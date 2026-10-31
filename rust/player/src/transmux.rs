//! MPEG-TS segment -> fragmented MP4, the job hls.js used to do in the
//! browser. H.264 video and AAC audio (what every Nyxframe rendition
//! carries); anything else is reported so the player can fall back to
//! another rendition or the plain file.

use crate::fmp4::{self, AudioConfig, Run, Sample, VideoConfig};
use crate::ts::{self, Codec};

#[derive(Debug, Clone, PartialEq)]
pub enum TransmuxError {
    /// A codec Media Source can't take from us ("hevc", "mp3", ...).
    Unsupported(String),
    /// No audio or video found in the segment.
    Empty,
}

impl std::fmt::Display for TransmuxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransmuxError::Unsupported(c) => write!(f, "unsupported codec: {c}"),
            TransmuxError::Empty => write!(f, "segment has no audio or video"),
        }
    }
}

#[derive(Debug, Default)]
pub struct Output {
    /// A new init segment, when the stream setup changed (first segment,
    /// or a switch to a rendition with different codec parameters).
    pub init: Option<Vec<u8>>,
    /// moof + mdat for this segment.
    pub data: Vec<u8>,
    /// MIME codecs, e.g. `avc1.64001f,mp4a.40.2`.
    pub codecs: String,
    /// Media time covered, in seconds (on the playlist timeline).
    pub start: f64,
    pub end: f64,
    pub has_video: bool,
    pub has_audio: bool,
}

#[derive(Default)]
pub struct Transmuxer {
    video: Option<VideoConfig>,
    audio: Option<AudioConfig>,
    emitted_init: Option<Vec<u8>>,
    /// 90 kHz ticks subtracted from TS timestamps so playback time matches
    /// the playlist timeline. Fixed per rendition.
    offset: Option<i64>,
    rendition: Option<String>,
    sequence: u32,
}

fn codec_name(c: Codec) -> String {
    match c {
        Codec::H264 => "h264".into(),
        Codec::Hevc => "hevc".into(),
        Codec::Aac => "aac".into(),
        Codec::Mp3 => "mp3".into(),
        Codec::Other(t) => format!("stream type 0x{t:02x}"),
    }
}

impl Transmuxer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget timing (call after switching to a different rendition, or a
    /// discontinuity).
    pub fn reset_timeline(&mut self) {
        self.offset = None;
    }

    /// Repackage one segment. `rendition` identifies the quality it came
    /// from and `playlist_start` is the segment's start in its playlist.
    pub fn push(&mut self, segment: &[u8], rendition: &str, playlist_start: f64) -> Result<Output, TransmuxError> {
        if self.rendition.as_deref() != Some(rendition) {
            self.rendition = Some(rendition.to_string());
            self.offset = None;
        }
        let d = ts::demux(segment);
        if let Some(c) = d.video_codec.filter(|c| *c != Codec::H264) {
            return Err(TransmuxError::Unsupported(codec_name(c)));
        }
        if let Some(c) = d.audio_codec.filter(|c| *c != Codec::Aac) {
            return Err(TransmuxError::Unsupported(codec_name(c)));
        }

        // ---- video access units -> AVCC samples
        let mut v_samples: Vec<(i64, i64, bool, Vec<u8>)> = Vec::new(); // dts, pts, key, data
        for pes in &d.video {
            let (Some(pts), Some(dts)) = (pes.pts, pes.dts) else { continue };
            let mut data = Vec::with_capacity(pes.data.len() + 16);
            let mut key = false;
            for nal in ts::nal_units(&pes.data) {
                match nal[0] & 0x1f {
                    7 => {
                        if let Some((w, h)) = ts::sps_dimensions(nal) {
                            let pps = self.video.as_ref().map(|v| v.pps.clone()).unwrap_or_default();
                            if self.video.as_ref().is_none_or(|v| v.sps != nal) {
                                self.video = Some(VideoConfig { sps: nal.to_vec(), pps, width: w, height: h });
                            }
                        }
                        continue;
                    }
                    8 => {
                        if let Some(v) = self.video.as_mut() {
                            v.pps = nal.to_vec();
                        } else {
                            self.video = Some(VideoConfig { sps: Vec::new(), pps: nal.to_vec(), width: 0, height: 0 });
                        }
                        continue;
                    }
                    9 => continue, // access unit delimiter
                    5 => key = true,
                    _ => {}
                }
                data.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                data.extend_from_slice(nal);
            }
            if !data.is_empty() {
                v_samples.push((dts, pts, key, data));
            }
        }
        let video_ok = self.video.as_ref().is_some_and(|v| !v.sps.is_empty() && !v.pps.is_empty()) && !v_samples.is_empty();

        // ---- audio frames
        let mut a_frames: Vec<(i64, Vec<u8>)> = Vec::new();
        let mut a_cfg = None;
        for pes in &d.audio {
            let Some(pts) = pes.pts else { continue };
            let (cfg, frames) = ts::adts_frames(&pes.data);
            if let Some(c) = cfg {
                a_cfg = Some(c);
                let step = 1024.0 * 90_000.0 / c.sample_rate() as f64;
                for (k, f) in frames.iter().enumerate() {
                    a_frames.push((pts + (k as f64 * step).round() as i64, f.to_vec()));
                }
            }
        }
        if let Some(c) = a_cfg {
            let cfg = AudioConfig { object_type: c.object_type, sample_rate: c.sample_rate(), channels: c.channels.max(1) as u16, asc: c.audio_specific_config().to_vec() };
            if self.audio.as_ref().is_none_or(|a| a.asc != cfg.asc) {
                self.audio = Some(cfg);
            }
        }
        let audio_ok = self.audio.is_some() && !a_frames.is_empty();
        if !video_ok && !audio_ok {
            return Err(TransmuxError::Empty);
        }

        // ---- timeline
        let first = if video_ok { v_samples.iter().map(|s| s.0).min().unwrap_or(0) } else { a_frames[0].0 };
        let offset = *self.offset.get_or_insert(first - (playlist_start * 90_000.0).round() as i64);

        // ---- init segment when the setup changed
        // Track set comes from what the stream carries, not from this one
        // segment, so a segment that happens to lack audio frames doesn't
        // swap in a video-only init segment.
        let video_cfg = self.video.clone().filter(|v| !v.sps.is_empty() && !v.pps.is_empty() && d.video_codec.is_some());
        let audio_cfg = self.audio.clone().filter(|_| d.audio_codec.is_some());
        let init = fmp4::init_segment(video_cfg.as_ref(), audio_cfg.as_ref());
        let new_init = if self.emitted_init.as_ref() != Some(&init) {
            self.emitted_init = Some(init.clone());
            Some(init)
        } else {
            None
        };
        let codecs = [video_cfg.as_ref().map(|v| v.codec()), audio_cfg.as_ref().map(|a| a.codec())].into_iter().flatten().collect::<Vec<_>>().join(",");

        // ---- video run
        let mut v_meta = Vec::new();
        let mut v_data = Vec::new();
        let mut v_base = 0u64;
        let mut start = f64::MAX;
        let mut end: f64 = 0.0;
        if video_ok {
            v_samples.sort_by_key(|s| s.0);
            let avg = if v_samples.len() > 1 { ((v_samples.last().unwrap().0 - v_samples[0].0) / (v_samples.len() as i64 - 1)).max(1) } else { 3000 };
            v_base = (v_samples[0].0 - offset).max(0) as u64;
            for (i, s) in v_samples.iter().enumerate() {
                let next = v_samples.get(i + 1).map(|n| n.0).unwrap_or(s.0 + avg);
                v_meta.push(Sample { duration: (next - s.0).max(1) as u32, size: s.3.len() as u32, keyframe: s.2, cto: (s.1 - s.0) as i32 });
                v_data.extend_from_slice(&s.3);
            }
            start = start.min(v_base as f64 / 90_000.0);
            end = end.max((v_samples.last().unwrap().0 + avg - offset) as f64 / 90_000.0);
        }

        // ---- audio run
        let mut a_meta = Vec::new();
        let mut a_data = Vec::new();
        let mut a_base = 0u64;
        if let (true, Some(a)) = (audio_ok, &self.audio) {
            let rate = a.sample_rate as i64;
            a_base = (((a_frames[0].0 - offset).max(0) as i128 * rate as i128) / 90_000) as u64;
            for (_, f) in &a_frames {
                a_meta.push(Sample { duration: 1024, size: f.len() as u32, keyframe: true, cto: 0 });
                a_data.extend_from_slice(f);
            }
            let a_start = a_base as f64 / rate as f64;
            start = start.min(a_start);
            end = end.max(a_start + a_frames.len() as f64 * 1024.0 / rate as f64);
        }

        self.sequence = self.sequence.wrapping_add(1);
        let data = fmp4::fragment(
            self.sequence,
            &[
                Run { track: fmp4::VIDEO_TRACK, base_decode_time: v_base, samples: &v_meta, data: &v_data },
                Run { track: fmp4::AUDIO_TRACK, base_decode_time: a_base, samples: &a_meta, data: &a_data },
            ],
        );
        Ok(Output { init: new_init, data, codecs, start: if start == f64::MAX { playlist_start } else { start }, end, has_video: video_ok, has_audio: audio_ok })
    }
}
