//! Personal timestamp notes: private markers on a video's seek bar ("best
//! part", "recipe starts"), with an optional label, listed in Library →
//! Notes. Only the profile that made them sees them.

use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

const MAX_PER_VIDEO: i64 = 100;
const MAX_LABEL: usize = 200;

/// The profile's notes on one video, by time.
pub async fn for_media(app: &crate::app::App, user: i64, profile: i64, media: i64) -> Vec<Value> {
    app.db
        .all("SELECT id, at_seconds, label, created_at FROM media_notes WHERE user_id=$1 AND profile_id=$2 AND media_id=$3 ORDER BY at_seconds, id", &[user.into(), profile.into(), media.into()])
        .await
}

/// GET /api/media/{media_id}/notes.
pub async fn list(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = super::media_id(&req)?;
    Ok(Reply::ok(json!({ "notes": for_media(&req.app, uid, prof.id, id).await })).header("Cache-Control", "private, no-store"))
}

/// POST /api/media/{media_id}/notes `{ at, label? }`.
pub async fn add(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = super::media_id(&req)?;
    let at = req.json.get("at").and_then(Value::as_f64).filter(|t| t.is_finite() && *t >= 0.0 && *t < 86_400.0).ok_or_else(|| Reply::err(400, "at (seconds) is required."))?;
    let label = crate::util::cut(req.js("label").unwrap_or_default().trim(), MAX_LABEL);
    let item = crate::media::fetch_by_id(&req, id, Some(uid)).await;
    crate::media::ensure_visible(&req, item.as_ref(), Some(uid)).await?;
    let db = &req.app.db;
    let n = db.opt("SELECT COUNT(*) AS n FROM media_notes WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &[uid.into(), prof.id.into(), id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if n >= MAX_PER_VIDEO {
        return Err(Reply::err(400, format!("A video can hold {MAX_PER_VIDEO} notes.")));
    }
    let row = db
        .opt(
            "INSERT INTO media_notes (user_id, profile_id, media_id, at_seconds, label) VALUES ($1, $2, $3, $4, $5) RETURNING id, at_seconds, label, created_at",
            &[uid.into(), prof.id.into(), id.into(), at.into(), label.into()],
        )
        .await
        .ok_or_else(|| Reply::err(500, "Could not save the note."))?;
    Ok(Reply::ok(json!({ "note": row })))
}

/// PATCH /api/notes/{note_id} `{ label }` / DELETE /api/notes/{note_id}.
pub async fn update(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let nid = req.pi("note_id").ok_or_else(|| Reply::err(404, "No such note."))?;
    let label = crate::util::cut(req.js("label").unwrap_or_default().trim(), MAX_LABEL);
    let n = req.app.db.exec("UPDATE media_notes SET label=$4 WHERE id=$1 AND user_id=$2 AND profile_id=$3", &[nid.into(), uid.into(), prof.id.into(), label.into()]).await.unwrap_or(0);
    if n == 0 {
        return Err(Reply::err(404, "No such note."));
    }
    Ok(Reply::ok(json!({ "saved": true })))
}

pub async fn remove(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let nid = req.pi("note_id").ok_or_else(|| Reply::err(404, "No such note."))?;
    let n = req.app.db.exec("DELETE FROM media_notes WHERE id=$1 AND user_id=$2 AND profile_id=$3", &[nid.into(), uid.into(), prof.id.into()]).await.unwrap_or(0);
    if n == 0 {
        return Err(Reply::err(404, "No such note."));
    }
    Ok(Reply::ok(json!({ "removed": true })))
}

/// GET /api/me/notes?offset= -> every note of the profile, newest video first
/// (grouped per video by the clients).
pub async fn mine(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let offset = req.qi("offset").unwrap_or(0).max(0);
    let rows = all_notes(&req.app, uid, prof.id, 200, offset).await;
    Ok(Reply::ok(json!({ "notes": rows, "offset": offset })).header("Cache-Control", "private, no-store"))
}

pub async fn all_notes(app: &crate::app::App, user: i64, profile: i64, limit: i64, offset: i64) -> Vec<Value> {
    app.db
        .all(
            "SELECT n.id, n.media_id, n.at_seconds, n.label, n.created_at, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title \
             FROM media_notes n JOIN media_items m ON m.id=n.media_id AND m.deleted_at IS NULL \
             WHERE n.user_id=$1 AND n.profile_id=$2 ORDER BY n.created_at DESC LIMIT $3 OFFSET $4",
            &[user.into(), profile.into(), limit.into(), offset.into()],
        )
        .await
}
