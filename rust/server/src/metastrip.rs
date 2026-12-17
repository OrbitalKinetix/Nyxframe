//! Picture metadata removal on the server: uploads (finalize) and a
//! backfill of pictures uploaded before it existed. The stripping itself is
//! `nyxframe_forms::metastrip` (the website runs it too, before sending).

/// The shared stripper, behind a safety net: a picture that trips it up is
/// kept as it was instead of taking the request down.
pub fn strip(data: &[u8], mime: &str) -> Option<Vec<u8>> {
    std::panic::catch_unwind(|| nyxframe_forms::metastrip::strip(data, mime)).ok().flatten()
}

/// Strips the file at `path` in place; its new size when anything changed.
/// Blocking (file I/O): call through `util::blocking`.
pub fn strip_file(path: &str, mime: &str) -> Option<u64> {
    let data = std::fs::read(path).ok()?;
    let out = strip(&data, mime)?;
    let tmp = format!("{path}.strip");
    std::fs::write(&tmp, &out).ok()?;
    if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    Some(out.len() as u64)
}

// ---- backfill --------------------------------------------------------------------------------
/// Pictures uploaded before stripping existed: 200 per pass, oldest first,
/// rewritten in place (same storage path; content_sha256 updated). The
/// position is kept in `<uploads>/_metastrip_cursor`; done when it passes
/// the newest picture. Posts whose uploader chose to keep metadata didn't
/// exist then, so every older picture is stripped.
pub async fn sweep(app: crate::app::AppRef) -> Option<serde_json::Value> {
    use crate::db::J;
    let cursor_file = format!("{}/_metastrip_cursor", app.settings.uploads_dir);
    let after: i64 = tokio::fs::read_to_string(&cursor_file).await.ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    if after < 0 {
        return None;
    }
    let rows = app
        .db
        .all(
            "SELECT id, storage_path, mime_type FROM media_items WHERE id > $1 AND media_kind='image' \
             AND mime_type IN ('image/jpeg','image/png','image/webp') ORDER BY id LIMIT 200",
            &[after.into()],
        )
        .await;
    if rows.is_empty() {
        let _ = tokio::fs::write(&cursor_file, "-1").await;
        return Some(serde_json::json!({ "done": true }));
    }
    let (mut stripped, mut last) = (0usize, after);
    for r in &rows {
        last = r.i("id").unwrap_or(last);
        let (Some(sp), Some(mime)) = (r.s("storage_path"), r.s("mime_type")) else { continue };
        let Some(path) = crate::media_files::legacy_upload_path(&app.settings.uploads_dir, &sp) else { continue };
        let p = path.clone();
        if crate::util::blocking(move || strip_file(&p, &mime)).is_none() {
            continue;
        }
        stripped += 1;
        crate::ramcache::forget(&path);
        let size = crate::media_files::file_size(&path) as i64;
        if let Some(sha) = crate::media_files::sha256_file(&path).await {
            let _ = app.db.exec("UPDATE media_items SET content_sha256=$1, file_size=$2 WHERE storage_path=$3", &[sha.into(), size.into(), sp.as_str().into()]).await;
        }
    }
    let _ = tokio::fs::write(&cursor_file, last.to_string()).await;
    Some(serde_json::json!({ "checked": rows.len(), "stripped": stripped, "through_id": last }))
}
