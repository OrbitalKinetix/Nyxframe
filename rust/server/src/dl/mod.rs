//! Downloads, part 2 (2026-12-18, plan section 3).
//!
//! | Piece | What |
//! | --- | --- |
//! | [`options`] | every quality with its exact size (estimated until encoded), audio, extras |
//! | [`stitched`] | a quality's MP4 made from its stored CMAF segments as it's sent: no second copy on disk |
//! | [`audio`] | sound only, as M4A (the AAC copied, not re-encoded, when the source has it) |
//! | [`extras`] | captions, chapters and transcript in one small zip |
//! | [`zip`] / [`parts`] | collection and selection zips streamed and resumable (no temp zip) |
//! | [`who`] | the creator's rule: everyone, followers, or only inside the apps |
//! | [`queue`] | "save on my iPhone": the TV (or the website) queues a video; the phone fetches it |
//!
//! Kill switches: GALLERY_DISABLE_{STITCHED_DOWNLOADS,AUDIO_DOWNLOADS,STREAM_ZIPS,DOWNLOAD_RULES,OFFLINE_QUEUE}.

pub mod page;
pub mod parts;
pub mod zip;

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::util::tobool;
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

pub const SCHEMA: &str = "
ALTER TABLE media_items ADD COLUMN IF NOT EXISTS download_who TEXT NOT NULL DEFAULT 'everyone';
CREATE TABLE IF NOT EXISTS media_crc32 (
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  size BIGINT NOT NULL,
  crc BIGINT NOT NULL,
  PRIMARY KEY (media_id, size)
);
CREATE TABLE IF NOT EXISTS offline_queue (
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  media_id BIGINT NOT NULL REFERENCES media_items(id) ON DELETE CASCADE,
  quality TEXT NOT NULL DEFAULT 'auto',
  from_device TEXT,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (user_id, media_id)
);
";

static READY: AtomicBool = AtomicBool::new(false);

pub fn off(name: &str) -> bool {
    !READY.load(Ordering::Relaxed) || crate::upgrades::off(name)
}

pub async fn start(app: &crate::app::AppRef) {
    match app.db.batch(SCHEMA).await {
        Ok(()) => {
            READY.store(true, Ordering::Relaxed);
            println!("[nyxframe] downloads schema: ok");
        }
        Err(e) => println!("[nyxframe] WARNING: downloads schema failed (apply scripts/pg_add_downloads.sql): {e}"),
    }
}

pub const WHO: [&str; 3] = ["everyone", "followers", "app"];

/// Whether the request comes from the Nyxframe apps (the core sends this on every call).
pub fn from_app(req: &Req) -> bool {
    matches!(req.header("x-nyx-client"), Some("ios" | "tvos"))
}

// ---- who may download ---------------------------------------------------------------------------

/// The creator's download rule for a non-owner. Owners and posts with
/// downloads off are handled by the caller.
pub async fn who_ok(req: &Req, item: &Value, viewer: Option<i64>) -> R<()> {
    if off("download_rules") {
        return Ok(());
    }
    let id = item.i("id").unwrap_or(0);
    let who = req.app.db.opt("SELECT download_who FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("download_who")).unwrap_or_else(|| "everyone".into());
    check_who(req, &who, item.i("user_id").unwrap_or(0), viewer).await
}

async fn check_who(req: &Req, who: &str, owner: i64, viewer: Option<i64>) -> R<()> {
    match who {
        "followers" => {
            let Some(v) = viewer else { return Err(Reply::err(403, "Only followers can download this post. Sign in and follow the creator.")) };
            let follows = req.app.db.opt("SELECT 1 AS x FROM user_follows WHERE follower_id=$1 AND followed_id=$2", &[v.into(), owner.into()]).await.is_some();
            if follows { Ok(()) } else { Err(Reply::err(403, "Only followers can download this post.")) }
        }
        "app" if !from_app(req) => Err(Reply::err(403, "The creator lets people save this post only in the Nyxframe app, to watch offline there.")),
        _ => Ok(()),
    }
}

/// PUT /api/media/{media_id}/download-who {who}: the owner's rule.
pub async fn set_who(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let who = req.js("who").unwrap_or_default();
    if !WHO.contains(&who.as_str()) {
        return Err(Reply::err(400, "Pick everyone, followers or app."));
    }
    let n = req.app.db.exec("UPDATE media_items SET download_who=$1 WHERE id=$2 AND user_id=$3", &[who.clone().into(), id.into(), uid(&user).into()]).await.unwrap_or(0);
    if n == 0 {
        return Err(Reply::err(404, "Media not found."));
    }
    Ok(Reply::ok(json!({ "ok": true, "who": who })))
}

/// The full check for one post's download (private, downloads off, 18+, blocks, the rule).
async fn allowed(req: &Req, id: i64) -> R<(Value, Option<i64>)> {
    let viewer = req.viewer().await;
    let item = crate::guard::post(req, id, viewer).await?;
    if !item["deleted_at"].is_null() {
        return Err(Reply::err(404, "Media not found."));
    }
    let owner = viewer.is_some() && item.i("user_id") == viewer;
    if !owner {
        if !tobool(item.get("downloads_enabled")) {
            return Err(Reply::err(403, "Downloads are disabled for this post."));
        }
        who_ok(req, &item, viewer).await?;
    }
    Ok((item, viewer))
}

fn stem(item: &Value) -> String {
    let name = item.s("title").filter(|t| !t.trim().is_empty()).or_else(|| item.s("original_filename").map(|n| n.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or(n))).unwrap_or_else(|| "download".into());
    let s: String = name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { ' ' }).collect();
    let s = crate::util::cut(&s.split_whitespace().collect::<Vec<_>>().join(" "), 80);
    if s.is_empty() { "download".into() } else { s }
}

// ---- options with sizes -------------------------------------------------------------------------

/// A finished rung's files in order (init first for CMAF) and their sizes.
pub fn rung_files(dir: &str) -> Option<Vec<(String, u64)>> {
    if !crate::video::variant_ready(dir) {
        return None;
    }
    let text = crate::video::ready_playlist(dir)?;
    let mut out = Vec::new();
    let init = format!("{dir}/init.mp4");
    let cmaf = text.lines().any(|l| l.starts_with("seg_") && l.ends_with(".m4s"));
    if !cmaf {
        return None;
    }
    out.push((init.clone(), std::fs::metadata(&init).ok()?.len()));
    for l in text.lines().filter(|l| l.starts_with("seg_") && l.ends_with(".m4s")) {
        let p = format!("{dir}/{l}");
        out.push((p.clone(), std::fs::metadata(&p).ok()?.len()));
    }
    Some(out)
}

/// GET /api/media/{media_id}/download/options
pub async fn options(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let (v, _) = options_of(&req, id).await?;
    Ok(Reply::ok(v).header("Cache-Control", "private, max-age=60"))
}

/// The choices for one post (and the post).
pub(crate) async fn options_of(req: &Req, id: i64) -> R<(Value, Value)> {
    let (item, _) = allowed(req, id).await?;
    let app = req.app.clone();
    let src = crate::serve::source_or_blob(&app, &item).await.ok_or_else(|| Reply::err(404, "File is missing."))?;
    let src_bytes = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    let mut list = vec![json!({ "quality": "original", "label": "Nyx Origin", "bytes": src_bytes, "exact": true, "ready": true })];
    let video = item.s("media_kind").as_deref() == Some("video");
    let mut audio = Value::Null;
    if video {
        let info = crate::video::source_info(&app, id, &item).await;
        let seconds = info.filter(|i| i.bitrate > 0).map(|i| src_bytes as f64 * 8.0 / i.bitrate as f64).unwrap_or(0.0);
        let seed = crate::video::digest_seed(id, &item);
        for q in crate::video::QUALITIES {
            if info.is_some_and(|i| crate::video::upscale_or_same(q, &i)) {
                continue;
            }
            let Some(p) = crate::video::profile(q) else { continue };
            let dir = crate::video::variant_dir(&app, id, q, &seed);
            let files = { let d = dir.clone(); crate::util::blocking(move || rung_files(&d)) };
            let (bytes, exact) = match &files {
                Some(f) => (f.iter().map(|x| x.1).sum::<u64>(), true),
                None => {
                    let abps: f64 = p.audio_bitrate.trim_end_matches('k').parse::<f64>().unwrap_or(128.0) * 1000.0;
                    // A smaller copy never carries more than the source does:
                    // a light source stays light at every rung.
                    let src_bps = info.map(|i| i.bitrate as f64).filter(|b| *b > 0.0).unwrap_or(f64::MAX);
                    let total = (p.target_bps as f64 + abps).min(src_bps * 0.9);
                    ((total * seconds / 8.0) as u64, false)
                }
            };
            list.push(json!({ "quality": q, "label": q, "bytes": bytes, "exact": exact, "ready": files.is_some() }));
        }
        if !off("audio_downloads") {
            audio = json!({ "bytes": (160_000.0 * seconds / 8.0) as u64, "exact": false });
        }
    }
    let ex = extras_list(&app, id, &item).await;
    let who = app.db.opt("SELECT download_who FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("download_who")).unwrap_or_else(|| "everyone".into());
    let v = json!({ "qualities": list, "audio": audio, "extras": ex.iter().map(|e| e.name.clone()).collect::<Vec<_>>(), "who": who, "queue": !off("offline_queue") && video });
    Ok((v, item))
}

// ---- stitched MP4 -------------------------------------------------------------------------------

/// A finished CMAF rung as one fragmented MP4 (init + segments), with
/// Range. None when the rung isn't encoded (or is an old .ts rung).
pub async fn stitched(req: &Req, id: i64, item: &Value, quality: &str) -> Option<R<Reply>> {
    if off("stitched_downloads") || quality == "original" {
        return None;
    }
    let dir = crate::video::variant_dir(&req.app, id, quality, &crate::video::digest_seed(id, item));
    let files = { let d = dir.clone(); crate::util::blocking(move || rung_files(&d)) }?;
    let total: u64 = files.iter().map(|f| f.1).sum();
    let etag = format!("\"st-{id}-{quality}-{total}\"");
    let parts: Vec<parts::Part> = files.into_iter().map(|(path, len)| parts::Part::File { path, len, slot: None }).collect();
    let name = format!("{}-{quality}.mp4", stem(item));
    let crcs = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let headers = vec![("Content-Disposition", crate::serve::attachment(&name)), ("Cache-Control", "private, max-age=0, no-cache".into()), ("X-Video-Quality", quality.to_string())];
    Some(parts::reply(req, parts, crcs, "video/mp4", &etag, headers, None).await)
}

// ---- audio only ---------------------------------------------------------------------------------

static AUDIO_JOBS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// GET /api/media/{media_id}/download/audio.m4a
pub async fn audio(req: Req) -> R<Reply> {
    if off("audio_downloads") {
        return Err(Reply::err(404, "Not found."));
    }
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let (item, viewer) = allowed(&req, id).await?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Only videos have a sound-only download."));
    }
    let key = viewer.map(|v| v.to_string()).unwrap_or_else(|| req.client_ip.clone());
    req.app.rate_check(&format!("dl_audio:{key}"), 30, 3600).await?;
    let src = crate::serve::source_or_blob(&req.app, &item).await.ok_or_else(|| Reply::err(404, "File is missing."))?;
    let copy = matches!(crate::video::source_info(&req.app, id, &item).await.map(|i| i.aac), Some(2 | 5 | 29));
    let permit = AUDIO_JOBS.try_acquire().map_err(|_| Reply::err(503, "Busy, try again in a minute."))?;
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "10", "ffmpeg", "-v", "error", "-nostdin", "-i"]).arg(&src).args(["-vn", "-sn", "-dn", "-map", "0:a:0"]);
    if copy {
        c.args(["-c:a", "copy"]);
    } else {
        c.args(["-c:a", "aac", "-b:a", "160k", "-ac", "2"]);
    }
    c.args(["-movflags", "frag_keyframe+empty_moov+default_base_moof", "-f", "mp4", "pipe:1"]);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let mut child = c.spawn().map_err(|_| Reply::err(500, "Couldn't start the audio download."))?;
    let out = child.stdout.take().ok_or_else(|| Reply::err(500, "Couldn't start the audio download."))?;
    let _ = req.app.db.exec("UPDATE media_items SET downloads=downloads+1 WHERE id=$1", &[id.into()]).await;
    // The child and the permit live as long as the body: a dropped download stops ffmpeg.
    let held = std::sync::Arc::new(tokio::sync::Mutex::new((child, permit)));
    let s = futures_util::StreamExt::map(tokio_util::io::ReaderStream::with_capacity(out, 64 * 1024), move |b| {
        let _keep = &held;
        b
    });
    let name = format!("{}.m4a", stem(&item));
    Ok(Reply::stream(200, axum::body::Body::from_stream(crate::serve::meter(s, true)), "audio/mp4").header("Content-Disposition", crate::serve::attachment(&name)).header("Cache-Control", "private, no-store"))
}

// ---- extras (captions, chapters, transcript) ----------------------------------------------------

fn clock(s: f64) -> String {
    let s = s.max(0.0) as i64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

async fn extras_list(app: &crate::app::App, id: i64, item: &Value) -> Vec<zip::Entry> {
    let mut out = Vec::new();
    let dir = crate::video::extras_dir(app, id, &crate::video::digest_seed(id, item));
    if let Ok(v) = tokio::fs::read(format!("{dir}/captions.vtt")).await {
        out.push(zip::Entry { name: "captions.vtt".into(), src: zip::Src::Mem(v) });
    }
    let chapters = crate::watch::chapters::load(app, id).await;
    if !chapters.is_empty() {
        let text: String = chapters.iter().map(|c| format!("{} {}\n", clock(c.f("start").or(c.f("t")).unwrap_or(0.0)), c.s("title").unwrap_or_default())).collect();
        out.push(zip::Entry { name: "chapters.txt".into(), src: zip::Src::Mem(text.into_bytes()) });
    }
    if let Some(r) = app.db.opt("SELECT segments FROM media_transcripts WHERE media_id=$1 AND status='done'", &[id.into()]).await {
        let text: String = r["segments"].as_array().into_iter().flatten().map(|s| format!("[{}] {}\n", clock(s.f("start").unwrap_or(0.0)), s.s("text").unwrap_or_default().trim())).collect();
        if !text.is_empty() {
            out.push(zip::Entry { name: "transcript.txt".into(), src: zip::Src::Mem(text.into_bytes()) });
        }
    }
    out
}

/// GET /api/media/{media_id}/download/extras.zip
pub async fn extras(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let (item, _) = allowed(&req, id).await?;
    let list = extras_list(&req.app, id, &item).await;
    if list.is_empty() {
        return Err(Reply::err(404, "This post has no captions, chapters or transcript yet."));
    }
    let (parts, crcs) = zip::build(list, &[]);
    let total = parts::total(&parts);
    let name = format!("{}-extras.zip", stem(&item));
    parts::reply(&req, parts, crcs, "application/zip", &format!("\"ex-{id}-{total}\""), vec![("Content-Disposition", crate::serve::attachment(&name)), ("Cache-Control", "private, no-store".into())], None).await
}

// ---- streamed zips of many posts ----------------------------------------------------------------

/// Largest streamed zip (nothing lands on disk, so it's only a sanity cap).
const ZIP_MAX: u64 = 64 << 30;

/// Zip of posts as it's sent; posts the viewer may not download are left out.
pub async fn zip_posts(req: &Req, items: &[Value], viewer: Option<i64>, filename: &str) -> Option<R<Reply>> {
    if off("stream_zips") {
        return None;
    }
    let ids: Vec<i64> = items.iter().filter_map(|i| i.i("id")).collect();
    let who: std::collections::HashMap<i64, String> = req.app.db.all("SELECT id, download_who FROM media_items WHERE id = ANY($1)", &[crate::db::P::IntArray(ids.clone())]).await.into_iter().filter_map(|r| Some((r.i("id")?, r.s("download_who")?))).collect();
    let mut entries = Vec::new();
    let mut media_of = Vec::new();
    let mut total = 0u64;
    for it in items {
        let owner = viewer.is_some() && it.i("user_id") == viewer;
        let id = it.i("id").unwrap_or(0);
        if !owner {
            if it.s("visibility").as_deref() == Some("private") || !tobool(it.get("downloads_enabled")) {
                continue;
            }
            if check_who(req, who.get(&id).map(String::as_str).unwrap_or("everyone"), it.i("user_id").unwrap_or(0), viewer).await.is_err() {
                continue;
            }
        }
        let Some(src) = crate::serve::source_or_blob(&req.app, it).await else { continue };
        let Ok(len) = std::fs::metadata(&src).map(|m| m.len()) else { continue };
        total += len;
        if total > ZIP_MAX {
            return Some(Err(Reply::err(413, format!("That's over {} GB in one zip -- download it in smaller batches.", ZIP_MAX >> 30))));
        }
        let base = it.s("original_filename").unwrap_or_else(|| format!("media-{id}")).replace(['/', '\\'], "_");
        entries.push(zip::Entry { name: format!("{id}-{base}"), src: zip::Src::File { path: src, len } });
        media_of.push((id, len));
    }
    if entries.is_empty() {
        return Some(Err(Reply::err(404, "None of the selected posts could be downloaded.")));
    }
    // CRCs worked out on earlier downloads (so a resume needn't read files again).
    let known_rows = req.app.db.all("SELECT media_id, size, crc FROM media_crc32 WHERE media_id = ANY($1)", &[crate::db::P::IntArray(media_of.iter().map(|m| m.0).collect())]).await;
    let known: Vec<Option<u32>> = media_of.iter().map(|(id, len)| known_rows.iter().find(|r| r.i("media_id") == Some(*id) && r.i("size") == Some(*len as i64)).and_then(|r| r.i("crc")).map(|c| c as u32)).collect();
    let etag = {
        let sig: String = media_of.iter().map(|(i, l)| format!("{i}:{l},")).collect();
        format!("\"z-{}\"", crate::util::cut(&crate::auth::sha256_hex(&sig), 20))
    };
    let (parts, crcs) = zip::build(entries, &known);
    let app = req.app.clone();
    let save: Box<dyn Fn(usize, u32) + Send + Sync> = Box::new(move |slot, crc| {
        if let Some((id, len)) = media_of.get(slot).copied() {
            if known.get(slot).copied().flatten().is_none() {
                let app = app.clone();
                tokio::spawn(async move {
                    let _ = app.db.exec("INSERT INTO media_crc32 (media_id, size, crc) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING", &[id.into(), (len as i64).into(), (crc as i64).into()]).await;
                });
            }
        }
    });
    let headers = vec![("Content-Disposition", format!("attachment; filename=\"{filename}\"")), ("Cache-Control", "private, no-store".into())];
    Some(parts::reply(req, parts, crcs, "application/zip", &etag, headers, Some(save)).await)
}

// ---- offline queue ("save on my iPhone") --------------------------------------------------------

/// GET /api/me/offline-queue: what to fetch next time the app runs.
pub async fn queue_list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if off("offline_queue") {
        return Ok(Reply::ok(json!({ "items": [] })));
    }
    let rows = req.app.db.all("SELECT media_id, quality, from_device, created_at FROM offline_queue WHERE user_id=$1 ORDER BY created_at LIMIT 50", &[uid(&user).into()]).await;
    Ok(Reply::ok(json!({ "items": rows })).header("Cache-Control", "private, no-store"))
}

/// POST /api/me/offline-queue {media_id, quality?}: queue a video for the phone.
pub async fn queue_add(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if off("offline_queue") {
        return Err(Reply::err(404, "Not found."));
    }
    let me = uid(&user);
    req.app.rate_check(&format!("offline_queue:{me}"), 120, 3600).await?;
    let id = req.json.get("media_id").and_then(|v| crate::util::vint(Some(v))).ok_or_else(|| Reply::err(400, "Which video?"))?;
    let item = crate::guard::post(&req, id, Some(me)).await?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Only videos can be saved for offline."));
    }
    let owner = item.i("user_id") == Some(me);
    if !owner && !tobool(item.get("downloads_enabled")) {
        return Err(Reply::err(403, "Downloads are disabled for this post."));
    }
    let quality = req.js("quality").filter(|q| q == "auto" || q == "original" || crate::video::profile(q).is_some()).unwrap_or_else(|| "auto".into());
    let n: i64 = req.app.db.opt("SELECT COUNT(*) AS n FROM offline_queue WHERE user_id=$1", &[me.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if n >= 50 {
        return Err(Reply::err(429, "50 videos are already waiting for your phone. Open the app to fetch them first."));
    }
    let device = req.header("x-nyx-client").map(str::to_string).unwrap_or_else(|| "web".into());
    req.app
        .db
        .exec("INSERT INTO offline_queue (user_id, media_id, quality, from_device) VALUES ($1,$2,$3,$4) ON CONFLICT (user_id, media_id) DO UPDATE SET quality=EXCLUDED.quality", &[me.into(), id.into(), quality.into(), device.into()])
        .await
        .map_err(|_| Reply::err(500, "Couldn't queue it."))?;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// DELETE /api/me/offline-queue/{media_id}: fetched (or not wanted).
pub async fn queue_remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Not found."))?;
    let _ = req.app.db.exec("DELETE FROM offline_queue WHERE user_id=$1 AND media_id=$2", &[uid(&user).into(), id.into()]).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

