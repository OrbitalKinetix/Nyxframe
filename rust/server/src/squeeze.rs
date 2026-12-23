//! Squeeze: imported YouTube videos stored in less space, looking the same.
//!
//! YouTube only hands this server its HLS H.264 streams (the signed-in
//! clients; DASH is behind SABR since 2026-12). Each imported original is
//! re-encoded once with x264 (`-preset slow`, CRF 25, capped at the source's
//! own bitrate), still H.264 so every player, app and download keeps working,
//! audio copied, a keyframe every segment. The copy replaces the original only
//! when it is clearly smaller AND looks the same: SSIM against the original
//! over three windows.
//!
//! Why the CPU (2026-12-22, Ryzen 3 7320U + Radeon 610M, Mesa 26.3.1,
//! FFmpeg 9.1): hevc_vaapi still writes 1080p as 1088 coded lines and a
//! corrupt (green) picture; h264_vaapi at ~60% of the bits fell to SSIM
//! 0.94-0.97 on 1080p60 imports, where x264 slow at CRF 24-25 kept 0.986-0.99.
//! x264 runs at ~0.3-0.8x playback speed, on all eight threads (one encode
//! at a time: RAM is the limit, a second one would push the site into swap), so it only gets
//! spare CPU time (SCHED_IDLE, idle I/O) and is the first thing the OOM
//! killer takes. A one-minute sample (three 20 s windows) is encoded first:
//! a video that won't come out clearly smaller is left alone without a
//! full encode.
//!
//! Videos the earlier GPU squeeze replaced are not encoded a second time;
//! the ones it kept, found lean or failed on are tried again with x264. New
//! imports go first (the warmer waits for them), then the biggest files.
//! Direct uploads are never touched (downloads stay byte-exact). One video
//! at a time, never a video someone watched in the last few hours. While its
//! full encode runs, the video's playback URLs answer 423 with
//! `nyxframe_player::REENCODING_MSG` ("This video is being re-encoded, Please
//! play something else"), so nobody is playing it when the file is replaced.
//! `GALLERY_SQUEEZE=0` turns it off; `GALLERY_SQUEEZE_CRF`,
//! `GALLERY_SQUEEZE_PRESET`, `GALLERY_SQUEEZE_THREADS` tune it.

use crate::app::{App, AppRef};
use crate::db::J;
use crate::media_files::{ffmpeg_bin, ffprobe_bin, run_out};
use crate::video;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::process::Command;

/// What `media_squeeze.encoder` says for this encoder's results.
pub const ENCODER: &str = "x264";
const CRF: f64 = 25.0;
const PRESET: &str = "slow";
const THREADS: u32 = 8;
/// The copy must be at most this share of the original's size to be kept
/// (and the sample must promise it).
const KEEP_AT_MOST: f64 = 0.85;
/// Lowest SSIM (average of the windows) a kept copy may have.
const MIN_SSIM: f64 = 0.975;
/// Seconds of each SSIM window, and where the windows sit.
const WINDOW_SECS: f64 = 6.0;
const WINDOWS: [f64; 3] = [0.2, 0.5, 0.8];
/// Seconds of each sample window (at the same places as the SSIM windows).
const SAMPLE_SECS: f64 = 20.0;
/// Shorter videos are encoded whole, without a sample first.
const SAMPLE_FROM_SECS: f64 = 180.0;
/// A video watched this recently is skipped for now (its renditions are live).
const QUIET_SECS: i64 = 3 * 3600;
/// A failed video is tried again after this many days.
const RETRY_FAILED_DAYS: i64 = 7;
/// Work per pass (checked between videos).
const PASS_BUDGET: Duration = Duration::from_secs(25 * 60);
const SMALLEST_BYTES: i64 = 20 * 1024 * 1024;

/// Videos whose full encode is running: their playback URLs answer 423 with
/// `REENCODING_MSG` until the copy has replaced the file (or was dropped).
static BUSY: LazyLock<Mutex<HashSet<i64>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Marks a video as being re-encoded for as long as it lives. While it is,
/// the video leaves every list it was in (`hide_sql`) for the "Current
/// Re-Encodes" row on Home (website and Apple TV), and goes back after.
struct Busy(i64, Option<AppRef>);

impl Busy {
    fn start(app: Option<&AppRef>, id: i64) -> Busy {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).insert(id);
        forget_lists(app);
        crate::watch::channels::forget_schedules(id);
        Busy(id, app.cloned())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        forget_lists(self.1.as_ref());
    }
}

/// Lists kept for a minute (cached queries, signed-out TV Home) are made
/// again, so the video moves at once.
fn forget_lists(app: Option<&AppRef>) {
    if let Some(app) = app {
        app.db.clear_cached();
    }
    crate::tv::forget_anon_home();
    crate::pages::mark_pages_stale();
}

/// The videos being re-encoded now, lowest id first.
pub fn current() -> Vec<i64> {
    let mut v: Vec<i64> = BUSY.lock().unwrap_or_else(|e| e.into_inner()).iter().copied().collect();
    v.sort_unstable();
    v
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// SQL for list queries: `col` (a media id) isn't being re-encoded. None
/// when nothing is. Ids are numbers, written in as literals.
pub fn hide_sql(col: &str) -> Option<String> {
    let ids = current();
    (!ids.is_empty()).then(|| format!("{col} <> ALL(ARRAY[{}]::bigint[])", id_list(&ids)))
}

/// SQL for the "Current Re-Encodes" row: only the videos being re-encoded
/// (`false` when none, so the row comes back empty).
pub fn only_sql(col: &str) -> String {
    let ids = current();
    if ids.is_empty() { "false".into() } else { format!("{col} = ANY(ARRAY[{}]::bigint[])", id_list(&ids)) }
}

/// Drops re-encoding videos from a finished list (lists built without SQL
/// clauses: similar, random, continue watching).
pub fn hide_rows(rows: &mut Vec<Value>, key: &str) {
    if !BUSY.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        rows.retain(|r| !r.i(key).is_some_and(reencoding));
    }
}

pub fn reencoding(id: i64) -> bool {
    BUSY.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

/// For playback routes: a video being re-encoded can't be played meanwhile
/// (its renditions and file are replaced at the end).
pub fn refuse_play(id: i64) -> Result<(), crate::http::Reply> {
    if reencoding(id) {
        return Err(crate::http::Reply::err(nyxframe_player::REENCODING_STATUS, nyxframe_player::REENCODING_MSG).header("Cache-Control", "no-store"));
    }
    Ok(())
}

pub fn enabled() -> bool {
    std::env::var("GALLERY_SQUEEZE").map(|v| v != "0").unwrap_or(true)
}

fn env_f(k: &str, d: f64) -> f64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// SQL: the squeeze is finished with `media_squeeze` row `s` (it replaced
/// the file once, or x264 already had its go; failures retry after a while).
pub fn done_sql() -> String {
    format!("(s.state = 'squeezed' OR (s.encoder = '{ENCODER}' AND (s.state <> 'failed' OR s.at > now() - interval '{RETRY_FAILED_DAYS} days')))")
}

/// The x264 settings shared by the sample and the full encode: CRF, never
/// above the source's own video bitrate, a keyframe at every segment start.
pub fn x264_args(video_bps: i64) -> Vec<String> {
    let crf = env_f("GALLERY_SQUEEZE_CRF", CRF);
    let preset = std::env::var("GALLERY_SQUEEZE_PRESET").unwrap_or_else(|_| PRESET.into());
    let threads = std::env::var("GALLERY_SQUEEZE_THREADS").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(THREADS).max(1);
    let cap = video_bps.max(200_000);
    [
        "-c:v", "libx264", "-preset", &preset, "-crf", &format!("{crf}"), "-profile:v", "high", "-pix_fmt", "yuv420p",
        "-threads", &threads.to_string(), "-x264-params", "rc-lookahead=30",
        "-maxrate", &cap.to_string(), "-bufsize", &(cap * 2).to_string(),
        "-force_key_frames", &format!("expr:gte(t,n_forced*{})", video::HLS_SEGMENT_SECONDS),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// The sample's share of what the source spends on the same seconds
/// (the source at its average video bitrate).
pub fn sample_share(sample_bytes: u64, video_bps: i64, secs: f64) -> f64 {
    let source = video_bps.max(1) as f64 / 8.0 * secs;
    sample_bytes as f64 / source
}

/// How long a full encode may take before it counts as stuck: spare CPU
/// time only, so far longer than the encoder's own speed.
pub fn encode_limit(duration: f64) -> Duration {
    Duration::from_secs((duration * 8.0) as u64 + 3600)
}

/// Whether a finished copy may replace the original.
pub fn keep(before: u64, after: u64, ssim: f64, d_before: f64, d_after: f64) -> bool {
    after > 0 && (after as f64) <= before as f64 * KEEP_AT_MOST && ssim >= env_f("GALLERY_SQUEEZE_MIN_SSIM", MIN_SSIM) && (d_before - d_after).abs() <= 1.0
}

/// The average "All:" value of ffmpeg's ssim stats lines.
pub fn ssim_average(stats: &str) -> Option<f64> {
    let v: Vec<f64> = stats.split_whitespace().filter_map(|w| w.strip_prefix("All:")).filter_map(|n| n.parse().ok()).collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

pub async fn ensure_table(app: &App) {
    let _ = app
        .db
        .exec(
            "CREATE TABLE IF NOT EXISTS media_squeeze (media_id bigint PRIMARY KEY REFERENCES media_items(id) ON DELETE CASCADE, \
             state text NOT NULL, before_bytes bigint, after_bytes bigint, ssim double precision, note text, at timestamptz NOT NULL DEFAULT now())",
            &[],
        )
        .await;
    // Rows from before x264 have none: those videos get another go.
    let _ = app.db.exec("ALTER TABLE media_squeeze ADD COLUMN IF NOT EXISTS encoder text", &[]).await;
}

async fn record(app: &App, id: i64, state: &str, before: i64, after: i64, ssim: f64, note: &str) {
    let _ = app
        .db
        .exec(
            "INSERT INTO media_squeeze (media_id, state, before_bytes, after_bytes, ssim, note, encoder) VALUES ($1,$2,$3,$4,$5,$6,$7) \
             ON CONFLICT (media_id) DO UPDATE SET state=EXCLUDED.state, before_bytes=EXCLUDED.before_bytes, after_bytes=EXCLUDED.after_bytes, ssim=EXCLUDED.ssim, note=EXCLUDED.note, encoder=EXCLUDED.encoder, at=now()",
            &[id.into(), state.into(), before.into(), after.into(), ssim.into(), crate::util::cut(note, 300).into(), ENCODER.into()],
        )
        .await;
}

/// A viewer asked for it in the last QUIET_SECS (`.last_watched`, written
/// for viewers' requests only; the warmer's own encodes don't count).
fn recently_watched(id: i64) -> bool {
    let now = crate::util::now();
    let prefix = format!("{id}_");
    crate::storage::dirs("_hls_cache").iter().any(|d| {
        std::fs::read_dir(d).into_iter().flatten().flatten().any(|e| {
            if !e.file_name().to_string_lossy().starts_with(&prefix) {
                return false;
            }
            let p = e.path();
            std::fs::read_to_string(p.join(".last_watched")).ok().and_then(|t| t.trim().get(..10).and_then(|s| s.parse::<i64>().ok())).is_some_and(|t| now - t < QUIET_SECS)
        })
    })
}

async fn probe_video_bps(path: &str) -> Option<i64> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-select_streams", "v:0", "-show_entries", "stream=bit_rate,codec_name", "-of", "csv=p=0"]).arg(path);
    let out = run_out(c).await?;
    let mut parts = out.trim().split(',');
    if parts.next()? != "h264" {
        return Some(-1);
    }
    parts.next().and_then(|b| b.trim().parse().ok())
}

/// ffmpeg on spare CPU time only (SCHED_IDLE, idle I/O), first to go when
/// memory runs out.
fn idle_ffmpeg() -> Command {
    let mut c = crate::ytdlp::light(&ffmpeg_bin(), crate::ytdlp::Load::Background);
    // SAFETY: only open/write/close between fork and exec.
    unsafe {
        c.pre_exec(|| {
            let fd = libc::open(c"/proc/self/oom_score_adj".as_ptr(), libc::O_WRONLY);
            if fd >= 0 {
                libc::write(fd, b"1000".as_ptr().cast(), 4);
                libc::close(fd);
            }
            Ok(())
        });
    }
    c.args(["-y", "-hide_banner", "-loglevel", "error"]);
    c
}

async fn run_limited(mut c: Command, limit: Duration) -> Result<(), String> {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    match c.spawn() {
        Ok(child) => match tokio::time::timeout(limit, child.wait_with_output()).await {
            Ok(Ok(o)) if o.status.success() => Ok(()),
            Ok(Ok(o)) => Err(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ffmpeg failed").to_string()),
            Ok(Err(e)) => Err(format!("ffmpeg: {e}")),
            Err(_) => Err("the encode took too long".into()),
        },
        Err(e) => Err(format!("ffmpeg: {e}")),
    }
}

/// The sample's share of the source's bytes (three SAMPLE_SECS windows,
/// video only). None when a window failed.
async fn sample(src: &str, tmp: &str, duration: f64, vbps: i64) -> Option<f64> {
    let mut bytes = 0u64;
    for at in WINDOWS {
        let start = (duration * at).max(0.0);
        let mut c = idle_ffmpeg();
        c.arg("-ss").arg(format!("{start:.3}")).arg("-t").arg(format!("{SAMPLE_SECS}")).arg("-i").arg(src);
        c.args(["-map", "0:v:0", "-an", "-fps_mode", "passthrough"]).args(x264_args(vbps)).args(["-f", "mp4"]).arg(tmp);
        let ok = run_limited(c, Duration::from_secs((SAMPLE_SECS * 20.0) as u64 + 600)).await.is_ok();
        bytes += if ok { crate::media_files::file_size(tmp) } else { 0 };
        let _ = tokio::fs::remove_file(tmp).await;
        if !ok {
            return None;
        }
    }
    Some(sample_share(bytes, vbps, SAMPLE_SECS * WINDOWS.len() as f64))
}

/// The `select` expression for the SSIM windows (by time: the two files
/// number their frames differently, their timestamps match).
pub fn window_select(duration: f64) -> String {
    WINDOWS.iter().map(|at| {
        let t = (duration * at).max(0.0);
        format!("between(t\\,{t:.3}\\,{:.3})", t + WINDOW_SECS)
    }).collect::<Vec<_>>().join("+")
}

/// SSIM of `copy` against `src` over the WINDOWS: both decoded on the GPU,
/// only the window frames downloaded and compared (idle CPU priority).
/// None when the frames didn't pair up (then nothing is replaced).
async fn ssim(app: &App, src: &str, copy: &str, duration: f64, fps: f64) -> Option<f64> {
    let sel = window_select(duration);
    let mut c = Command::new("nice");
    c.args(["-n", "19", "ionice", "-c3"]).arg(ffmpeg_bin()).args(["-v", "error", "-threads", "2"]);
    for f in [copy, src] {
        c.args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi", "-vaapi_device"]).arg(&app.settings.vaapi_device).arg("-i").arg(f);
    }
    c.arg("-lavfi").arg(format!("[0:v]select={sel},hwdownload,format=nv12[a];[1:v]select={sel},hwdownload,format=nv12[b];[a][b]ssim=stats_file=-"));
    c.args(["-an", "-f", "null", "-"]);
    let mut c = crate::gpu::route(c);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs((duration / 2.0) as u64 + 600), c.output()).await.ok()?.ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let frames = text.lines().filter(|l| l.contains("All:")).count() as f64;
    let expected = WINDOWS.len() as f64 * WINDOW_SECS * fps.max(1.0);
    (frames >= expected * 0.8).then(|| ssim_average(&text)).flatten()
}

enum Outcome {
    Squeezed { before: i64, after: i64, ssim: f64 },
    Kept(String, i64, i64, f64),
    Lean(i64, String),
    Later,
    Failed(String),
}

async fn squeeze_one(app: &AppRef, item: &Value) -> Outcome {
    let id = item.i("id").unwrap_or(0);
    if recently_watched(id) {
        return Outcome::Later;
    }
    // The stored original itself (never a cached copy of it).
    let Some(src) = crate::media_files::legacy_upload_path(&app.settings.uploads_dir, &item.s("storage_path").unwrap_or_default()) else {
        return Outcome::Failed("original not found".into());
    };
    let before = crate::media_files::file_size(&src) as i64;
    let ((duration, _), fps, vbps) = tokio::join!(video::probe_duration_bitrate(&src), video::probe_fps(&src), probe_video_bps(&src));
    let Some(duration) = duration.filter(|d| *d > 1.0) else {
        return Outcome::Failed("could not probe".into());
    };
    let vbps = match vbps {
        Some(-1) => return Outcome::Lean(before, "not H.264".into()),
        Some(b) if b > 0 => b,
        // No per-stream rate: the file's, less ~130 kbit/s of audio.
        _ => (before as f64 * 8.0 / duration) as i64 - 130_000,
    };
    if vbps <= 0 {
        return Outcome::Failed("could not probe".into());
    }
    let tmp = format!("{src}.tmp.squeeze");
    if duration >= SAMPLE_FROM_SECS {
        match sample(&src, &format!("{tmp}.sample"), duration, vbps).await {
            Some(share) if share <= KEEP_AT_MOST => {}
            Some(share) => return Outcome::Lean(before, format!("sample came out at {:.0}%", share * 100.0)),
            None => return Outcome::Failed("the sample encode failed".into()),
        }
    }
    // Nobody can start playing it from here until the swap is done (or the
    // copy is dropped): the swap replaces the file and drops its renditions.
    let _busy = Busy::start(Some(app), id);
    // passthrough: the source's own frames and timestamps (the default
    // constant-rate mode added a frame where the video starts a frame after
    // the sound, nudging the picture off the audio).
    let mut c = idle_ffmpeg();
    c.arg("-i").arg(&src);
    c.args(["-map", "0:v:0", "-map", "0:a:0?", "-map_metadata", "0", "-fps_mode", "passthrough"]).args(x264_args(vbps));
    c.args(["-c:a", "copy", "-movflags", "+faststart", "-f", "mp4"]).arg(&tmp);
    if let Err(why) = run_limited(c, encode_limit(duration)).await {
        return discard(&tmp, why).await;
    }
    let after = crate::media_files::file_size(&tmp) as i64;
    let (d_after, _) = video::probe_duration_bitrate(&tmp).await;
    let score = ssim(app, &src, &tmp, duration, fps.unwrap_or(30.0)).await.unwrap_or(0.0);
    if !keep(before as u64, after as u64, score, duration, d_after.unwrap_or(0.0)) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Outcome::Kept(format!("{:.0}% of the size, SSIM {score:.4}", after as f64 * 100.0 / before.max(1) as f64), before, after, score);
    }
    match swap(app, item, &src, &tmp, after).await {
        Ok(()) => Outcome::Squeezed { before, after, ssim: score },
        Err(e) => discard(&tmp, e).await,
    }
}

async fn discard(tmp: &str, why: String) -> Outcome {
    let _ = tokio::fs::remove_file(tmp).await;
    Outcome::Failed(why)
}

/// Put the copy in place of the original: new sha path, caches of the old
/// bytes dropped, extras (captions, sprites, scenes) carried over.
async fn swap(app: &App, item: &Value, src: &str, tmp: &str, size: i64) -> Result<(), String> {
    let id = item.i("id").unwrap_or(0);
    let sha = crate::media_files::sha256_file(tmp).await.ok_or("could not hash the copy")?;
    let stored = crate::media_files::save_to_disk(&app.settings.uploads_dir, &sha, ".mp4", Some(tmp), None).await?;
    let old_path = item.s("storage_path").unwrap_or_default();
    let old_seed = video::digest_seed(id, item);
    let n = app
        .db
        .exec(
            "UPDATE media_items SET storage_path=$1, file_size=$2, content_sha256=$3, media_file_id=NULL WHERE id=$4 AND storage_path=$5",
            &[stored.storage_path.as_str().into(), size.into(), sha.as_str().into(), id.into(), old_path.as_str().into()],
        )
        .await?;
    if n == 0 {
        return Err("the post changed meanwhile".into());
    }
    let mut fresh = item.clone();
    fresh["content_sha256"] = json!(sha);
    let new_seed = video::digest_seed(id, &fresh);
    let (old_x, new_x) = (video::extras_dir(app, id, &old_seed), video::extras_dir(app, id, &new_seed));
    let still_used = app.db.opt("SELECT 1 AS x FROM media_items WHERE storage_path=$1 LIMIT 1", &[old_path.as_str().into()]).await.is_some();
    let src = src.to_string();
    let sh = video::shard(id);
    crate::util::blocking(move || {
        if !still_used && !src.contains("..") {
            let _ = std::fs::remove_file(&src);
        }
        if std::fs::rename(&old_x, &new_x).is_ok() {
            // Tied to the old bytes: keyframes, rates, the sync check.
            for f in ["keyframes.cuts", "keyframes.plan", "source-info.json", "sync.idr"] {
                let _ = std::fs::remove_file(format!("{new_x}/{f}"));
            }
        }
        let prefix = format!("{id}_");
        let mut dirs = crate::storage::dirs("_hls_cache");
        dirs.extend(crate::storage::dirs("_video_cache"));
        dirs.extend(crate::storage::dirs(&format!("_original_cache/{sh}")));
        for d in dirs {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let p = e.path();
                    let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                }
            }
        }
    });
    app.db.clear_cached();
    Ok(())
}

/// Job: squeeze imported videos not done yet, one at a time: new imports
/// first (the warmer waits for them), then the biggest.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if !enabled() || !video::vaapi_available(&app) || crate::jobs::io_stalled() {
        return None;
    }
    ensure_table(&app).await;
    let started = Instant::now();
    let (mut done, mut kept, mut lean, mut failed, mut saved) = (0, 0, 0, 0, 0i64);
    let mut skip: Vec<i64> = Vec::new();
    // No waiting for the transcode slots: x264 only gets CPU time nobody else
    // wants (SCHED_IDLE), so viewers' and the warmer's GPU encodes keep theirs.
    while started.elapsed() < PASS_BUDGET {
        let rows = app
            .db
            .all(
                &format!(
                    "SELECT m.* FROM media_items m WHERE m.media_kind='video' AND m.deleted_at IS NULL AND m.youtube_video_id IS NOT NULL AND m.file_size > $1 \
                     AND m.storage_path LIKE 'media/%' {} AND NOT EXISTS (SELECT 1 FROM media_squeeze s WHERE s.media_id=m.id AND {}) \
                     AND NOT EXISTS (SELECT 1 FROM media_views v WHERE v.media_id=m.id AND v.created_at > now() - interval '3 hours') \
                     ORDER BY EXISTS (SELECT 1 FROM media_squeeze s WHERE s.media_id=m.id), m.file_size DESC LIMIT 20",
                    if crate::upgrades::ready() { "AND NOT m.squeeze_opt_out" } else { "" },
                    done_sql()
                ),
                &[SMALLEST_BYTES.into()],
            )
            .await;
        let Some(item) = rows.into_iter().find(|r| !skip.contains(&r.i("id").unwrap_or(0))) else { break };
        let id = item.i("id").unwrap_or(0);
        match squeeze_one(&app, &item).await {
            Outcome::Squeezed { before, after, ssim } => {
                record(&app, id, "squeezed", before, after, ssim, "").await;
                println!("[nyxframe] squeeze: video {id} {:.0} MB -> {:.0} MB (SSIM {ssim:.4})", before as f64 / 1e6, after as f64 / 1e6);
                done += 1;
                saved += before - after;
            }
            Outcome::Kept(why, before, after, ssim) => {
                println!("[nyxframe] squeeze: video {id} kept as is: {why}");
                record(&app, id, "kept", before, after, ssim, &why).await;
                kept += 1;
            }
            Outcome::Lean(before, why) => {
                record(&app, id, "lean", before, before, 1.0, &why).await;
                lean += 1;
            }
            Outcome::Failed(why) => {
                println!("[nyxframe] squeeze: video {id} failed: {why}");
                record(&app, id, "failed", item.i("file_size").unwrap_or(0), 0, 0.0, &why).await;
                failed += 1;
            }
            Outcome::Later => skip.push(id),
        }
    }
    (done + kept + lean + failed > 0).then(|| json!({ "squeezed": done, "kept": kept, "lean": lean, "failed": failed, "saved_mb": saved / 1_000_000 }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x264_never_spends_more_than_the_source() {
        let a = x264_args(3_500_000);
        let at = |k: &str| a[a.iter().position(|x| x == k).unwrap() + 1].clone();
        assert_eq!(at("-c:v"), "libx264");
        assert_eq!(at("-maxrate"), "3500000");
        assert_eq!(at("-bufsize"), "7000000");
        assert_eq!(at("-pix_fmt"), "yuv420p");
        assert_eq!(at("-force_key_frames"), format!("expr:gte(t,n_forced*{})", video::HLS_SEGMENT_SECONDS));
        // A source with no usable rate still gets a sane cap.
        let b = x264_args(0);
        assert_eq!(b[b.iter().position(|x| x == "-maxrate").unwrap() + 1], "200000");
    }

    #[test]
    fn sample_share_compares_like_for_like() {
        // 60 s at 4 Mbit/s = 30 MB; a 21 MB sample is 70%.
        assert!((sample_share(21_000_000, 4_000_000, 60.0) - 0.7).abs() < 1e-9);
        assert!(sample_share(29_000_000, 4_000_000, 60.0) > KEEP_AT_MOST);
    }

    #[test]
    fn slow_encodes_get_room_but_stuck_ones_end() {
        assert_eq!(encode_limit(600.0), Duration::from_secs(4800 + 3600));
        assert!(encode_limit(3.0 * 3600.0) > Duration::from_secs(24 * 3600));
    }

    #[test]
    fn a_video_is_locked_only_while_its_encode_runs() {
        assert!(refuse_play(-42).is_ok());
        {
            let _b = Busy::start(None, -42);
            assert!(reencoding(-42));
            let r = refuse_play(-42).unwrap_err();
            assert_eq!(r.status, 423);
            // It leaves every list for the Current Re-Encodes row.
            assert!(current().contains(&-42));
            assert!(hide_sql("m.id").unwrap().contains("-42"));
            assert!(only_sql("m.id").contains("-42"));
            let mut rows = vec![json!({"id": -42}), json!({"id": 7})];
            hide_rows(&mut rows, "id");
            assert_eq!(rows, vec![json!({"id": 7})]);
        }
        assert!(!reencoding(-42));
        assert!(refuse_play(-42).is_ok());
        assert!(!current().contains(&-42));
    }

    #[test]
    fn gpu_squeezed_videos_are_not_encoded_twice() {
        let s = done_sql();
        assert!(s.contains("s.state = 'squeezed'"));
        assert!(s.contains(&format!("s.encoder = '{ENCODER}'")));
        assert!(s.contains(&format!("interval '{RETRY_FAILED_DAYS} days'")));
    }

    #[test]
    fn only_clearly_smaller_and_same_looking_copies_are_kept() {
        assert!(keep(100, 70, 0.985, 600.0, 600.1));
        assert!(!keep(100, 90, 0.99, 600.0, 600.0), "not 15% smaller");
        assert!(!keep(100, 60, 0.96, 600.0, 600.0), "looks different");
        assert!(!keep(100, 60, 0.99, 600.0, 590.0), "shorter");
        assert!(!keep(100, 0, 0.99, 600.0, 600.0));
    }

    #[test]
    fn ssim_stats_are_averaged() {
        let s = "n:1 Y:0.98 U:0.99 V:0.99 All:0.984 (17.9)\nn:2 Y:0.97 U:0.99 V:0.99 All:0.976 (16.2)\n";
        assert!((ssim_average(s).unwrap() - 0.98).abs() < 1e-9);
        assert_eq!(ssim_average("nothing"), None);
    }

    #[test]
    fn windows_select_by_time() {
        assert_eq!(window_select(100.0), "between(t\\,20.000\\,26.000)+between(t\\,50.000\\,56.000)+between(t\\,80.000\\,86.000)");
    }
}
