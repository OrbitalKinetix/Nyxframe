//! One audio pass per video feeds three features:
//!
//! * **Even volume**: integrated loudness (ITU-R BS.1770-4, gated) and the
//!   peak, so the player can bring every video to the same level.
//! * **Smart speed**: the silent stretches (0.6 s or longer), which the
//!   player can play through quickly.
//! * **Skip intro / recap / credits**: a fingerprint of 16 bits five times a
//!   second (Haitsma–Kalker style band-energy differences), matched across
//!   a series or an uploader's videos by [`super::skips`].
//!
//! The decode is ffmpeg to 16 kHz mono floats on a pipe, read in small
//! chunks: memory stays at a few hundred KB however long the video is. The
//! analysis runs on its own thread at nice 15 next to a nice-15 ffmpeg,
//! one video at a time, opened videos first, the backlog resting as long
//! as each one took, and waiting while the machine is busy.

use crate::app::{App, AppRef};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::io::Read;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const RATE: f64 = 16_000.0;
/// Fingerprint frames per second.
pub const FP_HZ: f64 = 5.0;
const BLOCK: usize = 1600; // 100 ms
const FP_STEP: usize = 3200; // 200 ms
const FFT_N: usize = 2048;
const MAX_SECONDS: f64 = 3.0 * 3600.0;
/// Loudness the player aims for.
pub const TARGET_LUFS: f64 = -16.0;

// ---- K-weighting (BS.1770 two-stage filter, coefficients for any rate) -------------------------------
#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

fn k_weighting(fs: f64) -> [Biquad; 2] {
    // Stage 1: high shelf (head effects).
    let (f0, g, q) = (1681.974450955533, 3.999843853973347, 0.7071752369554196);
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let vh = 10f64.powf(g / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let a0 = 1.0 + k / q + k * k;
    let shelf = Biquad { b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0], z: [0.0; 2] };
    // Stage 2: high pass (RLB).
    let (f0, q) = (38.13547087602444, 0.5003270373238773);
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let hp = Biquad { b: [1.0, -2.0, 1.0], a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0], z: [0.0; 2] };
    [shelf, hp]
}

/// Integrated loudness (LUFS) from 100 ms mean squares of K-weighted audio:
/// 400 ms blocks every 100 ms, absolute gate -70 LUFS, relative gate -10 LU.
pub fn integrated_lufs(ms100: &[f64]) -> Option<f64> {
    if ms100.len() < 4 {
        return None;
    }
    let lufs = |z: f64| -0.691 + 10.0 * z.max(1e-12).log10();
    let blocks: Vec<f64> = ms100.windows(4).map(|w| w.iter().sum::<f64>() / 4.0).collect();
    let abs: Vec<f64> = blocks.iter().copied().filter(|z| lufs(*z) > -70.0).collect();
    if abs.is_empty() {
        return None;
    }
    let rel = lufs(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
    let gated: Vec<f64> = abs.into_iter().filter(|z| lufs(*z) > rel).collect();
    (!gated.is_empty()).then(|| lufs(gated.iter().sum::<f64>() / gated.len() as f64))
}

/// Silent stretches (seconds) from 100 ms RMS levels in dBFS: runs under
/// `threshold` lasting `min_len` seconds or more, trimmed so a breath stays.
pub fn silences(db100: &[f32], threshold: f32, min_len: f64) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let close = |s: usize, e: usize, out: &mut Vec<[f64; 2]>| {
        let (a, b) = (s as f64 * 0.1 + 0.15, e as f64 * 0.1 - 0.1);
        if (e - s) as f64 * 0.1 >= min_len && b - a >= 0.3 {
            out.push([(a * 10.0).round() / 10.0, (b * 10.0).round() / 10.0]);
        }
    };
    for (i, l) in db100.iter().enumerate() {
        match (start, *l < threshold) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                close(s, i, &mut out);
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        close(s, db100.len(), &mut out);
    }
    out.truncate(5000);
    out
}

// ---- fingerprint ----------------------------------------------------------------------------------------
struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    window: Vec<f32>,
    rev: Vec<usize>,
}

impl Fft {
    fn new(n: usize) -> Self {
        let bits = n.trailing_zeros();
        let rev = (0..n).map(|i| i.reverse_bits() >> (usize::BITS - bits)).collect();
        let tw = |f: fn(f64) -> f64| (0..n / 2).map(|i| f(-2.0 * std::f64::consts::PI * i as f64 / n as f64) as f32).collect();
        let window = (0..n).map(|i| (0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos()) as f32).collect();
        Fft { n, cos: tw(f64::cos), sin: tw(f64::sin), window, rev }
    }

    /// Power spectrum (first n/2 bins) of a real frame, Hann-windowed.
    fn power(&self, frame: &[f32], re: &mut Vec<f32>, im: &mut Vec<f32>) -> Vec<f32> {
        re.clear();
        im.clear();
        re.resize(self.n, 0.0);
        im.resize(self.n, 0.0);
        for (i, x) in frame.iter().enumerate().take(self.n) {
            re[self.rev[i]] = x * self.window[i];
        }
        let mut len = 2;
        while len <= self.n {
            let step = self.n / len;
            for start in (0..self.n).step_by(len) {
                for k in 0..len / 2 {
                    let (wr, wi) = (self.cos[k * step], self.sin[k * step]);
                    let (a, b) = (start + k, start + k + len / 2);
                    let (tr, ti) = (re[b] * wr - im[b] * wi, re[b] * wi + im[b] * wr);
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len <<= 1;
        }
        (0..self.n / 2).map(|i| re[i] * re[i] + im[i] * im[i]).collect()
    }
}

/// 18 log-spaced band edges from 300 Hz to 3 kHz, as FFT bins.
fn band_edges() -> Vec<usize> {
    (0..18).map(|i| ((300.0 * 10f64.powf(i as f64 / 17.0)) / (RATE / FFT_N as f64)).round() as usize).collect()
}

/// 16-bit sub-fingerprint from two frames' band energies. 0 = no data.
pub fn sub_fingerprint(cur: &[f32], prev: &[f32]) -> u16 {
    let mut h = 0u16;
    for b in 0..16 {
        if (cur[b] - cur[b + 1]) - (prev[b] - prev[b + 1]) > 0.0 {
            h |= 1 << b;
        }
    }
    if h == 0 { 1 } else { h }
}

/// Everything one pass measures.
pub struct Analysis {
    pub seconds: f64,
    pub lufs: Option<f64>,
    pub peak_db: f64,
    pub silences: Vec<[f64; 2]>,
    pub fp: Vec<u16>,
}

/// Streaming analyzer: push 16 kHz mono samples, then `finish`.
pub struct Analyzer {
    k: [Biquad; 2],
    blk_k: f64,
    blk_sq: f64,
    blk_n: usize,
    ms100: Vec<f64>,
    db100: Vec<f32>,
    peak: f32,
    ring: Vec<f32>,
    ring_pos: usize,
    filled: usize,
    since_fp: usize,
    fft: Fft,
    edges: Vec<usize>,
    prev_bands: Option<Vec<f32>>,
    fp: Vec<u16>,
    re: Vec<f32>,
    im: Vec<f32>,
    total: usize,
}

impl Default for Analyzer {
    fn default() -> Self {
        Self::new()
    }
}

impl Analyzer {
    pub fn new() -> Self {
        Analyzer {
            k: k_weighting(RATE),
            blk_k: 0.0,
            blk_sq: 0.0,
            blk_n: 0,
            ms100: Vec::new(),
            db100: Vec::new(),
            peak: 0.0,
            ring: vec![0.0; FFT_N],
            ring_pos: 0,
            filled: 0,
            since_fp: 0,
            fft: Fft::new(FFT_N),
            edges: band_edges(),
            prev_bands: None,
            fp: Vec::new(),
            re: Vec::new(),
            im: Vec::new(),
            total: 0,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        for &x in samples {
            self.total += 1;
            self.peak = self.peak.max(x.abs());
            let k0 = self.k[0].run(x as f64);
            let kx = self.k[1].run(k0);
            self.blk_k += kx * kx;
            self.blk_sq += (x as f64) * (x as f64);
            self.blk_n += 1;
            if self.blk_n == BLOCK {
                self.ms100.push(self.blk_k / BLOCK as f64);
                self.db100.push((10.0 * (self.blk_sq / BLOCK as f64).max(1e-12).log10()) as f32);
                self.blk_k = 0.0;
                self.blk_sq = 0.0;
                self.blk_n = 0;
            }
            self.ring[self.ring_pos] = x;
            self.ring_pos = (self.ring_pos + 1) % FFT_N;
            self.filled = (self.filled + 1).min(FFT_N);
            self.since_fp += 1;
            if self.since_fp == FP_STEP {
                self.since_fp = 0;
                self.fingerprint_frame();
            }
        }
    }

    fn fingerprint_frame(&mut self) {
        if self.filled < FFT_N {
            self.fp.push(0);
            return;
        }
        let frame: Vec<f32> = (0..FFT_N).map(|i| self.ring[(self.ring_pos + i) % FFT_N]).collect();
        let energy = frame.iter().map(|x| x * x).sum::<f32>() / FFT_N as f32;
        let power = self.fft.power(&frame, &mut self.re, &mut self.im);
        let bands: Vec<f32> = self.edges.windows(2).map(|w| power[w[0]..w[1].max(w[0] + 1)].iter().sum::<f32>().max(1e-12).ln()).collect();
        // Quieter than -55 dBFS: nothing to match on.
        let h = match &self.prev_bands {
            Some(prev) if energy > 3.2e-6 => sub_fingerprint(&bands, prev),
            _ => 0,
        };
        self.fp.push(h);
        self.prev_bands = Some(bands);
    }

    pub fn finish(self) -> Analysis {
        let lufs = integrated_lufs(&self.ms100);
        let threshold = lufs.map(|l| (l as f32 - 20.0).clamp(-55.0, -35.0)).unwrap_or(-45.0);
        Analysis {
            seconds: self.total as f64 / RATE,
            lufs,
            peak_db: 20.0 * (self.peak.max(1e-6) as f64).log10(),
            silences: silences(&self.db100, threshold, 0.6),
            fp: self.fp,
        }
    }
}

pub fn fp_bytes(fp: &[u16]) -> Vec<u8> {
    fp.iter().flat_map(|h| h.to_le_bytes()).collect()
}

pub fn fp_from(bytes: &[u8]) -> Vec<u16> {
    bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect()
}

/// The player's gain in dB toward [`TARGET_LUFS`], kept 1 dB under clipping
/// and within ±12 dB (boosts past +6 dB are left to the night mode).
pub fn gain_db(lufs: f64, peak_db: f64) -> f64 {
    let want = TARGET_LUFS - lufs;
    let headroom = -1.0 - peak_db;
    want.min(headroom.max(0.0)).clamp(-12.0, 6.0)
}

// ---- the decode (own thread, nice 15) ------------------------------------------------------------------
fn analyze_file(src: &str) -> Result<Analysis, String> {
    // SAFETY: setpriority on the calling thread (Linux: who=0 is this thread).
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 15);
    }
    let mut child = std::process::Command::new("nice")
        .args(["-n", "15"])
        .arg(crate::media_files::ffmpeg_bin())
        .args(["-nostdin", "-v", "error", "-threads", "1", "-i", src, "-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let mut out = child.stdout.take().ok_or("no ffmpeg output")?;
    let mut a = Analyzer::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut carry: Vec<u8> = Vec::new();
    let mut samples: Vec<f32> = Vec::with_capacity(16 * 1024);
    loop {
        let n = match out.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                let _ = child.kill();
                return Err(format!("reading audio: {e}"));
            }
        };
        carry.extend_from_slice(&buf[..n]);
        let whole = carry.len() / 4 * 4;
        samples.clear();
        samples.extend(carry[..whole].chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
        carry.drain(..whole);
        a.push(&samples);
        if a.total as f64 > MAX_SECONDS * RATE {
            let _ = child.kill();
            break;
        }
    }
    let _ = child.wait();
    if a.total < (RATE as usize) {
        return Err("no audio".into());
    }
    Ok(a.finish())
}

async fn analyze(src: String) -> Result<Analysis, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("nyx-audio".into())
        .spawn(move || {
            let _ = tx.send(analyze_file(&src));
        })
        .map_err(|e| e.to_string())?;
    rx.await.map_err(|_| "audio analysis thread ended".to_string())?
}

// ---- the job ---------------------------------------------------------------------------------------
static WANTED: Mutex<VecDeque<i64>> = Mutex::new(VecDeque::new());
static NEXT_BACKLOG: Mutex<Option<Instant>> = Mutex::new(None);

/// Puts a video first in line (someone opened it).
pub fn want(id: i64) {
    let mut q = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if !q.contains(&id) && q.len() < 500 {
        q.push_back(id);
    }
}

fn busy() -> bool {
    let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    let cpus = std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(1.0);
    load.is_some_and(|l| l > cpus * 0.75) || crate::jobs::io_stalled()
}

/// Job `audio_scan`: one video per pass.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if std::env::var("GALLERY_AUDIO_SCAN").is_ok_and(|v| matches!(v.as_str(), "0" | "false" | "off")) || busy() || !app.db.table_exists("media_audio").await {
        return None;
    }
    let next = WANTED.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
    let backlog = next.is_none();
    if backlog && NEXT_BACKLOG.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| Instant::now() < t) {
        return None;
    }
    let id = match next {
        Some(id) => id,
        None => app
            .db
            .opt(
                "SELECT m.id FROM media_items m LEFT JOIN media_audio a ON a.media_id=m.id WHERE m.media_kind='video' AND m.deleted_at IS NULL \
                 AND (a.media_id IS NULL OR (a.status='failed' AND a.analyzed_at < now() - interval '7 days')) ORDER BY m.id DESC LIMIT 1",
                &[],
            )
            .await?
            .i("id")?,
    };
    let t0 = Instant::now();
    let r = scan(&app, id).await;
    let secs = t0.elapsed().as_secs_f64();
    if backlog {
        let rest = (secs * 2.0).clamp(5.0, 1800.0);
        *NEXT_BACKLOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + Duration::from_secs_f64(rest));
    }
    match r {
        Ok(v) => Some(json!({ "media_id": id, "seconds": (secs * 10.0).round() / 10.0, "result": v })),
        Err(e) => {
            let _ = app
                .db
                .exec(
                    "INSERT INTO media_audio (media_id, status, error) VALUES ($1, 'failed', $2) ON CONFLICT (media_id) DO UPDATE SET status='failed', error=EXCLUDED.error, analyzed_at=now()",
                    &[id.into(), crate::util::cut(&e, 300).into()],
                )
                .await;
            Some(json!({ "media_id": id, "error": e }))
        }
    }
}

async fn scan(app: &App, id: i64) -> Result<Value, String> {
    let item = app
        .db
        .opt("SELECT id, user_id, storage_path, mime_type, original_filename, file_size, media_kind, updated_at, created_at, content_sha256, video_codecs FROM media_items WHERE id=$1 AND deleted_at IS NULL", &[id.into()])
        .await
        .ok_or("post is gone")?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err("not a video".into());
    }
    let src = crate::serve::source_or_blob(app, &item).await.ok_or("the video file is missing")?;
    let a = analyze(src).await?;
    let silences = json!(a.silences);
    app.db
        .exec(
            "INSERT INTO media_audio (media_id, status, lufs, peak_db, duration, silences, fp, error, analyzed_at, skips_checked_at) VALUES ($1, 'done', $2, $3, $4, $5, $6, NULL, now(), NULL) \
             ON CONFLICT (media_id) DO UPDATE SET status='done', lufs=EXCLUDED.lufs, peak_db=EXCLUDED.peak_db, duration=EXCLUDED.duration, silences=EXCLUDED.silences, fp=EXCLUDED.fp, \
             error=NULL, analyzed_at=now(), skips_checked_at=NULL",
            &[id.into(), a.lufs.into(), a.peak_db.into(), a.seconds.into(), P::Json(silences), P::Bytes(fp_bytes(&a.fp))],
        )
        .await?;
    let _ = app.db.exec("UPDATE media_items SET duration_seconds=$2 WHERE id=$1 AND duration_seconds IS NULL", &[id.into(), a.seconds.into()]).await;
    // Its siblings may share an intro or credits now that it has a fingerprint.
    super::skips::check(app, id).await;
    Ok(json!({ "lufs": a.lufs.map(|l| (l * 10.0).round() / 10.0), "silences": a.silences.len(), "fp_frames": a.fp.len() }))
}

/// Playback extras: `{ gain_db, lufs, silences }` once analysed, else null
/// (and the video goes first in line).
pub async fn load(app: &App, id: i64) -> Value {
    match app.db.opt("SELECT status, lufs, peak_db, silences FROM media_audio WHERE media_id=$1", &[id.into()]).await {
        Some(r) if r.s("status").as_deref() == Some("done") => {
            let lufs = r.f("lufs");
            json!({
                "lufs": lufs.map(|l| (l * 10.0).round() / 10.0),
                "gain_db": lufs.map(|l| (gain_db(l, r.f("peak_db").unwrap_or(0.0)) * 10.0).round() / 10.0),
                "target_lufs": TARGET_LUFS,
                "silences": r["silences"],
            })
        }
        Some(_) => Value::Null,
        None => {
            want(id);
            Value::Null
        }
    }
}

/// Job `duration_backfill`: probes the length of videos that have none
/// (400 per pass, header reads only), for the Browse length filter and Channels.
pub async fn duration_backfill(app: AppRef) -> Option<Value> {
    if crate::jobs::io_stalled() {
        return None;
    }
    let rows = app
        .db
        .all(
            "SELECT id, user_id, storage_path, mime_type, original_filename, file_size, media_kind, updated_at, created_at, content_sha256, video_codecs FROM media_items \
             WHERE media_kind='video' AND deleted_at IS NULL AND duration_seconds IS NULL ORDER BY id DESC LIMIT 400",
            &[],
        )
        .await;
    if rows.is_empty() {
        return None;
    }
    let mut done = 0;
    for item in &rows {
        let Some(src) = crate::serve::source_path(&app, item) else { continue };
        let (d, _) = crate::video::probe_duration_bitrate(&src).await;
        // 0 = unreadable: marked so it isn't probed every pass.
        let d = d.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
        let _ = app.db.exec("UPDATE media_items SET duration_seconds=$2 WHERE id=$1", &[item.i("id").unwrap_or(0).into(), d.into()]).await;
        done += 1;
    }
    Some(json!({ "probed": done }))
}

// ---- audio only -----------------------------------------------------------------------------------
/// The rungs whose segments the audio stream is cut from, smallest first
/// (every rung carries the same audio). Only finished ones: audio-only
/// never starts an encode.
const AUDIO_FROM: [&str; 7] = ["360p", "480p", "144p", "720p", "1080p", "1440p", "original"];

async fn audio_rung(app: &App, id: i64, item: &Value) -> Option<(String, String)> {
    let seed = crate::video::digest_seed(id, item);
    for q in AUDIO_FROM {
        let dir = crate::video::variant_dir(app, id, q, &seed);
        let d = dir.clone();
        let text = crate::util::blocking(move || if crate::video::variant_ready(&d) { std::fs::read_to_string(format!("{d}/playlist.m3u8")).ok() } else { None });
        if let Some(t) = text.filter(|t| t.contains(".ts")) {
            return Some((q.to_string(), t));
        }
    }
    None
}

fn access_qs(req: &Req) -> String {
    if let Some(a) = req.q("access") {
        return format!("&access={a}");
    }
    req.q("key").map(|k| format!("&key={k}")).unwrap_or_default()
}

/// GET /api/media/{media_id}/hls/audio/playlist.m3u8: the sound of a
/// finished rung (404 until one is ready; the player then just hides the picture).
pub async fn hls_playlist(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    crate::squeeze::refuse_play(id)?;
    let (item, public) = crate::serve::hls_access(&req, id).await?;
    let (rung, text) = audio_rung(&req.app, id, &item).await.ok_or_else(|| Reply::err(404, "No audio-only stream for this video yet."))?;
    let qs = access_qs(&req);
    let body: String = text
        .lines()
        .map(|l| if l.starts_with("seg_") && l.ends_with(".ts") { format!("{l}?r={rung}{qs}\n") } else { format!("{l}\n") })
        .collect();
    Ok(Reply::text(200, body, "application/vnd.apple.mpegurl").header("Cache-Control", if public { "public, max-age=3600" } else { "private, max-age=3600" }))
}

/// GET /api/media/{media_id}/hls/audio/{segment}?r=360p: a segment with the video packets taken out.
pub async fn hls_segment(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    crate::squeeze::refuse_play(id)?;
    let seg = req.p("segment");
    let ok = seg.strip_prefix("seg_").and_then(|r| r.strip_suffix(".ts")).is_some_and(|n| !n.is_empty() && n.len() <= 8 && n.bytes().all(|c| c.is_ascii_digit()));
    let rung = req.q("r").unwrap_or_default();
    if !ok || !AUDIO_FROM.contains(&rung.as_str()) {
        return Err(Reply::err(404, "Not found."));
    }
    let (item, public) = crate::serve::hls_access(&req, id).await?;
    let path = format!("{}/{seg}", crate::video::variant_dir(&req.app, id, &rung, &crate::video::digest_seed(id, &item)));
    let data = tokio::fs::read(&path).await.map_err(|_| Reply::err(404, "Not found."))?;
    let out = tokio::task::spawn_blocking(move || nyxframe_player::ts::audio_only(&data).unwrap_or(data)).await.map_err(|e| Reply::err(500, e.to_string()))?;
    Ok(Reply::bytes(200, out, "video/mp2t").header("Cache-Control", if public { "public, max-age=604800, immutable" } else { "private, max-age=604800" }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(freq: f64, amp: f32, secs: f64) -> Vec<f32> {
        (0..(secs * RATE) as usize).map(|i| amp * (2.0 * std::f64::consts::PI * freq * i as f64 / RATE).sin() as f32).collect()
    }

    #[test]
    fn loudness_of_a_1k_tone() {
        // A full-scale-ish 1 kHz sine at -20 dBFS RMS reads about -20 LUFS
        // (K-weighting is ~0 dB at 1 kHz; mono, so -3 dB vs. stereo sums).
        let amp = (10f64.powf(-20.0 / 20.0) * 2f64.sqrt()) as f32;
        let mut a = Analyzer::new();
        a.push(&tone(1000.0, amp, 10.0));
        let r = a.finish();
        let l = r.lufs.unwrap();
        assert!((l - (-20.0 - 0.691 + 0.691)).abs() < 1.0, "lufs {l}");
        assert!((r.seconds - 10.0).abs() < 0.01);
        assert_eq!(r.fp.len(), 50);
    }

    #[test]
    fn silence_is_found() {
        let mut s = tone(440.0, 0.3, 3.0);
        s.extend(std::iter::repeat_n(0.0, (2.0 * RATE) as usize));
        s.extend(tone(440.0, 0.3, 3.0));
        let mut a = Analyzer::new();
        a.push(&s);
        let r = a.finish();
        assert_eq!(r.silences.len(), 1, "{:?}", r.silences);
        let [st, en] = r.silences[0];
        assert!((st - 3.15).abs() < 0.2 && (en - 4.9).abs() < 0.2, "{st} {en}");
        // Silent frames carry no fingerprint.
        assert!(r.fp[18..22].iter().all(|h| *h == 0), "{:?}", &r.fp[14..26]);
    }

    #[test]
    fn fingerprints_repeat_for_the_same_audio() {
        let mut clip = Vec::new();
        for (i, f) in [300.0, 520.0, 880.0, 1250.0, 700.0, 1900.0, 410.0, 2600.0].iter().enumerate() {
            clip.extend(tone(*f, 0.1 + i as f32 * 0.02, 0.6));
        }
        let fp = |pre: usize| {
            let mut a = Analyzer::new();
            let mut s = vec![0.0f32; pre];
            s.extend(&clip);
            a.push(&s);
            a.finish().fp
        };
        // Same audio, same frame alignment -> same hashes.
        let (x, y) = (fp(0), fp(0));
        assert_eq!(x, y);
        assert!(x.iter().filter(|h| **h != 0).count() > 15);
    }

    #[test]
    fn gain_rules() {
        assert!((gain_db(-20.0, -10.0) - 4.0).abs() < 1e-9);
        assert!((gain_db(-30.0, -10.0) - 6.0).abs() < 1e-9, "boost capped at +6");
        assert!((gain_db(-20.0, -2.0) - 1.0).abs() < 1e-9, "peak headroom");
        assert!((gain_db(-5.0, 0.0) - (-11.0)).abs() < 1e-9);
        assert!((gain_db(0.0, 0.0) - (-12.0)).abs() < 1e-9);
    }

    #[test]
    fn fp_roundtrip() {
        let v = vec![0u16, 1, 65535, 4242];
        assert_eq!(fp_from(&fp_bytes(&v)), v);
    }
}
