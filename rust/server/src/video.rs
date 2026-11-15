//! Video pipeline (port of the server's transcode/HLS section): quality
//! profiles, GPU (VAAPI) HLS renditions, the legacy MP4 quality cache,
//! global transcode slots, and the cache-path formulas (byte-identical to
//! the Lua build so existing caches keep working).

use crate::app::App;
use crate::db::J;
use crate::media_files::{exists, ffmpeg_bin, ffprobe_bin, run_out};
use serde_json::Value;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub const HLS_SEGMENT_SECONDS: u32 = 6;
pub const PENDING_STALE_SECS: i64 = 30 * 60;
/// How often a running encode re-stamps its `.pending` marker and slot
/// claims. Long encodes (multi-hour videos) outlive `PENDING_STALE_SECS`
/// and stale_cleanup's 1 h limit; without this their slot was handed out
/// again and their half-made rendition deleted mid-encode.
const KEEPALIVE_SECS: u64 = 300;

/// Biggest source that gets an HLS ladder / quality MP4s
/// (`GALLERY_TRANSCODE_MAX_BYTES`, default the upload limit); bigger ones
/// play as "original" only.
pub fn transcode_limit(app: &App) -> i64 {
    app.settings.transcode_max_bytes
}

/// Wait for an encode, re-stamping `markers` (that still exist) every
/// `KEEPALIVE_SECS` so a long encode never looks stale.
async fn wait_keepalive(child: &mut tokio::process::Child, markers: &[String]) -> std::io::Result<std::process::ExitStatus> {
    wait_keepalive_every(child, markers, std::time::Duration::from_secs(KEEPALIVE_SECS)).await
}

async fn wait_keepalive_every(child: &mut tokio::process::Child, markers: &[String], every: std::time::Duration) -> std::io::Result<std::process::ExitStatus> {
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    loop {
        tokio::select! {
            s = child.wait() => return s,
            _ = tick.tick() => {
                let now = crate::util::now().to_string();
                for m in markers {
                    if exists(m) {
                        let _ = tokio::fs::write(m, &now).await;
                    }
                }
            }
        }
    }
}
pub const MAX_CONCURRENT: usize = 2;
/// Concurrent "original" stream copies (cheap remuxes, no GPU). Kept low:
/// the media drive sits behind a USB card-reader bridge (one command at a
/// time, ~24MB/s sequential) and six parallel readers dropped it to ~3MB/s,
/// starving the viewers' own file and segment reads.
pub const REMUX_CONCURRENT: usize = 3;
/// A partial rendition's previous playlist, kept while a restarted ffmpeg
/// catches back up so players never see the playlist shrink.
pub const PREV_PLAYLIST: &str = "playlist.prev.m3u8";
/// Re-encoded rungs, best first. A rung only exists for a video when it is
/// really smaller than the source; the full-quality stream (a stream copy
/// of the upload, URL key "original") takes the source's own label instead
/// (see [`source_label`]), so there is never a separate "Original" choice.
pub const QUALITIES: [&str; 6] = ["1440p", "1080p", "720p", "480p", "360p", "144p"];

pub struct Profile {
    /// Longest side, in pixels (a 16:9 frame's width).
    pub max_long: i64,
    /// Shortest side, in pixels (the "p" number).
    pub lines: i64,
    pub audio_bitrate: &'static str,
    pub profile: &'static str,
    pub level: &'static str,
    /// Average video bitrate at up to 30 fps (VBR target).
    pub target_bps: i64,
    /// Peak video bitrate at up to 30 fps (VBR maxrate).
    pub peak_bps: i64,
}

/// H.264 (VAAPI, VBR) settings per rung. Targets sit near the usual
/// streaming ladders (YouTube/Apple HLS authoring spec) for 30 fps H.264;
/// over 30 fps gets 1.5x ([`fps_factor`]). Audio is AAC-LC, which is
/// transparent well under the old 256-320k.
pub fn profile(q: &str) -> Option<Profile> {
    let p = |max_long, lines, audio_bitrate, profile, level, target_bps, peak_bps| Profile { max_long, lines, audio_bitrate, profile, level, target_bps, peak_bps };
    Some(match q {
        "1440p" => p(2560, 1440, "192k", "high", "5.1", 9_000_000, 13_500_000),
        "1080p" => p(1920, 1080, "192k", "high", "4.2", 5_000_000, 7_500_000),
        "720p" => p(1280, 720, "160k", "high", "4.1", 2_700_000, 4_000_000),
        "480p" => p(854, 480, "128k", "main", "3.1", 1_100_000, 1_650_000),
        "360p" => p(640, 360, "96k", "main", "3.0", 650_000, 1_000_000),
        "144p" => p(256, 144, "48k", "baseline", "1.3", 140_000, 220_000),
        _ => return None,
    })
}

/// Rungs at or below this many lines are capped at 30 fps: on a small
/// picture the extra frames cost bits nobody sees.
pub const FPS_CAP_LINES: i64 = 360;

/// Bitrate factor for the source frame rate (60 fps needs ~1.5x, not 2x).
pub fn fps_factor(fps: Option<f64>, lines: i64) -> f64 {
    match fps {
        Some(f) if f > 34.0 && lines > FPS_CAP_LINES => 1.5,
        _ => 1.0,
    }
}

/// Audio bits per second from "192k".
fn audio_bps(a: &str) -> i64 {
    a.trim_end_matches('k').parse::<i64>().unwrap_or(128) * 1000
}

/// The master playlist's BANDWIDTH for a rung: its peak plus audio.
pub fn bandwidth(q: &str) -> i64 {
    profile(q).map(|p| p.peak_bps + audio_bps(p.audio_bitrate)).unwrap_or(8_000_000)
}

/// What a source's bitrate is worth at a smaller size: bits scale with
/// pixels to the 0.75 power (smaller frames compress a bit worse).
pub fn scaled_source_bps(src_bps: i64, px_ratio: f64) -> i64 {
    (src_bps as f64 * px_ratio.clamp(0.0, 1.0).powf(0.75)) as i64
}

/// (target, peak) video bits per second for an encode of `p` from a source
/// with `src_bps` (whole file) at `fps`, `px_ratio` = output pixels /
/// source pixels. Never more than the source had for that many pixels, so
/// a thin source (a still-image video) gets thin rungs too.
pub fn encode_rates(p: &Profile, src_bps: Option<i64>, fps: Option<f64>, px_ratio: f64) -> (i64, i64) {
    let f = fps_factor(fps, p.lines);
    let (mut target, mut peak) = ((p.target_bps as f64 * f) as i64, (p.peak_bps as f64 * f) as i64);
    if let Some(src) = src_bps.filter(|b| *b > 0) {
        let src = scaled_source_bps(src, px_ratio);
        peak = peak.min(src);
        target = target.min((src as f64 * 0.85) as i64);
    }
    (target.max(64_000), peak.max(96_000))
}

/// Output pixels / source pixels for rung `p`.
pub fn px_ratio(w: i64, h: i64, p: &Profile) -> f64 {
    let (ow, oh) = out_dims(w, h, p);
    if w <= 0 || h <= 0 { 1.0 } else { (ow * oh) as f64 / (w * h) as f64 }
}

/// The output size for rung `p`: fits inside max_long x lines (either
/// orientation), keeps the aspect ratio, even numbers, never upscaled.
pub fn out_dims(w: i64, h: i64, p: &Profile) -> (i64, i64) {
    if w <= 0 || h <= 0 {
        return (p.max_long, p.lines);
    }
    let (long, short) = (w.max(h) as f64, w.min(h) as f64);
    let k = (p.max_long as f64 / long).min(p.lines as f64 / short).min(1.0);
    let even = |v: f64| (((v / 2.0).round() as i64) * 2).max(2);
    (even(w as f64 * k), even(h as f64 * k))
}

/// Standard names for the full-quality stream, with the box each covers.
const LABELS: [(&str, i64, i64); 9] = [
    ("144p", 256, 144),
    ("240p", 426, 240),
    ("360p", 640, 360),
    ("480p", 854, 480),
    ("720p", 1280, 720),
    ("1080p", 1920, 1080),
    ("1440p", 2560, 1440),
    ("2160p", 3840, 2160),
    ("4320p", 7680, 4320),
];

/// The name the full-quality stream is shown as: the smallest standard
/// size the source fits in ("1080p" for 1920x1080 or 1080x1920). Every
/// re-encoded rung that would get this label is skipped (it would not be
/// smaller), so names in the menu never repeat.
pub fn source_label(info: &SourceInfo) -> &'static str {
    let (long, short) = (info.long_side(), info.width.min(info.height));
    LABELS.iter().find(|(_, l, s)| *l >= long && *s >= short).map(|(n, _, _)| *n).unwrap_or("4320p")
}

/// "medium"/"low"/"high" legacy names; anything unknown is "original".
pub fn normalize_quality(v: Option<&str>) -> String {
    let q = v.unwrap_or("high").to_lowercase();
    let q = match q.as_str() {
        "medium" => "720p".to_string(),
        "low" => "480p".to_string(),
        "high" | "original" => "original".to_string(),
        _ => q,
    };
    if q == "original" || profile(&q).is_some() { q } else { "original".into() }
}

fn sha16(s: &str) -> String {
    crate::auth::sha256_hex(s)[..16].to_string()
}

pub fn shard(id: i64) -> String {
    format!("{:02x}", id.rem_euclid(256))
}

/// content_sha256 (else updated_at/created_at/id) + "|wm=" (watermarks are off).
pub fn digest_seed(id: i64, item: &Value) -> String {
    let base = item.s("content_sha256").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).or(item.s("updated_at")).or(item.s("created_at")).unwrap_or_else(|| id.to_string());
    format!("{base}|wm=")
}

pub fn variant_dir(app: &App, id: i64, quality: &str, seed: &str) -> String {
    let _ = app;
    crate::storage::place(&format!("_hls_cache/{id}_{quality}_{}", sha16(seed)))
}

pub fn quality_cache_path(app: &App, id: i64, quality: &str, seed: &str) -> String {
    let _ = app;
    crate::storage::place(&format!("_video_cache/{id}_{quality}_{}.mp4", sha16(seed)))
}

pub fn extras_dir(app: &App, id: i64, seed: &str) -> String {
    format!("{}/_extras_cache/{id}_{}", app.settings.uploads_dir, sha16(seed))
}

/// The source video's size and bitrate, probed once and kept beside the
/// post's other extras (and in memory).
#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
pub struct SourceInfo {
    pub width: i64,
    pub height: i64,
    /// Whole-file bits per second (video + audio).
    pub bitrate: i64,
}

static SOURCE_INFO: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, SourceInfo>>> = std::sync::LazyLock::new(Default::default);

impl SourceInfo {
    /// The long side, so portrait videos compare like landscape ones.
    pub fn long_side(&self) -> i64 {
        self.width.max(self.height)
    }
}

/// Cached probe of the source; probes (and caches) on first use.
pub async fn source_info(app: &App, id: i64, item: &Value) -> Option<SourceInfo> {
    let file = format!("{}/source-info.json", extras_dir(app, id, &digest_seed(id, item)));
    if let Some(i) = SOURCE_INFO.lock().ok()?.get(&file).copied() {
        return Some(i);
    }
    let info = match tokio::fs::read(&file).await.ok().and_then(|b| serde_json::from_slice::<SourceInfo>(&b).ok()) {
        Some(i) => i,
        None => {
            let src = crate::serve::source_path(app, item)?;
            let (w, h) = probe_dims(&src).await?;
            let (duration, rate) = probe_duration_bitrate(&src).await;
            let size = crate::media_files::file_size(&src) as f64;
            let bitrate = rate.filter(|r| *r > 0).or_else(|| duration.filter(|d| *d > 0.0).map(|d| (size * 8.0 / d) as i64)).unwrap_or(0);
            let i = SourceInfo { width: w, height: h, bitrate };
            if let Some(dir) = Path::new(&file).parent() {
                let _ = tokio::fs::create_dir_all(dir).await;
            }
            let _ = tokio::fs::write(&file, serde_json::to_vec(&i).unwrap_or_default()).await;
            i
        }
    };
    SOURCE_INFO.lock().ok()?.insert(file, info);
    Some(info)
}

/// A rendition that wouldn't make the picture smaller than the source:
/// re-encoding it only loses quality, so the stream copy ("original")
/// stands in for it.
pub fn upscale_or_same(quality: &str, info: &SourceInfo) -> bool {
    profile(quality).is_some_and(|p| p.max_long >= info.long_side() && p.lines >= info.width.min(info.height))
}

/// Original-bytes cache for DB-stored originals.
pub fn original_cache_path(app: &App, id: i64, item: &Value) -> String {
    let seed = item.s("updated_at").or(item.s("created_at")).unwrap_or_else(|| id.to_string());
    let _ = app;
    crate::storage::place(&format!("_original_cache/{}/{id}_{}.bin", shard(id), sha16(&seed)))
}

pub fn preview_cache_path(app: &App, id: i64, item: &Value, size: &str) -> String {
    let seed = item.s("updated_at").or(item.s("created_at")).unwrap_or_else(|| id.to_string());
    format!("{}/_preview_cache/{}/{id}_{size}_{}.webp", app.settings.uploads_dir, shard(id), &crate::auth::sha256_hex(&seed)[..12])
}

fn read_num(path: &str) -> Option<f64> {
    let s = crate::util::blocking(|| std::fs::read_to_string(path)).ok()?;
    let t: String = s.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    t.parse().ok()
}

/// Finished rendition: ENDLIST present and >=97% of the expected duration.
pub fn variant_ready(dir: &str) -> bool {
    if exists(&format!("{dir}/.verified")) {
        return true;
    }
    let Ok(text) = crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/playlist.m3u8"))) else { return false };
    if !text.contains("#EXT-X-ENDLIST") {
        return false;
    }
    if let Some(expected) = read_num(&format!("{dir}/.expected_duration")).filter(|e| *e > 0.0) {
        if playlist_duration(&text) < expected * 0.97 {
            return false;
        }
    }
    let _ = crate::util::blocking(|| std::fs::write(format!("{dir}/.verified"), "1"));
    true
}

pub fn playlist_duration(text: &str) -> f64 {
    text.lines().filter_map(|l| l.strip_prefix("#EXTINF:")).filter_map(|r| r.split(',').next()?.trim().parse::<f64>().ok()).sum()
}

/// Segment lines in a playlist.
pub fn segment_count(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("seg_")).count()
}

/// Prepare a partial rendition for a re-run: keep its segments, move its
/// playlist aside (unless an older, longer one is already there), drop
/// markers from the old run and half-written temp files.
async fn keep_partial(dir: &str) {
    forget_heartbeat(dir);
    if !Path::new(dir).is_dir() {
        return;
    }
    let cur = format!("{dir}/playlist.m3u8");
    let prev = format!("{dir}/{PREV_PLAYLIST}");
    let cur_n = tokio::fs::read_to_string(&cur).await.map(|t| segment_count(&t)).unwrap_or(0);
    let prev_n = tokio::fs::read_to_string(&prev).await.map(|t| segment_count(&t)).unwrap_or(0);
    if cur_n > 0 && cur_n >= prev_n {
        let _ = tokio::fs::rename(&cur, &prev).await;
    } else {
        let _ = tokio::fs::remove_file(&cur).await;
    }
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let n = e.file_name().to_string_lossy().to_string();
            if n.ends_with(".tmp") || matches!(n.as_str(), ".pid" | ".verified" | "source.bin" | ".warm" | ".last_watched" | ".watched") {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

pub fn ffmpeg_running(pid: i64) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).map(|c| String::from_utf8_lossy(&c).contains("ffmpeg")).unwrap_or(false)
}

// ---- slots ------------------------------------------------------------------------------------------
fn slots_dir(app: &App) -> String {
    let d = format!("{}/_transcode_slots", app.settings.uploads_dir);
    let _ = crate::util::blocking(|| std::fs::create_dir_all(&d));
    d
}

fn claimed_at(path: &str) -> Option<i64> {
    let s = crate::util::blocking(|| std::fs::read_to_string(path)).ok()?;
    Some(s.trim().split_whitespace().next().and_then(|t| t.parse().ok()).unwrap_or_else(crate::util::now))
}

pub fn active_slots(app: &App) -> usize {
    let dir = slots_dir(app);
    let now = crate::util::now();
    (1..=MAX_CONCURRENT).filter(|i| claimed_at(&format!("{dir}/slot_{i}")).is_some_and(|t| now - t < PENDING_STALE_SECS)).count()
}

pub fn slot_available(app: &App) -> bool {
    active_slots(app) < MAX_CONCURRENT
}

/// Claim one of `count` slot files (`prefix`N) atomically; stale ones are reclaimed.
pub fn acquire_slot(app: &App, prefix: &str, count: usize) -> Option<String> {
    let dir = slots_dir(app);
    let now = crate::util::now();
    crate::util::blocking(|| {
        for i in 1..=count {
            let p = format!("{dir}/{prefix}{i}");
            if claimed_at(&p).is_some_and(|t| now - t >= PENDING_STALE_SECS) {
                let _ = std::fs::remove_file(&p);
            }
            if let Ok(mut f) = std::fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                use std::io::Write;
                let _ = f.write_all(now.to_string().as_bytes());
                return Some(p);
            }
        }
        None
    })
}

pub fn acquire_transcode_slot(app: &App) -> Option<String> {
    acquire_slot(app, "slot_", MAX_CONCURRENT)
}

pub fn warmer_jobs_max() -> usize {
    std::env::var("GALLERY_WARMER_MAX_JOBS").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

pub fn vaapi_available(app: &App) -> bool {
    Path::new(&app.settings.vaapi_device).exists()
}

// ---- probes ---------------------------------------------------------------------------------------
pub async fn probe_dims(path: &str) -> Option<(i64, i64)> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0"]).arg(path);
    let out = run_out(c).await?;
    let mut it = out.lines().next()?.split(',');
    Some((it.next()?.trim().parse().ok()?, it.next()?.trim().parse().ok()?))
}

/// Frames per second of the first video stream (avg, else r_frame_rate).
pub async fn probe_fps(path: &str) -> Option<f64> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=avg_frame_rate,r_frame_rate", "-of", "csv=p=0"]).arg(path);
    let out = run_out(c).await?;
    parse_fps_line(out.lines().next()?)
}

/// "30000/1001,60/1" -> the first usable rate.
fn parse_fps_line(line: &str) -> Option<f64> {
    line.split(',').find_map(|r| {
        let (n, d) = r.trim().split_once('/').unwrap_or((r.trim(), "1"));
        let (n, d) = (n.parse::<f64>().ok()?, d.parse::<f64>().ok()?);
        (d > 0.0 && n > 0.0).then(|| n / d).filter(|f| (1.0..=240.0).contains(f))
    })
}

pub async fn probe_duration_bitrate(path: &str) -> (Option<f64>, Option<i64>) {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-show_entries", "format=duration,bit_rate", "-of", "csv=p=0"]).arg(path);
    let out = run_out(c).await.unwrap_or_default();
    let line = out.lines().next().unwrap_or("");
    let mut it = line.split(',');
    let d = it.next().and_then(|s| s.trim().parse::<f64>().ok());
    let b = it.next().and_then(|s| s.trim().parse::<i64>().ok());
    (d, b)
}

/// "h264/yuv420p+aac"-style codec summary.
pub async fn probe_codecs(path: &str) -> Option<String> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-show_entries", "stream=codec_type,codec_name,pix_fmt", "-of", "compact=p=0"]).arg(path);
    let out = run_out(c).await?;
    let (mut video, mut audio) = (None, None);
    for line in out.lines() {
        let field = |k: &str| line.split('|').find_map(|p| p.strip_prefix(&format!("{k}="))).map(str::to_string);
        match field("codec_type").as_deref() {
            Some("video") if video.is_none() => {
                if let Some(n) = field("codec_name") {
                    video = Some(format!("{n}/{}", field("pix_fmt").unwrap_or_else(|| "?".into())));
                }
            }
            Some("audio") if audio.is_none() => audio = field("codec_name"),
            _ => {}
        }
    }
    let v = video?;
    Some(match audio {
        Some(a) => format!("{v}+{a}"),
        None => v,
    })
}

/// Software scale when the source size couldn't be read: the long side
/// at most `max_long`, never upscaled.
fn scale_filter(max_long: i64) -> String {
    format!("scale='if(gte(iw,ih),min({max_long},iw),-2)':'if(gte(iw,ih),-2,min({max_long},ih))':flags=lanczos")
}

/// Background renders run at the lowest CPU/IO priority. A render a viewer
/// is waiting on (they asked for this rendition) gets normal priority, so
/// the warmer and other low-priority work can't starve it on the slow drive.
fn nice_ffmpeg() -> Command {
    ffmpeg_cmd(true)
}

fn ffmpeg_cmd(background: bool) -> Command {
    let mut c = Command::new("nice");
    if background {
        c.args(["-n", "19", "ionice", "-c2", "-n7"]);
    } else {
        c.args(["-n", "0", "ionice", "-c2", "-n2"]);
    }
    c.arg(ffmpeg_bin());
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    c
}

// ---- HLS -----------------------------------------------------------------------------------------
pub enum HlsErr {
    Busy,
    Gpu,
    Missing,
    Unavailable,
}

pub struct HlsOpts {
    pub warmer: bool,
    pub source_path: Option<String>,
}

/// Start (or find) the HLS rendition; Ok(dir) while encoding or when done.
pub async fn ensure_hls_variant(app: &App, id: i64, item: &Value, quality: &str, opts: HlsOpts) -> Result<String, HlsErr> {
    if quality != "original" && profile(quality).is_none() {
        return Err(HlsErr::Unavailable);
    }
    if quality != "original" && item.i("file_size").unwrap_or(0) > transcode_limit(app) {
        return Err(HlsErr::Unavailable);
    }
    let seed = digest_seed(id, item);
    let dir = variant_dir(app, id, quality, &seed);
    // A finished rendition plays even while the GPU is unavailable.
    if variant_ready(&dir) {
        return Ok(dir);
    }
    if quality != "original" && !vaapi_available(app) {
        return Err(HlsErr::Gpu);
    }
    let pending = format!("{dir}.pending");
    let mut still = read_num(&pending).is_some_and(|t| crate::util::now() - (t as i64) < PENDING_STALE_SECS);
    if still {
        if let Some(pid) = read_num(&format!("{dir}/.pid")) {
            still = ffmpeg_running(pid as i64);
        }
    }
    if variant_ready(&dir) || still {
        return Ok(dir);
    }
    // A partial rendition (its ffmpeg was stopped or the server restarted):
    // re-run it in place instead of wiping it. A player may still be in the
    // middle of it, so its segments stay put (ffmpeg replaces each one
    // atomically with the same cut) and its playlist is kept aside and
    // served until the new run catches up. Wiping it here made those
    // players' next segment 404, which AVPlayer reports as a fatal error.
    keep_partial(&dir).await;
    let _ = tokio::fs::remove_file(&pending).await;
    // The "original" rendition is a stream copy (no GPU, little CPU), so it
    // gets its own pool and never waits behind GPU encodes: it is what
    // every viewer falls back to while a quality is still encoding.
    let cap_slot = if quality == "original" { acquire_slot(app, "remux_", REMUX_CONCURRENT) } else { acquire_transcode_slot(app) };
    let Some(cap_slot) = cap_slot else { return Err(HlsErr::Busy) };
    let warm_slot = if opts.warmer {
        match acquire_slot(app, "warm_", warmer_jobs_max()) {
            Some(s) => Some(s),
            None => {
                let _ = crate::util::blocking(|| std::fs::remove_file(&cap_slot));
                return Err(HlsErr::Busy);
            }
        }
    } else {
        None
    };
    let release = |extra: &[&str]| {
        crate::util::blocking(|| {
            for p in [cap_slot.as_str()].iter().chain(extra.iter()).chain(warm_slot.as_deref().iter()) {
                let _ = std::fs::remove_file(p);
            }
        })
    };
    let _ = tokio::fs::create_dir_all(&dir).await;
    let _ = tokio::fs::write(&pending, crate::util::now().to_string()).await;
    if opts.warmer {
        let _ = tokio::fs::write(format!("{dir}/.warm"), "1").await;
    }
    let src = format!("{dir}/source.bin");
    let mut linked = false;
    if let Some(sp) = opts.source_path.as_deref().filter(|p| exists(p)) {
        linked = std::fs::hard_link(sp, &src).is_ok() || std::os::unix::fs::symlink(sp, &src).is_ok() || tokio::fs::copy(sp, &src).await.is_ok();
    }
    if !linked {
        let ok = match crate::serve::db_blob_to_cache(app, id, item).await {
            Some(p) => std::fs::hard_link(&p, &src).is_ok() || tokio::fs::copy(&p, &src).await.is_ok(),
            None => false,
        };
        if !ok {
            release(&[pending.as_str()]);
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(HlsErr::Missing);
        }
    }
    let (duration, src_bitrate) = probe_duration_bitrate(&src).await;
    if let Some(d) = duration.filter(|d| *d > 0.0) {
        let _ = tokio::fs::write(format!("{dir}/.expected_duration"), format!("{d:.3}")).await;
    }
    let mut c = ffmpeg_cmd(opts.warmer);
    c.args(["-y", "-hide_banner", "-loglevel", "error"]);
    let keyframes = format!("expr:gte(t,n_forced*{HLS_SEGMENT_SECONDS})");
    if quality == "original" {
        c.arg("-i").arg(&src).args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy"]);
    } else {
        let p = profile(quality).unwrap();
        c.args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi", "-vaapi_device"]).arg(&app.settings.vaapi_device);
        c.arg("-i").arg(&src);
        let dims = probe_dims(&src).await;
        let fps = probe_fps(&src).await;
        // Small rungs drop to 30 fps (fps works on GPU frames: it only
        // drops them).
        let cap = if p.lines <= FPS_CAP_LINES && fps.is_some_and(|f| f > 34.0) { "fps=30," } else { "" };
        match dims {
            Some((w, h)) => {
                let (ow, oh) = out_dims(w, h, &p);
                c.arg("-filter_complex").arg(format!("[0:v]{cap}scale_vaapi=w={ow}:h={oh}[v]")).args(["-map", "[v]", "-map", "0:a:0?"]);
            }
            None => {
                let vf = format!("hwdownload,format=nv12,{cap}{},format=nv12,hwupload", scale_filter(p.max_long));
                c.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf"]).arg(vf);
            }
        }
        let ratio = dims.map(|(w, h)| px_ratio(w, h, &p)).unwrap_or(1.0);
        let (target, peak) = encode_rates(&p, src_bitrate, fps, ratio);
        let vprof = if p.profile == "baseline" { "constrained_baseline" } else { p.profile };
        c.arg("-force_key_frames").arg(&keyframes).args(["-c:v", "h264_vaapi", "-rc_mode", "VBR"]);
        c.arg("-b:v").arg(target.to_string()).arg("-maxrate").arg(peak.to_string()).arg("-bufsize").arg((peak * 2).to_string());
        c.args(["-profile:v", vprof, "-level", p.level, "-c:a", "aac", "-b:a", p.audio_bitrate, "-ac", "2"]);
    }
    c.args(["-f", "hls", "-hls_time", &HLS_SEGMENT_SECONDS.to_string(), "-hls_list_size", "0", "-hls_playlist_type", "event", "-hls_flags", "independent_segments+temp_file"]);
    c.arg("-hls_segment_filename").arg(format!("{dir}/seg_%05d.ts")).arg(format!("{dir}/playlist.m3u8"));
    let pid_file = format!("{dir}/.pid");
    match c.spawn() {
        Ok(mut child) => {
            if let Some(pid) = child.id() {
                let _ = tokio::fs::write(&pid_file, pid.to_string()).await;
            }
            let (src, pending, pid_file, cap, warm, dir2) = (src.clone(), pending.clone(), pid_file.clone(), cap_slot.clone(), warm_slot.clone(), dir.clone());
            tokio::spawn(async move {
                let markers: Vec<String> = [Some(pending.clone()), Some(cap.clone()), warm.clone()].into_iter().flatten().collect();
                let status = wait_keepalive(&mut child, &markers).await;
                let mut done = vec![Some(src), Some(pending), Some(cap), Some(pid_file), warm];
                if variant_ready(&dir2) {
                    done.push(Some(format!("{dir2}/{PREV_PLAYLIST}")));
                } else if !status.as_ref().is_ok_and(|s| s.success()) {
                    // Killed by the idle reaper (SIGTERM) is expected; anything else is worth a log line.
                    let code = status.ok().and_then(|s| s.code());
                    if code.is_some_and(|c| c != 255) {
                        println!("[nyxframe] hls ffmpeg exited with {code:?} for {dir2}");
                    }
                }
                for p in done.into_iter().flatten() {
                    let _ = tokio::fs::remove_file(p).await;
                }
            });
            Ok(dir)
        }
        Err(e) => {
            println!("[nyxframe] hls ffmpeg spawn failed: {e}");
            release(&[pending.as_str(), src.as_str()]);
            Err(HlsErr::Busy)
        }
    }
}

/// /file?quality=720p: the cached MP4 if present, else start a background encode.
pub async fn ensure_quality_cache(app: &App, id: i64, item: &Value, quality: &str, source: &str) -> Option<String> {
    let p = profile(quality)?;
    if !vaapi_available(app) {
        return None;
    }
    let sha = app.db.opt("SELECT content_sha256 FROM media_items WHERE id=$1", &[id.into()]).await;
    let mut seed_item = item.clone();
    if let Some(s) = sha.and_then(|r| r.s("content_sha256")) {
        seed_item["content_sha256"] = serde_json::json!(s);
    }
    let cache = quality_cache_path(app, id, quality, &digest_seed(id, &seed_item));
    if crate::media_files::file_size(&cache) > 0 {
        return Some(cache);
    }
    let pending = format!("{cache}.pending");
    if read_num(&pending).is_some_and(|t| crate::util::now() - (t as i64) < PENDING_STALE_SECS) {
        return None;
    }
    let slot = acquire_transcode_slot(app)?;
    if let Some(parent) = Path::new(&cache).parent() {
        let _ = tokio::fs::create_dir_all(parent).await;
    }
    let _ = tokio::fs::write(&pending, crate::util::now().to_string()).await;
    let tmp = format!("{cache}.tmp.{}.mp4", rand::random_range(100000..999999));
    let dims = probe_dims(source).await;
    let fps = probe_fps(source).await;
    let (_, src_bps) = probe_duration_bitrate(source).await;
    let cap = if p.lines <= FPS_CAP_LINES && fps.is_some_and(|f| f > 34.0) { "fps=30," } else { "" };
    let scale = match dims {
        Some((w, h)) => {
            let (ow, oh) = out_dims(w, h, &p);
            format!("scale={ow}:{oh}:flags=lanczos")
        }
        None => scale_filter(p.max_long),
    };
    let ratio = dims.map(|(w, h)| px_ratio(w, h, &p)).unwrap_or(1.0);
    let (target, peak) = encode_rates(&p, src_bps, fps, ratio);
    let mut c = nice_ffmpeg();
    c.args(["-y", "-hide_banner", "-loglevel", "error", "-vaapi_device"]).arg(&app.settings.vaapi_device).arg("-i").arg(source);
    c.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf"]).arg(format!("{cap}{scale},format=nv12,hwupload"));
    let vprof = if p.profile == "baseline" { "constrained_baseline" } else { p.profile };
    c.args(["-c:v", "h264_vaapi", "-rc_mode", "VBR"]).arg("-b:v").arg(target.to_string());
    c.arg("-maxrate").arg(peak.to_string()).arg("-bufsize").arg((peak * 2).to_string());
    c.args(["-profile:v", vprof, "-level", p.level, "-c:a", "aac", "-b:a", p.audio_bitrate, "-ac", "2", "-movflags", "+faststart", "-f", "mp4"]).arg(&tmp);
    match c.spawn() {
        Ok(mut child) => {
            tokio::spawn(async move {
                let ok = wait_keepalive(&mut child, &[pending.clone(), slot.clone()]).await.map(|s| s.success()).unwrap_or(false);
                if ok {
                    let _ = tokio::fs::rename(&tmp, &cache).await;
                }
                for f in [tmp, pending, slot] {
                    let _ = tokio::fs::remove_file(f).await;
                }
            });
        }
        Err(_) => {
            crate::util::blocking(|| {
                let _ = std::fs::remove_file(&pending);
                let _ = std::fs::remove_file(&slot);
            });
        }
    }
    None
}

// ---- viewer heartbeats ----------------------------------------------------------------------------
// Kept in memory, not as marker files: on the media drive every small
// write can hold up the reads queued behind it for a second or more, and
// these were written on every playlist and segment request.
struct Beat {
    last: i64,
    /// Fetched past the first few segments: really watching, not a preview.
    watched: bool,
}

static BEATS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Beat>>> = std::sync::LazyLock::new(Default::default);

fn beats() -> std::sync::MutexGuard<'static, std::collections::HashMap<String, Beat>> {
    BEATS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Any HLS rendition watched within `secs`? (warmers back off while someone watches)
pub fn someone_is_watching(_app: &App, secs: i64) -> bool {
    let now = crate::util::now();
    let mut b = beats();
    b.retain(|_, v| now - v.last < 3600);
    b.values().any(|v| now - v.last <= secs)
}

pub fn touch_heartbeat(dir: &str) {
    let now = crate::util::now();
    beats().entry(dir.to_string()).and_modify(|v| v.last = now).or_insert(Beat { last: now, watched: false });
}

pub fn mark_watched(dir: &str) {
    let now = crate::util::now();
    beats().entry(dir.to_string()).and_modify(|v| v.watched = true).or_insert(Beat { last: now, watched: true });
}

/// (last request time, really watched) for a rendition.
pub fn heartbeat(dir: &str) -> Option<(i64, bool)> {
    beats().get(dir).map(|v| (v.last, v.watched))
}

fn forget_heartbeat(dir: &str) {
    beats().remove(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn long_encodes_keep_their_markers_fresh() {
        let dir = std::env::temp_dir().join(format!("nyx-keepalive-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (pending, slot, gone) = (dir.join("v.pending"), dir.join("slot_1"), dir.join("removed"));
        std::fs::write(&pending, "100").unwrap();
        std::fs::write(&slot, "100").unwrap();
        let markers: Vec<String> = [&pending, &slot, &gone].iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let mut child = tokio::process::Command::new("sleep").arg("0.5").spawn().unwrap();
        let st = wait_keepalive_every(&mut child, &markers, std::time::Duration::from_millis(100)).await.unwrap();
        assert!(st.success());
        let now = crate::util::now();
        for p in [&pending, &slot] {
            let t: i64 = std::fs::read_to_string(p).unwrap().trim().parse().unwrap();
            assert!(now - t < 5, "{} not re-stamped", p.display());
        }
        // A marker someone else removed is not brought back.
        assert!(!gone.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn keep_partial_keeps_segments_and_longest_playlist() {
        let dir = std::env::temp_dir().join(format!("nyx-kp-{}", std::process::id()));
        let d = dir.to_string_lossy().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pl = "#EXTM3U\n#EXTINF:6,\nseg_00000.ts\n#EXTINF:6,\nseg_00001.ts\n";
        std::fs::write(format!("{d}/playlist.m3u8"), pl).unwrap();
        for f in ["seg_00000.ts", "seg_00001.ts", "seg_00002.ts.tmp", ".pid", ".verified", ".last_watched"] {
            std::fs::write(format!("{d}/{f}"), "x").unwrap();
        }
        keep_partial(&d).await;
        assert!(exists(&format!("{d}/seg_00000.ts")) && exists(&format!("{d}/seg_00001.ts")));
        assert!(!exists(&format!("{d}/seg_00002.ts.tmp")) && !exists(&format!("{d}/.pid")) && !exists(&format!("{d}/.last_watched")));
        assert!(!exists(&format!("{d}/playlist.m3u8")));
        assert_eq!(segment_count(&std::fs::read_to_string(format!("{d}/{PREV_PLAYLIST}")).unwrap()), 2);
        // A second stop before the re-run caught up keeps the longer, older list.
        std::fs::write(format!("{d}/playlist.m3u8"), "#EXTM3U\n#EXTINF:6,\nseg_00000.ts\n").unwrap();
        keep_partial(&d).await;
        assert_eq!(segment_count(&std::fs::read_to_string(format!("{d}/{PREV_PLAYLIST}")).unwrap()), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn info(width: i64, height: i64) -> SourceInfo {
        SourceInfo { width, height, bitrate: 6_000_000 }
    }

    #[test]
    fn source_label_and_rungs_never_repeat() {
        for (w, h, label) in [(1920, 1080, "1080p"), (1080, 1920, "1080p"), (1280, 720, "720p"), (3840, 2160, "2160p"), (2560, 1080, "1440p"), (640, 360, "360p"), (1000, 562, "720p"), (1920, 800, "1080p")] {
            let i = info(w, h);
            assert_eq!(source_label(&i), label, "{w}x{h}");
            let shown: Vec<&str> = QUALITIES.iter().copied().filter(|q| !upscale_or_same(q, &i)).collect();
            assert!(!shown.contains(&label), "{w}x{h} would list {label} twice");
        }
        // 4K: every re-encoded rung is offered under the full-quality one.
        assert_eq!(QUALITIES.iter().filter(|q| !upscale_or_same(q, &info(3840, 2160))).count(), 6);
        // A 1080p upload: 720p, 480p, 360p, 144p.
        assert_eq!(QUALITIES.iter().filter(|q| !upscale_or_same(q, &info(1920, 1080))).copied().collect::<Vec<_>>(), ["720p", "480p", "360p", "144p"]);
    }

    #[test]
    fn out_dims_fit_the_box_both_ways() {
        let p = profile("720p").unwrap();
        assert_eq!(out_dims(1920, 1080, &p), (1280, 720));
        assert_eq!(out_dims(1080, 1920, &p), (720, 1280));
        assert_eq!(out_dims(2560, 1080, &p), (1280, 540));
        assert_eq!(out_dims(640, 360, &p), (640, 360), "never upscales");
        let p = profile("144p").unwrap();
        assert_eq!(out_dims(1920, 1080, &p), (256, 144));
    }

    #[test]
    fn rates_follow_fps_and_source() {
        let p = profile("1080p").unwrap();
        assert_eq!(encode_rates(&p, None, Some(30.0), 1.0), (5_000_000, 7_500_000));
        assert_eq!(encode_rates(&p, None, Some(59.94), 1.0), (7_500_000, 11_250_000));
        // A thin source isn't padded up to the ladder's rate.
        assert_eq!(encode_rates(&p, Some(2_000_000), Some(30.0), 1.0), (1_700_000, 2_000_000));
        // Small rungs are capped at 30 fps, so no 60 fps boost.
        let p = profile("360p").unwrap();
        assert_eq!(encode_rates(&p, None, Some(60.0), 1.0), (650_000, 1_000_000));
        // A 550 kb/s 1080p source: 360p (1/9 of the pixels) gets ~1/5 of it.
        let r = px_ratio(1920, 1080, &p);
        let (t, pk) = encode_rates(&p, Some(550_000), Some(30.0), r);
        assert!(pk < 140_000 && t < pk, "{t} {pk}");
        assert_eq!(parse_fps_line("30000/1001,60/1").map(|f| (f * 100.0).round()), Some(2997.0));
        assert_eq!(parse_fps_line("0/0,25/1"), Some(25.0));
        assert!(bandwidth("1080p") > bandwidth("720p") && bandwidth("144p") < 300_000);
    }
}
