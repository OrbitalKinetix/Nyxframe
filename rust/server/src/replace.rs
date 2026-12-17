//! Replace a picture post's image (2026-12-08): the uploader swaps the file
//! behind a post for a better copy (an upscale made on their phone, a
//! cleaner scan) and keeps everything else: title, tags, likes, comments,
//! views, collections, links.
//!
//! `POST /api/media/{media_id}/replace` (multipart, field `file`, streamed
//! to disk). The new file goes through the same checks as an upload (magic
//! bytes, drive room, the account's quota counted as the size difference),
//! is stored content-addressed like every original, and the row gets the
//! new path, size, hash, dimensions and picture fingerprints. Everything
//! derived from the old picture is dropped (thumbnails, previews, watermark
//! and original caches, palette, search-by-meaning embedding) and rebuilt
//! in the background; the old file is deleted when no other post uses it.
//! Image URLs are keyed by the content hash, so browsers and the apps fetch
//! the new picture at once. The edit history records the swap.

use crate::app::{is_site_owner, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media_files as mf;
use axum::extract::Request;
use serde_json::json;

/// Why a replacement file can't be used, before anything is stored.
pub fn check_kind(new_kind: Option<&str>, old_kind: &str) -> Result<(), &'static str> {
    match (old_kind, new_kind) {
        ("image", Some("image")) => Ok(()),
        ("image", _) => Err("Pick an image file (JPEG, PNG, WebP, GIF, AVIF or BMP)."),
        _ => Err("Only picture posts can have their image replaced."),
    }
}

/// Quota bytes a replacement adds (a smaller file adds nothing).
pub fn added_bytes(old_size: i64, new_size: u64) -> u64 {
    new_size.saturating_sub(old_size.max(0) as u64)
}

/// "1024×768 → 4096×3072", or just the size change when dimensions are unknown.
pub fn change_label(old: (Option<i64>, Option<i64>), new: (Option<i64>, Option<i64>), old_size: i64, new_size: u64) -> String {
    let dims = |d: (Option<i64>, Option<i64>)| match d {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some(format!("{w}×{h}")),
        _ => None,
    };
    match (dims(old), dims(new)) {
        (Some(a), Some(b)) => format!("{a} → {b}"),
        (_, Some(b)) => format!("now {b}"),
        _ => format!("{} → {}", crate::pages::admin::bytes(old_size), crate::pages::admin::bytes(new_size as i64)),
    }
}

fn rm_prefix(dir: &str, prefix: &str) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(prefix) {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
    }
}

pub async fn replace_image(request: Request) -> R<Reply> {
    let (req, body) = Req::split(request).await;
    let user = req.current_user().await?;
    let u = uid(&user);
    let app = req.app.clone();
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let row = app
        .db
        .opt("SELECT id, user_id, media_kind, storage_path, content_sha256, file_size, image_width, image_height, deleted_at FROM media_items WHERE id=$1", &[id.into()])
        .await
        .filter(|r| r["deleted_at"].is_null())
        .ok_or_else(|| Reply::err(404, "Media not found."))?;
    if row.i("user_id") != Some(u) && !is_site_owner(&user) {
        return Err(Reply::err(403, "Only the uploader can replace this post's image."));
    }
    check_kind(Some("image"), &row.s("media_kind").unwrap_or_default()).map_err(|e| Reply::err(400, e))?;
    app.rate_check(&format!("upload:{u}"), app.settings.upload_rate_limit_per_hour, 3600).await?;

    let dir = crate::serve::staging_dir(&app);
    let _ = tokio::fs::create_dir_all(&dir).await;
    let temp = format!("{dir}/_replace_{id}_{}.part", crate::auth::random_hex(8));
    let cleanup = |p: String| async move {
        let _ = tokio::fs::remove_file(p).await;
    };
    let (_, file) = crate::upload::stream_multipart(&req.headers, body, &temp, app.settings.max_upload_bytes as u64)
        .await
        .map_err(|r| if r.status == 413 { Reply::err(413, format!("Images must be {} or smaller.", crate::upload::limit_label(&app))) } else { r })?;
    let Some((fname, size)) = file.filter(|f| f.1 > 0) else {
        cleanup(temp).await;
        return Err(Reply::err(400, "Pick an image to upload."));
    };
    let result = store(&req, &user, &row, &temp, &fname, size).await;
    cleanup(temp).await;
    result?;
    crate::serve::media_out(&req, &user, id).await
}

/// Everything after the upload landed in `temp`.
async fn store(req: &Req, user: &serde_json::Value, row: &serde_json::Value, temp: &str, fname: &str, mut size: u64) -> Result<(), Reply> {
    let app = &req.app;
    let id = row.i("id").unwrap_or(0);
    let prefix = {
        use tokio::io::AsyncReadExt;
        let mut buf = vec![0u8; 512];
        let n = match tokio::fs::File::open(temp).await {
            Ok(mut f) => f.read(&mut buf).await.unwrap_or(0),
            Err(_) => 0,
        };
        buf.truncate(n);
        buf
    };
    let sniffed = crate::sniff::sniff_magic(&prefix);
    check_kind(sniffed.map(|s| s.1), "image").map_err(|e| Reply::err(400, e))?;
    let mime = sniffed.map(|s| s.0).unwrap_or("image/jpeg");
    if !req.query.get("keep_metadata").is_some_and(|v| v == "1" || v == "true") {
        let (p, m) = (temp.to_string(), mime.to_string());
        if let Some(n) = crate::util::blocking(move || crate::metastrip::strip_file(&p, &m)) {
            size = n;
        }
    }
    let filename = crate::sniff::clean_filename(fname, "image");
    let ext = crate::sniff::safe_extension(&filename, mime).ok_or_else(|| Reply::err(400, "Unsupported file extension."))?;
    let old_size = row.i("file_size").unwrap_or(0);
    if !crate::storage::upload_room(size) {
        return Err(Reply::err(507, crate::storage::LOW_DISK_MSG));
    }
    if let Some(quota) = crate::upload::user_quota(app, user).await {
        if let Some(msg) = crate::upload::quota_message(crate::upload::used_bytes(app, uid(user)).await, added_bytes(old_size, size), quota) {
            return Err(Reply::err(507, msg));
        }
    }
    let (sha, fp) = tokio::join!(mf::sha256_file(temp), mf::image_fingerprint_from_path(temp));
    let sha = sha.ok_or_else(|| Reply::err(500, "Could not read the image."))?;
    if row.s("content_sha256").as_deref().map(str::trim) == Some(sha.as_str()) {
        return Err(Reply::err(400, "That's the same image the post already has."));
    }
    let fp = fp.ok_or_else(|| Reply::err(400, "That image couldn't be read. Try a JPEG or PNG copy."))?;
    let stored = mf::save_to_disk(&app.settings.uploads_dir, &sha, &ext, Some(temp), None).await.map_err(|e| Reply::err(500, e))?;
    let old_path = row.s("storage_path").unwrap_or_default();
    app.db
        .exec(
            "UPDATE media_items SET storage_path=$1, file_size=$2, content_sha256=$3, mime_type=$4, original_filename=$5, image_phash=$6, image_dhash=$7, \
             image_width=$8, image_height=$9, dominant_color=$10, palette=NULL, media_file_id=NULL, updated_at=now() WHERE id=$11",
            &[
                stored.storage_path.as_str().into(),
                (size as i64).into(),
                sha.as_str().into(),
                mime.into(),
                filename.as_str().into(),
                fp.phash.clone().into(),
                fp.dhash.clone().into(),
                fp.width.into(),
                fp.height.into(),
                fp.dominant_color.clone().into(),
                id.into(),
            ],
        )
        .await
        .map_err(|e| Reply::err(500, format!("Could not save the new image: {e}")))?;
    let label = change_label((row.i("image_width"), row.i("image_height")), (fp.width, fp.height), old_size, size);
    let changes = json!({ "image": { "from": row["storage_path"], "to": stored.storage_path, "label": label } });
    let _ = app.db.exec("INSERT INTO media_edit_history (media_id, editor_id, changes) VALUES ($1, $2, $3)", &[id.into(), uid(user).into(), changes.to_string().into()]).await;

    // The old picture and everything made from it.
    let still_used = old_path.is_empty() || old_path == stored.storage_path || app.db.opt("SELECT 1 AS x FROM media_items WHERE storage_path=$1 LIMIT 1", &[old_path.as_str().into()]).await.is_some();
    let mut roots = crate::storage::roots();
    roots.extend(mf::hot_root());
    let up = app.settings.uploads_dir.clone();
    let up2 = up.clone();
    crate::util::blocking(move || {
        let up = up2;
        if !still_used && !old_path.starts_with("db://") && !old_path.contains("..") {
            for root in &roots {
                let _ = std::fs::remove_file(format!("{root}/{old_path}"));
            }
        }
        let sh = crate::video::shard(id);
        let p = format!("{id}_");
        for d in ["_extras_cache", "_watermark_cache"] {
            rm_prefix(&format!("{up}/{d}"), &p);
        }
        rm_prefix(&format!("{up}/_preview_cache/{sh}"), &p);
        for dir in crate::storage::dirs(&format!("_original_cache/{sh}")) {
            rm_prefix(&dir, &p);
        }
    });
    crate::ramcache::forget_prefix(&format!("{up}/_preview_cache/{}/{id}_", crate::video::shard(id)));
    crate::serve::clear_thumb_cache(app, id);
    crate::nocturne::palette::forget(app, id).await;
    // Thumbnails and previews of the new picture, ready before anyone asks.
    if let Some(fresh) = app.db.opt("SELECT * FROM media_items WHERE id=$1", &[id.into()]).await {
        let a = app.clone();
        tokio::spawn(async move { crate::jobs::warm_image_renditions(&a, &fresh, 10).await });
    }
    println!("[nyxframe] post {id}: image replaced ({label})");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_replace_images() {
        assert!(check_kind(Some("image"), "image").is_ok());
        assert!(check_kind(Some("video"), "image").is_err());
        assert!(check_kind(None, "image").is_err());
        assert!(check_kind(Some("image"), "video").is_err());
    }

    #[test]
    fn quota_counts_only_growth() {
        assert_eq!(added_bytes(1000, 5000), 4000);
        assert_eq!(added_bytes(5000, 1000), 0);
        assert_eq!(added_bytes(-1, 10), 10);
    }

    #[test]
    fn labels_say_what_changed() {
        assert_eq!(change_label((Some(1024), Some(768)), (Some(4096), Some(3072)), 1, 2), "1024×768 → 4096×3072");
        assert_eq!(change_label((None, None), (Some(800), Some(600)), 1, 2), "now 800×600");
        assert!(change_label((None, None), (None, None), 2048, 4096).contains('→'));
    }
}
