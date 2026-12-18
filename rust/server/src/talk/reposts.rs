//! Reposts: share someone's post on your channel with a short note. The
//! creator hears about it (unless they switched that off); it shows on your
//! channel as a "Reposts" row and on the post as a count.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

pub const MAX_NOTE: usize = 280;

/// POST /api/media/{id}/repost `{ note }` (again = update the note); DELETE removes it.
pub async fn repost(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("reposts") {
        return Err(Reply::err(503, "Reposts are switched off right now."));
    }
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let item = crate::guard::post(&req, id, Some(me)).await?;
    if item.s("visibility").as_deref() != Some("public") {
        return Err(Reply::err(400, "Only public posts can be reposted."));
    }
    let owner = item.i("user_id").unwrap_or(0);
    if owner == me {
        return Err(Reply::err(400, "That's your own post: pin it on your channel instead."));
    }
    req.app.rate_check(&format!("repost:{me}"), 60, 3600).await?;
    let note = crate::util::cut(req.js("note").unwrap_or_default().trim(), MAX_NOTE);
    let fresh = req
        .app
        .db
        .opt(
            "INSERT INTO reposts (user_id, media_id, note) VALUES ($1, $2, NULLIF($3, '')) ON CONFLICT (user_id, media_id) DO UPDATE SET note=EXCLUDED.note RETURNING (xmax = 0) AS fresh",
            &[me.into(), id.into(), note.as_str().into()],
        )
        .await
        .map(|r| r.b("fresh"))
        .unwrap_or(false);
    if fresh {
        crate::routes::notify::create(&req.app, owner, Some(me), "repost", Some(id), Some(if note.is_empty() { "Reposted your post" } else { &note })).await;
    }
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "reposted": true, "count": count(&req.app, id).await })))
}

pub async fn unrepost(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    if super::ready() {
        let _ = req.app.db.exec("DELETE FROM reposts WHERE user_id=$1 AND media_id=$2", &[uid(&user).into(), id.into()]).await;
    }
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "reposted": false, "count": count(&req.app, id).await })))
}

pub async fn count(app: &crate::app::App, media: i64) -> i64 {
    if !super::ready() {
        return 0;
    }
    app.db.opt("SELECT COUNT(*) AS n FROM reposts WHERE media_id=$1", &[media.into()]).await.and_then(|r| r.i("n")).unwrap_or(0)
}

/// The viewer's repost of a post (note), if any.
pub async fn mine(app: &crate::app::App, viewer: Option<i64>, media: i64) -> Option<String> {
    let v = viewer.filter(|_| super::ready())?;
    app.db.opt("SELECT COALESCE(note, '') AS note FROM reposts WHERE user_id=$1 AND media_id=$2", &[v.into(), media.into()]).await.and_then(|r| r.s("note"))
}

/// Someone's reposts the viewer may see, newest first, with the note on each row.
pub async fn for_profile(req: &Req, owner: i64, viewer: Option<i64>, limit: i64) -> Vec<Value> {
    if !super::ready() {
        return vec![];
    }
    let notes = req.app.db.all("SELECT media_id, note FROM reposts WHERE user_id=$1 ORDER BY created_at DESC LIMIT $2", &[owner.into(), limit.into()]).await;
    let ids: Vec<i64> = notes.iter().filter_map(|r| r.i("media_id")).collect();
    if ids.is_empty() {
        return vec![];
    }
    let list = ids.clone();
    let mut rows = crate::media::fetch_feed(req, viewer, move |q| Some(format!("m.id = ANY({})", q.bind(crate::db::P::IntArray(list)))), "m.id", limit, 0).await.unwrap_or_default();
    let adult = req.app.viewer_adult_allowed(viewer).await;
    rows.retain(|m| adult || !crate::util::tobool(m.get("is_adult")));
    rows.sort_by_key(|r| ids.iter().position(|i| Some(*i) == r.i("id")).unwrap_or(usize::MAX));
    for r in &mut rows {
        if let Some(n) = notes.iter().find(|n| n.i("media_id") == r.i("id")).and_then(|n| n.s("note")) {
            r["repost_note"] = json!(n);
        }
    }
    rows
}
