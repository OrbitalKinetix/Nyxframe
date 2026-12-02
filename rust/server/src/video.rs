//! Video pipeline (port of the server's transcode/HLS section): quality
//! profiles, GPU (VAAPI) HLS renditions, the legacy MP4 quality cache,
//! global transcode slots, and the cache-path formulas (byte-identical to
//! the Lua build so existing caches keep working).

use crate::app::App;
use crate::db::J;
use crate::media_files::{exists, ffmpeg_bin, ffprobe_bin, run_out};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use crate::app::AppRef;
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
    wait_supervised(child, markers, std::time::Duration::from_secs(KEEPALIVE_SECS)).await.0
}

async fn wait_keepalive_every(child: &mut tokio::process::Child, markers: &[String], every: std::time::Duration) -> std::io::Result<std::process::ExitStatus> {
    wait_supervised(child, markers, every).await.0
}

/// Bytes a process has read and written so far (`/proc/<pid>/io`).
fn io_counters(pid: u32) -> Option<(u64, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse().ok());
    Some((get("rchar:")?, get("wchar:")?))
}

/// The process is waiting on the disk (state D): slow, not stuck.
fn in_disk_wait(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| s.rsplit_once(')').map(|(_, r)| r.trim_start().starts_with('D'))).unwrap_or(false)
}

/// Seconds without any read or write before an ffmpeg counts as hung
/// (`GALLERY_FFMPEG_STALL_SECS`, default 120, 0 = never).
fn stall_secs() -> u64 {
    std::env::var("GALLERY_FFMPEG_STALL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(120)
}

/// [`wait_keepalive`] plus a hang check: an ffmpeg that has neither read
/// nor written a byte for [`stall_secs`] (and isn't waiting on the disk) is
/// killed, and the second value is true. On 2026-11-29 a 720p encode sat
/// 2 h 17 min at 100% of one core inside Mesa's VA-API driver
/// (libgallium_drv_video busy-wait) without producing one segment.
async fn wait_supervised(child: &mut tokio::process::Child, markers: &[String], every: std::time::Duration) -> (std::io::Result<std::process::ExitStatus>, bool) {
    let mut tick = tokio::time::interval(every);
    tick.tick().await;
    let mut check = tokio::time::interval(std::time::Duration::from_secs(15));
    check.tick().await;
    let limit = stall_secs();
    let pid = child.id();
    let mut last = pid.and_then(io_counters);
    let mut since = std::time::Instant::now();
    loop {
        tokio::select! {
            s = child.wait() => return (s, false),
            _ = tick.tick() => {
                let now = crate::util::now().to_string();
                for m in markers {
                    if exists(m) {
                        let _ = tokio::fs::write(m, &now).await;
                    }
                }
            }
            _ = check.tick(), if limit > 0 && pid.is_some() => {
                let pid = pid.unwrap_or(0);
                let io = io_counters(pid);
                if io.is_none() || io != last || in_disk_wait(pid) {
                    last = io;
                    since = std::time::Instant::now();
                } else if since.elapsed().as_secs() >= limit {
                    println!("[nyxframe] ffmpeg {pid} read and wrote nothing for {} s; stopping it as hung", since.elapsed().as_secs());
                    let _ = child.start_kill();
                    return (child.wait().await, true);
                }
            }
        }
    }
}

/// A rendition whose GPU-decoded encode hung once: its next run decodes on
/// the CPU (still encoded on the GPU), see [`wait_supervised`].
fn sw_decode_marker(dir: &str) -> String {
    format!("{dir}/.swdecode")
}

/// Decoder threads for background ffmpeg runs (`GALLERY_FFMPEG_THREADS`,
/// default 2): left to itself ffmpeg starts one per core (8 here), and a
/// poster or scene scan of a 1080p video then took every core for a moment.
pub fn ffmpeg_threads(background: bool) -> String {
    let n: usize = std::env::var("GALLERY_FFMPEG_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    if background { n.max(1).to_string() } else { (n * 2).max(1).to_string() }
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
    /// HEVC (hevc_vaapi, fMP4 segments) instead of H.264: the `-hevc` rungs.
    pub hevc: bool,
}

/// Rungs that also come in HEVC (`1080p-hevc`...): about 40% fewer bits for
/// the same picture. Only Apple players get them (every iPhone/iPad/Apple
/// TV since 2015 decodes HEVC in hardware; most browsers can't), and only
/// once made: the warmer makes them for the week's most watched videos.
pub const HEVC_RUNGS: [&str; 3] = ["1440p", "1080p", "720p"];

/// HEVC bitrate as a share of the H.264 rung's.
const HEVC_SHARE: f64 = 0.6;

/// `1080p-hevc` -> Some("1080p").
pub fn hevc_base(q: &str) -> Option<&str> {
    q.strip_suffix("-hevc").filter(|b| HEVC_RUNGS.contains(b))
}

static HEVC_FAILS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// HEVC encodes that failed in a row (a GPU/driver without hevc_vaapi fails
/// every one): after 3 the warmer stops trying until the next restart.
fn note_hevc_result(ready: bool, code: Option<i32>) {
    use std::sync::atomic::Ordering;
    if ready {
        HEVC_FAILS.store(0, Ordering::Relaxed);
    } else if code.is_some_and(|c| c != 0 && c != 255) {
        // 255 = stopped on purpose (idle reaper / shutdown): not the encoder's fault.
        if HEVC_FAILS.fetch_add(1, Ordering::Relaxed) + 1 == 3 {
            println!("[nyxframe] hevc: 3 encodes failed in a row; the warmer stops making HEVC rungs until restart");
        }
    }
}

pub fn hevc_broken() -> bool {
    HEVC_FAILS.load(std::sync::atomic::Ordering::Relaxed) >= 3
}

/// RFC 6381 codec string of an HEVC rung (Main profile, Main tier), for the
/// master playlist's CODECS so players that can't decode HEVC skip it.
pub fn hevc_codecs(q: &str) -> Option<String> {
    let p = profile(q).filter(|p| p.hevc)?;
    let level: f64 = p.level.parse().ok()?;
    Some(format!("hvc1.1.6.L{}.90,mp4a.40.2", (level * 30.0).round() as i64))
}

/// H.264 (VAAPI, VBR) settings per rung. Targets sit near the usual
/// streaming ladders (YouTube/Apple HLS authoring spec) for 30 fps H.264;
/// over 30 fps gets 1.5x ([`fps_factor`]). Audio is AAC-LC, which is
/// transparent well under the old 256-320k.
pub fn profile(q: &str) -> Option<Profile> {
    if let Some(base) = hevc_base(q) {
        let b = profile(base)?;
        let level = match base {
            "1440p" => "5.0",
            "1080p" => "4.1",
            _ => "4.0",
        };
        return Some(Profile {
            profile: "main",
            level,
            target_bps: (b.target_bps as f64 * HEVC_SHARE) as i64,
            peak_bps: (b.peak_bps as f64 * HEVC_SHARE) as i64,
            hevc: true,
            ..b
        });
    }
    let p = |max_long, lines, audio_bitrate, profile, level, target_bps, peak_bps| Profile { max_long, lines, audio_bitrate, profile, level, target_bps, peak_bps, hevc: false };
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
    /// Frames per second (0 = not probed yet: files written before it was
    /// kept; `source_info_backfill` fills it in). HLS masters declare it as
    /// FRAME-RATE so Apple TV can switch the TV to the video's own rate.
    #[serde(default)]
    pub fps: f64,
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
            let ((duration, rate), fps) = tokio::join!(probe_duration_bitrate(&src), probe_fps(&src));
            let size = crate::media_files::file_size(&src) as f64;
            let bitrate = rate.filter(|r| *r > 0).or_else(|| duration.filter(|d| *d > 0.0).map(|d| (size * 8.0 / d) as i64)).unwrap_or(0);
            let i = SourceInfo { width: w, height: h, bitrate, fps: fps.unwrap_or(0.0) };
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

/// Adds the frame rate to a source info written before it was kept.
/// True when it probed (the caller paces itself on that).
pub async fn ensure_source_fps(app: &App, id: i64, item: &Value) -> bool {
    let Some(mut info) = source_info(app, id, item).await else { return false };
    if info.fps > 0.0 {
        return false;
    }
    let Some(src) = crate::serve::source_path(app, item) else { return false };
    // -1 = probed, no usable rate: don't ask again.
    info.fps = probe_fps(&src).await.unwrap_or(-1.0);
    let file = format!("{}/source-info.json", extras_dir(app, id, &digest_seed(id, item)));
    let _ = tokio::fs::write(&file, serde_json::to_vec(&info).unwrap_or_default()).await;
    if let Ok(mut m) = SOURCE_INFO.lock() {
        m.insert(file, info);
    }
    true
}

/// The FRAME-RATE a rendition plays at (small rungs are capped at 30, see
/// `FPS_CAP_LINES`), with three decimals as HLS wants; None when unknown.
pub fn rung_frame_rate(quality: &str, info: &SourceInfo) -> Option<String> {
    if info.fps <= 0.0 {
        return None;
    }
    let capped = profile(quality).is_some_and(|p| p.lines <= FPS_CAP_LINES) && info.fps > 34.0;
    Some(format!("{:.3}", if capped { 30.0 } else { info.fps }))
}

/// A rendition that wouldn't make the picture smaller than the source:
/// re-encoding it only loses quality, so the stream copy ("original")
/// stands in for it.
///
/// Also true for a rung the GPU encoder can't make: the Radeon's h264_vaapi
/// only encodes 256x128 and up (`GALLERY_VAAPI_MIN_WIDTH` / `_HEIGHT`), so a
/// portrait video's 144p (192x256) failed with EINVAL on every try.
pub fn upscale_or_same(quality: &str, info: &SourceInfo) -> bool {
    profile(quality).is_some_and(|p| {
        let same = p.max_long >= info.long_side() && p.lines >= info.width.min(info.height);
        let (w, h) = out_dims(info.width, info.height, &p);
        same || (info.width > 0 && info.height > 0 && (w < vaapi_min("WIDTH", 256) || h < vaapi_min("HEIGHT", 128)))
    })
}

fn vaapi_min(k: &str, d: i64) -> i64 {
    std::env::var(format!("GALLERY_VAAPI_MIN_{k}")).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// Original-bytes cache for DB-stored originals.
/// Is the source info already known (memory or its file)? A known file is
/// loaded into memory on the way.
pub async fn source_info_known(app: &App, id: i64, item: &Value) -> bool {
    let file = format!("{}/source-info.json", extras_dir(app, id, &digest_seed(id, item)));
    if SOURCE_INFO.lock().is_ok_and(|m| m.contains_key(&file)) {
        return true;
    }
    if tokio::fs::try_exists(&file).await.unwrap_or(false) {
        return source_info(app, id, item).await.is_some();
    }
    false
}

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

static STARTING: std::sync::LazyLock<std::sync::Mutex<HashSet<String>>> = std::sync::LazyLock::new(Default::default);

/// A rendition being started (until its ffmpeg is spawned and its .pid /
/// .pending markers are written).
struct StartGuard(String);

impl StartGuard {
    fn take(dir: &str) -> Option<Self> {
        STARTING.lock().unwrap_or_else(|e| e.into_inner()).insert(dir.to_string()).then(|| StartGuard(dir.to_string()))
    }
}

impl Drop for StartGuard {
    fn drop(&mut self) {
        STARTING.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
    }
}

/// Put a rendition's source at `link` (its `source.bin`): a hard link, else
/// a symlink, else a copy. A `source.bin` left by a run that was cut off (a
/// restart kills the task that removes it) is dropped first: it is usually
/// a hard link to the original itself, and copying the original onto it
/// truncated the original to 0 bytes (post 5953, 2026-11-23).
async fn link_source(original: &str, link: &str) -> bool {
    let (o, l) = (original.to_string(), link.to_string());
    tokio::task::spawn_blocking(move || {
        use std::os::unix::fs::MetadataExt;
        let want = match std::fs::metadata(&o) {
            Ok(m) if m.is_file() && m.len() > 0 => m,
            _ => return false,
        };
        // Already the same file (an earlier run's link): use it as is.
        if std::fs::metadata(&l).is_ok_and(|m| m.dev() == want.dev() && m.ino() == want.ino()) {
            return true;
        }
        // Removing a link never touches the original's bytes.
        let _ = std::fs::remove_file(&l);
        if std::fs::hard_link(&o, &l).is_ok() || std::os::unix::fs::symlink(&o, &l).is_ok() {
            return true;
        }
        // Copy into a fresh file only, never onto an existing path.
        let tmp = format!("{l}.copy");
        let ok = std::fs::copy(&o, &tmp).is_ok_and(|n| n == want.len()) && std::fs::rename(&tmp, &l).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp);
        }
        ok
    })
    .await
    .unwrap_or(false)
}

/// Finished rendition: ENDLIST present and >=97% of the expected duration.
// ---- evicted renditions -----------------------------------------------------------------------
/// Renditions the HLS cache trim (jobs::hls_trim) deleted to keep the drives
/// under their cap. The warmer leaves these alone, so it never re-encodes
/// what was just trimmed; someone watching makes them again on demand.
/// Kept in `<root>/_hls_cache/.evicted` (one directory name per line).
static EVICTED: std::sync::LazyLock<std::sync::RwLock<HashSet<String>>> = std::sync::LazyLock::new(|| {
    let mut set = HashSet::new();
    for root in crate::storage::roots() {
        if let Ok(t) = std::fs::read_to_string(format!("{root}/_hls_cache/.evicted")) {
            set.extend(t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string));
        }
    }
    std::sync::RwLock::new(set)
});

fn dir_name(dir: &str) -> &str {
    dir.trim_end_matches('/').rsplit('/').next().unwrap_or(dir)
}

/// Was this rendition trimmed from the cache (and not made again since)?
pub fn evicted(dir: &str) -> bool {
    EVICTED.read().unwrap_or_else(|e| e.into_inner()).contains(dir_name(dir))
}

/// Records trimmed renditions (by directory name) and saves the list.
pub fn mark_evicted(names: &[String]) {
    if names.is_empty() {
        return;
    }
    let all: Vec<String> = {
        let mut g = EVICTED.write().unwrap_or_else(|e| e.into_inner());
        g.extend(names.iter().cloned());
        // Bounded: the oldest marks only matter until the warmer's next lap.
        if g.len() > 50_000 {
            g.clear();
            g.extend(names.iter().cloned());
        }
        let mut v: Vec<String> = g.iter().cloned().collect();
        v.sort();
        v
    };
    let root = crate::storage::primary();
    let path = format!("{root}/_hls_cache/.evicted");
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, all.join("\n")).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

pub fn variant_ready(dir: &str) -> bool {
    if exists(&format!("{dir}/.verified")) {
        return true;
    }
    if plan_complete(dir) {
        let _ = crate::util::blocking(|| std::fs::write(format!("{dir}/.verified"), "1"));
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

/// The source video stream's first timestamp (0 when unknown). A
/// mid-video restart adds it to its output offset so its segments carry the
/// same timestamps as a straight-through run (checked: identical frames,
/// within the same 33 ms frame otherwise).
pub async fn probe_start_time(path: &str) -> f64 {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=start_time", "-of", "csv=p=0"]).arg(path);
    run_out(c).await.and_then(|o| o.lines().next().and_then(|l| l.trim().parse::<f64>().ok())).filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0)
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
    // Input option for the first -i: decoder threads. Filters run on one.
    c.args(["-threads"]).arg(ffmpeg_threads(background)).args(["-filter_threads", "1", "-filter_complex_threads", "1"]);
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
    /// Start the encode at this segment (a player jumped past what's encoded).
    pub start_segment: u32,
}

// ---- planned (VOD) playlists ---------------------------------------------------------------
//
// While a rendition was still encoding, its playlist was ffmpeg's growing
// EVENT playlist (no #EXT-X-ENDLIST). Players treat that as a live stream:
// Apple TV showed old/long videos as "live", a resume point or a long jump
// past the encoded part restarted from the beginning, and a far seek on the
// web asked for segments that didn't exist yet. Now every rendition has its
// full segment plan as soon as it starts, and the server serves that plan as
// a normal VOD playlist; a segment far ahead of the encoder restarts the
// encoder there (`start_segment`).
//
// * transcoded rungs force a keyframe every HLS_SEGMENT_SECONDS from t=0,
//   so every segment is exactly that long (the last one is the rest);
// * the stream copy ("original") cuts at the source's keyframes: the first
//   keyframe at/after each multiple of HLS_SEGMENT_SECONDS from the first
//   packet (what ffmpeg's hls muxer does; checked against finished
//   renditions: identical counts and durations). `.cuts` keeps the absolute
//   cut times so a restart can cut at exactly the same frames.

pub const PLAN: &str = ".plan";
const CUTS: &str = ".cuts";
const RUN: &str = ".run";
const RUN_START: &str = ".run_start";
const SEGMUX: &str = ".segmux";
const STOPPED: &str = ".stopped";

/// Segment durations of a transcoded rung of `duration` seconds.
pub fn fixed_plan(duration: f64) -> Vec<f64> {
    let t = HLS_SEGMENT_SECONDS as f64;
    if duration <= 0.0 {
        return vec![];
    }
    let n = ((duration / t) - 1e-6).ceil().max(1.0) as usize;
    (0..n).map(|i| if i + 1 == n { (duration - t * (n - 1) as f64).max(0.001) } else { t }).collect()
}

/// (cut times in source seconds, first packet time, end) for the stream copy.
pub fn keyframe_cuts(packets: &[(f64, bool)], frame: f64) -> (Vec<f64>, f64, f64) {
    let mut pk: Vec<(f64, bool)> = packets.to_vec();
    pk.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some(&(t0, _)) = pk.first() else { return (vec![], 0.0, 0.0) };
    let t = HLS_SEGMENT_SECONDS as f64;
    let mut cuts: Vec<f64> = vec![];
    for &(p, key) in &pk {
        if !key {
            continue;
        }
        if cuts.is_empty() || p - t0 >= t * cuts.len() as f64 - 1e-6 {
            cuts.push(p);
        }
    }
    let end = pk.last().map(|p| p.0).unwrap_or(t0) + frame;
    (cuts, t0, end)
}

fn durations_from_cuts(cuts: &[f64], end: f64) -> Vec<f64> {
    cuts.iter().enumerate().map(|(i, c)| (cuts.get(i + 1).copied().unwrap_or(end) - c).max(0.001)).collect()
}

fn write_lines(path: &str, v: &[f64]) {
    let tmp = format!("{path}.tmp");
    let text: String = v.iter().map(|x| format!("{x:.6}\n")).collect();
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn read_lines(path: &str) -> Option<Vec<f64>> {
    let t = std::fs::read_to_string(path).ok()?;
    let v: Vec<f64> = t.lines().filter_map(|l| l.trim().parse().ok()).collect();
    (!v.is_empty()).then_some(v)
}

/// The stream copy's keyframe scan, kept per source beside its other extras:
/// one ffprobe pass over the whole file (on the USB disks that is minutes
/// for a long video), so it's done once -- right after upload, or by the
/// `keyframe_backfill` job -- never while someone waits for a playlist.
const SOURCE_CUTS: &str = "keyframes.cuts";
const SOURCE_PLAN: &str = "keyframes.plan";

fn source_cut_files(app: &App, id: i64, item: &Value) -> (String, String) {
    let d = extras_dir(app, id, &digest_seed(id, item));
    (format!("{d}/{SOURCE_CUTS}"), format!("{d}/{SOURCE_PLAN}"))
}

/// The source's (cuts, plan) if it was scanned before.
pub fn source_cuts(app: &App, id: i64, item: &Value) -> Option<(Vec<f64>, Vec<f64>)> {
    let (c, p) = source_cut_files(app, id, item);
    Some((read_lines(&c)?, read_lines(&p)?))
}

/// One ffprobe pass over the source's video packets (no decoding, idle IO
/// priority): (cuts, plan). None if it can't be read or has < 2 segments.
async fn scan_keyframes(src: &str, limit_secs: u64, idr: Option<Vec<bool>>) -> Option<(Vec<f64>, Vec<f64>)> {
    let out = tokio::process::Command::new("ionice")
        .args(["-c3", "nice", "-n", "15", "ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "packet=pts_time,duration_time,flags", "-of", "csv=p=0"])
        .arg(src)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let o = tokio::time::timeout(std::time::Duration::from_secs(limit_secs), out).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&o.stdout);
    let mut packets = vec![];
    let mut frame = 0.0;
    for l in text.lines() {
        let f: Vec<&str> = l.split(',').collect();
        let Some(pts) = f.first().and_then(|x| x.trim().parse::<f64>().ok()) else { continue };
        if let Some(d) = f.get(1).and_then(|x| x.trim().parse::<f64>().ok()) {
            frame = d;
        }
        packets.push((pts, f.iter().skip(2).any(|x| x.contains('K'))));
    }
    // Cut only at IDR frames: a segment starting on an open-GOP I-frame
    // can't be decoded on its own (see mp4sync). ffprobe lists packets in
    // decode order, the same order as the stss entries.
    if let Some(idr) = idr {
        let mut keys: Vec<bool> = packets.iter().map(|p| p.1).collect();
        if crate::mp4sync::idr_only(&mut keys, &idr) {
            for (p, k) in packets.iter_mut().zip(keys) {
                p.1 = k;
            }
        }
    }
    let (cuts, _, end) = keyframe_cuts(&packets, frame);
    (cuts.len() >= 2).then(|| {
        let plan = durations_from_cuts(&cuts, end);
        (cuts, plan)
    })
}

/// Scans the source once and keeps the result. True when it scanned now.
pub async fn ensure_source_cuts(app: &App, id: i64, item: &Value) -> bool {
    if source_cuts(app, id, item).is_some() {
        return false;
    }
    let Some(src) = crate::serve::source_path(app, item) else { return false };
    ensure_sync(app, id, item).await;
    let (c, p) = source_cut_files(app, id, item);
    match scan_keyframes(&src, 1800, sync_idr(&extras_dir(app, id, &digest_seed(id, item)))).await {
        Some((cuts, plan)) => {
            crate::util::blocking(move || {
                if let Some(d) = Path::new(&c).parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                write_lines(&c, &cuts);
                write_lines(&p, &plan);
            });
            true
        }
        None => {
            // Unreadable / no keyframes: mark it so the job moves on (the
            // copy's own scan still runs when someone plays it).
            crate::util::blocking(move || {
                if let Some(d) = Path::new(&p).parent() {
                    let _ = std::fs::create_dir_all(d);
                }
                let _ = std::fs::write(format!("{p}.none"), "");
            });
            true
        }
    }
}

// ---- sync samples (mp4sync) ------------------------------------------------------------------------

static SYNC_CACHE: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Option<Arc<crate::mp4sync::Patch>>>>> = std::sync::LazyLock::new(Default::default);
static SYNC_RUNNING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<i64>>> = std::sync::LazyLock::new(Default::default);

/// The kept per-source IDR flags, when that source has non-IDR sync samples.
fn sync_idr(dir: &str) -> Option<Vec<bool>> {
    crate::mp4sync::load(dir).flatten().map(|i| i.idr).filter(|v| v.iter().any(|b| !b))
}

/// Whether the source's sync samples were scanned (fixable or not).
pub fn sync_known(app: &App, id: i64, item: &Value) -> bool {
    crate::mp4sync::load(&extras_dir(app, id, &digest_seed(id, item))).is_some()
}

/// The `/file` patch for this source: Some(Some) = splice it in, Some(None) =
/// nothing to fix, None = not scanned yet (a scan starts in the background).
pub fn sync_patch(app: &AppRef, id: i64, item: &Value) -> Option<Option<Arc<crate::mp4sync::Patch>>> {
    let dir = extras_dir(app, id, &digest_seed(id, item));
    if let Some(p) = SYNC_CACHE.lock().ok().and_then(|c| c.get(&dir).cloned()) {
        return Some(p);
    }
    match crate::mp4sync::load(&dir) {
        Some(info) => {
            let p = info.and_then(|i| i.patch).map(Arc::new);
            if let Ok(mut c) = SYNC_CACHE.lock() {
                if c.len() > 8192 {
                    c.clear();
                }
                c.insert(dir, p.clone());
            }
            Some(p)
        }
        None => {
            let (app, item) = (app.clone(), item.clone());
            tokio::spawn(async move {
                ensure_sync(&app, id, &item).await;
            });
            None
        }
    }
}

/// Scans the source's sync samples once and keeps the result. True when it
/// scanned now. A source found to have non-IDR ones also loses its kept
/// keyframe scan (made before this knew), so its stream copy is re-planned.
pub async fn ensure_sync(app: &App, id: i64, item: &Value) -> bool {
    let dir = extras_dir(app, id, &digest_seed(id, item));
    if crate::mp4sync::load(&dir).is_some() {
        return false;
    }
    let Some(src) = crate::serve::source_path(app, item) else { return false };
    if !SYNC_RUNNING.lock().map(|mut r| r.insert(id)).unwrap_or(false) {
        return false;
    }
    let started = std::time::Instant::now();
    let res = tokio::task::spawn_blocking(move || {
        let info = crate::mp4sync::scan(&src).ok().flatten();
        let mixed = info.as_ref().is_some_and(|i| i.idr.iter().any(|b| !b));
        crate::mp4sync::save(&dir, if mixed { info.as_ref() } else { None });
        if mixed {
            for f in [SOURCE_CUTS, SOURCE_PLAN] {
                let _ = std::fs::remove_file(format!("{dir}/{f}"));
            }
            let _ = std::fs::remove_file(format!("{dir}/{SOURCE_PLAN}.none"));
        }
        info.map(|i| (i.idr.len(), i.idr.iter().filter(|b| !**b).count(), i.patch.is_some()))
    })
    .await
    .ok()
    .flatten();
    if let Ok(mut r) = SYNC_RUNNING.lock() {
        r.remove(&id);
    }
    if let Some((n, bad, patched)) = res.filter(|r| r.1 > 0) {
        println!("[nyxframe] sync samples: post {id}: {bad} of {n} keyframes are not IDR (patched={patched}, {} ms)", started.elapsed().as_millis());
    }
    true
}

/// Whether the backfill already looked at this source (scanned or not scannable).
pub fn source_cuts_known(app: &App, id: i64, item: &Value) -> bool {
    let (_, p) = source_cut_files(app, id, item);
    Path::new(&p).is_file() || Path::new(&format!("{p}.none")).is_file()
}

/// The stream copy's plan: the kept scan if there is one (instant), else
/// a scan now (in the background while the copy starts), kept for next time.
async fn plan_original(dir: String, src: String, kept: (String, String)) {
    let idr = Path::new(&kept.0).parent().and_then(|d| sync_idr(&d.to_string_lossy()));
    let Some((cuts, plan)) = scan_keyframes(&src, 1800, idr).await else { return };
    crate::util::blocking(move || {
        write_lines(&format!("{dir}/{CUTS}"), &cuts);
        write_lines(&format!("{dir}/{PLAN}"), &plan);
        if let Some(d) = Path::new(&kept.0).parent() {
            let _ = std::fs::create_dir_all(d);
        }
        write_lines(&kept.0, &cuts);
        write_lines(&kept.1, &plan);
    });
}

/// The planned segment durations, once known.
pub fn plan(dir: &str) -> Option<Vec<f64>> {
    read_lines(&format!("{dir}/{PLAN}"))
}

/// The full VOD playlist for a rendition that is still encoding.
pub fn plan_playlist(dir: &str, fmp4: bool) -> Option<String> {
    let durs = plan(dir)?;
    let target = durs.iter().fold(0f64, |m, d| m.max(*d)).ceil().max(1.0) as i64;
    let ext = if fmp4 { "m4s" } else { "ts" };
    let mut out = format!("#EXTM3U\n#EXT-X-VERSION:{}\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-INDEPENDENT-SEGMENTS\n", if fmp4 { 7 } else { 3 });
    if fmp4 {
        out.push_str("#EXT-X-MAP:URI=\"init.mp4\"\n");
    }
    for (i, d) in durs.iter().enumerate() {
        out.push_str(&format!("#EXTINF:{d:.6},\nseg_{i:05}.{ext}\n"));
    }
    out.push_str("#EXT-X-ENDLIST\n");
    Some(out)
}

/// Every planned segment is on disk (a rendition finished in pieces, after
/// restarts, is as ready as one that ran straight through).
fn plan_complete(dir: &str) -> bool {
    let Some(n) = plan(dir).map(|p| p.len()) else { return false };
    let ext = if exists(&format!("{dir}/seg_00000.m4s")) { "m4s" } else { "ts" };
    if !exists(&format!("{dir}/seg_{:05}.{ext}", n - 1)) {
        return false;
    }
    if read_num(&format!("{dir}/.pid")).is_some_and(|p| ffmpeg_running(p as i64)) {
        return false; // the newest segment may still be written
    }
    (0..n).all(|i| exists(&format!("{dir}/seg_{i:05}.{ext}")))
}

/// Where the running encode started and the newest segment on disk.
pub fn encoder_position(dir: &str) -> (u32, Option<u32>) {
    let start = read_num(&format!("{dir}/{RUN_START}")).map(|n| n as u32).unwrap_or(0);
    let mut newest: Option<u32> = None;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(k) = n.strip_prefix("seg_").and_then(|r| r.split('.').next()).and_then(|x| x.parse::<u32>().ok()) {
                if k >= start && !n.ends_with(".tmp") {
                    newest = Some(newest.map_or(k, |m| m.max(k)));
                }
            }
        }
    }
    (start, newest)
}

/// A segment-muxer run (stream-copy restart) writes its newest segment in place.
pub fn writes_in_place(dir: &str) -> bool {
    exists(&format!("{dir}/{SEGMUX}"))
}

/// Stop the running encode of `dir` (a player jumped elsewhere).
pub fn stop_encoder(dir: &str) {
    if let Some(pid) = read_num(&format!("{dir}/.pid")).map(|p| p as i64).filter(|p| ffmpeg_running(*p)) {
        // Tell that run's supervisor it was replaced: it must not clean up the
        // source link / pid file the next run is about to use.
        let _ = std::fs::write(format!("{dir}/{STOPPED}"), "1");
        // An encoder stuck in the GPU driver ignores SIGTERM: kill it then.
        for sig in [libc::SIGTERM, libc::SIGKILL] {
            unsafe {
                libc::kill(pid as i32, sig);
            }
            for _ in 0..40 {
                if !ffmpeg_running(pid) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            if !ffmpeg_running(pid) {
                break;
            }
        }
    }
    let _ = std::fs::remove_file(format!("{dir}/.pid"));
    // Otherwise the next start would see a fresh ".pending" and think an
    // encode is still starting.
    let _ = std::fs::remove_file(format!("{dir}.pending"));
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
    // One start per rendition at a time: a player asks for the master and
    // a playlist (or retries) at once, and two starts raced on the same
    // source.bin. The other request waits for the playlist like any viewer.
    let Some(_starting) = StartGuard::take(&dir) else { return Ok(dir) };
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
    if let Some(sp) = opts.source_path.as_deref().filter(|p| crate::media_files::file_size(p) > 0) {
        linked = link_source(sp, &src).await;
    }
    if !linked {
        let ok = match crate::serve::db_blob_to_cache(app, id, item).await {
            Some(p) => link_source(&p, &src).await,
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
        if quality != "original" && !exists(&format!("{dir}/{PLAN}")) {
            let (d2, p) = (dir.clone(), format!("{dir}/{PLAN}"));
            let _ = d2;
            crate::util::blocking(|| write_lines(&p, &fixed_plan(d)));
        }
    }
    if quality == "original" && !exists(&format!("{dir}/{PLAN}")) {
        match source_cuts(app, id, item) {
            Some((cuts, plan)) => {
                let d2 = dir.clone();
                crate::util::blocking(move || {
                    write_lines(&format!("{d2}/{CUTS}"), &cuts);
                    write_lines(&format!("{d2}/{PLAN}"), &plan);
                });
            }
            None => {
                tokio::spawn(plan_original(dir.clone(), src.clone(), source_cut_files(app, id, item)));
            }
        }
    }
    // Restart mid-video: the segment a player asked for is far ahead of (or
    // behind) what is encoded. Stream copies need the keyframe cuts for that.
    let cuts = if quality == "original" { read_lines(&format!("{dir}/{CUTS}")) } else { None };
    let start = match opts.start_segment {
        0 => 0,
        k if quality != "original" => k,
        k if cuts.as_ref().is_some_and(|c| (k as usize) < c.len()) => k,
        _ => 0,
    };
    let seg_offset = start as f64 * HLS_SEGMENT_SECONDS as f64;
    let _ = tokio::fs::write(format!("{dir}/{RUN_START}"), start.to_string()).await;
    let run = format!("{}-{}", crate::util::now(), rand::random_range(1000..9999));
    let _ = tokio::fs::write(format!("{dir}/{RUN}"), &run).await;
    let segmux = quality == "original" && start > 0;
    if segmux {
        let _ = tokio::fs::write(format!("{dir}/{SEGMUX}"), "1").await;
    } else {
        let _ = tokio::fs::remove_file(format!("{dir}/{SEGMUX}")).await;
    }
    if start > 0 {
        println!("[nyxframe] hls: {dir} restarting at segment {start}");
    }
    let mut c = ffmpeg_cmd(opts.warmer);
    c.args(["-y", "-hide_banner", "-loglevel", "error"]);
    let keyframes = format!("expr:gte(t,n_forced*{HLS_SEGMENT_SECONDS})");
    if segmux {
        // Same frames as the full run: seek to the planned cut, keep the
        // source timestamps, cut at the planned keyframes (relative to the
        // seek point, 1 ms early so rounding never skips a keyframe).
        let cuts = cuts.unwrap_or_default();
        let at = cuts[start as usize];
        let rel: Vec<String> = cuts[start as usize + 1..].iter().map(|t| format!("{:.6}", (t - at - 0.001).max(0.0))).collect();
        c.arg("-ss").arg(format!("{at:.6}")).arg("-copyts").arg("-i").arg(&src).args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-f", "segment"]);
        if !rel.is_empty() {
            c.arg("-segment_times").arg(rel.join(","));
        }
        c.arg("-segment_start_number").arg(start.to_string()).args(["-segment_format", "mpegts"]).arg(format!("{dir}/seg_%05d.ts"));
    } else if quality == "original" {
        c.arg("-i").arg(&src).args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy"]);
    } else {
        let p = profile(quality).unwrap();
        let sw_decode = exists(&sw_decode_marker(&dir));
        if sw_decode {
            println!("[nyxframe] hls: {dir} hung on the GPU decoder before; decoding on the CPU this time");
            c.arg("-vaapi_device").arg(&app.settings.vaapi_device);
        } else {
            c.args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi", "-vaapi_device"]).arg(&app.settings.vaapi_device);
        }
        if start > 0 {
            c.arg("-ss").arg(format!("{seg_offset:.3}"));
        }
        c.arg("-i").arg(&src);
        let dims = probe_dims(&src).await;
        let fps = probe_fps(&src).await;
        // Small rungs drop to 30 fps (fps works on GPU frames: it only
        // drops them).
        let cap = if p.lines <= FPS_CAP_LINES && fps.is_some_and(|f| f > 34.0) { "fps=30," } else { "" };
        match dims {
            // CPU-decoded frames: scale on the CPU, then upload for the GPU encoder.
            Some((w, h)) if sw_decode => {
                let (ow, oh) = out_dims(w, h, &p);
                c.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf"]).arg(format!("{cap}scale={ow}:{oh}:flags=lanczos,format=nv12,hwupload"));
            }
            None if sw_decode => {
                c.args(["-map", "0:v:0", "-map", "0:a:0?", "-vf"]).arg(format!("{cap}{},format=nv12,hwupload", scale_filter(p.max_long)));
            }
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
        let encoder = if p.hevc { "hevc_vaapi" } else { "h264_vaapi" };
        // No B-frames: Mesa's VAAPI encoder (this Radeon) busy-loops forever on
        // some sources with them (media 6550: 0 frames after minutes at 100 %
        // CPU; the same encode with -bf 0 took 2 s), so the rendition never got
        // a segment and players reported the video as unavailable.
        c.arg("-force_key_frames").arg(&keyframes).args(["-c:v", encoder, "-bf", "0", "-rc_mode", "VBR"]);
        c.arg("-b:v").arg(target.to_string()).arg("-maxrate").arg(peak.to_string()).arg("-bufsize").arg((peak * 2).to_string());
        c.args(["-profile:v", vprof, "-level", p.level]);
        if p.hevc {
            // Apple players need the hvc1 sample entry (not hev1).
            c.args(["-tag:v", "hvc1"]);
        }
        c.args(["-c:a", "aac", "-b:a", p.audio_bitrate, "-ac", "2"]);
    }
    let fmp4 = profile(quality).is_some_and(|p| p.hevc);
    if segmux {
        // (the segment muxer's output is already set above)
    } else {
    if start > 0 {
        // Keep the timestamps of the full run, so segments join up.
        let t0 = probe_start_time(&src).await;
        c.arg("-output_ts_offset").arg(format!("{:.6}", seg_offset + t0)).arg("-start_number").arg(start.to_string());
    }
    c.args(["-f", "hls", "-hls_time", &HLS_SEGMENT_SECONDS.to_string(), "-hls_list_size", "0", "-hls_playlist_type", "event", "-hls_flags", "independent_segments+temp_file"]);
    if fmp4 {
        // HEVC in HLS must be fragmented MP4 (Apple's rule), with an init segment.
        c.args(["-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", "init.mp4"]);
        c.arg("-hls_segment_filename").arg(format!("{dir}/seg_%05d.m4s")).arg(format!("{dir}/playlist.m3u8"));
    } else {
        c.arg("-hls_segment_filename").arg(format!("{dir}/seg_%05d.ts")).arg(format!("{dir}/playlist.m3u8"));
    }
    }
    let pid_file = format!("{dir}/.pid");
    match c.spawn() {
        Ok(mut child) => {
            if let Some(pid) = child.id() {
                let _ = tokio::fs::write(&pid_file, pid.to_string()).await;
            }
            let (src, pending, pid_file, cap, warm, dir2, run2) = (src.clone(), pending.clone(), pid_file.clone(), cap_slot.clone(), warm_slot.clone(), dir.clone(), run.clone());
            tokio::spawn(async move {
                let markers: Vec<String> = [Some(pending.clone()), Some(cap.clone()), warm.clone()].into_iter().flatten().collect();
                let (status, hung) = wait_supervised(&mut child, &markers, std::time::Duration::from_secs(KEEPALIVE_SECS)).await;
                if hung {
                    // Next run of this rendition decodes on the CPU.
                    let _ = tokio::fs::write(sw_decode_marker(&dir2), "1").await;
                }
                // A restart replaced this run: its successor owns the source
                // link and the pid file now; only give back our slots.
                let replaced = tokio::fs::read_to_string(format!("{dir2}/{RUN}")).await.ok().is_some_and(|r| r.trim() != run2)
                    || tokio::fs::remove_file(format!("{dir2}/{STOPPED}")).await.is_ok();
                if replaced {
                    for p in [Some(cap), warm].into_iter().flatten() {
                        let _ = tokio::fs::remove_file(p).await;
                    }
                    return;
                }
                let mut done = vec![Some(src), Some(pending), Some(cap), Some(pid_file), warm];
                if fmp4 {
                    note_hevc_result(variant_ready(&dir2), status.as_ref().ok().and_then(|s| s.code()));
                }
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
    // Download MP4s are H.264 only (they must play anywhere).
    let p = profile(quality).filter(|p| !p.hevc)?;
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
    // No B-frames (see the HLS encode: Mesa VAAPI hangs on some sources with them).
    c.args(["-c:v", "h264_vaapi", "-bf", "0", "-rc_mode", "VBR"]).arg("-b:v").arg(target.to_string());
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

/// Any rendition requested in the last `secs` seconds (no App needed, for
/// blocking-pool jobs).
pub fn watched_within(secs: i64) -> bool {
    let now = crate::util::now();
    beats().values().any(|v| now - v.last <= secs)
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

    /// A source.bin left behind (hard link to the original, or a stale
    /// file) must never cost the original its bytes (post 5953).
    #[tokio::test(flavor = "multi_thread")]
    async fn link_source_never_truncates_the_original() {
        let dir = std::env::temp_dir().join(format!("nyx-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (orig, link) = (dir.join("orig.mp4"), dir.join("source.bin"));
        std::fs::write(&orig, b"original video bytes").unwrap();
        let (o, l) = (orig.to_str().unwrap(), link.to_str().unwrap());
        // Leftover hard link from a run that was cut off, then a second start.
        std::fs::hard_link(&orig, &link).unwrap();
        assert!(link_source(o, l).await);
        assert!(link_source(o, l).await);
        assert_eq!(std::fs::read(&orig).unwrap(), b"original video bytes");
        // A stale unrelated file is replaced by the real source.
        std::fs::remove_file(&link).unwrap();
        std::fs::write(&link, b"stale").unwrap();
        assert!(link_source(o, l).await);
        assert_eq!(std::fs::read(&link).unwrap(), b"original video bytes");
        assert_eq!(std::fs::read(&orig).unwrap(), b"original video bytes");
        // An empty original is refused.
        std::fs::write(dir.join("empty.mp4"), b"").unwrap();
        assert!(!link_source(dir.join("empty.mp4").to_str().unwrap(), dir.join("x.bin").to_str().unwrap()).await);
        let _ = std::fs::remove_dir_all(&dir);
    }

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

    #[test]
    fn plans_cover_the_whole_video() {
        let p = super::fixed_plan(20.5);
        assert_eq!(p.len(), 4);
        assert!((p.iter().sum::<f64>() - 20.5).abs() < 1e-9);
        assert_eq!(super::fixed_plan(18.0).len(), 3);
        // Stream copy: first keyframe at/after each 6 s mark.
        let pk: Vec<(f64, bool)> = [(0.0, true), (2.0, true), (6.5, true), (7.0, false), (11.9, true), (13.0, true), (14.0, false)].to_vec();
        let (cuts, t0, end) = super::keyframe_cuts(&pk, 1.0);
        assert_eq!((cuts, t0, end), (vec![0.0, 6.5, 13.0], 0.0, 15.0));
    }

    #[test]
    fn plan_playlist_is_vod() {
        let dir = std::env::temp_dir().join(format!("nyx-plan-{}", std::process::id()));
        let d = dir.to_string_lossy().to_string();
        std::fs::create_dir_all(&dir).unwrap();
        super::write_lines(&format!("{d}/{}", super::PLAN), &super::fixed_plan(13.0));
        let t = super::plan_playlist(&d, false).unwrap();
        assert!(t.contains("#EXT-X-PLAYLIST-TYPE:VOD") && t.trim_end().ends_with("#EXT-X-ENDLIST"));
        assert_eq!(t.matches("seg_").count(), 3);
        assert!(t.contains("seg_00002.ts"));
        std::fs::remove_dir_all(&dir).unwrap();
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
        SourceInfo { width, height, bitrate: 6_000_000, fps: 30.0 }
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
        // Portrait 810x1080: 144p would be 192x256, below the GPU encoder's 256 px minimum width.
        assert!(upscale_or_same("144p", &info(810, 1080)));
        assert!(!upscale_or_same("360p", &info(810, 1080)));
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
