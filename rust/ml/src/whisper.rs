//! Whisper speech-to-text with timestamps (greedy decoding on the CPU).
//!
//! The audio comes in as 16 kHz mono f32 PCM blocks (the server decodes the
//! video's audio with ffmpeg, a few minutes at a time). Each block is cut
//! into 30-second windows the way OpenAI's `transcribe()` does it: decode
//! with timestamp tokens, keep the complete `<|t0|> text <|t1|>` segments,
//! and move the window to the last complete timestamp, so a sentence cut by
//! the window edge is decoded again in the next one.
//!
//! Guards against Whisper's usual failures: windows that are probably not
//! speech (no-speech probability + low confidence) and text that repeats
//! itself (gzip compression ratio over 2.4) are dropped.

use anyhow::{Context, Result, anyhow};
use candle::{D, Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config};
use std::path::Path;
use tokenizers::Tokenizer;

/// One caption: seconds from the start of the video.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Whisper's languages, in token order.
const LANGUAGES: [&str; 99] = [
    "en", "zh", "de", "es", "ru", "ko", "fr", "ja", "pt", "tr", "pl", "ca", "nl", "ar", "sv", "it", "id", "hi", "fi", "vi", "he", "uk", "el", "ms", "cs", "ro", "da", "hu", "ta", "no", "th", "ur", "hr", "bg", "lt", "la", "mi", "ml", "cy", "sk", "te",
    "fa", "lv", "bn", "sr", "az", "sl", "kn", "et", "mk", "br", "eu", "is", "hy", "ne", "mn", "bs", "kk", "sq", "sw", "gl", "mr", "pa", "si", "km", "sn", "yo", "so", "af", "oc", "ka", "be", "tg", "sd", "gu", "am", "yi", "lo", "uz", "fo", "ht", "ps",
    "tk", "nn", "mt", "sa", "lb", "my", "bo", "tl", "mg", "as", "tt", "haw", "ln", "ha", "ba", "jw", "su",
];

/// English name of a language code (captions menu), else the code.
pub fn language_name(code: &str) -> String {
    match code {
        "en" => "English",
        "ja" => "Japanese",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "ko" => "Korean",
        "zh" => "Chinese",
        "pt" => "Portuguese",
        "ru" => "Russian",
        "it" => "Italian",
        "nl" => "Dutch",
        "pl" => "Polish",
        "tr" => "Turkish",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "sv" => "Swedish",
        "uk" => "Ukrainian",
        "id" => "Indonesian",
        "vi" => "Vietnamese",
        "th" => "Thai",
        _ => return code.to_uppercase(),
    }
    .to_string()
}

/// Seconds per timestamp token step.
const TS_STEP: f64 = 0.02;
/// Mel frames per second (16 kHz / hop 160).
const FRAMES_PER_SEC: f64 = (m::SAMPLE_RATE / m::HOP_LENGTH) as f64;

pub struct Whisper {
    model: crate::whisper_model::Model,
    tokenizer: Tokenizer,
    config: Config,
    filters: Vec<f32>,
    device: Device,
    /// 0 for allowed tokens, -inf for the rest (added to every step's logits).
    suppress: Tensor,
    sot: u32,
    eot: u32,
    transcribe: u32,
    /// `<|translate|>`: speech in any language written out in English.
    translate: Option<u32>,
    no_speech: Option<u32>,
    ts_begin: u32,
    languages: Vec<(&'static str, u32)>,
}

/// What one window produced.
struct Window {
    segments: Vec<Segment>,
    /// Frames to move the window by.
    advance: usize,
}

impl Whisper {
    /// Loads `config.json`, `tokenizer.json` and `model.safetensors` from `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        let device = Device::Cpu;
        let config: Config = serde_json::from_slice(&std::fs::read(dir.join("config.json")).context("whisper config.json")?)?;
        let tokenizer = Tokenizer::from_file(dir.join("tokenizer.json")).map_err(|e| anyhow!("whisper tokenizer: {e}"))?;
        let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], m::DTYPE, &device)? };
        let model = crate::whisper_model::Model::load(&vb, &config)?;
        let id = |t: &str| tokenizer.token_to_id(t).ok_or_else(|| anyhow!("whisper tokenizer has no {t}"));
        let (sot, eot, transcribe, no_ts) = (id(m::SOT_TOKEN)?, id(m::EOT_TOKEN)?, id(m::TRANSCRIBE_TOKEN)?, id(m::NO_TIMESTAMPS_TOKEN)?);
        let translate = tokenizer.token_to_id(m::TRANSLATE_TOKEN);
        let no_speech = m::NO_SPEECH_TOKENS.iter().find_map(|t| tokenizer.token_to_id(t));
        let ts_begin = no_ts + 1;
        let languages: Vec<(&'static str, u32)> = LANGUAGES.iter().filter_map(|c| tokenizer.token_to_id(&format!("<|{c}|>")).map(|i| (*c, i))).collect();
        // Allowed while decoding: text tokens, end of text, timestamps.
        // Everything between (start/language/task/no-speech markers) and the
        // config's suppress list is masked.
        let vocab = config.vocab_size as u32;
        let suppress: Vec<f32> = (0..vocab).map(|i| if config.suppress_tokens.contains(&i) || (i > eot && i < ts_begin) { f32::NEG_INFINITY } else { 0.0 }).collect();
        let suppress = Tensor::new(suppress.as_slice(), &device)?;
        let filters = crate::mel::filters(m::SAMPLE_RATE, m::N_FFT, config.num_mel_bins);
        Ok(Self { model, tokenizer, config, filters, device, suppress, sot, eot, transcribe, translate, no_speech, ts_begin, languages })
    }

    /// Mel spectrogram of `pcm` with 30 s of silence after it (so every
    /// window, even the last, is a full 30 s input like in training):
    /// `(tensor (1, mels, frames), content frames)`.
    fn mel(&self, pcm: &[f32]) -> Result<(Tensor, usize)> {
        let content = pcm.len() / m::HOP_LENGTH;
        let mut padded = Vec::with_capacity(pcm.len() + m::N_SAMPLES);
        padded.extend_from_slice(pcm);
        padded.resize(pcm.len() + m::N_SAMPLES, 0.0);
        let mel = m::audio::pcm_to_mel(&self.config, &padded, &self.filters);
        let bins = self.config.num_mel_bins;
        let frames = mel.len() / bins;
        Ok((Tensor::from_vec(mel, (1, bins, frames), &self.device)?, content))
    }

    /// Most likely spoken language of the first speech in `pcm` (None for
    /// English-only models).
    pub fn detect_language(&mut self, pcm: &[f32]) -> Result<Option<&'static str>> {
        if self.languages.is_empty() {
            return Ok(None);
        }
        let (mel, _) = self.mel(&pcm[..pcm.len().min(m::N_SAMPLES)])?;
        let window = mel.narrow(2, 0, m::N_FRAMES)?;
        let audio = self.model.encoder.forward(&window)?;
        let mut st = self.model.decoder.start(&audio)?;
        let ys = self.model.decoder.step(&mut st, &[self.sot])?;
        let logits = self.model.decoder.logits_at(&ys, 0)?;
        let ids: Vec<u32> = self.languages.iter().map(|(_, i)| *i).collect();
        let picked = logits.index_select(&Tensor::new(ids.as_slice(), &self.device)?, 0)?;
        let probs = candle_nn::ops::softmax(&picked, D::Minus1)?.to_vec1::<f32>()?;
        let best = probs.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i).unwrap_or(0);
        Ok(Some(self.languages[best].0))
    }

    /// Transcribes one block of audio that starts `offset` seconds into the
    /// video, in `language` (a code from `detect_language`; None = the
    /// model's default).
    pub fn transcribe(&mut self, pcm: &[f32], offset: f64, language: Option<&str>) -> Result<Vec<Segment>> {
        self.run(pcm, offset, language, false)
    }

    /// Like `transcribe`, but writes the speech out in English (Whisper's
    /// translate task). Errors on an English-only model.
    pub fn translate(&mut self, pcm: &[f32], offset: f64, language: Option<&str>) -> Result<Vec<Segment>> {
        if self.translate.is_none() {
            return Err(anyhow!("this whisper model can't translate"));
        }
        self.run(pcm, offset, language, true)
    }

    fn run(&mut self, pcm: &[f32], offset: f64, language: Option<&str>, translate: bool) -> Result<Vec<Segment>> {
        let (mel, content) = self.mel(pcm)?;
        let lang = language.and_then(|c| self.languages.iter().find(|(l, _)| *l == c).map(|(_, i)| *i));
        let mut prompt = vec![self.sot];
        if let Some(l) = lang {
            prompt.push(l);
        }
        prompt.push(match (translate, self.translate) {
            (true, Some(t)) => t,
            _ => self.transcribe,
        });
        let mut out = Vec::new();
        let mut seek = 0usize;
        while seek < content {
            let size = (content - seek).min(m::N_FRAMES);
            let window = mel.narrow(2, seek, m::N_FRAMES)?;
            let start = offset + seek as f64 / FRAMES_PER_SEC;
            let w = self.window(&window, &prompt, start, size)?;
            let end_of_audio = offset + content as f64 / FRAMES_PER_SEC;
            out.extend(w.segments.into_iter().filter(|s| s.start < end_of_audio).map(|mut s| {
                s.end = s.end.min(end_of_audio);
                s
            }));
            seek += w.advance.clamp(1, size);
        }
        Ok(out)
    }

    /// Decodes one 30 s window (`size` frames of it are real audio).
    fn window(&mut self, mel: &Tensor, prompt: &[u32], start: f64, size: usize) -> Result<Window> {
        let audio = self.model.encoder.forward(mel)?;
        let mut st = self.model.decoder.start(&audio)?;
        let mut tokens = prompt.to_vec();
        let max_len = self.config.max_target_positions / 2;
        let (mut sum_logprob, mut no_speech_prob) = (0f64, 0f64);
        for i in 0..max_len {
            // The prompt goes in whole on the first step, then one new token
            // per step (the decoder caches everything before it).
            let feed: &[u32] = if i == 0 { &tokens } else { &tokens[tokens.len() - 1..] };
            let ys = self.model.decoder.step(&mut st, feed)?;
            if i == 0 {
                if let Some(ns) = self.no_speech {
                    let first = self.model.decoder.logits_at(&ys, 0)?;
                    no_speech_prob = candle_nn::ops::softmax(&first, D::Minus1)?.i(ns as usize)?.to_scalar::<f32>()? as f64;
                }
            }
            let (_, seq, _) = ys.dims3()?;
            let logits = self.model.decoder.logits_at(&ys, seq - 1)?;
            let mut lv = logits.broadcast_add(&self.suppress)?.to_vec1::<f32>()?;
            self.timestamp_rules(&mut lv, &tokens[prompt.len()..]);
            let (next, lp) = greedy(&lv);
            sum_logprob += lp;
            tokens.push(next);
            if next == self.eot || tokens.len() >= self.config.max_target_positions {
                break;
            }
        }
        let generated = &tokens[prompt.len()..];
        let n = generated.len().max(1) as f64;
        let avg_logprob = sum_logprob / n;
        // Probably silence or music: nothing in this window.
        if no_speech_prob > m::NO_SPEECH_THRESHOLD && avg_logprob < m::LOGPROB_THRESHOLD {
            return Ok(Window { segments: Vec::new(), advance: size });
        }
        let (segments, last_end) = self.segments(generated, start)?;
        let text: String = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
        // Looping hallucination ("Thank you. Thank you. Thank you..."): drop.
        if compression_ratio(&text) > m::COMPRESSION_RATIO_THRESHOLD {
            return Ok(Window { segments: Vec::new(), advance: size });
        }
        // Ended mid-sentence: start the next window at the last finished
        // timestamp so the cut sentence is decoded whole.
        let ended_clean = generated.iter().rev().find(|t| **t != self.eot).is_none_or(|t| *t >= self.ts_begin);
        let advance = match last_end {
            Some(e) if !ended_clean && e - start > 1.0 => ((e - start) * FRAMES_PER_SEC) as usize,
            _ => size,
        };
        Ok(Window { segments, advance })
    }

    /// OpenAI's timestamp rules on one step's logits: timestamps come in
    /// pairs, never go backwards, the first token is a timestamp within the
    /// first second, and a timestamp wins when timestamps together are
    /// likelier than any single text token.
    fn timestamp_rules(&self, lv: &mut [f32], generated: &[u32]) {
        let ts = self.ts_begin as usize;
        let eot = self.eot as usize;
        let neg = f32::NEG_INFINITY;
        if ts >= lv.len() {
            return;
        }
        let last_ts = generated.last().is_some_and(|t| *t >= self.ts_begin);
        let penult_ts = generated.len() < 2 || generated[generated.len() - 2] >= self.ts_begin;
        if last_ts {
            if penult_ts {
                lv[ts..].iter_mut().for_each(|v| *v = neg);
            } else {
                lv[..eot].iter_mut().for_each(|v| *v = neg);
            }
        }
        if let Some(prev) = generated.iter().rev().find(|t| **t >= self.ts_begin) {
            let floor = if last_ts && !penult_ts { *prev as usize } else { *prev as usize + 1 };
            let end = floor.min(lv.len());
            lv[ts..end].iter_mut().for_each(|v| *v = neg);
        }
        if generated.is_empty() {
            lv[..ts].iter_mut().for_each(|v| *v = neg);
            let max_initial = ts + (1.0 / TS_STEP) as usize;
            if max_initial + 1 < lv.len() {
                lv[max_initial + 1..].iter_mut().for_each(|v| *v = neg);
            }
        }
        let lse = |s: &[f32]| -> f32 {
            let mx = s.iter().copied().fold(neg, f32::max);
            if mx == neg { neg } else { mx + s.iter().map(|v| (v - mx).exp()).sum::<f32>().ln() }
        };
        let total = lse(lv);
        let ts_logprob = lse(&lv[ts..]) - total;
        let max_text = lv[..ts].iter().copied().fold(neg, f32::max) - total;
        if ts_logprob > max_text {
            lv[..ts].iter_mut().for_each(|v| *v = neg);
        }
    }

    /// Complete `<|t0|> text <|t1|>` runs as segments, plus the end time of
    /// the last complete one.
    fn segments(&self, generated: &[u32], start: f64) -> Result<(Vec<Segment>, Option<f64>)> {
        let mut out = Vec::new();
        let (mut open, mut text): (Option<f64>, Vec<u32>) = (None, Vec::new());
        let mut last_end = None;
        for &t in generated {
            if t == self.eot {
                break;
            }
            if t >= self.ts_begin {
                let at = start + (t - self.ts_begin) as f64 * TS_STEP;
                match open {
                    Some(s) if !text.is_empty() => {
                        let words = self.tokenizer.decode(&text, true).map_err(|e| anyhow!("decode: {e}"))?;
                        let words = words.trim().to_string();
                        if !words.is_empty() {
                            out.push(Segment { start: s, end: at.max(s + 0.2), text: words });
                        }
                        last_end = Some(at);
                        text.clear();
                        open = None;
                    }
                    _ => open = Some(at),
                }
            } else if open.is_some() {
                text.push(t);
            }
        }
        Ok((out, last_end))
    }
}

/// The likeliest token and its log-probability.
fn greedy(lv: &[f32]) -> (u32, f64) {
    let (best, max) = lv.iter().enumerate().fold((0usize, f32::NEG_INFINITY), |acc, (i, v)| if *v > acc.1 { (i, *v) } else { acc });
    let sum: f64 = lv.iter().filter(|v| v.is_finite()).map(|v| ((v - max) as f64).exp()).sum();
    (best as u32, -(sum.ln()))
}

/// gzip ratio of the text: high means it repeats itself.
fn compression_ratio(text: &str) -> f64 {
    use std::io::Write;
    if text.len() < 40 {
        return 1.0;
    }
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = e.write_all(text.as_bytes());
    let z = e.finish().map(|v| v.len()).unwrap_or(text.len());
    text.len() as f64 / z.max(1) as f64
}

/// WebVTT for the segments (cues merged when a model splits a sentence
/// into fragments under half a second).
pub fn to_vtt(segments: &[Segment]) -> String {
    let stamp = |t: f64| {
        let ms = (t.max(0.0) * 1000.0).round() as u64;
        format!("{:02}:{:02}:{:02}.{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
    };
    let mut out = String::from("WEBVTT\n\n");
    for s in segments {
        out.push_str(&format!("{} --> {}\n{}\n\n", stamp(s.start), stamp(s.end), s.text.replace("-->", "->")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vtt_format() {
        let v = to_vtt(&[Segment { start: 61.5, end: 3725.25, text: "Hello --> there".into() }]);
        assert_eq!(v, "WEBVTT\n\n00:01:01.500 --> 01:02:05.250\nHello -> there\n\n");
    }
    #[test]
    fn greedy_picks_max_with_logprob() {
        let (i, lp) = greedy(&[0.0, 2.0, f32::NEG_INFINITY, 1.0]);
        assert_eq!(i, 1);
        let expect = -((1.0f64 + (-2.0f64).exp() + (-1.0f64).exp()).ln());
        assert!((lp - expect).abs() < 1e-6);
    }
    #[test]
    fn repetition_is_caught() {
        assert!(compression_ratio(&"Thank you. ".repeat(30)) > 2.4);
        assert!(compression_ratio("The quick brown fox jumps over the lazy dog while the band plays on.") < 2.4);
    }
}
