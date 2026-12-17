//! Squeeze: imported YouTube videos stored in about two thirds of the space.
//!
//! YouTube only hands this server its HLS H.264 streams (the signed-in
//! clients; DASH is behind SABR since 2026-12), at generous rates: 1080p30
//! ~3.5-4.8 Mbit/s, 1080p60 ~6-7. Each imported original is re-encoded once
//! on the GPU (h264_vaapi, so every player and app keeps playing it as
//! before) at ~65% of its video bitrate, audio copied, a keyframe every
//! segment. The copy replaces the original only when it is clearly smaller
//! AND looks the same: SSIM against the original over three windows.
//! Measured 2026-12-08 on this Radeon, 90 s of a 1080p30 import: 70% of the
//! bits = SSIM 0.985, 60% = 0.983.
//!
//! Why not HEVC (~20% smaller again at the same SSIM): Mesa's HEVC encoder
//! with FFmpeg 6.1 writes 1080p keyframes as 1088 lines with no crop while
//! the container says 1080, and FFmpeg 9.1 + Mesa 25 wrote a corrupt stream.
//! Revisit when the image moves past both.
//!
//! Direct uploads are never touched (downloads stay byte-exact). One video
//! at a time, only when no viewer's encode is running, never a video someone
//! watched in the last few hours. `GALLERY_SQUEEZE=0` turns it off.

use crate::app::{App, AppRef};
use crate::db::J;
use crate::media_files::{ffmpeg_bin, ffprobe_bin, run_out};
use crate::video;
use serde_json::{Value, json};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::Command;

/// Share of the source's video bitrate the copy aims for.
const RATIO: f64 = 0.65;
/// The copy must be at most this share of the original's size to be kept.
const KEEP_AT_MOST: f64 = 0.85;
/// Lowest SSIM (average of the windows) a kept copy may have.
const MIN_SSIM: f64 = 0.975;
/// Never aim below this share of the matching rung's bitrate (with the fps
/// factor): lean sources are left alone.
const FLOOR_SHARE: f64 = 0.4;
/// Seconds of each SSIM window, and where the windows sit.
const WINDOW_SECS: f64 = 6.0;
const WINDOWS: [f64; 3] = [0.2, 0.5, 0.8];
/// A video watched this recently is skipped for now (its renditions are live).
const QUIET_SECS: i64 = 3 * 3600;
/// Work per pass.
const PASS_BUDGET: Duration = Duration::from_secs(25 * 60);
const SMALLEST_BYTES: i64 = 20 * 1024 * 1024;

pub fn enabled() -> bool {
    std::env::var("GALLERY_SQUEEZE").map(|v| v != "0").unwrap_or(true)
}

fn env_f(k: &str, d: f64) -> f64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

/// The video bitrate to aim for, or None when the source is lean already.
pub fn target_bps(video_bps: i64, lines: i64, fps: Option<f64>) -> Option<i64> {
    if video_bps <= 0 {
        return None;
    }
    let label = match lines {
        l if l > 1080 => "1440p",
        l if l > 720 => "1080p",
        l if l > 480 => "720p",
        l if l > 360 => "480p",
        _ => "360p",
    };
    let p = video::profile(label)?;
    // Its own floor table (the streaming ladder's rates were raised for the
    // GPU encoder; originals are shrunk on the CPU, SSIM-checked, as before).
    let base = match label {
        "1440p" => 9_000_000.0,
        "1080p" => 5_000_000.0,
        "720p" => 2_700_000.0,
        "480p" => 1_100_000.0,
        _ => 650_000.0,
    };
    let floor = base * video::fps_factor(fps, p.lines) * FLOOR_SHARE;
    let want = (video_bps as f64 * env_f("GALLERY_SQUEEZE_RATIO", RATIO)).max(floor);
    // Not worth a re-encode: less than 15% to gain.
    (want <= video_bps as f64 * KEEP_AT_MOST).then_some(want as i64)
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
}

async fn record(app: &App, id: i64, state: &str, before: i64, after: i64, ssim: f64, note: &str) {
    let _ = app
        .db
        .exec(
            "INSERT INTO media_squeeze (media_id, state, before_bytes, after_bytes, ssim, note) VALUES ($1,$2,$3,$4,$5,$6) \
             ON CONFLICT (media_id) DO UPDATE SET state=EXCLUDED.state, before_bytes=EXCLUDED.before_bytes, after_bytes=EXCLUDED.after_bytes, ssim=EXCLUDED.ssim, note=EXCLUDED.note, at=now()",
            &[id.into(), state.into(), before.into(), after.into(), ssim.into(), crate::util::cut(note, 300).into()],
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
    Lean(i64),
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
    let ((duration, _), fps, dims, vbps) = tokio::join!(video::probe_duration_bitrate(&src), video::probe_fps(&src), video::probe_dims(&src), probe_video_bps(&src));
    let (Some(duration), Some((w, h))) = (duration.filter(|d| *d > 1.0), dims) else {
        return Outcome::Failed("could not probe".into());
    };
    let vbps = match vbps {
        Some(-1) => return Outcome::Lean(before),
        Some(b) if b > 0 => b,
        // No per-stream rate: the file's, less ~130 kbit/s of audio.
        _ => (before as f64 * 8.0 / duration) as i64 - 130_000,
    };
    let Some(target) = target_bps(vbps, w.min(h), fps) else {
        return Outcome::Lean(before);
    };
    let Some(slot) = video::acquire_transcode_slot(app) else {
        return Outcome::Later;
    };
    let tmp = format!("{src}.tmp.squeeze");
    let peak = vbps.max(target * 3 / 2);
    let mut c = Command::new("nice");
    c.args(["-n", "19", "ionice", "-c2", "-n7"]).arg(ffmpeg_bin()).args(["-y", "-hide_banner", "-loglevel", "error", "-threads"]).arg(video::ffmpeg_threads(true));
    c.args(["-hwaccel", "vaapi", "-hwaccel_output_format", "vaapi", "-vaapi_device"]).arg(&app.settings.vaapi_device).arg("-i").arg(&src);
    // passthrough: the source's own frames and timestamps (the default
    // constant-rate mode added a frame where the video starts a frame after
    // the sound, nudging the picture off the audio).
    c.args(["-map", "0:v:0", "-map", "0:a:0?", "-map_metadata", "0", "-fps_mode", "passthrough", "-c:v", "h264_vaapi", "-bf", "0", "-rc_mode", "VBR", "-profile:v", "high"]);
    c.arg("-b:v").arg(target.to_string()).arg("-maxrate").arg(peak.to_string()).arg("-bufsize").arg((peak * 2).to_string());
    c.arg("-force_key_frames").arg(format!("expr:gte(t,n_forced*{})", video::HLS_SEGMENT_SECONDS));
    c.args(["-c:a", "copy", "-movflags", "+faststart", "-f", "mp4"]).arg(&tmp);
    let mut c = crate::gpu::route(c);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
    // The GPU runs ~3-4x playback speed at 1080p; a stuck encoder is killed.
    let limit = Duration::from_secs((duration * 1.5) as u64 + 300);
    let res = match c.spawn() {
        Ok(child) => tokio::time::timeout(limit, child.wait_with_output()).await,
        Err(e) => Ok(Err(e)),
    };
    let _ = tokio::fs::remove_file(&slot).await;
    match res {
        Ok(Ok(o)) if o.status.success() => {}
        Ok(Ok(o)) => return discard(&tmp, String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("ffmpeg failed").to_string()).await,
        Ok(Err(e)) => return discard(&tmp, format!("ffmpeg: {e}")).await,
        Err(_) => return discard(&tmp, "the encode took too long".into()).await,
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

/// Job: squeeze the biggest imported videos not done yet, one at a time.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if !enabled() || !video::vaapi_available(&app) || crate::jobs::io_stalled() {
        return None;
    }
    ensure_table(&app).await;
    let started = Instant::now();
    let (mut done, mut kept, mut lean, mut failed, mut saved) = (0, 0, 0, 0, 0i64);
    let mut skip: Vec<i64> = Vec::new();
    while started.elapsed() < PASS_BUDGET {
        // Viewers first: their encodes take the GPU.
        if video::active_slots(&app) > 0 {
            break;
        }
        let rows = app
            .db
            .all(
                &format!(
                    "SELECT m.* FROM media_items m WHERE m.media_kind='video' AND m.deleted_at IS NULL AND m.youtube_video_id IS NOT NULL AND m.file_size > $1 \
                     AND m.storage_path LIKE 'media/%' {} AND NOT EXISTS (SELECT 1 FROM media_squeeze s WHERE s.media_id=m.id) \
                     AND NOT EXISTS (SELECT 1 FROM media_views v WHERE v.media_id=m.id AND v.created_at > now() - interval '3 hours') ORDER BY m.file_size DESC LIMIT 20",
                    if crate::upgrades::ready() { "AND NOT m.squeeze_opt_out" } else { "" }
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
                record(&app, id, "kept", before, after, ssim, &why).await;
                kept += 1;
            }
            Outcome::Lean(before) => {
                record(&app, id, "lean", before, before, 1.0, "already lean").await;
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
    fn targets_follow_the_source_and_skip_lean_ones() {
        // 1080p30 import at 3.55 Mbit/s video: 65%.
        assert_eq!(target_bps(3_550_000, 1080, Some(30.0)), Some(2_307_500));
        // 1080p60 at 6.5: 65% (above the 60 fps floor).
        assert_eq!(target_bps(6_500_000, 1080, Some(60.0)), Some(4_225_000));
        // A 1080p30 file at 2.2 Mbit/s: the floor (2.0) is over 85%? no: 2.0/2.2 = 91% -> lean.
        assert_eq!(target_bps(2_200_000, 1080, Some(30.0)), None);
        // 720p30 at 1.0 Mbit/s: lean.
        assert_eq!(target_bps(1_000_000, 720, Some(30.0)), None);
        assert_eq!(target_bps(0, 1080, None), None);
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
