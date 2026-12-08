//! Play queue: "Add to queue" / "Play next" from any card, shared by every
//! device of a profile. Opening a queued video takes it off the queue; the
//! player's "Up next" plays the queue before anything else.

use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

pub const MAX_ITEMS: i64 = 200;

/// The queued ids in order (at most `limit`).
pub async fn ids(app: &crate::app::App, user: i64, profile: i64, limit: i64) -> Vec<i64> {
    app.db
        .all("SELECT media_id FROM play_queue WHERE user_id=$1 AND profile_id=$2 ORDER BY position LIMIT $3", &[user.into(), profile.into(), limit.into()])
        .await
        .iter()
        .filter_map(|r| r.i("media_id"))
        .collect()
}

/// Rows for `ids`, visible to the viewer, in the order of `ids`.
pub async fn rows_in_order(req: &Req, viewer: i64, ids: &[i64]) -> Vec<Value> {
    if ids.is_empty() {
        return Vec::new();
    }
    let list = ids.to_vec();
    let mut rows = crate::media::fetch_feed_unfiltered(req, Some(viewer), move |q| Some(format!("m.id = ANY({})", q.bind(P::IntArray(list)))), "m.id", ids.len() as i64, 0).await.unwrap_or_default();
    rows.sort_by_key(|r| ids.iter().position(|i| Some(*i) == r.i("id")).unwrap_or(usize::MAX));
    rows
}

/// The first queued video that isn't `current` (the player's next).
pub async fn next_after(req: &Req, viewer: i64, profile: i64, current: i64) -> Option<Value> {
    let ids: Vec<i64> = ids(&req.app, viewer, profile, 6).await.into_iter().filter(|i| *i != current).collect();
    rows_in_order(req, viewer, &ids).await.into_iter().find(|m| m.s("media_kind").as_deref() == Some("video") && !crate::util::tobool(m.get("locked")))
}

/// Takes a video off the queue (it was opened).
pub async fn consume(app: &crate::app::App, user: i64, profile: i64, media: i64) {
    let _ = app.db.exec("DELETE FROM play_queue WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &[user.into(), profile.into(), media.into()]).await;
}

/// GET /api/me/queue -> `{ media: [...] }`.
pub async fn list(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let ids = ids(&req.app, uid, prof.id, MAX_ITEMS).await;
    let rows = rows_in_order(&req, uid, &ids).await;
    Ok(Reply::ok(json!({ "media": rows, "count": ids.len() })).header("Cache-Control", "private, no-store"))
}

/// POST /api/me/queue `{ media_id, next? }`: adds at the end (or plays next).
pub async fn add(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = req.ji("media_id").filter(|i| *i > 0).ok_or_else(|| Reply::err(400, "media_id is required."))?;
    let item = crate::media::fetch_by_id(&req, id, Some(uid)).await;
    crate::media::ensure_visible(&req, item.as_ref(), Some(uid)).await?;
    let db = &req.app.db;
    let n = db.opt("SELECT COUNT(*) AS n FROM play_queue WHERE user_id=$1 AND profile_id=$2", &[uid.into(), prof.id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if n >= MAX_ITEMS {
        return Err(Reply::err(400, format!("Your queue holds up to {MAX_ITEMS} videos.")));
    }
    let next = req.jb("next");
    let pos_sql = if next {
        "(SELECT COALESCE(MIN(position), 1) - 1 FROM play_queue WHERE user_id=$1 AND profile_id=$2)"
    } else {
        "(SELECT COALESCE(MAX(position), 0) + 1 FROM play_queue WHERE user_id=$1 AND profile_id=$2)"
    };
    db.exec(
        &format!("INSERT INTO play_queue (user_id, profile_id, media_id, position) VALUES ($1, $2, $3, {pos_sql}) ON CONFLICT (user_id, profile_id, media_id) DO UPDATE SET position=EXCLUDED.position, added_at=now()"),
        &[uid.into(), prof.id.into(), id.into()],
    )
    .await
    .map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "queued": true, "next": next, "count": (n + 1).min(MAX_ITEMS) })))
}

/// DELETE /api/me/queue/{media_id}.
pub async fn remove(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = super::media_id(&req)?;
    consume(&req.app, uid, prof.id, id).await;
    Ok(Reply::ok(json!({ "removed": true })))
}

/// POST /api/me/queue/reorder `{ ids: [...] }` (the whole new order).
pub async fn reorder(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let ids: Vec<i64> = req.json.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).take(MAX_ITEMS as usize).collect()).unwrap_or_default();
    if ids.is_empty() {
        return Err(Reply::err(400, "ids is required."));
    }
    // One statement: each listed id gets its index as position.
    req.app
        .db
        .exec(
            "UPDATE play_queue q SET position = o.ord FROM unnest($3::bigint[]) WITH ORDINALITY AS o(id, ord) WHERE q.user_id=$1 AND q.profile_id=$2 AND q.media_id=o.id",
            &[uid.into(), prof.id.into(), P::IntArray(ids)],
        )
        .await
        .map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "saved": true })))
}

/// POST /api/me/queue/clear.
pub async fn clear(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let _ = req.app.db.exec("DELETE FROM play_queue WHERE user_id=$1 AND profile_id=$2", &[uid.into(), prof.id.into()]).await;
    Ok(Reply::ok(json!({ "cleared": true })))
}
