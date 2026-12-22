//! Media bytes: thumbnails, previews, originals (Range), downloads, zips,
//! avatars, HLS playlists/segments and custom video thumbnails. Files are
//! streamed from disk; nothing large is held in memory.

use crate::app::{App, uid};
use crate::auth::media_access_token;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::{decode_media_row, fetch_by_id};
use crate::media_files::{self as mf, exists, file_size, legacy_upload_path};
use crate::util::{tobool, vstr};
use crate::video::{self, HlsErr, HlsOpts, shard};
use axum::body::Body;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

pub const THUMB_WIDTHS: [i64; 11] = [160, 240, 320, 420, 520, 640, 720, 960, 1024, 1280, 1440];
pub const THUMB_MASTER_WIDTH: i64 = 1440;
pub const GRID_WIDTH: i64 = 640;
pub const LIGHTBOX_WIDTH: i64 = 1280;

pub fn preview_size(name: &str) -> Option<(i64, i64)> {
    match name {
        "mini" => Some((360, 78)),
        "card" => Some((880, 86)),
        "detail" => Some((1920, 92)),
        _ => None,
    }
}

pub fn snap_width(requested: i64) -> i64 {
    let r = requested.clamp(160, 1440);
    THUMB_WIDTHS.iter().copied().find(|w| *w >= r).unwrap_or(1440)
}

fn mid(req: &Req) -> R<i64> {
    req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))
}

// ---- rows + access -----------------------------------------------------------------------------
/// Slim row for byte routes (no counts/subcategories).
pub async fn fetch_for_bytes(app: &App, id: i64) -> Option<Value> {
    app.db
        .opt(
            "SELECT m.id, m.user_id, m.media_kind, m.mime_type, m.original_filename, m.storage_path, m.file_size, m.created_at, m.updated_at, m.visibility, m.is_adult, \
               m.youtube_video_id, m.deleted_at, m.expires_at, m.content_sha256, m.custom_thumb_path, m.downloads_enabled \
             FROM media_items m JOIN users u ON u.id = m.user_id WHERE m.id = $1",
            &[id.into()],
        )
        .await
}

fn token_ok(req: &Req, id: i64) -> bool {
    req.q("access").is_some_and(|a| a == media_access_token(req.app.secret(), id))
}

/// Private/18+ rules for byte routes (session owner, or the URL's access token).
async fn check_access(req: &Req, item: &Value, viewer: Option<i64>) -> R<bool> {
    let id = item.i("id").unwrap_or(0);
    let owner = viewer.is_some() && item.i("user_id") == viewer;
    if item.s("visibility").as_deref() == Some("private") && !owner && !token_ok(req, id) {
        return Err(Reply::err(403, "This post is private."));
    }
    if tobool(item.get("is_adult")) && !token_ok(req, id) && !req.app.viewer_adult_allowed(viewer).await {
        return Err(Reply::err(403, "Age verification required for this 18+ post."));
    }
    Ok(owner)
}

pub fn image_cache_control(item: &Value, max_age: i64) -> String {
    let shareable = item.s("visibility").as_deref() == Some("public") && !tobool(item.get("is_adult")) && item["expires_at"].is_null();
    format!("{}, max-age={max_age}, immutable", if shareable { "public" } else { "private" })
}

/// A usable original-bytes cache file: present and, when the post's size
/// is known, exactly that size. Two half-written copies from October
/// (posts 4323, 4326) made every remux of them stop partway, so those
/// videos never finished loading.
fn cached_original_ok(path: &str, item: &Value) -> bool {
    let size = file_size(path);
    size > 0 && item.i("file_size").filter(|s| *s > 0).is_none_or(|s| s as u64 == size)
}

/// Write a DB-stored original to the original-bytes cache; returns its path.
pub async fn db_blob_to_cache(app: &App, id: i64, item: &Value) -> Option<String> {
    let path = video::original_cache_path(app, id, item);
    if cached_original_ok(&path, item) {
        return Some(path);
    }
    mf::get_media_file_info(&app.db, id).await?;
    let (_, content) = mf::get_media_file(&app.db, id).await?;
    if content.is_empty() {
        return None;
    }
    write_atomic(&path, &content).await.then_some(path)
}

/// A path ffmpeg / the streamer can read: original cache, else the upload on disk.
pub fn source_path(app: &App, item: &Value) -> Option<String> {
    let id = item.i("id")?;
    let cache = video::original_cache_path(app, id, item);
    if cached_original_ok(&cache, item) {
        return Some(cache);
    }
    legacy_upload_path(&app.settings.uploads_dir, &item.s("storage_path").unwrap_or_default())
}

/// source_path, falling back to materializing a DB blob.
pub async fn source_or_blob(app: &App, item: &Value) -> Option<String> {
    if let Some(p) = source_path(app, item) {
        return Some(p);
    }
    db_blob_to_cache(app, item.i("id")?, item).await
}

pub async fn write_atomic(path: &str, bytes: &[u8]) -> bool {
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = tokio::fs::create_dir_all(dir).await;
    }
    let tmp = format!("{path}.part{}", rand::random_range(100000..999999));
    if tokio::fs::write(&tmp, bytes).await.is_err() {
        return false;
    }
    let ok = tokio::fs::rename(&tmp, path).await.is_ok();
    crate::ramcache::forget(path);
    if ok {
        crate::ramcache::put(path, bytes::Bytes::copy_from_slice(bytes));
    }
    ok
}

// ---- streaming ------------------------------------------------------------------------------------
/// (status, start, end) for a Range header against `total` bytes.
pub(crate) fn parse_range(h: Option<&str>, total: u64) -> (u16, u64, u64) {
    let full = (200, 0, total.saturating_sub(1));
    let Some(r) = h.and_then(|r| r.strip_prefix("bytes=")) else { return full };
    let Some((s, e)) = r.split_once('-') else { return full };
    if s.is_empty() && e.is_empty() || !s.chars().chain(e.chars()).all(|c| c.is_ascii_digit()) {
        return full;
    }
    let (start, mut end) = if s.is_empty() {
        let n: u64 = e.parse().unwrap_or(0);
        (total.saturating_sub(n), total.saturating_sub(1))
    } else {
        (s.parse().unwrap_or(0), if e.is_empty() { total.saturating_sub(1) } else { e.parse().unwrap_or(0) })
    };
    end = end.min(total.saturating_sub(1));
    if total == 0 || start > end || start >= total {
        return (416, 0, 0);
    }
    (206, start, end)
}

/// Stream a file (optionally honoring Range) with the given headers.
/// Small images and caption files come from (and go into) the RAM cache.
fn ram_cacheable(ctype: &str, ranges: bool) -> bool {
    !ranges && (ctype.starts_with("image/") || ctype.starts_with("text/vtt"))
}

fn ram_reply(data: bytes::Bytes, ctype: &str, headers: &[(&str, String)]) -> Reply {
    let len = data.len();
    let mut r = Reply::stream(200, Body::from(data), ctype).header("Content-Length", len.to_string());
    for (k, v) in headers {
        r = r.header(k, v.clone());
    }
    r
}

/// Count a body's bytes toward `uplink` (when `on`) as they are sent.
pub(crate) fn meter<S>(s: S, on: bool) -> impl futures_util::Stream<Item = std::io::Result<bytes::Bytes>>
where
    S: futures_util::Stream<Item = std::io::Result<bytes::Bytes>>,
{
    use futures_util::StreamExt;
    s.inspect(move |r| {
        if let (true, Ok(b)) = (on, r) {
            crate::uplink::add(b.len() as u64);
        }
    })
}

pub async fn file_reply(req: &Req, path: &str, ctype: &str, headers: &[(&str, String)], ranges: bool) -> R<Reply> {
    file_reply_patched(req, path, ctype, headers, ranges, None).await
}

/// file_reply with a same-length patch spliced over the bytes it covers
/// (mp4sync: the `stss` table listing only IDR frames).
pub async fn file_reply_patched(req: &Req, path: &str, ctype: &str, headers: &[(&str, String)], ranges: bool, patch: Option<&crate::mp4sync::Patch>) -> R<Reply> {
    let cacheable = ram_cacheable(ctype, ranges);
    if cacheable {
        if let Some(data) = crate::ramcache::get(path) {
            return Ok(ram_reply(data, ctype, headers));
        }
    }
    let mut f = tokio::fs::File::open(path).await.map_err(|_| Reply::err(404, "File is missing."))?;
    if cacheable {
        let small = f.metadata().await.map(|m| m.len()).is_ok_and(|n| n <= crate::ramcache::MAX_FILE);
        if small {
            let mut buf = Vec::new();
            if f.read_to_end(&mut buf).await.is_ok() {
                let data = bytes::Bytes::from(buf);
                crate::ramcache::put(path, data.clone());
                return Ok(ram_reply(data, ctype, headers));
            }
            let _ = f.seek(std::io::SeekFrom::Start(0)).await;
        }
    }
    let total = f.metadata().await.map(|m| m.len()).unwrap_or(0);
    let (status, start, end) = if ranges { parse_range(req.header("range"), total) } else { (200, 0, total.saturating_sub(1)) };
    let mut r = if status == 416 {
        Reply::bytes(416, vec![], ctype).header("Content-Range", format!("bytes */{total}"))
    } else {
        if start > 0 {
            let _ = f.seek(std::io::SeekFrom::Start(start)).await;
        }
        let len = if total == 0 { 0 } else { end - start + 1 };
        // Big reads, and the kernel told the file is read front to back
        // (double readahead): with several viewers on one USB hard disk,
        // fewer and larger reads mean far fewer seeks between them.
        let chunk = if len >= 4 * 1024 * 1024 {
            use std::os::fd::AsRawFd;
            // SAFETY: f's descriptor is open for the call's duration.
            unsafe { libc::posix_fadvise(f.as_raw_fd(), start as libc::off_t, len as libc::off_t, libc::POSIX_FADV_SEQUENTIAL) };
            1024 * 1024
        } else {
            256 * 1024
        };
        let split = if total == 0 { None } else { patch.and_then(|p| crate::mp4sync::split(start, end, p).map(|sp| (sp, p.bytes.clone()))) };
        // Video/audio bytes count toward the uplink governor as the socket takes them.
        let metered = ctype.starts_with("video/") || ctype.starts_with("audio/");
        let body = match split {
            None => Body::from_stream(meter(tokio_util::io::ReaderStream::with_capacity(f.take(len), chunk), metered)),
            Some((sp, bytes)) => {
                use futures_util::StreamExt;
                // `f` sits at `start`, which is where `before` begins (or
                // inside the patch, when there's no `before`).
                let before = tokio_util::io::ReaderStream::with_capacity(f.take(sp.before.map_or(0, |b| b.1)), chunk);
                let (a, b) = sp.patch.unwrap_or((0, 0));
                let mid = futures_util::stream::iter([Ok::<_, std::io::Error>(bytes::Bytes::from(bytes).slice(a..b))]);
                let after = match sp.after {
                    Some((at, n)) => {
                        let mut g = tokio::fs::File::open(path).await.map_err(|_| Reply::err(404, "File is missing."))?;
                        let _ = g.seek(std::io::SeekFrom::Start(at)).await;
                        tokio_util::io::ReaderStream::with_capacity(g.take(n), chunk).left_stream()
                    }
                    None => futures_util::stream::empty().right_stream(),
                };
                Body::from_stream(meter(before.chain(mid).chain(after), metered))
            }
        };
        let mut r = Reply::stream(status, body, ctype).header("Content-Length", len.to_string());
        if status == 206 {
            r = r.header("Content-Range", format!("bytes {start}-{end}/{total}"));
        }
        r
    };
    if ranges {
        r = r.header("Accept-Ranges", "bytes");
    }
    for (k, v) in headers {
        r = r.header(k, v.clone());
    }
    Ok(r)
}

fn webp(bytes: Vec<u8>, cc: String) -> Reply {
    Reply::bytes(200, bytes, "image/webp").header("Cache-Control", cc)
}

fn placeholder(width: i64) -> Reply {
    Reply::text(200, mf::video_placeholder_svg(width), "image/svg+xml").header("Cache-Control", "public, max-age=20")
}

// ---- thumbnails ------------------------------------------------------------------------------------
pub fn image_thumb_path(app: &App, id: i64, w: i64) -> String {
    format!("{}/_thumb_cache/{id}_{w}.webp", app.settings.uploads_dir)
}

pub fn video_master_path(app: &App, id: i64) -> String {
    format!("{}/_thumb_cache/{}/{id}_master.webp", app.settings.uploads_dir, shard(id))
}

/// The video's master poster (or the largest cached width >= 520).
pub fn video_master(app: &App, id: i64) -> Option<String> {
    let m = video_master_path(app, id);
    if exists(&m) {
        return Some(m);
    }
    THUMB_WIDTHS.iter().rev().take_while(|w| **w >= 520).map(|w| format!("{}/_thumb_cache/{}/{id}_{w}.webp", app.settings.uploads_dir, shard(id))).find(|p| exists(p))
}

pub async fn youtube_thumb_bytes(app: &App, vid: &str) -> Option<Vec<u8>> {
    for variant in ["maxresdefault", "hqdefault"] {
        let url = format!("https://img.youtube.com/vi/{vid}/{variant}.jpg");
        for _ in 0..2 {
            if let Ok(r) = app.http.get(&url).timeout(std::time::Duration::from_secs(10)).send().await {
                if r.status().as_u16() == 200 {
                    if let Ok(b) = r.bytes().await {
                        if b.len() >= 2000 {
                            return Some(b.to_vec());
                        }
                    }
                    break;
                }
                if r.status().is_client_error() {
                    break;
                }
            }
        }
    }
    None
}

pub async fn make_youtube_master(app: &App, id: i64, vid: &str) -> Option<String> {
    let bytes = youtube_thumb_bytes(app, vid).await?;
    let rendered = mf::render_webp_from_bytes(&bytes, THUMB_MASTER_WIDTH, 90, None).await?;
    let path = video_master_path(app, id);
    write_atomic(&path, &rendered).await.then_some(path)
}

async fn render_from_image(src: &str, width: i64, cache: &str) -> Option<Vec<u8>> {
    let bytes = mf::render_webp_bytes_from_path(src, width, 86).await?;
    write_atomic(cache, &bytes).await;
    Some(bytes)
}

/// Render the master poster for a video in the background (shares the transcode cap).
pub fn spawn_video_master(app: &crate::app::AppRef, id: i64, item: Value, wait_for_slot: bool) {
    let app = app.clone();
    tokio::spawn(async move {
        let master = video_master_path(&app, id);
        let marker = format!("{master}.pending");
        if let Some(d) = std::path::Path::new(&master).parent() {
            let _ = tokio::fs::create_dir_all(d).await;
        }
        if let Ok(t) = tokio::fs::read_to_string(&marker).await {
            if t.trim().parse::<i64>().is_ok_and(|t| crate::util::now() - t < 120) || wait_for_slot {
                return;
            }
        }
        let mut slot = video::acquire_transcode_slot(&app);
        if wait_for_slot {
            for _ in 0..120 {
                if slot.is_some() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                slot = video::acquire_transcode_slot(&app);
            }
        }
        let Some(slot) = slot else { return };
        let _ = tokio::fs::write(&marker, crate::util::now().to_string()).await;
        if let Some(src) = source_or_blob(&app, &item).await {
            mf::render_webp_scene_aware(&src, &master, THUMB_MASTER_WIDTH, 90, Some(0.35)).await;
        }
        let _ = tokio::fs::remove_file(&marker).await;
        let _ = tokio::fs::remove_file(&slot).await;
    });
}

/// Upload-time / backfill poster render (no-op when one exists or a custom thumb is set).
pub async fn prewarm_video_thumb(app: &crate::app::AppRef, id: i64, item: &Value) {
    let custom = app.db.opt("SELECT custom_thumb_path FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("custom_thumb_path"));
    if custom.is_some() || video_master(app, id).is_some() {
        return;
    }
    if let Some(y) = item.s("youtube_video_id") {
        make_youtube_master(app, id, &y).await;
        return;
    }
    // A source link (any site, age-gated too): its own thumbnail.
    if item.s("source_url").is_some_and(|s| !s.trim().is_empty()) && crate::source_thumb::apply_if_missing(app, id).await {
        return;
    }
    spawn_video_master(app, id, item.clone(), true);
}

pub async fn thumb(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let viewer = req.viewer().await;
    let app = req.app.clone();
    let item = fetch_for_bytes(&app, id).await.ok_or_else(|| Reply::err(404, "Media not found."))?;
    check_access(&req, &item, viewer).await?;
    let width = snap_width(req.qi("w").unwrap_or(520));
    let kind = item.s("media_kind").unwrap_or_default().to_lowercase();
    let cache = if kind == "video" { format!("{}/_thumb_cache/{}/{id}_{width}.webp", app.settings.uploads_dir, shard(id)) } else { image_thumb_path(&app, id, width) };
    let cc = image_cache_control(&item, 604800);
    if crate::ramcache::has(&cache) || exists(&cache) {
        return file_reply(&req, &cache, "image/webp", &[("Cache-Control", cc)], false).await;
    }
    if kind == "video" {
        if let Some(src) = item.s("custom_thumb_path").and_then(|c| legacy_upload_path(&app.settings.uploads_dir, &c)) {
            if let Some(b) = render_from_image(&src, width, &cache).await {
                return Ok(webp(b, cc));
            }
        }
        let mut master = video_master(&app, id);
        if master.is_none() {
            if let Some(y) = item.s("youtube_video_id") {
                master = make_youtube_master(&app, id, &y).await;
            }
        }
        if let Some(m) = master {
            if let Some(b) = render_from_image(&m, width, &cache).await {
                return Ok(webp(b, cc));
            }
        }
        if item.s("youtube_video_id").is_none() {
            spawn_video_master(&app, id, item, false);
        }
        return Ok(placeholder(width));
    }
    let mut rendered = match source_path(&app, &item) {
        Some(src) => mf::render_webp_bytes_from_path(&src, width, 84).await,
        None => None,
    };
    if rendered.is_none() {
        if let Some(src) = db_blob_to_cache(&app, id, &item).await {
            rendered = mf::render_webp_bytes_from_path(&src, width, 84).await;
        }
    }
    match rendered {
        Some(b) => {
            write_atomic(&cache, &b).await;
            Ok(webp(b, cc))
        }
        None => Err(Reply::err(404, "File missing from database.")),
    }
}

pub async fn preview(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let viewer = req.viewer().await;
    let app = req.app.clone();
    let item = fetch_for_bytes(&app, id).await.filter(|i| i["deleted_at"].is_null()).ok_or_else(|| Reply::err(404, "Media not found."))?;
    check_access(&req, &item, viewer).await?;
    if item.s("media_kind").as_deref() != Some("image") {
        return file_response(req, id, false, None).await;
    }
    let size = req.q("size").filter(|s| preview_size(s).is_some()).unwrap_or_else(|| "card".into());
    let (edge, q) = preview_size(&size).unwrap();
    let cc = image_cache_control(&item, 604800);
    let cache = video::preview_cache_path(&app, id, &item, &size);
    if crate::ramcache::has(&cache) || exists(&cache) {
        return file_reply(&req, &cache, "image/webp", &[("Cache-Control", cc)], false).await;
    }
    let src = source_or_blob(&app, &item).await.ok_or_else(|| Reply::err(404, "Preview is missing. Re-upload this post once so it can be saved into the new DB-backed file store."))?;
    match mf::render_webp_bytes_from_path(&src, edge, q).await {
        Some(b) => {
            write_atomic(&cache, &b).await;
            Ok(webp(b, cc))
        }
        None => file_reply(&req, &src, &item.s("mime_type").unwrap_or_else(|| "application/octet-stream".into()), &[("Cache-Control", "private, max-age=86400".into())], false).await,
    }
}

// ---- originals / downloads -----------------------------------------------------------------------
pub(crate) fn attachment(name: &str) -> String {
    format!("attachment; filename=\"{}\"", name.replace('"', ""))
}

async fn file_response(req: Req, id: i64, download: bool, quality: Option<String>) -> R<Reply> {
    let viewer = req.viewer().await;
    let app = req.app.clone();
    let item = fetch_by_id(&req, id, viewer).await.filter(|i| i["deleted_at"].is_null()).ok_or_else(|| Reply::err(404, "Media not found."))?;
    let owner = check_access_private_first(&req, &item, viewer, download).await?;
    let _ = owner;
    let mime = item.s("mime_type").unwrap_or_else(|| "application/octet-stream".into());
    let src = source_or_blob(&app, &item).await.ok_or_else(|| Reply::err(404, "File is missing. Re-upload this post once so it can be saved into the new DB-backed file store."))?;
    if download {
        // Count a download once, not for every resumed range of it.
        if req.header("range").is_none_or(|r| r.trim_start_matches("bytes=").starts_with("0-")) {
            let _ = app.db.exec("UPDATE media_items SET downloads=downloads+1 WHERE id=$1", &[id.into()]).await;
        }
        let name = item.s("original_filename").unwrap_or_else(|| "download".into());
        // Retired rungs (1080p, 480p...) download as what replaced them.
        let wanted = quality.as_deref().map(|q| video::normalize_quality(Some(q))).map(|q| video::retired_rung(&q).map(str::to_string).unwrap_or(q)).filter(|q| q != "original");
        if let Some(q) = wanted.filter(|_| item.s("media_kind").as_deref() == Some("video")) {
            // A finished CMAF rung goes out as its own segments: no MP4 copy kept.
            if let Some(r) = crate::dl::stitched(&req, id, &item, &q).await {
                return r;
            }
            if let Some(t) = video::ensure_quality_cache(&app, id, &item, &q, &src).await {
                let stem = name.rsplit_once('.').map(|(s, _)| s.to_string()).unwrap_or_else(|| name.clone());
                return file_reply(&req, &t, "video/mp4", &[("Content-Disposition", attachment(&format!("{stem}-{q}.mp4"))), ("Cache-Control", "private, max-age=0, no-cache".into()), ("X-Video-Quality", q)], true).await;
            }
        }
        return file_reply(&req, &src, &mime, &[("Content-Disposition", attachment(&name)), ("Cache-Control", "private, max-age=0, no-cache".into())], true).await;
    }
    let q = video::normalize_quality(quality.as_deref());
    // Shared caches may keep only plain public posts; private, unlisted,
    // 18+ and expiring ones stay in the viewer's own cache.
    let shareable = item.s("visibility").as_deref() == Some("public") && !tobool(item.get("is_adult")) && item["expires_at"].is_null();
    let cc = if shareable { "public, max-age=86400" } else { "private, max-age=86400" };
    if item.s("media_kind").as_deref() == Some("video") && q != "original" {
        if let Some(t) = video::ensure_quality_cache(&app, id, &item, &q, &src).await {
            return file_reply(&req, &t, "video/mp4", &[("Cache-Control", cc.into()), ("X-Video-Quality", q), ("X-Video-Codec", "h264/aac".into())], true).await;
        }
    }
    // Seeks restart at real IDR frames only (mp4sync); the first request
    // of a source not scanned yet starts its scan and gets the file as is.
    let patch = if item.s("media_kind").as_deref() == Some("video") { video::sync_patch(&app, id, &item).flatten() } else { None };
    file_reply_patched(&req, &src, &mime, &[("Cache-Control", cc.into())], true, patch.as_deref()).await
}

/// serve_media_bytes_response's order: private, downloads-disabled, then 18+.
async fn check_access_private_first(req: &Req, item: &Value, viewer: Option<i64>, download: bool) -> R<bool> {
    let id = item.i("id").unwrap_or(0);
    let owner = viewer.is_some() && item.i("user_id") == viewer;
    if item.s("visibility").as_deref() == Some("private") && !owner && !token_ok(req, id) {
        return Err(Reply::err(403, "This post is private."));
    }
    if download && !tobool(item.get("downloads_enabled")) && !owner {
        return Err(Reply::err(403, "Downloads are disabled for this post."));
    }
    if download && !owner {
        crate::dl::who_ok(req, item, viewer).await?;
    }
    if tobool(item.get("is_adult")) && !token_ok(req, id) && !req.app.viewer_adult_allowed(viewer).await {
        return Err(Reply::err(403, "Age verification required for this 18+ post."));
    }
    Ok(owner)
}

pub async fn file(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let q = req.q("quality");
    file_response(req, id, false, q).await
}

/// `?quality=720p`: the smaller H.264 MP4 when it is ready (the apps'
/// offline saves); the original otherwise. Same download rules either way.
pub async fn download(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let q = req.q("quality");
    file_response(req, id, true, q).await
}

/// Largest zip a batch / collection download builds (store-only, so about
/// the size of the files): past this, download in smaller batches.
const ZIP_MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;

/// Where zips are built: a media drive (`_tmp_zips`), never the container's
/// /tmp on the small system disk -- a 17.5 GB collection zip left there by a
/// dropped request (2026-12-01) took most of the root disk.
fn zip_tmp() -> String {
    format!("{}/_tmp_zips/nyx-{}", crate::storage::pick_root(), crate::auth::random_hex(8))
}

/// Removes the zip's folder and file if the request goes away before the
/// zip is handed over (a dropped connection drops this future).
struct ZipGuard(Option<String>);

impl Drop for ZipGuard {
    fn drop(&mut self) {
        if let Some(dir) = self.0.take() {
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_file(format!("{dir}.zip"));
        }
    }
}

/// Job helper: zips older than 2 hours (anything a crash left behind).
pub fn sweep_stale_zips() -> usize {
    let mut n = 0;
    for root in crate::storage::roots() {
        let Ok(rd) = std::fs::read_dir(format!("{root}/_tmp_zips")) else { continue };
        for e in rd.flatten() {
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|a| a.as_secs() > 7200);
            if old {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                n += 1;
            }
        }
    }
    // Leftovers of the old place (container /tmp).
    if let Ok(rd) = std::fs::read_dir(std::env::temp_dir()) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("nyx-") && (name.ends_with(".zipdir") || name.ends_with(".zipdir.zip")) {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                n += 1;
            }
        }
    }
    n
}

/// Zip (store-only) of the allowed items; returns the temp zip path, or an
/// error message for the viewer.
async fn build_zip(app: &App, items: &[Value], viewer: Option<i64>) -> Result<String, String> {
    let dir = zip_tmp();
    tokio::fs::create_dir_all(&dir).await.map_err(|_| "Couldn't prepare the download.".to_string())?;
    let mut guard = ZipGuard(Some(dir.clone()));
    let mut names = Vec::new();
    let mut total = 0u64;
    for it in items {
        let owner = viewer.is_some() && it.i("user_id") == viewer;
        if (it.s("visibility").as_deref() == Some("private") && !owner) || (!tobool(it.get("downloads_enabled")) && !owner) {
            continue;
        }
        let id = it.i("id").unwrap_or(0);
        let base = it.s("original_filename").unwrap_or_else(|| format!("media-{id}")).replace(['/', '\\'], "_");
        let name = format!("{id}-{base}");
        if let Some(src) = source_or_blob(app, it).await {
            total += file_size(&src);
            if total > ZIP_MAX_BYTES {
                return Err(format!("That's over {} GB in one zip -- download it in smaller batches.", ZIP_MAX_BYTES >> 30));
            }
            if std::os::unix::fs::symlink(&src, format!("{dir}/{name}")).is_ok() {
                names.push(name);
            }
        }
    }
    let zip = format!("{dir}.zip");
    let ok = !names.is_empty() && {
        let mut c = tokio::process::Command::new("nice");
        c.args(["-n", "10", "zip", "-0", "-q"]).arg(&zip).args(&names).current_dir(&dir).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        mf::run_ok(c).await && file_size(&zip) > 0
    };
    let _ = tokio::fs::remove_dir_all(&dir).await;
    if ok {
        // Handed over: the reply deletes it once it's open.
        guard.0 = None;
        Ok(zip)
    } else {
        Err("None of the selected posts could be downloaded.".to_string())
    }
}

fn zip_err(e: String) -> Reply {
    Reply::err(if e.starts_with("That's over") { 413 } else { 404 }, e)
}

/// Stream a temp zip and delete it once the response finished.
async fn zip_reply(req: &Req, zip: String, filename: &str) -> R<Reply> {
    let r = file_reply(req, &zip, "application/zip", &[("Content-Disposition", format!("attachment; filename=\"{filename}\""))], false).await;
    // The open file handle keeps the bytes readable after the unlink.
    let _ = tokio::fs::remove_file(&zip).await;
    r
}

pub async fn download_batch(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let key = viewer.map(|v| v.to_string()).unwrap_or_else(|| req.client_ip.clone());
    req.app.rate_check(&format!("download_batch:{key}"), 30, 3600).await?;
    let ids: Vec<i64> = req.json.get("media_ids").and_then(Value::as_array).into_iter().flatten().filter_map(|v| crate::util::vint(Some(v))).collect();
    if ids.is_empty() {
        return Err(Reply::err(400, "No posts selected."));
    }
    if ids.len() > 50 {
        return Err(Reply::err(400, "Select 50 or fewer posts at a time."));
    }
    let mut items = Vec::new();
    for id in ids {
        if let Some(it) = fetch_by_id(&req, id, viewer).await.filter(|i| i["deleted_at"].is_null()) {
            items.push(it);
        }
    }
    if let Some(r) = crate::dl::zip_posts(&req, &items, viewer, "gallery-selection.zip").await {
        return r;
    }
    let zip = build_zip(&req.app, &items, viewer).await.map_err(zip_err)?;
    zip_reply(&req, zip, "gallery-selection.zip").await
}

pub async fn download_collection(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let detail = crate::routes::collections::detail_json(&req).await?;
    let items = detail["media"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return Err(Reply::err(404, "This collection has no downloadable posts."));
    }
    // The detail rows are already shaped; re-read raw rows for paths.
    let mut raw = Vec::new();
    for it in &items {
        if let Some(r) = fetch_by_id(&req, it.i("id").unwrap_or(0), viewer).await {
            raw.push(r);
        }
    }
    let name = vstr(detail["collection"].get("name")).unwrap_or_else(|| "collection".into());
    let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || "-_ ".contains(*c)).collect();
    let safe = crate::util::cut(&safe.split_whitespace().collect::<Vec<_>>().join("-"), 60);
    let safe = if safe.is_empty() { "collection".to_string() } else { safe };
    if let Some(r) = crate::dl::zip_posts(&req, &raw, viewer, &format!("{safe}.zip")).await {
        return r;
    }
    let zip = build_zip(&req.app, &raw, viewer).await.map_err(zip_err)?;
    zip_reply(&req, zip, &format!("{safe}.zip")).await
}

// ---- avatars ----------------------------------------------------------------------------------------
pub async fn avatar(req: Req) -> R<Reply> {
    let Some(uid_) = req.pi("user_id") else { return Err(Reply::err(404, "User not found.")) };
    let app = req.app.clone();
    let cc = "public, max-age=86400".to_string();
    let meta = app.db.opt("SELECT f.id, f.sha256, f.mime_type FROM user_avatar_files f JOIN users u ON u.avatar_file_id = f.id WHERE u.id = $1", &[uid_.into()]).await;
    if let Some(m) = meta.as_ref().filter(|m| m.s("mime_type").as_deref() != Some("image/gif")) {
        let sha = m.s("sha256").unwrap_or_default();
        let path = format!("{}/_preview_cache/avatars/{uid_}_{}_{}.webp", app.settings.uploads_dir, m.i("id").unwrap_or(0), crate::util::cut(sha.trim(), 12));
        if crate::ramcache::has(&path) || exists(&path) {
            return file_reply(&req, &path, "image/webp", &[("Cache-Control", cc)], false).await;
        }
        if let Some((_, content)) = mf::get_avatar_file(&app.db, uid_).await {
            if let Some(r) = mf::render_webp_from_bytes(&content, 256, 86, None).await.filter(|r| !r.is_empty() && r.len() < content.len()) {
                write_atomic(&path, &r).await;
                return Ok(webp(r, cc));
            }
            let mime = m.s("mime_type").unwrap_or_else(|| "image/jpeg".into());
            return Ok(Reply::bytes(200, content, &mime).header("Cache-Control", cc));
        }
    }
    if let Some((info, content)) = mf::get_avatar_file(&app.db, uid_).await.filter(|(_, c)| !c.is_empty()) {
        return Ok(Reply::bytes(200, content, &info.s("mime_type").unwrap_or_else(|| "image/jpeg".into())).header("Cache-Control", cc));
    }
    if let Some(u) = app.get_user(uid_).await {
        if let Some(p) = u.s("avatar_path").and_then(|p| legacy_upload_path(&app.settings.uploads_dir, &p)) {
            let mime = u.s("avatar_mime_type").unwrap_or_else(|| "image/jpeg".into());
            return file_reply(&req, &p, &mime, &[("Cache-Control", cc)], false).await;
        }
    }
    let svg = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='128' height='128' viewBox='0 0 128 128'><rect width='128' height='128' rx='64' fill='#202832'/><text x='64' y='74' text-anchor='middle' font-family='Inter,Arial,sans-serif' font-size='34' font-weight='800' fill='#9ba8b7'>U{uid_}</text></svg>"
    );
    Ok(Reply::text(200, svg, "image/svg+xml").header("Cache-Control", "public, max-age=3600"))
}

// ---- HLS -----------------------------------------------------------------------------------------
fn propagated_qs(req: &Req) -> String {
    if let Some(a) = req.q("access") {
        return format!("?access={a}");
    }
    req.q("key").map(|k| format!("?key={k}")).unwrap_or_default()
}

/// (stream row, publicly cacheable) after the byte-route access rules.
pub async fn hls_access(req: &Req, id: i64) -> R<(Value, bool)> {
    let viewer = req.viewer().await;
    let item = req
        .app
        .db
        .opt(
            "SELECT id, user_id, media_kind, mime_type, original_filename, storage_path, file_size, created_at, updated_at, visibility, is_adult, deleted_at, content_sha256 FROM media_items WHERE id = $1",
            &[id.into()],
        )
        .await
        .filter(|i| i["deleted_at"].is_null())
        .ok_or_else(|| Reply::err(404, "Media not found."))?;
    check_access(req, &item, viewer).await?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(404, "Not a video."));
    }
    let public = item.s("visibility").as_deref() != Some("private") && (!tobool(item.get("is_adult")) || token_ok(req, id));
    Ok((item, public))
}

const M3U8: &str = "application/vnd.apple.mpegurl";

/// Carries the access query (`?access=` / `?key=`) onto a media playlist's
/// segment and init-segment URLs.
fn with_qs(text: String, qs: &str) -> String {
    if qs.is_empty() {
        return text;
    }
    text.lines()
        .map(|l| {
            if l.starts_with("seg_") && (l.ends_with(".ts") || l.ends_with(".m4s")) {
                format!("{l}{qs}")
            } else if l == "#EXT-X-MAP:URI=\"init.mp4\"" {
                format!("#EXT-X-MAP:URI=\"init.mp4{qs}\"")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Media playlist URL in a master. `pv` (playlist version) changed on
/// 2026-12-06 so browsers stop using the short playlists they were told to
/// keep for a year (`immutable`), see video::ready_playlist.
pub(crate) fn variant_url(id: i64, q: &str, qs: &str) -> String {
    let sep = if qs.is_empty() { "?" } else { "&" };
    format!("/api/media/{id}/hls/{q}/playlist.m3u8{qs}{sep}pv=2")
}

pub async fn hls_master(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let (item, public) = hls_access(&req, id).await?;
    let qs = propagated_qs(&req);
    // The top rung is the untouched stream copy at its real bitrate, named
    // Nyx Origin in every player (2026-12-22: named by its size, "1080p",
    // it read as a re-encoded 1080p copy); its size is in RESOLUTION=. A
    // re-encoded rung only appears when it really is smaller than the
    // source: a "1080p" re-encode of a 1080p upload was just a blurrier copy.
    let info = video::source_info(&req.app, id, &item).await;
    let src_bps = info.map(|i| i.bitrate).filter(|b| *b > 0);
    let mut orig = format!("#EXT-X-STREAM-INF:BANDWIDTH={},NAME=\"{}\"", src_bps.unwrap_or(8_000_000), nyxframe_player::m3u8::ORIGIN_NAME);
    if let Some(i) = info {
        orig.push_str(&format!(",RESOLUTION={}x{}", i.width, i.height));
        if let Some(fr) = video::rung_frame_rate("original", &i) {
            orig.push_str(&format!(",FRAME-RATE={fr}"));
        }
        // The source's own codecs (probed with the source info); left out
        // when they can't be named (not H.264, odd audio).
        if let Some(c) = video::original_codecs(&i) {
            orig.push_str(&format!(",CODECS=\"{c}\""));
        }
    }
    // Rungs are AAC-LC when the source has sound (unknown: assume it has).
    let audio = info.is_none_or(|i| i.avc == 0 || i.aac != 0);
    // HEVC rungs for Apple players, once they are made (the warmer makes
    // them for the most watched videos; they are never encoded on a
    // viewer's request: an fMP4 rendition restarted mid-video isn't safe
    // yet). Where one is made it *replaces* its H.264 twin in an Apple
    // player's master: same picture at ~60% of the bits (measured
    // 2026-12-06 on this GPU: SSIM 0.9767 vs 0.9770 at 1.62 vs 2.7 Mbit/s),
    // so HEVC is what Apple devices play by default and H.264 the fallback
    // everything else plays.
    let apple = apple_player(&req) && hevc_enabled();
    let seed = video::digest_seed(id, &item);
    let hevc_ready: Vec<&str> = if apple {
        video::HEVC_RUNGS
            .into_iter()
            .filter(|base| info.is_some_and(|i| !video::upscale_or_same(base, &i) && video::hevc_dims_ok(base, &i)) && video::variant_ready(&video::variant_dir(&req.app, id, &format!("{base}-hevc"), &seed)))
            .collect()
    } else {
        Vec::new()
    };
    // subs=1 (the apps' Auto): the captions as a subtitle rendition, the
    // only way AVPlayer shows WebVTT captions. The website adds its own
    // <track>, so its master stays the same.
    let subs = req.q("subs").as_deref() == Some("1") && crate::extras::captions_ready(&req.app, id, &item);
    // Upload nearly full: new viewers top out at a smaller rung (uplink.rs).
    let cap = crate::uplink::current_cap();
    let mut lines = vec!["#EXTM3U".to_string(), "#EXT-X-VERSION:6".into()];
    if subs {
        lines.push(crate::extras::subtitles_media(&req.app, id, &item, &qs));
        orig.push_str(",SUBTITLES=\"subs\"");
    }
    let orig_lines = [orig, variant_url(id, "original", &qs)];
    let head = lines.len();
    let mut prev_bw = src_bps.unwrap_or(8_000_000).max(64_000);
    for q in video::QUALITIES {
        if info.is_some_and(|i| video::upscale_or_same(q, &i)) || !crate::uplink::allows(q, cap) {
            continue;
        }
        // A thin source's rungs are thinner still (by pixels), so Auto can
        // tell them apart; always below the rung above.
        let ratio = info.and_then(|i| video::profile(q).map(|p| video::px_ratio(i.width, i.height, &p))).unwrap_or(1.0);
        let bw = src_bps.map(|b| video::scaled_source_bps(b, ratio).min(video::bandwidth(q))).unwrap_or(video::bandwidth(q)).min(prev_bw - 1).max(32_000);
        prev_bw = bw;
        let res = info.and_then(|i| video::profile(q).map(|p| video::out_dims(i.width, i.height, &p))).map(|(w, h)| format!(",RESOLUTION={w}x{h}")).unwrap_or_default();
        let fr = info.and_then(|i| video::rung_frame_rate(q, &i)).map(|f| format!(",FRAME-RATE={f}")).unwrap_or_default();
        if hevc_ready.contains(&q) {
            continue;
        }
        let codecs = video::profile(q).map(|p| format!(",CODECS=\"{}\"", video::rung_codecs(&p, audio))).unwrap_or_default();
        lines.push(format!("#EXT-X-STREAM-INF:BANDWIDTH={bw},NAME=\"{q}\"{res}{fr}{codecs}{}", if subs { ",SUBTITLES=\"subs\"" } else { "" }));
        lines.push(variant_url(id, &q, &qs));
    }
    let mut hevc_lines = false;
    {
        for base in hevc_ready.iter().copied().filter(|b| crate::uplink::allows(b, cap)) {
            let q = format!("{base}-hevc");
            let Some(p) = video::profile(&q) else { continue };
            let ratio = info.map(|i| video::px_ratio(i.width, i.height, &p)).unwrap_or(1.0);
            let bw = ((p.peak_bps as f64 * ratio.min(1.0)) as i64 + 192_000).max(64_000);
            let res = info.map(|i| video::out_dims(i.width, i.height, &p)).map(|(w, h)| format!(",RESOLUTION={w}x{h}")).unwrap_or_default();
            let codecs = format!(",CODECS=\"{}\"", video::rung_codecs(&p, audio));
            let fr = info.and_then(|i| video::rung_frame_rate(&q, &i)).map(|f| format!(",FRAME-RATE={f}")).unwrap_or_default();
            lines.push(format!("#EXT-X-STREAM-INF:BANDWIDTH={bw},NAME=\"{base}\"{res}{fr}{codecs}{}", if subs { ",SUBTITLES=\"subs\"" } else { "" }));
            lines.push(variant_url(id, &q, &qs));
            hevc_lines = true;
        }
    }
    // The untouched original goes first, unless the cap leaves it out (it is
    // still kept when nothing else would be left to play).
    let orig_bw = src_bps.unwrap_or(8_000_000);
    if crate::uplink::allows_bps(orig_bw, cap) || lines.len() == head {
        lines.splice(head..head, orig_lines);
    }
    // With subs=1 the captions can turn up later: keep it short. A master
    // with HEVC rungs is Apple-only: no shared caches (Cloudflare ignores
    // Vary: User-Agent and would hand it to Chrome).
    let cache = match (public, req.q("subs").is_some()) {
        // A capped master is for this moment only: no cache may keep it.
        _ if cap.is_some() => "private, max-age=30",
        _ if hevc_lines => "private, max-age=300",
        (false, _) => "no-cache",
        (true, true) => "public, max-age=60",
        (true, false) => "public, max-age=3600",
    };
    // The playlist differs by player (HEVC rungs): caches must key on it.
    Ok(Reply::text(200, lines.join("\n") + "\n", M3U8).header("Cache-Control", cache).header("Vary", "User-Agent"))
}

/// `GALLERY_HEVC=false` turns the HEVC rungs off everywhere.
pub fn hevc_enabled() -> bool {
    std::env::var("GALLERY_HEVC").map(|v| !matches!(v.to_lowercase().as_str(), "false" | "0" | "no" | "off")).unwrap_or(true)
}

/// AVPlayer (the apps, Safari on iOS / macOS, Apple TV): the players that
/// decode HEVC in HLS. `?hevc=1` / `?hevc=0` overrides.
pub(crate) fn apple_player(req: &Req) -> bool {
    match req.q("hevc").as_deref() {
        Some("1") => return true,
        Some("0") => return false,
        _ => {}
    }
    let ua = req.header("user-agent").unwrap_or("");
    ua.contains("AppleCoreMedia") || ua.contains("AppleTV") || (ua.contains("Safari") && ua.contains("Version/") && !ua.contains("Chrome") && !ua.contains("Chromium") && !ua.contains("Android"))
}

/// The nearest finished rendition. Rungs that aren't smaller than the
/// source are skipped: they redirect to "original", and offering one in
/// place of a not-yet-ready original made the two redirect to each other.
fn best_ready(app: &App, id: i64, item: &Value, quality: &str, info: Option<video::SourceInfo>) -> Option<String> {
    let ladder = ["144p", "360p", "720p", "original"];
    let seed = video::digest_seed(id, item);
    let at = ladder.iter().position(|q| *q == quality);
    let mut order: Vec<&str> = ladder[..at.unwrap_or(ladder.len())].iter().rev().copied().collect();
    if let Some(a) = at {
        order.extend(ladder[a + 1..].iter().copied());
    }
    order
        .into_iter()
        .filter(|q| *q == "original" || !info.is_some_and(|i| video::upscale_or_same(q, &i)))
        .find(|q| video::variant_ready(&video::variant_dir(app, id, q, &seed)))
        .map(str::to_string)
}

fn redirect_quality(id: i64, q: &str, qs: &str) -> Reply {
    Reply { status: 302, payload: crate::http::Payload::Empty, headers: vec![("Location".into(), format!("/api/media/{id}/hls/{q}/playlist.m3u8{qs}")), ("Cache-Control".into(), "no-store".into())] }
}

pub async fn hls_playlist(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let quality = video::normalize_quality(Some(&req.p("quality")));
    let (item, public) = hls_access(&req, id).await?;
    let app = req.app.clone();
    let qs = propagated_qs(&req);
    // Retired rungs (old menus, saved preferences): never encoded again.
    if let Some(to) = video::retired_rung(&quality) {
        return Ok(redirect_quality(id, to, &qs));
    }
    // Asked for a quality the source doesn't exceed (the apps' fixed menu):
    // the stream copy is that quality, without re-encoding losses.
    let info = video::source_info(&app, id, &item).await;
    if quality != "original" && info.is_some_and(|i| video::upscale_or_same(&quality, &i)) {
        return Ok(redirect_quality(id, "original", &qs));
    }
    let dir = match video::ensure_hls_variant(&app, id, &item, &quality, HlsOpts { warmer: false, source_path: source_path(&app, &item), start_segment: 0 }).await {
        Ok(d) => d,
        Err(HlsErr::Missing) => {
            hls_problem(&app, id, &quality, "source_missing", None);
            return Err(Reply::err(404, "File is missing."));
        }
        Err(e @ (HlsErr::Busy | HlsErr::Gpu)) => {
            if let Some(q) = best_ready(&app, id, &item, &quality, info).filter(|q| *q != quality) {
                return Ok(redirect_quality(id, &q, &qs));
            }
            // Nothing encoded yet and the GPU is busy: play the stream copy
            // now rather than making the viewer wait for a slot.
            if quality != "original" {
                return Ok(redirect_quality(id, "original", &qs));
            }
            hls_problem(&app, id, &quality, if matches!(e, HlsErr::Busy) { "busy" } else { "gpu" }, None);
            let (msg, retry) = match e {
                HlsErr::Busy => ("Server is busy transcoding other videos right now. Try again in a few seconds.", "5"),
                _ => ("Video transcoding hardware is temporarily unavailable. Try again later.", "15"),
            };
            return Err(Reply::err(503, msg).header("Retry-After", retry));
        }
        Err(HlsErr::Unavailable) => return Err(Reply::err(404, "This quality is not available for this video.")),
    };
    // A transcode still running: play a finished rendition meanwhile. The
    // stream copy ("original") runs far faster than playback, so its
    // growing playlist is served as is (Auto asked for full quality).
    if quality != "original" && !video::variant_ready(&dir) {
        if let Some(q) = best_ready(&app, id, &item, &quality, info).filter(|q| *q != quality) {
            return Ok(redirect_quality(id, &q, &qs));
        }
    }
    video::touch_heartbeat(&dir);
    // Finished: the playlist covering the whole video (ffmpeg's own from a
    // straight run, else the plan), never a run's partial one: a rendition
    // pieced together after restarts used to play from wherever its last
    // run started or stopped (video::ready_playlist). A day of caching, not
    // a year: a rendition can be trimmed and made again.
    // (variant_ready checks a rendition once and marks it `.complete`, with
    // playlist.m3u8 rewritten to the whole video; after that it's one stat.)
    let finished = video::variant_ready(&dir);
    if let Some(text) = if finished { tokio::fs::read_to_string(format!("{dir}/playlist.m3u8")).await.ok() } else { None } {
        let cc = if public { "public, max-age=86400" } else { "private, max-age=86400" };
        return Ok(Reply::text(200, with_qs(text, &qs), M3U8).header("Cache-Control", cc));
    }
    let path = format!("{dir}/playlist.m3u8");
    let prev_path = format!("{dir}/{}", video::PREV_PLAYLIST);
    // Still encoding: serve the whole planned VOD playlist, never ffmpeg's
    // growing EVENT one (players treat that as live: Apple TV's "live mode",
    // resume points and long jumps going back to the start).
    let fmp4 = video::rung_fmp4(&dir, &quality);
    // The stream copy's plan comes from a keyframe scan: instant when it
    // was scanned ahead of time (upload / `keyframe_backfill`), else it may
    // take a while on a long video. Wait up to 15 s for it: a playlist that
    // arrives late plays normally, a growing one turns into "live" for the
    // whole session on Apple TV.
    for _ in 0..60 {
        if video::variant_ready(&dir) {
            break;
        }
        if let Some(text) = video::plan_playlist(&dir, fmp4) {
            return Ok(Reply::text(200, with_qs(text, &qs), M3U8).header("Cache-Control", "no-cache"));
        }
        // The stream copy's plan needs one pass over the source; usually a
        // second or two. Until then, its growing playlist below.
        if quality != "original" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    for _ in 0..80 {
        let cur = tokio::fs::read_to_string(&path).await.ok();
        // While a re-run of a partial rendition catches up, its earlier
        // (longer) playlist is what players already saw: keep serving it.
        let pick = match cur {
            Some(t) if t.contains("#EXT-X-ENDLIST") => Some(t),
            cur => {
                let prev = tokio::fs::read_to_string(&prev_path).await.ok();
                let n = |t: &Option<String>| t.as_deref().map(video::segment_count).unwrap_or(0);
                if n(&prev) > n(&cur) { prev } else { cur }
            }
        };
        if let Some(text) = pick {
            if text.contains("#EXTINF") {
                if !text.contains("#EXT-X-ENDLIST") {
                    // No plan yet: players may show this as live. Kept in
                    // telemetry so it can be watched (should be rare now).
                    static SEEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
                    let key = format!("{id}/{quality}");
                    let first = {
                        let mut m = SEEN.lock().unwrap_or_else(|e| e.into_inner());
                        m.retain(|_, t| t.elapsed().as_secs() < 600);
                        m.insert(key, std::time::Instant::now()).is_none()
                    };
                    if first {
                        hls_problem(&app, id, &quality, "growing_playlist", None);
                    }
                }
                let cc = if public && video::variant_ready(&dir) { "public, max-age=86400" } else { "no-cache" };
                return Ok(Reply::text(200, with_qs(text, &qs), M3U8).header("Cache-Control", cc));
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    hls_problem(&app, id, &quality, "playlist_slow_start", None);
    Err(Reply::err(503, "This video is still starting up -- try again in a moment.").header("Retry-After", "3"))
}

// ---- I-frame playlists (Apple TV scrub previews) -----------------------------------------------------
/// The H.264 rendition an I-frame playlist for `quality` reads: the rung
/// itself, or the stream copy for a size the source doesn't exceed (what
/// its playlist redirects to). Only one that already has segments on disk:
/// this never starts an encode.
pub(crate) async fn iframe_rung(app: &App, id: i64, item: &Value, quality: &str, info: Option<video::SourceInfo>) -> Option<(String, String)> {
    let base = video::hevc_base(quality).unwrap_or(quality);
    let rung = if base != "original" && info.is_some_and(|i| video::upscale_or_same(base, &i)) { "original" } else { base };
    let dir = video::variant_dir(app, id, rung, &video::digest_seed(id, item));
    let playlist = format!("{dir}/playlist.m3u8");
    let has_segs = crate::util::blocking(|| std::fs::read_to_string(&playlist)).ok().is_some_and(|t| t.lines().any(|l| l.starts_with("seg_") && (l.ends_with(".ts") || l.ends_with(".m4s"))));
    has_segs.then(|| (rung.to_string(), dir))
}

/// Per rendition dir: the frames measured so far (segment name, duration,
/// bytes). Segments never change once written, so a growing rendition only
/// measures its new ones; a finished one is also kept on disk (`iframes.idx`).
static IFRAMES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, Vec<nyxframe_player::m3u8::IFrame>>>> = std::sync::LazyLock::new(Default::default);

const IFRAME_INDEX: &str = "iframes.idx";

/// Reads a segment from the front until its first frame is closed (at most
/// 2 MB; a 1080p keyframe is far smaller). `cmaf`: fragmented MP4, with
/// the video track id from its init segment.
fn measure_first_frame(path: &str, cmaf: Option<Option<u32>>) -> Option<usize> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let total = f.metadata().ok()?.len() as usize;
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut chunk = vec![0u8; 256 * 1024];
    while buf.len() < 2 * 1024 * 1024 {
        let n = f.read(&mut chunk).ok()?;
        buf.extend_from_slice(&chunk[..n]);
        let complete = n == 0 || buf.len() >= total;
        let len = match cmaf {
            Some(track) => nyxframe_player::cmaf::first_frame_len(&buf, complete, track),
            None => nyxframe_player::ts::first_frame_len(&buf, complete),
        };
        if let Some(len) = len {
            return Some(len);
        }
        if complete {
            return None;
        }
    }
    None
}

fn iframe_index_text(frames: &[nyxframe_player::m3u8::IFrame]) -> String {
    frames.iter().map(|f| format!("{} {} {}\n", f.uri, f.duration, f.length)).collect()
}

fn parse_iframe_index(text: &str) -> Vec<nyxframe_player::m3u8::IFrame> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split(' ');
            Some(nyxframe_player::m3u8::IFrame { uri: it.next()?.to_string(), duration: it.next()?.parse().ok()?, length: it.next()?.parse().ok()? })
        })
        .collect()
}

/// `GET /api/media/{id}/hls/{quality}/iframes.m3u8`: one keyframe per
/// segment as byte ranges, for the scrub-bar previews of Apple TV (and any
/// AVPlayer). Linked from the per-quality master.
pub async fn hls_iframes(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let quality = video::normalize_quality(Some(&req.p("quality")));
    let (item, public) = hls_access(&req, id).await?;
    let info = video::source_info(&req.app, id, &item).await;
    let Some((_, dir)) = iframe_rung(&req.app, id, &item, &quality, info).await else {
        return Err(Reply::err(404, "No frames yet.").header("Cache-Control", "no-store"));
    };
    let qs = propagated_qs(&req);
    let ready = video::variant_ready(&dir);
    let dir2 = dir.clone();
    let frames = crate::util::blocking(move || {
        let index = format!("{dir2}/{IFRAME_INDEX}");
        if ready {
            if let Ok(t) = std::fs::read_to_string(&index) {
                let f = parse_iframe_index(&t);
                if !f.is_empty() {
                    return f;
                }
            }
        }
        let text = std::fs::read_to_string(format!("{dir2}/playlist.m3u8")).unwrap_or_default();
        let playlist = nyxframe_player::m3u8::parse_media(&text);
        let is_seg = |u: &str| u.ends_with(".ts") || u.ends_with(".m4s");
        // fMP4: the frames are measured in the video track's fragment.
        let cmaf = playlist.segments.first().is_some_and(|s| s.uri.ends_with(".m4s")).then(|| {
            std::fs::read(format!("{dir2}/init.mp4")).ok().and_then(|i| nyxframe_player::cmaf::tracks(&i).into_iter().find(|t| t.2).map(|t| t.0))
        });
        let mut known = IFRAMES.lock().unwrap_or_else(|e| e.into_inner()).get(&dir2).cloned().unwrap_or_default();
        let mut frames = Vec::with_capacity(playlist.segments.len());
        for seg in playlist.segments.iter().filter(|s| is_seg(&s.uri)) {
            if let Some(f) = known.iter().find(|f| f.uri == seg.uri) {
                frames.push(f.clone());
                continue;
            }
            // A segment that can't be measured ends the list: the next
            // request tries again (it may still be being written).
            let Some(length) = measure_first_frame(&format!("{dir2}/{}", seg.uri), cmaf) else { break };
            frames.push(nyxframe_player::m3u8::IFrame { uri: seg.uri.clone(), duration: seg.duration, length });
        }
        known.clone_from(&frames);
        let complete = ready && playlist.ended && frames.len() == playlist.segments.iter().filter(|s| is_seg(&s.uri)).count();
        let mut cache = IFRAMES.lock().unwrap_or_else(|e| e.into_inner());
        if complete {
            cache.remove(&dir2);
            let tmp = format!("{index}.tmp");
            if std::fs::write(&tmp, iframe_index_text(&frames)).is_ok() {
                let _ = std::fs::rename(&tmp, &index);
            }
        } else {
            // Bounded: a few hundred renditions in flight at most.
            if cache.len() > 512 {
                cache.clear();
            }
            cache.insert(dir2, known);
        }
        frames
    });
    if frames.is_empty() {
        return Err(Reply::err(404, "No frames yet.").header("Cache-Control", "no-store"));
    }
    // Always a closed (VOD) playlist: an open EVENT I-frame playlist makes
    // AVPlayer treat the whole video as live. While the rendition is still
    // encoding it lists the frames so far (no-cache, so the next load has more).
    let map = frames.first().is_some_and(|f| f.uri.ends_with(".m4s")).then(|| format!("init.mp4{qs}"));
    let text = nyxframe_player::m3u8::iframe_playlist(&frames, &qs, true, map.as_deref());
    let cc = match (public, ready) {
        (true, true) => "public, max-age=86400",
        (false, true) => "private, max-age=86400",
        _ => "no-cache",
    };
    Ok(Reply::text(200, text, M3U8).header("Cache-Control", cc))
}

/// A playback problem the viewer may have seen: logged and kept in
/// telemetry (container logs don't survive a redeploy).
fn hls_problem(app: &App, id: i64, quality: &str, what: &str, segment: Option<&str>) {
    println!("[nyxframe] hls problem media_id={id} quality={quality} {what}{}", segment.map(|s| format!(" segment={s}")).unwrap_or_default());
    app.telemetry.record("hls_error", Some(&id.to_string()), Some(what), None, Some(json!({ "quality": quality, "segment": segment })));
}

/// A requested segment this far past the newest encoded one restarts the
/// encoder there (encodes run several times faster than playback, so a few
/// segments ahead is cheaper to wait for).
const SEEK_AHEAD_SEGMENTS: u32 = 5;

/// Restarts of one rendition are spaced 2 s apart (two viewers at different
/// spots, or a player probing, mustn't make it thrash): how long this one
/// waits for its turn.
fn restart_slot(dir: &str) -> std::time::Duration {
    static NEXT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>> = std::sync::LazyLock::new(Default::default);
    let gap = std::time::Duration::from_secs(2);
    let now = std::time::Instant::now();
    let mut m = NEXT.lock().unwrap();
    m.retain(|_, t| *t + std::time::Duration::from_secs(600) > now);
    let at = m.get(dir).copied().filter(|t| *t > now).unwrap_or(now);
    m.insert(dir.to_string(), at + gap);
    at - now
}

/// Wait for a segment that the running (or just restarted) ffmpeg is about to write.
async fn wait_for_file(path: &str, secs: u64) -> bool {
    for _ in 0..secs * 4 {
        if exists(path) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    exists(path)
}

pub async fn hls_segment(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let quality = video::normalize_quality(Some(&req.p("quality")));
    let seg = req.p("segment");
    let numbered = |ext: &str| seg.strip_prefix("seg_").and_then(|r| r.strip_suffix(ext)).is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    // fMP4 (.m4s + init.mp4) for transcoded rungs; .ts for stream copies and renditions started before CMAF.
    let fmp4 = numbered(".m4s") || seg == "init.mp4";
    let valid = numbered(".ts") || fmp4;
    if !valid {
        return Err(Reply::err(404, "Not found."));
    }
    let (item, public) = hls_access(&req, id).await?;
    let dir = video::variant_dir(&req.app, id, &quality, &video::digest_seed(id, &item));
    let path = format!("{dir}/{seg}");
    let k: u32 = seg.get(4..9).and_then(|n| n.parse().ok()).unwrap_or(0);
    // A retired rung plays out what's already on disk, but is never restarted.
    if video::retired_rung(&quality).is_some() && !exists(&path) {
        return Err(Reply::err(404, "Not found."));
    }
    if !exists(&path) && !video::variant_ready(&dir) {
        // Not written yet: the rendition is still encoding, or its ffmpeg
        // was stopped (idle reaper, redeploy) while this player was paused.
        // Restart it if needed and give it a moment instead of a 404, which
        // AVPlayer treats as fatal. A segment far ahead of the encoder (a
        // seek, a resume point) or behind where it started restarts it
        // right there instead of making the player wait for the whole way.
        let running = crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/.pid"))).ok().and_then(|p| p.trim().parse::<i64>().ok()).is_some_and(video::ffmpeg_running);
        let (run_start, newest) = { let d = dir.clone(); crate::util::blocking(move || video::encoder_position(&d)) };
        let reachable = running && k >= run_start && k <= newest.unwrap_or(run_start) + SEEK_AHEAD_SEGMENTS;
        let encoding = if reachable {
            true
        } else {
            let start = if k > 0 && video::plan(&dir).is_some() {
                // Spaced restarts: wait for this rendition's turn rather than
                // waiting on an encoder that's somewhere else.
                tokio::time::sleep(restart_slot(&dir)).await;
                k
            } else {
                0
            };
            if running && start > 0 {
                let d = dir.clone();
                crate::util::blocking(move || video::stop_encoder(&d));
            }
            let app = req.app.clone();
            if running && start == 0 {
                true
            } else {
                // The stopped run gives its encoder slot back a moment after it exits.
                let mut ok = false;
                for _ in 0..8 {
                    match video::ensure_hls_variant(&app, id, &item, &quality, HlsOpts { warmer: false, source_path: source_path(&app, &item), start_segment: start }).await {
                        Ok(_) => {
                            ok = true;
                            break;
                        }
                        Err(video::HlsErr::Busy) if start > 0 => tokio::time::sleep(std::time::Duration::from_millis(400)).await,
                        Err(_) => break,
                    }
                }
                ok
            }
        };
        if encoding {
            video::touch_heartbeat(&dir);
            wait_for_file(&path, 25).await;
        }
    }
    // ffmpeg writes init.mp4 in place: only hand it out once it's whole
    // (its tracks parse), waiting up to 5 s.
    if seg == "init.mp4" && exists(&path) {
        for _ in 0..20 {
            let p = path.clone();
            let whole = crate::util::blocking(move || std::fs::read(&p).ok().filter(|b| b.len() <= 1024 * 1024).is_some_and(|b| nyxframe_player::cmaf::init_complete(&b)));
            if whole {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }
    // A stream-copy restart writes its newest segment in place: only hand it
    // out once the next one has started (or the copy finished).
    if exists(&path) && video::writes_in_place(&dir) {
        let next = format!("{dir}/seg_{:05}.ts", k + 1);
        for _ in 0..60 {
            let done = exists(&next) || !crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/.pid"))).ok().and_then(|p| p.trim().parse::<i64>().ok()).is_some_and(video::ffmpeg_running);
            if done {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
    }
    if !exists(&path) {
        hls_problem(&req.app, id, &quality, "segment_missing", Some(&seg));
        return Err(Reply::err(404, "Segment not found.").header("Cache-Control", "no-store"));
    }
    video::touch_heartbeat(&dir);
    // Past the first few segments someone is really watching (not a hover
    // preview); the idle reaper gives those renditions much longer. A
    // byte-range read is a scrub preview (the I-frame playlist), not that.
    let ranged = req.header("range").is_some();
    if !ranged && seg.get(4..9).and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 3) {
        video::mark_watched(&dir);
    }
    // Ranges: the I-frame playlist points at the first frame of each
    // segment as a byte range.
    file_reply(&req, &path, if fmp4 { "video/mp4" } else { "video/mp2t" }, &[("Cache-Control", format!("{}, max-age=86400", if public { "public" } else { "private" }))], true).await
}

// ---- custom video thumbnails ------------------------------------------------------------------------
pub(crate) fn custom_thumb_ext(content: &[u8]) -> Result<&'static str, String> {
    if content.is_empty() {
        return Err("Choose an image for the thumbnail.".into());
    }
    if content.len() > 15 * 1024 * 1024 {
        return Err("Thumbnail images must be 15MB or smaller.".into());
    }
    match crate::sniff::sniff_magic(&content[..content.len().min(512)]) {
        Some(("image/jpeg", _)) => Ok(".jpg"),
        Some(("image/png", _)) => Ok(".png"),
        Some(("image/webp", _)) => Ok(".webp"),
        Some(("image/gif", _)) => Ok(".gif"),
        _ => Err("Thumbnails must be a JPEG, PNG, WEBP or GIF image.".into()),
    }
}

pub(crate) fn clear_thumb_cache(app: &App, id: i64) {
    let base = format!("{}/_thumb_cache", app.settings.uploads_dir);
    let prefix = format!("{id}_");
    crate::ramcache::forget_prefix(&format!("{base}/{}/{prefix}", shard(id)));
    crate::ramcache::forget_prefix(&format!("{base}/{prefix}"));
    crate::util::blocking(|| for dir in [format!("{base}/{}", shard(id)), base] {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) && e.path().is_file() {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    });
}

pub async fn set_custom_thumb(app: &App, id: i64, content: Option<&[u8]>, ext: &str) -> Result<(), String> {
    // The palette follows the poster.
    crate::nocturne::palette::forget(app, id).await;
    let mut rel = None;
    if let Some(c) = content {
        let r = format!("custom_thumbs/{}/{id}_{}{ext}", shard(id), &mf::sha256_bytes(c)[..16]);
        let root = mf::hot_root().unwrap_or_else(|| app.settings.uploads_dir.clone());
        if !write_atomic(&format!("{root}/{r}"), c).await {
            return Err("Could not save thumbnail: write failed".into());
        }
        rel = Some(r);
    }
    let old = app.db.opt("SELECT custom_thumb_path FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("custom_thumb_path"));
    app.db.exec("UPDATE media_items SET custom_thumb_path=$1, updated_at=now() WHERE id=$2", &[rel.clone().into(), id.into()]).await.map_err(|e| format!("Could not save thumbnail: {e}"))?;
    if let Some(o) = old.filter(|o| Some(o) != rel.as_ref()) {
        for root in [Some(app.settings.uploads_dir.clone()), mf::hot_root()].into_iter().flatten() {
            let _ = crate::util::blocking(|| std::fs::remove_file(format!("{root}/{o}")));
        }
    }
    clear_thumb_cache(app, id);
    Ok(())
}

async fn owned_video(req: &Req) -> R<(Value, i64)> {
    let user = req.current_user().await?;
    let id = req.pi("media_id");
    let row = match id {
        Some(i) => req.app.db.opt("SELECT id, user_id, media_kind, deleted_at FROM media_items WHERE id=$1", &[i.into()]).await,
        None => None,
    };
    let row = row.filter(|r| r["deleted_at"].is_null()).ok_or_else(|| Reply::err(404, "Media not found."))?;
    if row.i("user_id") != Some(uid(&user)) {
        return Err(Reply::err(403, "Only the uploader can change this post's thumbnail."));
    }
    if row.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Custom thumbnails are for videos."));
    }
    Ok((user, id.unwrap()))
}

pub(crate) async fn media_out(req: &Req, user: &Value, id: i64) -> R<Reply> {
    let u = uid(user);
    let mut item = fetch_by_id(req, id, Some(u)).await.ok_or_else(|| Reply::err(404, "Media not found."))?;
    let adult = req.app.viewer_adult_allowed(Some(u)).await;
    decode_media_row(req, &mut item, adult);
    Ok(Reply::ok(json!({ "media": item })))
}

pub async fn set_thumbnail(req: Req) -> R<Reply> {
    let (user, id) = owned_video(&req).await?;
    let content = req.file("file").map(|f| f.data.to_vec()).unwrap_or_default();
    let ext = custom_thumb_ext(&content).map_err(|e| Reply::err(400, e))?;
    set_custom_thumb(&req.app, id, Some(&content), ext).await.map_err(|e| Reply::err(500, e))?;
    media_out(&req, &user, id).await
}

pub async fn clear_thumbnail(req: Req) -> R<Reply> {
    let (user, id) = owned_video(&req).await?;
    set_custom_thumb(&req.app, id, None, "").await.map_err(|e| Reply::err(500, e))?;
    media_out(&req, &user, id).await
}

/// POST /api/media/source-thumbnail {url}: the thumbnail a source link's
/// page shows, as image bytes (the upload form previews it, then stages it
/// like any chosen image).
pub async fn source_thumbnail_preview(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    req.app.rate_check(&format!("source_thumb:{}", uid(&user)), 60, 3600).await?;
    let url = req.js("url").unwrap_or_default();
    if url.trim().is_empty() {
        return Err(Reply::err(400, "Add a source link first."));
    }
    let (bytes, ext) = crate::source_thumb::fetch(&req.app, &url).await.map_err(|e| Reply::err(422, e))?;
    let ctype = match ext {
        ".png" => "image/png",
        ".webp" => "image/webp",
        ".gif" => "image/gif",
        _ => "image/jpeg",
    };
    Ok(Reply::bytes(200, bytes, ctype).header("Cache-Control", "private, no-store"))
}

/// POST /api/media/:id/thumbnail/source: use the post's source link
/// thumbnail (replaces a custom one).
pub async fn thumbnail_from_source(req: Req) -> R<Reply> {
    let (user, id) = owned_video(&req).await?;
    req.app.rate_check(&format!("source_thumb:{}", uid(&user)), 60, 3600).await?;
    let link = req.app.db.opt("SELECT source_url FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("source_url")).filter(|s| !s.trim().is_empty());
    let link = link.ok_or_else(|| Reply::err(400, "This post has no source link."))?;
    let (bytes, ext) = crate::source_thumb::fetch(&req.app, &link).await.map_err(|e| Reply::err(422, e))?;
    set_custom_thumb(&req.app, id, Some(&bytes), ext).await.map_err(|e| Reply::err(500, e))?;
    media_out(&req, &user, id).await
}

pub fn staging_dir(app: &App) -> String {
    if app.settings.hot_dir.is_empty() { app.settings.uploads_dir.clone() } else { format!("{}/staging", app.settings.hot_dir) }
}

pub async fn stage_thumbnail(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let content = req.file("file").map(|f| f.data.to_vec()).unwrap_or_default();
    let ext = custom_thumb_ext(&content).map_err(|e| Reply::err(400, e))?;
    let token = crate::auth::random_hex(16);
    let dir = staging_dir(&req.app);
    let _ = tokio::fs::create_dir_all(&dir).await;
    let path = format!("{dir}/_thumb_stage_{}_{token}{ext}", uid(&user));
    tokio::fs::write(&path, &content).await.map_err(|e| Reply::err(500, format!("Could not stage thumbnail: {e}")))?;
    Ok(Reply::ok(json!({ "thumbnail_token": token })))
}

/// Attach a thumbnail staged before the upload finished.
pub async fn attach_staged_thumbnail(app: &App, user_id: i64, media_id: i64, token: &str, is_video: bool) {
    if token.is_empty() || !token.chars().all(|c| c.is_ascii_hexdigit()) {
        return;
    }
    for ext in [".jpg", ".png", ".webp", ".gif"] {
        let path = format!("{}/_thumb_stage_{user_id}_{token}{ext}", staging_dir(app));
        if let Ok(content) = tokio::fs::read(&path).await {
            let _ = tokio::fs::remove_file(&path).await;
            if is_video {
                if let Ok(e) = custom_thumb_ext(&content) {
                    let _ = set_custom_thumb(app, media_id, Some(&content), e).await;
                }
            }
            return;
        }
    }
}

pub async fn media_picker(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    let q = crate::util::cut(req.q("q").unwrap_or_default().trim(), 120);
    let limit = req.qi("limit").unwrap_or(36).clamp(1, 60);
    let offset = req.qi("offset").unwrap_or(0).clamp(0, 100000);
    let direct = q.trim_start_matches('#').parse::<i64>().ok().filter(|_| q.trim_start_matches('#').chars().all(|c| c.is_ascii_digit())).or_else(|| {
        q.find("/media/").and_then(|i| q[i + 7..].chars().take_while(char::is_ascii_digit).collect::<String>().parse().ok())
    });
    let mut s = crate::db::Sql::new();
    // `for=placement` (reuse categories and subcategories) lists every
    // post; the default (reuse tags) only posts that have tags.
    let placement = req.q("for").as_deref() == Some("placement");
    let mut w = vec![format!("m.user_id={}", s.bind(u)), "m.deleted_at IS NULL".into()];
    if !placement {
        w.push("jsonb_array_length(COALESCE(m.tags::jsonb, '[]'::jsonb)) > 0".into());
    }
    if let Some(d) = direct {
        w.push(format!("m.id={}", s.bind(d)));
    } else if !q.is_empty() {
        let mut like = String::from("%");
        for c in q.chars() {
            if "%_\\".contains(c) {
                like.push('\\');
            }
            like.push(c);
        }
        like.push('%');
        let p = s.bind(like);
        w.push(format!("(m.title ILIKE {p} OR m.tags::text ILIKE {p})"));
    }
    let (l, o) = (s.bind(limit + 1), s.bind(offset));
    let sql = format!(
        "SELECT m.id, m.user_id, m.title, m.tags, m.media_kind, m.mime_type, m.original_filename, m.updated_at, m.created_at, m.visibility, m.is_adult, m.category_id, c.name AS category_name \
         FROM media_items m JOIN categories c ON c.id = m.category_id WHERE {} ORDER BY m.created_at DESC, m.id DESC LIMIT {l} OFFSET {o}",
        w.join(" AND ")
    );
    let mut rows = req.app.db.query(&sql, &s.params).await.map_err(crate::media::query_failed)?;
    rows.truncate(limit as usize + 1);
    let adult = req.app.viewer_adult_allowed(Some(u)).await;
    let has_more = rows.len() as i64 > limit;
    if placement {
        rows.truncate(limit as usize);
        crate::media::attach_subcategories(&req, &mut rows).await;
    }
    let items: Vec<Value> = rows
        .into_iter()
        .take(limit as usize)
        .map(|mut r| {
            r["is_adult"] = json!(tobool(r.get("is_adult")));
            let tags = crate::util::json_list(r.get("tags"));
            crate::media::with_urls(&req, &mut r, adult);
            let mut out = json!({ "id": r["id"], "title": r["title"], "media_kind": r["media_kind"], "category_id": r["category_id"], "category_name": r["category_name"], "created_at": r["created_at"], "visibility": r["visibility"], "tags": tags, "thumb_url": r["thumb_url"] });
            if placement {
                for k in ["subcategory_names", "extra_categories", "extra_category_names"] {
                    out[k] = if r[k].is_array() { r[k].clone() } else { json!([]) };
                }
            }
            out
        })
        .collect();
    Ok(Reply::ok(json!({ "items": items, "has_more": has_more })))
}
