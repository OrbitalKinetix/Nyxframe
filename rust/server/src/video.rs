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
                    // One that won't die is stuck in the kernel (GPU driver):
                    // no more GPU work in this process (gpu.rs).
                    return match tokio::time::timeout(std::time::Duration::from_secs(crate::gpu::REAP_SECS), child.wait()).await {
                        Ok(s) => (s, true),
                        Err(_) => {
                            crate::gpu::note_local_wedge(pid);
                            (Err(std::io::Error::other("ffmpeg stuck in the kernel")), true)
                        }
                    };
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
///
/// "Nyx Origin" ladder (2026-12-20, the owner's call): the untouched
/// original is the top (a 1080p upload streams as itself), and ffmpeg makes
/// only 720p, 360p and 144p under it. 1440p, 1080p and 480p are retired
/// ([`retired_rung`]): asked for, they redirect, and `rates_upgrade` deletes
/// the ones already made once they sit idle, which frees their space.
pub const QUALITIES: [&str; 3] = ["720p", "360p", "144p"];

/// What a retired rung's requests go to instead: 1080p and 1440p were full
/// quality for most uploads, so the original; 480p the next lighter rung.
/// None for a rung that is still made.
pub fn retired_rung(q: &str) -> Option<&'static str> {
    match q.strip_suffix("-hevc").unwrap_or(q) {
        "1440p" | "1080p" => Some("original"),
        "480p" => Some("360p"),
        _ => None,
    }
}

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
/// No 1080p: Mesa's hevc_vaapi (FFmpeg 6.1) codes 1080-line keyframes as
/// 1088 lines without a crop while the sample entry says 1080, so players
/// decoded garbage or 8 junk lines (found 2026-12-08). 1440 and 720 are
/// multiples of 16 and come out right.
pub const HEVC_RUNGS: [&str; 1] = ["720p"];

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
    profile(q).filter(|p| p.hevc).map(|p| rung_codecs(&p, true))
}

/// `-level` as the encoders take it: the level_idc number. ffmpeg's VAAPI
/// encoders only know some level *names* ("3", "4.1", ...), and "3.0" /
/// "4.0" were read as plain numbers: every 360p stream said level_idc 3 and
/// every HEVC rung level_idc 4 (found 2026-12-06) instead of 30 / 120.
pub fn level_idc(p: &Profile) -> i64 {
    let l: f64 = p.level.parse().unwrap_or(0.0);
    (l * if p.hevc { 30.0 } else { 10.0 }).round() as i64
}

/// A re-encoded rung's CODECS (RFC 6381), as the encoder writes it: the
/// profile and constraint bytes h264_vaapi / hevc_vaapi put in the stream
/// (read back from real renditions: 42000D, 4D001F, 640029, hvcC 1/60000000/B0).
pub fn rung_codecs(p: &Profile, audio: bool) -> String {
    let video = if p.hevc {
        format!("hvc1.1.6.L{}.B0", level_idc(p))
    } else {
        let prof = match p.profile {
            "baseline" => 0x42,
            "main" => 0x4D,
            _ => 0x64,
        };
        format!("avc1.{prof:02X}00{:02X}", level_idc(p))
    };
    if audio { format!("{video},mp4a.40.2") } else { video }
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
        // 720p and up raised 2026-12-17 (RATES_VERSION 2): the GPU's H.264
        // (no B-frames) needs more bits than a software encoder for the same picture.
        "1440p" => p(2560, 1440, "192k", "high", "5.1", 14_000_000, 21_000_000),
        "1080p" => p(1920, 1080, "192k", "high", "4.2", 8_000_000, 12_000_000),
        "720p" => p(1280, 720, "160k", "high", "4.1", 4_500_000, 6_750_000),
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
/// Target bitrate over the source's (scaled to the rung's pixels).
const SOURCE_HEADROOM: f64 = 1.4;

/// Bumped when the 720p+ bitrates change: those renditions get new folders
/// (encoded again on their next view) and `rates_upgrade` removes the old
/// ones once nobody is watching them.
pub const RATES_VERSION: &str = "2";
const RATES_FILE: &str = ".rates";

/// Rungs whose bitrates follow RATES_VERSION (HEVC ones are derived from them).
pub fn rates_versioned(quality: &str) -> bool {
    matches!(quality.strip_suffix("-hevc").unwrap_or(quality), "720p" | "1080p" | "1440p")
}

pub fn encode_rates(p: &Profile, src_bps: Option<i64>, fps: Option<f64>, px_ratio: f64) -> (i64, i64) {
    let f = fps_factor(fps, p.lines);
    let (mut target, mut peak) = ((p.target_bps as f64 * f) as i64, (p.peak_bps as f64 * f) as i64);
    if let Some(src) = src_bps.filter(|b| *b > 0) {
        // Never far past what the source had for that many pixels (a thin
        // source gets thin rungs), but with room over it: re-encoding on the
        // GPU needs more bits than the source's encoder to keep its detail.
        let src = scaled_source_bps(src, px_ratio);
        peak = peak.min(src * 2);
        target = target.min((src as f64 * SOURCE_HEADROOM) as i64);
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
        "low" => "360p".to_string(),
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
    let seed = if rates_versioned(quality) { format!("{seed}|rates={RATES_VERSION}") } else { seed.to_string() };
    crate::storage::place(&format!("_hls_cache/{id}_{quality}_{}", sha16(&seed)))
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
    /// The source's H.264 profile, constraint flags and level as RFC 6381
    /// hex (0x640028 = "avc1.640028"): the stream copy's CODECS. 0 = not
    /// probed yet (`source_info_backfill`), -1 = not H.264 (no CODECS).
    #[serde(default)]
    pub avc: i64,
    /// Its audio: 0 none, 2 AAC-LC, 5 HE-AAC, 29 HE-AACv2, -1 something
    /// else (no CODECS). Meaningless while `avc` is 0.
    #[serde(default)]
    pub aac: i8,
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
            let ((duration, rate), fps, (avc, aac)) = tokio::join!(probe_duration_bitrate(&src), probe_fps(&src), probe_source_codecs(&src));
            let size = crate::media_files::file_size(&src) as f64;
            let bitrate = rate.filter(|r| *r > 0).or_else(|| duration.filter(|d| *d > 0.0).map(|d| (size * 8.0 / d) as i64)).unwrap_or(0);
            let i = SourceInfo { width: w, height: h, bitrate, fps: fps.unwrap_or(0.0), avc, aac };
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
    if info.fps != 0.0 && info.avc != 0 {
        return false;
    }
    let Some(src) = crate::serve::source_path(app, item) else { return false };
    if info.fps == 0.0 {
        // -1 = probed, no usable rate: don't ask again.
        info.fps = probe_fps(&src).await.unwrap_or(-1.0);
    }
    if info.avc == 0 {
        (info.avc, info.aac) = probe_source_codecs(&src).await;
    }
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

/// Whether an HEVC rung comes out right from this source: the GPU encoder
/// mislabels pictures whose sides aren't multiples of 16 (see HEVC_RUNGS).
pub fn hevc_dims_ok(base: &str, info: &SourceInfo) -> bool {
    profile(base).is_some_and(|p| {
        let (w, h) = out_dims(info.width, info.height, &p);
        w > 0 && h > 0 && w % 16 == 0 && h % 16 == 0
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

// ---- readiness ------------------------------------------------------------------------------------
//
// 2026-12-06, "with some qualities some videos are shorter and not the full
// video". Measured on both drives (1,090 rendition folders, 910 finished):
// 18 finished renditions played short, in three ways.
// 1. Pieced together after restarts (a player jumped ahead while it
//    encoded): every planned segment was on disk, so it counted as done,
//    but the playlist served was the *last run's* own ffmpeg playlist,
//    which starts where that run started (seg_00012: the first 72 s gone)
//    or ends where that run was stopped (post 6673 720p: 223 s of 1,101).
//    15 renditions.
// 2. "ENDLIST and >= 97% of the source": a run stopped near the end (a
//    restart, a deploy: SIGTERM makes ffmpeg write ENDLIST) passed, and 3%
//    of a 3.5 h video is minutes (6704 720p-hevc: 271 s missing; 5180,
//    6612: 24 s). 3 renditions.
// 3. A run stopped with SIGTERM closes the segment it was writing and
//    renames it into place: post 5747's seg_00011.ts holds 0.2 s where 6 s
//    belong, a hole that still counted as "on disk". Stream copies of
//    sources with non-IDR sync samples were also cut by ffmpeg at other
//    keyframes than their plan, so a copy finished in pieces mixed two
//    cutting schemes.
// Now a rendition is finished when ffmpeg's own playlist covers the whole
// video from seg_00000 without gaps (one straight run), or when every
// planned segment is on disk and no playlist on disk shows one of them as a
// stub. The playlist served is that one, or the plan, and it is written
// back as playlist.m3u8 (sprites and I-frame lists read it).

/// Marker of a rendition checked complete under these rules. The old
/// `.verified` marker (looser rules) is ignored, so everything is checked
/// again once.
pub const COMPLETE: &str = ".complete";
const OLD_VERIFIED: &str = ".verified";
/// A whole-video playlist may be this much shorter than the source's
/// container duration (audio overhang; finished straight runs measured 2026-12-06: at most 0.45 s).
const DURATION_SLACK: f64 = 1.0;
/// A planned last segment shorter than this is folded into the one before:
/// ffmpeg doesn't start a segment for a few trailing audio frames.
const TAIL_MERGE_SECS: f64 = 0.1;
/// Plans written before TAIL_MERGE_SECS can end in a tiny segment (seen:
/// 0.001-0.071 s) that a finished run never writes.
const TAIL_TOLERANCE_SECS: f64 = 0.5;
/// A segment some playlist on disk lists this much shorter (or longer) than
/// its plan, and that wasn't written again since, holds the wrong stretch.
const STUB_SLACK: f64 = 0.5;

pub fn playlist_duration(text: &str) -> f64 {
    text.lines().filter_map(|l| l.strip_prefix("#EXTINF:")).filter_map(|r| r.split(',').next()?.trim().parse::<f64>().ok()).sum()
}

/// Segment lines in a playlist.
pub fn segment_count(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("seg_")).count()
}

/// (segment number, listed duration) of every `seg_NNNNN.*` line.
pub fn listed_segments(text: &str) -> Vec<(usize, f64)> {
    let mut out = Vec::new();
    let mut dur: Option<f64> = None;
    for l in text.lines().map(str::trim) {
        if let Some(r) = l.strip_prefix("#EXTINF:") {
            dur = r.split(',').next().and_then(|x| x.trim().parse().ok());
        } else if let Some(r) = l.strip_prefix("seg_") {
            if let (Some(k), Some(d)) = (r.get(..5).and_then(|x| x.parse::<usize>().ok()), dur.take()) {
                out.push((k, d));
            }
        }
    }
    out
}

/// One straight run's playlist covering the whole video: ENDLIST, segments
/// numbered from 0 without gaps, and (when known) the source's duration
/// less [`DURATION_SLACK`].
pub fn playlist_covers(text: &str, expected: Option<f64>) -> bool {
    if !text.contains("#EXT-X-ENDLIST") {
        return false;
    }
    let segs = listed_segments(text);
    if segs.is_empty() && text.contains("#EXTINF") {
        return false;
    }
    if segs.iter().enumerate().any(|(i, (k, _))| *k != i) {
        return false;
    }
    let total: f64 = segs.iter().map(|s| s.1).sum();
    expected.filter(|e| *e > 0.0).is_none_or(|e| total >= e - DURATION_SLACK)
}

/// Segments of a planned rendition that hold the wrong stretch of video: a
/// playlist on disk (`lists`: its mtime and segments) lists them at another
/// length than the plan and they weren't written again after that playlist
/// (`seg_mtime`). That is the stub a stopped run closed, or a stream copy
/// cut at other keyframes than its plan.
pub fn stub_segments(plan: &[f64], lists: &[(f64, Vec<(usize, f64)>)], seg_mtime: impl Fn(usize) -> Option<f64>) -> Vec<usize> {
    let n = plan.len();
    let mut out: Vec<usize> = Vec::new();
    for (list_mtime, segs) in lists {
        for &(k, d) in segs {
            if k >= n || out.contains(&k) {
                continue;
            }
            let want = plan[k];
            let tiny_tail = k + 2 == n && plan[n - 1] < TAIL_TOLERANCE_SECS;
            let bad = if k + 1 == n {
                // The very end: ffmpeg folds trailing frames in, so only "too short" counts.
                d < want - STUB_SLACK
            } else if tiny_tail {
                d < want - STUB_SLACK || d > want + plan[n - 1] + STUB_SLACK
            } else {
                (d - want).abs() > STUB_SLACK
            };
            // 1 s of slack: a playlist is written right after its segment.
            if bad && seg_mtime(k).is_some_and(|m| m <= list_mtime + 1.0) {
                out.push(k);
            }
        }
    }
    out.sort_unstable();
    out
}

/// What [`audit`] found in a planned rendition.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Audit {
    pub planned: usize,
    /// Planned segments not on disk (or empty files).
    pub missing: Vec<usize>,
    /// Segments on disk that hold the wrong stretch (see [`stub_segments`]).
    pub stubs: Vec<usize>,
}

impl Audit {
    /// Nothing missing but (maybe) a tiny planned tail, and no stubs.
    pub fn complete(&self, plan: &[f64]) -> bool {
        let n = plan.len();
        self.stubs.is_empty() && (self.missing.is_empty() || (n >= 2 && self.missing == [n - 1] && plan[n - 1] < TAIL_TOLERANCE_SECS))
    }

    /// The first segment an encode has to (re)make, if any.
    pub fn first_gap(&self) -> Option<usize> {
        match (self.missing.first(), self.stubs.first()) {
            (Some(a), Some(b)) => Some(*a.min(b)),
            (a, b) => a.or(b).copied(),
        }
    }
}

/// Where a run starting at `start` can stop: one past the last gap (missing
/// or stub) from `start` on, when the segments after it are all on disk.
/// None = run to the end.
pub fn gap_fill_end(a: &Audit, start: usize) -> Option<usize> {
    let last = a.missing.iter().chain(a.stubs.iter()).copied().filter(|k| *k >= start).max()?;
    (last + 1 < a.planned).then_some(last + 1)
}

/// Marker: this rendition is being written as fragmented MP4 (before its init.mp4 lands).
const CMAF: &str = ".cmaf";

/// Fragmented MP4 (`.m4s` + `init.mp4`) or MPEG-TS, as on disk.
fn seg_ext(dir: &str) -> &'static str {
    let hevc = dir_name(dir).split('_').nth(1).is_some_and(|q| q.ends_with("-hevc"));
    if hevc || exists(&format!("{dir}/init.mp4")) || exists(&format!("{dir}/{CMAF}")) { "m4s" } else { "ts" }
}

/// Whether a rendition is (or will be) fragmented MP4 (CMAF): HEVC always
/// (Apple's rule); transcoded H.264 rungs too, unless the rendition was
/// started as MPEG-TS (it stays that way: one format per rendition) or
/// GALLERY_DISABLE_CMAF is set. Stream copies ("original") stay MPEG-TS:
/// the segment muxer cuts them at the planned keyframes.
pub fn rung_fmp4(dir: &str, quality: &str) -> bool {
    if profile(quality).is_some_and(|p| p.hevc) || exists(&format!("{dir}/init.mp4")) || exists(&format!("{dir}/{CMAF}")) {
        return true;
    }
    if quality == "original" || profile(quality).is_none() || crate::upgrades::off("cmaf") {
        return false;
    }
    !has_ts_segments(dir)
}

fn has_ts_segments(dir: &str) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().any(|e| {
        let n = e.file_name();
        let n = n.to_string_lossy();
        n.starts_with("seg_") && (n.ends_with(".ts") || n.ends_with(".ts.tmp"))
    })
}

fn seg_path(dir: &str, k: usize, ext: &str) -> String {
    format!("{dir}/seg_{k:05}.{ext}")
}

fn mtime_secs(path: &str) -> Option<f64> {
    std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs_f64())
}

/// The ffmpeg run of this rendition is still going.
fn encoder_running(dir: &str) -> bool {
    read_num(&format!("{dir}/.pid")).is_some_and(|p| ffmpeg_running(p as i64))
}

/// Checks every planned segment (one stat each) against the plan and the
/// playlists on disk. None without a plan.
pub fn audit(dir: &str) -> Option<Audit> {
    let p = plan(dir)?;
    Some(audit_with(dir, &p))
}

fn audit_with(dir: &str, p: &[f64]) -> Audit {
    let ext = seg_ext(dir);
    crate::util::blocking(|| {
        let mut missing = Vec::new();
        let mut mtimes: Vec<Option<f64>> = Vec::with_capacity(p.len());
        let mut sizes: Vec<u64> = Vec::with_capacity(p.len());
        for k in 0..p.len() {
            match std::fs::metadata(seg_path(dir, k, ext)) {
                Ok(m) if m.len() > 0 => {
                    mtimes.push(m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs_f64()));
                    sizes.push(m.len());
                }
                _ => {
                    missing.push(k);
                    mtimes.push(None);
                    sizes.push(0);
                }
            }
        }
        let mut lists = Vec::new();
        for f in ["playlist.m3u8", PREV_PLAYLIST] {
            let path = format!("{dir}/{f}");
            if let (Ok(t), Some(m)) = (std::fs::read_to_string(&path), mtime_secs(&path)) {
                lists.push((m, listed_segments(&t)));
            }
        }
        let mut stubs = stub_segments(p, &lists, |k| mtimes.get(k).copied().flatten());
        // The playlist that showed a stub isn't always kept (a re-run moves
        // the shorter of two aside): a segment far smaller than its siblings
        // gets its video measured (post 5747's 0.2 s seg_00011 was 42 KB
        // among ~700 KB ones). A quiet scene that is merely small measures
        // its full length and stays.
        if ext == "ts" {
            for k in small_segments(&sizes, p) {
                if stubs.contains(&k) {
                    continue;
                }
                let secs = std::fs::read(seg_path(dir, k, ext)).ok().and_then(|b| ts_video_seconds(&b));
                if secs.is_some_and(|s| s < p[k] - STUB_SLACK) {
                    stubs.push(k);
                }
            }
            stubs.sort_unstable();
        }
        Audit { planned: p.len(), missing, stubs }
    })
}

/// Segments (not the last) under a third of the rendition's median segment
/// size, planned over a second: the ones worth measuring.
pub fn small_segments(sizes: &[u64], plan: &[f64]) -> Vec<usize> {
    let n = sizes.len().min(plan.len());
    if n < 3 {
        return vec![];
    }
    let mut on_disk: Vec<u64> = sizes[..n - 1].iter().copied().filter(|s| *s > 0).collect();
    if on_disk.len() < 2 {
        return vec![];
    }
    on_disk.sort_unstable();
    let median = on_disk[on_disk.len() / 2];
    (0..n - 1).filter(|k| sizes[*k] > 0 && sizes[*k] * 3 < median && plan[*k] > 1.0).collect()
}

/// Seconds of video in an MPEG-TS segment: first to last frame, plus one
/// frame. None without video.
pub fn ts_video_seconds(data: &[u8]) -> Option<f64> {
    let d = nyxframe_player::ts::demux(data);
    let mut pts: Vec<i64> = d.video.iter().filter_map(|p| p.pts).collect();
    if pts.is_empty() {
        return None;
    }
    pts.sort_unstable();
    let span = (pts[pts.len() - 1] - pts[0]) as f64 / 90_000.0;
    let mut gaps: Vec<i64> = pts.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 0).collect();
    gaps.sort_unstable();
    let frame = gaps.get(gaps.len() / 2).map_or(0.0, |g| *g as f64 / 90_000.0);
    Some(span + frame)
}

/// Every planned segment is on disk and none is a stub (a rendition
/// finished in pieces, after restarts, is as ready as a straight run).
fn plan_complete(dir: &str) -> bool {
    let Some(p) = plan(dir) else { return false };
    let n = p.len();
    let ext = seg_ext(dir);
    let has = |k: usize| std::fs::metadata(seg_path(dir, k, ext)).is_ok_and(|m| m.len() > 0);
    // Cheap first: the end of the video is there (or all but a tiny tail).
    if !has(n - 1) && !(n >= 2 && p[n - 1] < TAIL_TOLERANCE_SECS && has(n - 2)) {
        return false;
    }
    if encoder_running(dir) {
        return false; // the newest segment may still be written
    }
    if ext == "m4s" && !exists(&format!("{dir}/init.mp4")) {
        return false;
    }
    audit_with(dir, &p).complete(&p)
}

/// The plan as finished on disk: a tiny planned tail that was never written
/// is folded into the segment before it.
fn finished_plan(dir: &str) -> Option<Vec<f64>> {
    let mut p = plan(dir)?;
    let n = p.len();
    if n >= 2 && p[n - 1] < TAIL_TOLERANCE_SECS && !exists(&seg_path(dir, n - 1, seg_ext(dir))) {
        let tail = p.pop().unwrap_or(0.0);
        p[n - 2] += tail;
    }
    Some(p)
}

/// ffmpeg's playlist of one straight run that covered the whole video, with
/// every segment it lists on disk.
fn straight_complete(dir: &str, text: &str) -> bool {
    // The source's duration, else what the plan adds up to: a stopped run
    // writes ENDLIST too, so "has ENDLIST" alone proves nothing.
    let expected = read_num(&format!("{dir}/.expected_duration")).filter(|e| *e > 0.0).or_else(|| plan(dir).map(|p| p.iter().sum()));
    if !playlist_covers(text, expected) {
        return false;
    }
    if text.contains("#EXT-X-MAP") && !exists(&format!("{dir}/init.mp4")) {
        return false;
    }
    crate::util::blocking(|| text.lines().map(str::trim).filter(|l| l.starts_with("seg_")).all(|l| std::fs::metadata(format!("{dir}/{l}")).is_ok_and(|m| m.len() > 0)))
}

/// The playlist of a finished rendition (see the notes above), or None
/// while it isn't finished.
pub fn ready_playlist(dir: &str) -> Option<String> {
    if let Ok(t) = crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/playlist.m3u8"))) {
        if straight_complete(dir, &t) {
            return Some(t);
        }
    }
    if plan_complete(dir) {
        return finished_plan(dir).map(|p| playlist_from(&p, seg_ext(dir) == "m4s"));
    }
    None
}

/// Writes a finished rendition's playlist back as playlist.m3u8 (when it
/// differs) and marks it complete. A changed playlist invalidates the
/// I-frame index built from the old one.
fn finalize_ready(dir: &str, text: &str) {
    crate::util::blocking(|| {
        let path = format!("{dir}/playlist.m3u8");
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text) {
            let tmp = format!("{path}.tmp");
            if std::fs::write(&tmp, text).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                let _ = std::fs::remove_file(format!("{dir}/iframes.idx"));
            }
        }
        let _ = std::fs::remove_file(format!("{dir}/{PREV_PLAYLIST}"));
        let _ = std::fs::remove_file(format!("{dir}/{OLD_VERIFIED}"));
        let _ = std::fs::write(format!("{dir}/{COMPLETE}"), "1");
    });
}

pub fn variant_ready(dir: &str) -> bool {
    if exists(&format!("{dir}/{COMPLETE}")) {
        return true;
    }
    match ready_playlist(dir) {
        Some(text) => {
            finalize_ready(dir, &text);
            true
        }
        None => false,
    }
}

/// What the storage doctor's `truncated_renditions` check does with one
/// rendition folder (nothing running in it).
#[derive(Debug, Clone, PartialEq)]
pub enum Repair {
    /// Finished and served right.
    Fine,
    /// Finished, but playlist.m3u8 wasn't the whole video (case 1): written back.
    PlaylistFixed,
    /// Was marked finished but isn't: stubs dropped, the marker removed; the
    /// next play (or the warmer) encodes only what's missing.
    Reopened { missing: usize, stubs: usize },
    /// A stream copy (or a rendition without a plan) that can't be pieced
    /// back together: the folder goes (a copy is remade in seconds).
    Remove { bytes: u64 },
    /// Unfinished and never marked finished: left to the encoder / the
    /// dead-rendition check.
    Unfinished,
    /// Unfinished, with cut-off segments a player would get as they are:
    /// those went (an encode makes them again when asked for).
    StubsDropped { stubs: usize },
}

/// The doctor's check of one rendition folder; changes nothing when `dry`.
pub fn repair(dir: &str, dry: bool) -> Repair {
    // Checked under these rules already.
    if exists(&format!("{dir}/{COMPLETE}")) {
        return Repair::Fine;
    }
    let was_marked = exists(&format!("{dir}/{OLD_VERIFIED}"));
    let served = crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/playlist.m3u8"))).ok();
    if let Some(text) = ready_playlist(dir) {
        if served.as_deref() == Some(text.as_str()) {
            if !dry {
                finalize_ready(dir, &text);
            }
            return Repair::Fine;
        }
        if !dry {
            finalize_ready(dir, &text);
        }
        return Repair::PlaylistFixed;
    }
    if !was_marked {
        let stubs = audit(dir).map(|a| a.stubs).unwrap_or_default();
        if stubs.is_empty() {
            return Repair::Unfinished;
        }
        if !dry {
            let ext = seg_ext(dir);
            for k in &stubs {
                let _ = std::fs::remove_file(seg_path(dir, *k, ext));
            }
        }
        return Repair::StubsDropped { stubs: stubs.len() };
    }
    let copy = dir_name(dir).split('_').nth(1) == Some("original");
    match audit(dir) {
        Some(a) if !copy => {
            if !dry {
                let ext = seg_ext(dir);
                for k in &a.stubs {
                    let _ = std::fs::remove_file(seg_path(dir, *k, ext));
                }
                for f in [OLD_VERIFIED, COMPLETE, "iframes.idx"] {
                    let _ = std::fs::remove_file(format!("{dir}/{f}"));
                }
            }
            Repair::Reopened { missing: a.missing.len(), stubs: a.stubs.len() }
        }
        _ => {
            let bytes = crate::jobs::dir_size(Path::new(dir));
            if !dry {
                let _ = std::fs::remove_dir_all(dir);
            }
            Repair::Remove { bytes }
        }
    }
}

/// Prepare a partial rendition for a re-run: keep its segments, move its
/// playlist aside (unless an older, longer one is already there), drop
/// markers from the old run and half-written temp files.
async fn keep_partial(dir: &str) {
    forget_heartbeat(dir);
    if !Path::new(dir).is_dir() {
        return;
    }
    // Stubs go first, while the playlists that show them are still here.
    let d = dir.to_string();
    let dropped = crate::util::blocking(|| drop_stubs(&d));
    if dropped > 0 {
        println!("[nyxframe] hls: {dir}: dropped {dropped} cut-off segment(s) before re-running");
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
            if n.ends_with(".tmp") || matches!(n.as_str(), ".pid" | ".verified" | ".complete" | "source.bin" | ".warm" | ".last_watched" | ".watched") {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

/// Removes segments that hold the wrong stretch of video ([`audit`]'s
/// stubs) and, after an interrupted stream-copy restart (the segment muxer
/// writes in place, no temp file), its newest segment, which may be cut
/// off. Nothing while an encode runs. Returns how many went.
fn drop_stubs(dir: &str) -> usize {
    if encoder_running(dir) {
        return 0;
    }
    let ext = seg_ext(dir);
    let mut n = 0;
    if let Some(a) = audit(dir) {
        for k in a.stubs {
            if std::fs::remove_file(seg_path(dir, k, ext)).is_ok() {
                n += 1;
            }
        }
    }
    if exists(&format!("{dir}/{SEGMUX}")) {
        let (start, newest) = encoder_position(dir);
        if let Some(k) = newest.filter(|k| *k >= start) {
            if std::fs::remove_file(seg_path(dir, k as usize, ext)).is_ok() {
                n += 1;
            }
        }
        // Once: the next run marks itself again if it writes in place.
        let _ = std::fs::remove_file(format!("{dir}/{SEGMUX}"));
    }
    n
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

/// Stream copies read their source at this many times playback speed
/// (`GALLERY_COPY_READRATE`, default 8; 0 = as fast as the disk goes).
/// Unthrottled, a copy read a whole upload at ~50x: three at once kept the
/// USB drives busy for minutes and the viewers' own segment reads queued
/// behind them. 8x still stays far ahead of anyone watching (a seek far
/// ahead restarts the copy there anyway).
pub fn copy_readrate() -> Vec<String> {
    let r: f64 = std::env::var("GALLERY_COPY_READRATE").ok().and_then(|v| v.parse().ok()).unwrap_or(8.0);
    if r > 0.0 { vec!["-readrate".into(), format!("{r}")] } else { vec![] }
}

/// A stream copy nobody has asked anything of (playlist or segment) for
/// this long can give its slot to a viewer who is waiting for one. Someone
/// paused mid-video gets longer; a stopped copy resumes where it stopped.
pub const COPY_IDLE_SECS: i64 = 20;
pub const COPY_IDLE_WATCHED_SECS: i64 = 180;

/// A slot for a stream copy. All taken (2026-12-06: a viewer flicking
/// through the feed started copies that kept every slot for minutes while
/// the next viewer got "busy" for 30 s and gave up): the most idle copy is
/// stopped for this one, and the slot is waited for a few seconds before
/// giving up.
async fn acquire_copy_slot(app: &App) -> Option<String> {
    for i in 0..12 {
        if let Some(s) = acquire_slot(app, "remux_", REMUX_CONCURRENT) {
            return Some(s);
        }
        if i % 4 == 0 && crate::util::blocking(preempt_idle_copy) {
            // Its supervisor frees the slot as the process goes.
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            continue;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    None
}

/// The running copy to stop, by (dir, last request, watched): the one idle
/// longest past its limit.
pub fn pick_idle_copy(cands: &[(String, i64, bool)], now: i64) -> Option<usize> {
    cands
        .iter()
        .enumerate()
        .filter(|(_, (_, last, watched))| now - last >= if *watched { COPY_IDLE_WATCHED_SECS } else { COPY_IDLE_SECS })
        .min_by_key(|(_, (_, last, _))| *last)
        .map(|(i, _)| i)
}

/// Stops the most idle running stream copy (see [`acquire_copy_slot`]).
/// Its segments stay; the next run fills only the gaps.
fn preempt_idle_copy() -> bool {
    let now = crate::util::now();
    let mut cands: Vec<(String, i64, bool)> = Vec::new();
    let mut pids: Vec<i64> = Vec::new();
    for root in crate::storage::dirs("_hls_cache") {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().contains("_original_") {
                continue;
            }
            let dir = e.path().to_string_lossy().to_string();
            let Some(pid) = read_num(&format!("{dir}/.pid")).map(|p| p as i64) else { continue };
            if !ffmpeg_running(pid) {
                continue;
            }
            // Never asked for since it started: its start time counts.
            let (last, watched) = heartbeat(&dir).unwrap_or_else(|| (mtime_secs(&format!("{dir}/.pid")).map_or(0, |t| t as i64), false));
            cands.push((dir, last, watched));
            pids.push(pid);
        }
    }
    let Some(i) = pick_idle_copy(&cands, now) else { return false };
    println!("[nyxframe] hls: stopped idle stream copy {} ({} s since last request) for a waiting viewer", cands[i].0, now - cands[i].1);
    forget_heartbeat(&cands[i].0);
    kill_encoder(pids[i]);
    true
}

pub fn acquire_transcode_slot(app: &App) -> Option<String> {
    acquire_slot(app, "slot_", MAX_CONCURRENT)
}

pub fn warmer_jobs_max() -> usize {
    std::env::var("GALLERY_WARMER_MAX_JOBS").ok().and_then(|v| v.parse().ok()).unwrap_or(1)
}

/// GPU work may start: the GPU worker is healthy (or, without one, the
/// device exists and nothing got stuck in it). See gpu.rs.
pub fn vaapi_available(app: &App) -> bool {
    crate::gpu::usable(app)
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

/// The source's first audio stream as ffprobe reports it: codec, profile,
/// channels and bits per second (0 when the container doesn't say).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioProbe {
    pub codec: String,
    pub profile: String,
    pub channels: i64,
    pub bitrate: i64,
}

pub async fn probe_audio(path: &str) -> Option<AudioProbe> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=codec_name,profile,channels,bit_rate", "-of", "json"]).arg(path);
    let v: Value = serde_json::from_str(&run_out(c).await?).ok()?;
    parse_audio_probe(&v)
}

fn parse_audio_probe(v: &Value) -> Option<AudioProbe> {
    let s = v["streams"].as_array()?.first()?;
    let num = |k: &str| s[k].as_i64().or_else(|| s[k].as_str().and_then(|t| t.parse().ok())).unwrap_or(0);
    Some(AudioProbe {
        codec: s["codec_name"].as_str().unwrap_or("").to_string(),
        profile: s["profile"].as_str().unwrap_or("").to_string(),
        channels: num("channels"),
        bitrate: num("bit_rate"),
    })
}

/// ffmpeg's audio arguments for a rung. AAC is a quarter of a rendition's
/// CPU (2026-12-15: 24.5 s to encode 16 min of audio vs 0.24 s to copy it),
/// and it was encoded again for every rung. When the source is already what
/// the rung declares (AAC-LC, mono or stereo, at or under the rung's audio
/// bitrate, so BANDWIDTH and CODECS `mp4a.40.2` stay true) it is copied;
/// anything else (HE-AAC, 5.1, Opus, a bitrate above the rung's, or a
/// container that doesn't state one) is encoded as before.
pub fn audio_args(audio: Option<&AudioProbe>, rung_bitrate: &'static str) -> Vec<&'static str> {
    let fits = audio.is_some_and(|a| {
        a.codec == "aac" && a.profile == "LC" && (1..=2).contains(&a.channels) && a.bitrate > 0 && a.bitrate <= audio_bps(rung_bitrate)
    });
    if fits { vec!["-c:a", "copy"] } else { vec!["-c:a", "aac", "-b:a", rung_bitrate, "-ac", "2"] }
}

/// The source's codecs as [`SourceInfo::avc`] / [`SourceInfo::aac`].
pub async fn probe_source_codecs(path: &str) -> (i64, i8) {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-show_entries", "stream=codec_type,codec_name,profile,level", "-of", "json"]).arg(path);
    match run_out(c).await.and_then(|o| serde_json::from_str::<Value>(&o).ok()) {
        Some(v) => source_codecs(&v),
        // ffprobe failed: leave it unknown-but-probed (no CODECS).
        None => (-1, -1),
    }
}

/// [`probe_source_codecs`] from ffprobe's JSON (first video and audio stream).
pub fn source_codecs(v: &Value) -> (i64, i8) {
    let streams = v["streams"].as_array().cloned().unwrap_or_default();
    let first = |t: &str| streams.iter().find(|s| s["codec_type"] == t).cloned();
    let avc = match first("video") {
        Some(s) if s["codec_name"] == "h264" => {
            let (prof, flags) = match s["profile"].as_str().unwrap_or("") {
                "Constrained Baseline" => (0x42, 0x40),
                "Baseline" => (0x42, 0x00),
                "Main" => (0x4D, 0x00),
                "Extended" => (0x58, 0x00),
                "High" => (0x64, 0x00),
                "High 10" | "High 10 Intra" => (0x6E, 0x00),
                "High 4:2:2" | "High 4:2:2 Intra" => (0x7A, 0x00),
                "High 4:4:4 Predictive" | "High 4:4:4 Intra" => (0xF4, 0x00),
                _ => (0, 0),
            };
            let level = s["level"].as_i64().unwrap_or(0);
            if prof > 0 && (1..=255).contains(&level) { (prof << 16) | (flags << 8) | level } else { -1 }
        }
        _ => -1,
    };
    let aac = match first("audio") {
        None => 0,
        Some(s) if s["codec_name"] == "aac" => match s["profile"].as_str().unwrap_or("") {
            "LC" => 2,
            "HE-AAC" => 5,
            "HE-AACv2" => 29,
            _ => -1,
        },
        Some(_) => -1,
    };
    (avc, aac)
}

/// The stream copy's CODECS, when the source's codecs can be named.
pub fn original_codecs(i: &SourceInfo) -> Option<String> {
    if i.avc <= 0 {
        return None;
    }
    let audio = match i.aac {
        0 => String::new(),
        n if n > 0 => format!(",mp4a.40.{n}"),
        _ => return None,
    };
    Some(format!("avc1.{:06X}{audio}", i.avc))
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
    let mut n = ((duration / t) - 1e-6).ceil().max(1.0) as usize;
    // A few ms of trailing audio: ffmpeg never makes a segment of it (7
    // finished renditions had a planned 0.001-0.071 s last segment that
    // didn't exist, so they never counted as complete).
    if n > 1 && duration - t * ((n - 1) as f64) < TAIL_MERGE_SECS {
        n -= 1;
    }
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
    // The copy already running (ffmpeg's hls muxer) cuts at every keyframe.
    // On a source with non-IDR sync samples the plan cuts at IDR frames only,
    // so it would describe other segments than the ones on disk: keep the
    // scan for the next run (which cuts at the plan) and let this one finish
    // on its own playlist.
    let mixed = idr.is_some();
    let Some((cuts, plan)) = scan_keyframes(&src, 1800, idr).await else { return };
    crate::util::blocking(move || {
        if !mixed {
            write_lines(&format!("{dir}/{CUTS}"), &cuts);
            write_lines(&format!("{dir}/{PLAN}"), &plan);
        }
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
    Some(playlist_from(&plan(dir)?, fmp4))
}

/// A VOD playlist of `durs` (seg_00000 onwards).
fn playlist_from(durs: &[f64], fmp4: bool) -> String {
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
    out
}

/// Where the running encode started and the newest segment on disk.
pub fn encoder_position(dir: &str) -> (u32, Option<u32>) {
    let start = read_num(&format!("{dir}/{RUN_START}")).map(|n| n as u32).unwrap_or(0);
    // Only segments this run wrote (its .run_start is stamped when it
    // starts): a run resuming a gap has older segments further on, which
    // said nothing about where the encoder is.
    let since = mtime_secs(&format!("{dir}/{RUN_START}")).map_or(0.0, |t| t - 1.0);
    let mut newest: Option<u32> = None;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(k) = n.strip_prefix("seg_").and_then(|r| r.split('.').next()).and_then(|x| x.parse::<u32>().ok()) {
                let fresh = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|d| d.as_secs_f64() >= since);
                if k >= start && !n.ends_with(".tmp") && fresh {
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

/// Stops an encoder with SIGKILL and waits (up to 2 s) until it's gone.
/// Not SIGTERM: on SIGTERM ffmpeg closes the segment it is writing and
/// renames it into place, a 0.2-5 s stub where a 6 s segment belongs (a
/// hole mid-video that counted as "on disk"). Killed, the unfinished one
/// stays a `.tmp` file that the next run throws away. SIGKILL also stops
/// an encoder stuck in the GPU driver, which ignores SIGTERM.
pub fn kill_encoder(pid: i64) {
    if pid <= 1 {
        return;
    }
    unsafe {
        libc::kill(pid as i32, libc::SIGKILL);
    }
    for _ in 0..40 {
        if !ffmpeg_running(pid) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Stop the running encode of `dir` (a player jumped elsewhere).
pub fn stop_encoder(dir: &str) {
    if let Some(pid) = read_num(&format!("{dir}/.pid")).map(|p| p as i64).filter(|p| ffmpeg_running(*p)) {
        // Tell that run's supervisor it was replaced: it must not clean up the
        // source link / pid file the next run is about to use.
        let _ = std::fs::write(format!("{dir}/{STOPPED}"), "1");
        kill_encoder(pid);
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
    let cap_slot = if quality == "original" { acquire_copy_slot(app).await } else { acquire_transcode_slot(app) };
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
    // What earlier runs left: a partial rendition resumes at its first gap
    // instead of encoding everything again, and a transcode stops once the
    // gaps are filled (`-t`) when the rest is already on disk.
    // (Transcodes only: a stream copy is remade at ~50x playback speed, and
    // an old copy may have been cut at other keyframes than the plan.)
    let gaps = if quality == "original" { None } else { audit(&dir) };
    let wanted = match opts.start_segment {
        0 => gaps.as_ref().and_then(Audit::first_gap).map_or(0, |k| k as u32),
        k => k,
    };
    let start = match wanted {
        0 => 0,
        k if quality != "original" => k,
        k if cuts.as_ref().is_some_and(|c| (k as usize) < c.len()) => k,
        _ => 0,
    };
    let fill_until = if quality == "original" { None } else { gaps.as_ref().and_then(|a| gap_fill_end(a, start as usize)) };
    let seg_offset = start as f64 * HLS_SEGMENT_SECONDS as f64;
    let _ = tokio::fs::write(format!("{dir}/{RUN_START}"), start.to_string()).await;
    let run = format!("{}-{}", crate::util::now(), rand::random_range(1000..9999));
    let _ = tokio::fs::write(format!("{dir}/{RUN}"), &run).await;
    if rates_versioned(quality) {
        let _ = tokio::fs::write(format!("{dir}/{RATES_FILE}"), RATES_VERSION).await;
    }
    // Stream copies are always cut at their planned keyframes when the plan
    // is known (the segment muxer), never at ffmpeg's own choice: on sources
    // with non-IDR sync samples the hls muxer cut at other frames than the
    // plan, so a copy finished in pieces mixed two cutting schemes.
    let segmux = quality == "original" && cuts.as_ref().is_some_and(|c| c.len() >= 2 && (start as usize) < c.len());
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
        c.args(copy_readrate()).arg("-ss").arg(format!("{at:.6}")).arg("-copyts").arg("-i").arg(&src).args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy", "-f", "segment"]);
        if !rel.is_empty() {
            c.arg("-segment_times").arg(rel.join(","));
        }
        c.arg("-segment_start_number").arg(start.to_string()).args(["-segment_format", "mpegts"]).arg(format!("{dir}/seg_%05d.ts"));
    } else if quality == "original" {
        c.args(copy_readrate()).arg("-i").arg(&src).args(["-map", "0:v:0", "-map", "0:a:0?", "-c", "copy"]);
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
        let (dims, fps, audio) = tokio::join!(probe_dims(&src), probe_fps(&src), probe_audio(&src));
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
        c.args(["-profile:v", vprof, "-level"]).arg(level_idc(&p).to_string());
        if p.hevc {
            // Apple players need the hvc1 sample entry (not hev1).
            c.args(["-tag:v", "hvc1"]);
        }
        c.args(audio_args(audio.as_ref(), p.audio_bitrate));
    }
    let fmp4 = !segmux && rung_fmp4(&dir, quality);
    if fmp4 {
        let _ = tokio::fs::write(format!("{dir}/{CMAF}"), "1").await;
    }
    // A resumed run writes its own init (the first run's stays in place
    // for players already reading it); same encoder settings, same codec.
    let init_name = if start > 0 && exists(&format!("{dir}/init.mp4")) { "init_r.mp4" } else { "init.mp4" };
    if segmux {
        // (the segment muxer's output is already set above)
    } else {
    if start > 0 {
        // Keep the timestamps of the full run, so segments join up.
        let t0 = probe_start_time(&src).await;
        c.arg("-output_ts_offset").arg(format!("{:.6}", seg_offset + t0)).arg("-start_number").arg(start.to_string());
    }
    if let Some(end) = fill_until.filter(|e| *e > start as usize) {
        // Only the gaps: the segments after them are already on disk.
        c.arg("-t").arg(format!("{:.3}", (end - start as usize) as f64 * HLS_SEGMENT_SECONDS as f64));
        println!("[nyxframe] hls: {dir} filling segments {start}..{end}");
    }
    c.args(["-f", "hls", "-hls_time", &HLS_SEGMENT_SECONDS.to_string(), "-hls_list_size", "0", "-hls_playlist_type", "event", "-hls_flags", "independent_segments+temp_file"]);
    if fmp4 {
        // Fragmented MP4 (CMAF) with an init segment: required for HEVC
        // (Apple's rule); for H.264 it plays in browsers without repackaging.
        c.args(["-hls_segment_type", "fmp4", "-hls_fmp4_init_filename", init_name]);
        c.arg("-hls_segment_filename").arg(format!("{dir}/seg_%05d.m4s")).arg(format!("{dir}/playlist.m3u8"));
    } else {
        c.arg("-hls_segment_filename").arg(format!("{dir}/seg_%05d.ts")).arg(format!("{dir}/playlist.m3u8"));
    }
    }
    let pid_file = format!("{dir}/.pid");
    // GPU encodes run in the GPU worker's container (gpu.rs); stream copies stay here.
    if !segmux && quality != "original" {
        c = crate::gpu::route(c);
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    }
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
                    // A stopped run may have closed the segment it was writing
                    // (SIGTERM from outside; or the in-place stream-copy muxer):
                    // drop it now so it never plays as a hole.
                    let d3 = dir2.clone();
                    crate::util::blocking(move || drop_stubs(&d3));
                    // Killed by the idle reaper is expected; anything else is worth a log line.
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
    c.args(["-profile:v", vprof, "-level"]).arg(level_idc(&p).to_string()).args(audio_args(probe_audio(source).await.as_ref(), p.audio_bitrate)).args(["-movflags", "+faststart", "-f", "mp4"]).arg(&tmp);
    let mut c = crate::gpu::route(c);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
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

/// Job `rates_upgrade`: 720p+ renditions made with older bitrates (no
/// current `.rates`), and every rendition of a retired rung (1440p, 1080p,
/// 480p and their HEVC twins), are deleted once finished, idle and
/// unwatched for an hour; replacements are encoded on the next view. At most 200 a
/// pass, never while viewers are streaming or the disks are stalled.
pub async fn rates_upgrade(app: crate::app::AppRef) -> Option<serde_json::Value> {
    if crate::upgrades::off("rates_upgrade") {
        return None;
    }
    let _ = &app;
    let roots = crate::storage::roots();
    crate::util::blocking(move || {
        let now = crate::util::now();
        let (mut removed, mut bytes) = (0u64, 0u64);
        for root in roots {
            let Ok(rd) = std::fs::read_dir(format!("{root}/_hls_cache")) else { continue };
            for e in rd.flatten() {
                if removed >= 200 || crate::jobs::io_stalled() || watched_within(120) {
                    break;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let Some(quality) = name.split('_').nth(1) else { continue };
                let retired = retired_rung(quality).is_some();
                if !(retired || rates_versioned(quality)) || name.ends_with(".moving") || !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let p = e.path();
                let ps = p.to_string_lossy().to_string();
                if !retired && std::fs::read_to_string(p.join(RATES_FILE)).is_ok_and(|v| v.trim() == RATES_VERSION) {
                    continue;
                }
                if p.join(".pid").exists() || exists(&format!("{ps}.pending")) || encoder_running(&ps) {
                    continue;
                }
                let watched = std::fs::read_to_string(p.join(".last_watched"))
                    .ok()
                    .and_then(|t| t.trim().chars().take_while(|c| c.is_ascii_digit()).take(10).collect::<String>().parse::<i64>().ok())
                    .or_else(|| std::fs::metadata(&p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64))
                    .unwrap_or(0);
                if now - watched < 3600 {
                    continue;
                }
                let size = crate::jobs::dir_size(&p);
                if std::fs::remove_dir_all(&p).is_ok() {
                    removed += 1;
                    bytes += size;
                }
            }
        }
        (removed > 0).then(|| serde_json::json!({ "removed": removed, "bytes": bytes }))
    })
}

/// Writes when each rendition was last asked for as `<dir>/.last_watched`
/// (epoch seconds), at most once an hour per rendition: the HLS trim and
/// the warmer's eviction then go by real viewing, not by when a rendition
/// was encoded (the in-memory heartbeats are gone after a restart, and
/// before 2026-12-06 nothing wrote this file, so "least recently watched"
/// meant "encoded longest ago"). Returns how many were written.
pub fn flush_watch_marks() -> usize {
    static FLUSHED: std::sync::LazyLock<std::sync::Mutex<HashMap<String, i64>>> = std::sync::LazyLock::new(Default::default);
    let snapshot: Vec<(String, i64)> = beats().iter().map(|(d, b)| (d.clone(), b.last)).collect();
    let mut flushed = FLUSHED.lock().unwrap_or_else(|e| e.into_inner());
    flushed.retain(|d, _| snapshot.iter().any(|(x, _)| x == d));
    let mut n = 0;
    for (dir, last) in snapshot {
        if flushed.get(&dir).is_some_and(|t| last - t < 3600) || !Path::new(&dir).is_dir() {
            continue;
        }
        if std::fs::write(format!("{dir}/.last_watched"), last.to_string()).is_ok() {
            flushed.insert(dir, last);
            n += 1;
        }
    }
    n
}

fn forget_heartbeat(dir: &str) {
    beats().remove(dir);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aud(codec: &str, profile: &str, channels: i64, bitrate: i64) -> AudioProbe {
        AudioProbe { codec: codec.into(), profile: profile.into(), channels, bitrate }
    }

    #[test]
    fn audio_is_copied_only_when_it_fits_the_rung() {
        let copy = vec!["-c:a", "copy"];
        // Typical import: 128k AAC-LC stereo fits 1080p (192k), 720p (160k), 480p (128k).
        for q in ["192k", "160k", "128k"] {
            assert_eq!(audio_args(Some(&aud("aac", "LC", 2, 128_000)), q), copy, "{q}");
        }
        // ...but 360p (96k) and 144p (48k) are made smaller for slow connections.
        assert_eq!(audio_args(Some(&aud("aac", "LC", 2, 128_000)), "96k"), vec!["-c:a", "aac", "-b:a", "96k", "-ac", "2"]);
        assert_eq!(audio_args(Some(&aud("aac", "LC", 2, 128_000)), "48k")[1], "aac");
        assert_eq!(audio_args(Some(&aud("aac", "LC", 1, 64_000)), "128k"), copy);
        // Anything the master's CODECS (mp4a.40.2, stereo) wouldn't describe is encoded.
        assert_eq!(audio_args(Some(&aud("aac", "HE-AAC", 2, 64_000)), "160k")[1], "aac");
        assert_eq!(audio_args(Some(&aud("aac", "LC", 6, 128_000)), "192k")[1], "aac");
        assert_eq!(audio_args(Some(&aud("opus", "", 2, 128_000)), "192k")[1], "aac");
        assert_eq!(audio_args(Some(&aud("aac", "LC", 2, 0)), "192k")[1], "aac");
        assert_eq!(audio_args(None, "192k")[1], "aac");
    }

    #[test]
    fn audio_probe_reads_ffprobe_json() {
        let v: Value = serde_json::from_str(r#"{"streams":[{"codec_name":"aac","profile":"LC","channels":2,"bit_rate":"128002"}]}"#).unwrap();
        assert_eq!(parse_audio_probe(&v), Some(aud("aac", "LC", 2, 128_002)));
        assert_eq!(parse_audio_probe(&serde_json::from_str(r#"{"streams":[]}"#).unwrap()), None);
    }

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

    /// Codec strings as the container's encoders write them (read back from
    /// real renditions 2026-12-06) and the levels they're now given.
    #[test]
    fn codec_strings_match_the_streams() {
        let rc = |q: &str| rung_codecs(&profile(q).unwrap(), true);
        assert_eq!(rc("144p"), "avc1.42000D,mp4a.40.2");
        assert_eq!(rc("360p"), "avc1.4D001E,mp4a.40.2");
        assert_eq!(rc("480p"), "avc1.4D001F,mp4a.40.2");
        assert_eq!(rc("720p"), "avc1.640029,mp4a.40.2");
        assert_eq!(rc("1080p"), "avc1.64002A,mp4a.40.2");
        assert_eq!(rc("1440p"), "avc1.640033,mp4a.40.2");
        assert_eq!(rc("720p-hevc"), "hvc1.1.6.L120.B0,mp4a.40.2");
        // 1080p-hevc is gone (1088-line pictures, see HEVC_RUNGS).
        assert!(profile("1080p-hevc").is_none());
        // 1440p-hevc is retired with 1440p (the Nyx Origin ladder).
        assert!(profile("1440p-hevc").is_none());
        assert_eq!(rung_codecs(&profile("480p").unwrap(), false), "avc1.4D001F");
        // "3.0" / "4.0" went to ffmpeg as 3 / 4 before.
        assert_eq!(level_idc(&profile("360p").unwrap()), 30);
        assert_eq!(level_idc(&profile("720p-hevc").unwrap()), 120);
        assert_eq!(hevc_codecs("720p-hevc").as_deref(), Some("hvc1.1.6.L120.B0,mp4a.40.2"));
        assert_eq!(hevc_codecs("720p"), None);
    }

    #[test]
    fn source_codecs_from_ffprobe() {
        let j = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let v = j(r#"{"streams":[{"codec_name":"h264","profile":"High","codec_type":"video","level":40},{"codec_name":"aac","profile":"LC","codec_type":"audio"}]}"#);
        assert_eq!(source_codecs(&v), (0x640028, 2));
        let mut i = SourceInfo { width: 1920, height: 1080, bitrate: 1, fps: 30.0, avc: 0x640028, aac: 2 };
        assert_eq!(original_codecs(&i).as_deref(), Some("avc1.640028,mp4a.40.2"));
        // No sound: video only. Not probed / not namable: no CODECS.
        i.aac = 0;
        assert_eq!(original_codecs(&i).as_deref(), Some("avc1.640028"));
        i.aac = -1;
        assert_eq!(original_codecs(&i), None);
        i.aac = 2;
        i.avc = 0;
        assert_eq!(original_codecs(&i), None);
        let v = j(r#"{"streams":[{"codec_name":"h264","profile":"Constrained Baseline","codec_type":"video","level":31}]}"#);
        assert_eq!(source_codecs(&v), (0x42401F, 0));
        let v = j(r#"{"streams":[{"codec_name":"hevc","profile":"Main","codec_type":"video","level":120},{"codec_name":"opus","codec_type":"audio"}]}"#);
        assert_eq!(source_codecs(&v), (-1, -1));
        // Older source-info.json files read as "not probed".
        let old: SourceInfo = serde_json::from_str(r#"{"width":1,"height":1,"bitrate":1,"fps":30.0}"#).unwrap();
        assert_eq!((old.avc, old.aac), (0, 0));
    }

    #[test]
    fn idle_copies_give_way_to_waiting_viewers() {
        let now = 10_000;
        let c = |d: &str, ago: i64, w: bool| (d.to_string(), now - ago, w);
        // Being watched right now: kept.
        assert_eq!(pick_idle_copy(&[c("a", 3, false), c("b", 10, true)], now), None);
        // The longest idle past its limit goes; a paused viewer's copy has longer.
        assert_eq!(pick_idle_copy(&[c("a", 30, false), c("b", 120, true), c("c", 90, false)], now), Some(2));
        assert_eq!(pick_idle_copy(&[c("b", 400, true), c("c", 90, false)], now), Some(0));
        assert_eq!(pick_idle_copy(&[], now), None);
    }

    #[test]
    fn tiny_tails_fold_into_the_last_segment() {
        // 18.05 s: ffmpeg makes 3 segments, not 3 + a 0.05 s one.
        let p = super::fixed_plan(18.05);
        assert_eq!(p.len(), 3);
        assert!((p[2] - 6.05).abs() < 1e-9);
        // A real last piece stays its own segment.
        assert_eq!(super::fixed_plan(18.2).len(), 4);
        assert_eq!(super::fixed_plan(0.05).len(), 1);
    }

    #[test]
    fn whole_video_playlists_only() {
        let full = "#EXTM3U\n#EXTINF:6.0,\nseg_00000.ts\n#EXTINF:6.0,\nseg_00001.ts\n#EXTINF:2.9,\nseg_00002.ts\n#EXT-X-ENDLIST\n";
        assert!(playlist_covers(full, Some(15.0)));
        assert!(playlist_covers(full, None));
        assert_eq!(listed_segments(full), vec![(0, 6.0), (1, 6.0), (2, 2.9)]);
        // A run restarted at segment 12 (post 5747): starts mid-video.
        let late = "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:12\n#EXTINF:6.0,\nseg_00012.ts\n#EXTINF:6.0,\nseg_00013.ts\n#EXT-X-ENDLIST\n";
        assert!(!playlist_covers(late, None));
        // A run stopped near the end: ENDLIST but 2% short (6704 720p-hevc).
        assert!(!playlist_covers(full, Some(15.0 * 1.02 + 1.0)));
        // Still growing.
        assert!(!playlist_covers(&full.replace("#EXT-X-ENDLIST\n", ""), None));
        // A gap in the numbering.
        assert!(!playlist_covers("#EXTINF:6,\nseg_00000.ts\n#EXTINF:6,\nseg_00002.ts\n#EXT-X-ENDLIST\n", None));
    }

    #[test]
    fn stubs_are_found_unless_written_again() {
        let plan = vec![6.0, 6.0, 6.0, 6.0, 2.0];
        // A stopped run's playlist: seg 2 closed at 1.6 s (post 5747's seg 11).
        let stopped = (100.0, vec![(0, 6.0), (1, 6.0), (2, 1.6)]);
        let old = |_: usize| Some(99.5);
        assert_eq!(stub_segments(&plan, &[stopped.clone()], old), vec![2]);
        // Written again by a later run: not a stub any more.
        let fresh = |k: usize| Some(if k == 2 { 200.0 } else { 99.5 });
        assert!(stub_segments(&plan, &[stopped.clone()], fresh).is_empty());
        // The last segment may be longer (trailing frames), not shorter.
        assert!(stub_segments(&plan, &[(100.0, vec![(4, 2.3)])], old).is_empty());
        assert_eq!(stub_segments(&plan, &[(100.0, vec![(4, 0.4)])], old), vec![4]);
        // Frame rounding (5.967 for 6.0) is fine.
        assert!(stub_segments(&plan, &[(100.0, vec![(1, 5.967), (3, 6.033)])], old).is_empty());
        // A stream copy cut at other keyframes than its plan.
        assert_eq!(stub_segments(&[8.27, 6.3, 3.43], &[(100.0, vec![(0, 8.27), (1, 4.28)])], old), vec![1]);
    }

    #[test]
    fn audits_find_gaps_and_where_to_stop() {
        let a = Audit { planned: 10, missing: vec![3, 4], stubs: vec![6] };
        assert_eq!(a.first_gap(), Some(3));
        assert!(!a.complete(&[6.0; 10]));
        // From 3: fill up to 6 (7..9 are on disk).
        assert_eq!(gap_fill_end(&a, 3), Some(7));
        // A gap at the very end: run to the end.
        let b = Audit { planned: 10, missing: vec![2, 9], stubs: vec![] };
        assert_eq!(gap_fill_end(&b, 2), None);
        // Nothing missing from the start point on.
        assert_eq!(gap_fill_end(&b, 10), None);
        // Only a tiny planned tail missing: complete.
        let mut plan = vec![6.0; 5];
        plan.push(0.04);
        let c = Audit { planned: 6, missing: vec![5], stubs: vec![] };
        assert!(c.complete(&plan));
        assert_eq!(Audit { planned: 3, missing: vec![], stubs: vec![] }.first_gap(), None);
    }

    /// Post 5747 480p as found on 2026-12-06: every segment on disk, the
    /// served playlist from a run restarted at segment 2. Now the plan is
    /// served (whole video) and written back as playlist.m3u8.
    #[test]
    fn pieced_renditions_serve_the_whole_video() {
        let dir = std::env::temp_dir().join(format!("nyx-pieced-{}", std::process::id()));
        let d = dir.join("5747_480p_k");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&d).unwrap();
        let ds = d.to_string_lossy().to_string();
        write_lines(&format!("{ds}/{PLAN}"), &[6.0, 6.0, 6.0, 3.0]);
        std::fs::write(format!("{ds}/.expected_duration"), "21.000").unwrap();
        // Last run started at 2 (its own playlist), segments 0-3 on disk.
        std::fs::write(format!("{ds}/playlist.m3u8"), "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:2\n#EXTINF:6.0,\nseg_00002.ts\n#EXTINF:3.0,\nseg_00003.ts\n#EXT-X-ENDLIST\n").unwrap();
        for k in 0..4 {
            std::fs::write(format!("{ds}/seg_{k:05}.ts"), "x").unwrap();
        }
        std::fs::write(format!("{ds}/{OLD_VERIFIED}"), "1").unwrap();
        assert_eq!(repair(&ds, true), Repair::PlaylistFixed);
        assert!(!exists(&format!("{ds}/{COMPLETE}")), "dry run changes nothing");
        let text = ready_playlist(&ds).unwrap();
        assert_eq!(segment_count(&text), 4);
        assert!((playlist_duration(&text) - 21.0).abs() < 1e-6);
        assert!(variant_ready(&ds));
        assert_eq!(std::fs::read_to_string(format!("{ds}/playlist.m3u8")).unwrap(), text);
        assert_eq!(repair(&ds, false), Repair::Fine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A rendition marked finished with a cut-off segment (a run stopped
    /// with SIGTERM) and a missing tail is reopened: the stub goes, the
    /// next run starts at the first gap.
    #[test]
    fn stubs_and_missing_tails_reopen() {
        let dir = std::env::temp_dir().join(format!("nyx-stub-{}", std::process::id()));
        let d = dir.join("6612_720p_k");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&d).unwrap();
        let ds = d.to_string_lossy().to_string();
        write_lines(&format!("{ds}/{PLAN}"), &[6.0, 6.0, 6.0, 6.0, 6.0]);
        for k in 0..4 {
            std::fs::write(format!("{ds}/seg_{k:05}.ts"), "x").unwrap();
        }
        // The run's playlist lists seg 1 as 1.6 s and was written after it.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(format!("{ds}/playlist.m3u8"), "#EXTM3U\n#EXTINF:6.0,\nseg_00000.ts\n#EXTINF:1.6,\nseg_00001.ts\n#EXT-X-ENDLIST\n").unwrap();
        std::fs::write(format!("{ds}/{OLD_VERIFIED}"), "1").unwrap();
        assert!(!variant_ready(&ds));
        let a = audit(&ds).unwrap();
        assert_eq!((a.missing.clone(), a.stubs.clone()), (vec![4], vec![1]));
        assert_eq!(repair(&ds, false), Repair::Reopened { missing: 1, stubs: 1 });
        assert!(!exists(&format!("{ds}/seg_00001.ts")) && exists(&format!("{ds}/seg_00002.ts")));
        assert!(!exists(&format!("{ds}/{OLD_VERIFIED}")));
        assert_eq!(audit(&ds).unwrap().first_gap(), Some(1));
        // Not marked finished before: left to the encoder.
        assert_eq!(repair(&ds, false), Repair::Unfinished);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn info(width: i64, height: i64) -> SourceInfo {
        SourceInfo { width, height, bitrate: 6_000_000, fps: 30.0, avc: 0, aac: 0 }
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
        assert_eq!(QUALITIES.iter().filter(|q| !upscale_or_same(q, &info(3840, 2160))).count(), 3);
        // A 1080p upload: Nyx Origin, then 720p, 360p, 144p.
        assert_eq!(QUALITIES.iter().filter(|q| !upscale_or_same(q, &info(1920, 1080))).copied().collect::<Vec<_>>(), ["720p", "360p", "144p"]);
    }

    #[test]
    fn retired_rungs_redirect() {
        assert_eq!(retired_rung("1080p"), Some("original"));
        assert_eq!(retired_rung("1440p-hevc"), Some("original"));
        assert_eq!(retired_rung("480p"), Some("360p"));
        for q in QUALITIES {
            assert_eq!(retired_rung(q), None, "{q} is still made");
        }
        assert_eq!(retired_rung("720p-hevc"), None);
        assert_eq!(normalize_quality(Some("low")), "360p");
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
        assert_eq!(encode_rates(&p, None, Some(30.0), 1.0), (8_000_000, 12_000_000));
        assert_eq!(encode_rates(&p, None, Some(59.94), 1.0), (12_000_000, 18_000_000));
        // A thin source isn't padded up to the ladder's rate (1.4x / 2x of it at most).
        assert_eq!(encode_rates(&p, Some(2_000_000), Some(30.0), 1.0), (2_800_000, 4_000_000));
        // 720p from a 3 Mb/s 1080p import: about 2.3 Mb/s (was 1.4).
        let p7 = profile("720p").unwrap();
        let (t, _) = encode_rates(&p7, Some(3_000_000), Some(30.0), px_ratio(1920, 1080, &p7));
        assert!((2_200_000..2_400_000).contains(&t), "{t}");
        assert!(rates_versioned("720p") && rates_versioned("1080p-hevc") && !rates_versioned("480p") && !rates_versioned("original"));
        // Small rungs are capped at 30 fps, so no 60 fps boost.
        let p = profile("360p").unwrap();
        assert_eq!(encode_rates(&p, None, Some(60.0), 1.0), (650_000, 1_000_000));
        // A 550 kb/s 1080p source: 360p (1/9 of the pixels) stays well under it.
        let r = px_ratio(1920, 1080, &p);
        let (t, pk) = encode_rates(&p, Some(550_000), Some(30.0), r);
        assert!(pk < 250_000 && t < pk, "{t} {pk}");
        assert_eq!(parse_fps_line("30000/1001,60/1").map(|f| (f * 100.0).round()), Some(2997.0));
        assert_eq!(parse_fps_line("0/0,25/1"), Some(25.0));
        assert!(bandwidth("1080p") > bandwidth("720p") && bandwidth("144p") < 300_000);
    }

    #[test]
    fn hevc_rungs_only_for_sides_in_sixteens() {
        let i = |w, h| SourceInfo { width: w, height: h, bitrate: 0, fps: 30.0, avc: 0, aac: 0 };
        assert!(hevc_dims_ok("720p", &i(1920, 1080)));
        assert!(hevc_dims_ok("1440p", &i(3840, 2160)));
        assert!(!hevc_dims_ok("720p", &i(1920, 800)), "1280x533");
        assert!(!HEVC_RUNGS.contains(&"1080p"));
    }
}
