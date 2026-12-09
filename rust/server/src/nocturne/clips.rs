//! Clip downloads: `GET /api/media/:id/clip.mp4?start=1:05&end=1:20` cuts
//! exactly that part out of the stored video (H.264/AAC MP4, long edge at
//! most 1920 px), cached for a few hours. Clip *links* need nothing here: the watch page reads `t` and
//! `end` and the player loops that part.

use crate::app::App;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::fetch_by_id;
use crate::media_files::{exists, ffmpeg_bin, run_ok};
use crate::util::tobool;
use nyxframe_player::clip;
use serde_json::Value;
use std::process::Stdio;
use std::sync::LazyLock;
use tokio::process::Command;
use tokio::sync::Semaphore;

/// At most this many clips being cut at once (each a short re-encode).
static CUTTING: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(2));
/// Cut clips are kept this long for repeat downloads.
const KEEP_SECS: u64 = 6 * 3600;

fn clip_dir(app: &App, id: i64, item: &Value) -> String {
    format!("{}/clips", crate::video::extras_dir(app, id, &crate::video::digest_seed(id, item)))
}

/// The same rules as a download: private (owner or access link),
/// downloads switched on (or the owner), 18+ needs a verified age.
async fn allowed(req: &Req, item: &Value, viewer: Option<i64>) -> R<()> {
    let id = item.i("id").unwrap_or(0);
    let owner = viewer.is_some() && item.i("user_id") == viewer;
    let token = req.q("access").is_some_and(|a| a == crate::auth::media_access_token(req.app.secret(), id));
    if item.s("visibility").as_deref() == Some("private") && !owner && !token {
        return Err(Reply::err(403, "This post is private."));
    }
    if !tobool(item.get("downloads_enabled")) && !owner {
        return Err(Reply::err(403, "Downloads are disabled for this post."));
    }
    if tobool(item.get("is_adult")) && !token && !req.app.viewer_adult_allowed(viewer).await {
        return Err(Reply::err(403, "Age verification required for this 18+ post."));
    }
    if item["publish_at"].as_str().is_some() && !owner {
        crate::media::ensure_visible(req, Some(item), viewer).await?;
    }
    Ok(())
}

pub async fn download(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let viewer = req.viewer().await;
    let item = fetch_by_id(&req, id, viewer).await.filter(|i| i["deleted_at"].is_null()).ok_or_else(|| Reply::err(404, "Media not found."))?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Only videos can be clipped."));
    }
    allowed(&req, &item, viewer).await?;
    let start = req.q("start").or_else(|| req.q("t"));
    let end = req.q("end");
    let r = clip::range(start.as_deref(), end.as_deref(), None)
        .ok_or_else(|| Reply::err(400, format!("Give a start and an end (at most {} seconds apart), like ?start=1:05&end=1:20.", clip::MAX_CLIP_SECONDS)))?;
    req.app.rate_check(&format!("clip:{}", req.client_ip), 60, 3600).await?;
    let app = req.app.clone();
    let src = crate::serve::source_or_blob(&app, &item).await.ok_or_else(|| Reply::err(404, "The video file is missing."))?;
    let (s_ms, e_ms) = ((r.start * 1000.0).round() as i64, (r.end * 1000.0).round() as i64);
    let dir = clip_dir(&app, id, &item);
    let out = format!("{dir}/{s_ms}-{e_ms}.mp4");
    if !exists(&out) {
        let _permit = CUTTING.acquire().await.map_err(|_| Reply::err(503, "Busy, try again."))?;
        if !exists(&out) {
            let _ = tokio::fs::create_dir_all(&dir).await;
            let tmp = format!("{out}.part{}", rand::random_range(100000..999999));
            // The GPU encoder (VAAPI, one of the shared transcode slots) when
            // one is free; the CPU (libx264) otherwise or if the GPU run fails.
            let slot = if crate::video::vaapi_available(&app) { crate::video::acquire_transcode_slot(&app) } else { None };
            let mut ok = false;
            if let Some(slot) = &slot {
                ok = cut(&app, &src, &tmp, r.start, r.len(), true).await;
                let _ = tokio::fs::remove_file(slot).await;
                if !ok {
                    let _ = tokio::fs::remove_file(&tmp).await;
                }
            }
            if !ok {
                ok = cut(&app, &src, &tmp, r.start, r.len(), false).await;
            }
            if !ok || tokio::fs::metadata(&tmp).await.map(|m| m.len()).unwrap_or(0) < 1024 {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(Reply::err(500, "The clip could not be cut from this video."));
            }
            let _ = tokio::fs::rename(&tmp, &out).await;
        }
    }
    let name = clip::file_name(&item.s("title").unwrap_or_default(), &r);
    crate::serve::file_reply(&req, &out, "video/mp4", &[("Content-Disposition", format!("attachment; filename=\"{}\"", name.replace('"', ""))), ("Cache-Control", "private, max-age=3600".into())], true).await
}

/// Re-encodes `len` seconds from `start` into an MP4 (so it starts on the
/// exact frame: a stream copy can only start at a keyframe, seconds early).
/// GPU: software decode -> hwupload -> h264_vaapi at constant quality,
/// ~10x faster than the CPU path and off the CPU. CPU: libx264 veryfast,
/// ~0.25 s per second of 1080p, 4 threads at low priority.
async fn cut(app: &App, src: &str, out: &str, start: f64, len: f64, gpu: bool) -> bool {
    const SCALE: &str = "scale='if(gte(iw,ih),min(1920,iw),-2)':'if(gte(iw,ih),-2,min(1920,ih))'";
    let mut c = Command::new("nice");
    c.args(["-n", "10"]).arg(ffmpeg_bin()).args(["-nostdin", "-v", "error"]);
    if gpu {
        c.arg("-vaapi_device").arg(&app.settings.vaapi_device);
    }
    c.arg("-ss").arg(format!("{start:.3}")).arg("-i").arg(src);
    c.arg("-t").arg(format!("{len:.3}")).args(["-map", "0:v:0", "-map", "0:a:0?"]);
    if gpu {
        c.arg("-vf").arg(format!("{SCALE},format=nv12,hwupload"));
        c.args(["-c:v", "h264_vaapi", "-rc_mode", "CQP", "-qp", "21", "-profile:v", "high"]);
    } else {
        c.args(["-vf", SCALE, "-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-pix_fmt", "yuv420p", "-threads", "4"]);
    }
    c.args(["-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart", "-f", "mp4", "-y"]).arg(out);
    // GPU cuts run in the GPU worker's container (gpu.rs).
    if gpu {
        c = crate::gpu::route(c);
    }
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true);
    tokio::time::timeout(std::time::Duration::from_secs(240), run_ok(c)).await.unwrap_or(false)
}

/// Deletes clips older than [`KEEP_SECS`] (job, every 30 min).
pub async fn sweep(app: crate::app::AppRef) -> Option<Value> {
    let root = format!("{}/_extras_cache", app.settings.uploads_dir);
    let removed = tokio::task::spawn_blocking(move || {
        let mut n = 0;
        let Ok(rd) = std::fs::read_dir(&root) else { return 0 };
        for e in rd.flatten() {
            let Ok(clips) = std::fs::read_dir(e.path().join("clips")) else { continue };
            for f in clips.flatten() {
                let old = f.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > KEEP_SECS);
                if old && std::fs::remove_file(f.path()).is_ok() {
                    n += 1;
                }
            }
            let _ = std::fs::remove_dir(e.path().join("clips"));
        }
        n
    })
    .await
    .unwrap_or(0);
    (removed > 0).then(|| serde_json::json!({ "removed": removed }))
}
