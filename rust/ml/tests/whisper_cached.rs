//! Checks the cached decoder (whisper_model.rs) against candle's reference
//! Whisper on real audio, and times a full transcription.
//! `NYX_WHISPER_DIR=<whisper-base dir> NYX_WHISPER_PCM=<16 kHz mono f32le file>
//!  cargo test --release -p nyxframe-ml --test whisper_cached -- --ignored --nocapture`

use candle::{Device, IndexOp, Tensor};
use candle_nn::VarBuilder;
use candle_transformers::models::whisper::{self as m, Config};
use std::time::Instant;

fn setup() -> Option<(std::path::PathBuf, Vec<f32>)> {
    let dir = std::path::PathBuf::from(std::env::var("NYX_WHISPER_DIR").ok()?);
    let raw = std::fs::read(std::env::var("NYX_WHISPER_PCM").ok()?).ok()?;
    Some((dir, nyxframe_ml::from_bytes(&raw)))
}

fn argmax(v: &[f32]) -> u32 {
    v.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i as u32).unwrap()
}

#[test]
#[ignore]
fn cached_decoder_matches_candle() {
    let Some((dir, pcm)) = setup() else { return };
    let dev = Device::Cpu;
    let cfg: Config = serde_json::from_slice(&std::fs::read(dir.join("config.json")).unwrap()).unwrap();
    let vb = unsafe { VarBuilder::from_mmaped_safetensors(&[dir.join("model.safetensors")], m::DTYPE, &dev).unwrap() };
    let mut reference = m::model::Whisper::load(&vb, cfg.clone()).unwrap();
    let ours = nyxframe_ml::whisper_model::Model::load(&vb, &cfg).unwrap();
    let filters = nyxframe_ml::mel::filters(m::SAMPLE_RATE, m::N_FFT, cfg.num_mel_bins);
    let mut padded = pcm[..pcm.len().min(m::N_SAMPLES)].to_vec();
    padded.resize(m::N_SAMPLES * 2, 0.0);
    let mel = m::audio::pcm_to_mel(&cfg, &padded, &filters);
    let frames = mel.len() / cfg.num_mel_bins;
    let mel = Tensor::from_vec(mel, (1, cfg.num_mel_bins, frames), &dev).unwrap().narrow(2, 0, m::N_FRAMES).unwrap();

    let a_ref = reference.encoder.forward(&mel, true).unwrap();
    let a_ours = ours.encoder.forward(&mel).unwrap();
    let diff = (&a_ref - &a_ours).unwrap().abs().unwrap().max_all().unwrap().to_scalar::<f32>().unwrap();
    println!("encoder max |diff| = {diff:e}");
    assert!(diff < 1e-3, "encoders differ by {diff}");

    // 60 greedy steps from <|sot|><|en|><|transcribe|>, both ways.
    let tok = |t: &str| -> u32 {
        let tk = tokenizers::Tokenizer::from_file(dir.join("tokenizer.json")).unwrap();
        tk.token_to_id(t).unwrap()
    };
    let prompt = vec![tok(m::SOT_TOKEN), tok("<|en|>"), tok(m::TRANSCRIBE_TOKEN)];
    let steps = 60;
    let t0 = Instant::now();
    let mut toks = prompt.clone();
    for i in 0..steps {
        let t = Tensor::new(toks.as_slice(), &dev).unwrap().unsqueeze(0).unwrap();
        let ys = reference.decoder.forward(&t, &a_ref, i == 0).unwrap();
        let (_, seq, _) = ys.dims3().unwrap();
        let l = reference.decoder.final_linear(&ys.i((..1, seq - 1..)).unwrap()).unwrap().i(0).unwrap().i(0).unwrap().to_vec1::<f32>().unwrap();
        toks.push(argmax(&l));
    }
    let t_ref = t0.elapsed();
    let t0 = Instant::now();
    let mut toks2 = prompt.clone();
    let mut st = ours.decoder.start(&a_ours).unwrap();
    for i in 0..steps {
        let feed: Vec<u32> = if i == 0 { toks2.clone() } else { vec![*toks2.last().unwrap()] };
        let ys = ours.decoder.step(&mut st, &feed).unwrap();
        let (_, seq, _) = ys.dims3().unwrap();
        let l = ours.decoder.logits_at(&ys, seq - 1).unwrap().to_vec1::<f32>().unwrap();
        toks2.push(argmax(&l));
    }
    let t_ours = t0.elapsed();
    println!("decoder {steps} steps: candle {:.2?}, cached {:.2?} ({:.1}x)", t_ref, t_ours, t_ref.as_secs_f64() / t_ours.as_secs_f64());
    assert_eq!(toks, toks2, "token sequences differ");
}

#[test]
#[ignore]
fn transcribe_speed() {
    let Some((dir, pcm)) = setup() else { return };
    nyxframe_ml::init_threads(std::env::var("NYX_ML_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(3));
    let mut w = nyxframe_ml::whisper::Whisper::load(&dir).unwrap();
    let t0 = Instant::now();
    let segs = w.transcribe(&pcm, 0.0, Some("en")).unwrap();
    let secs = t0.elapsed().as_secs_f64();
    let audio = pcm.len() as f64 / 16000.0;
    println!("{audio:.0} s of audio in {secs:.1} s ({:.2}x realtime), {} segments", audio / secs, segs.len());
    for s in segs.iter().take(6) {
        println!("  [{:.1} - {:.1}] {}", s.start, s.end, s.text);
    }
    assert!(!segs.is_empty());
}
