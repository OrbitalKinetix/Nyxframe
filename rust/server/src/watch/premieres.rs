//! Premieres: an uploader schedules a video's release; until then its page
//! is a countdown (anyone can ask to be reminded), and at the time the
//! server opens a watch-party room playing it from the top, so everyone
//! who comes watches the same moment with live chat. Reminders go out as
//! notifications and web pushes when it starts.
//!
//! Stored as `media_items.premiere` + the existing `publish_at` (the post
//! stays out of every feed until then, like any scheduled post).

use crate::app::{App, AppRef, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

/// The premiere state of a post: Some((starts at, unix s), seconds until) while scheduled or live.
pub struct Info {
    pub id: i64,
    pub user_id: i64,
    pub title: String,
    pub at: f64,
    pub until: f64,
    pub duration: f64,
    pub public: bool,
}

pub async fn info(app: &App, id: i64) -> Option<Info> {
    let r = app
        .db
        .opt(
            "SELECT id, user_id, COALESCE(NULLIF(title, ''), 'Untitled') AS title, extract(epoch FROM publish_at)::float8 AS at, extract(epoch FROM publish_at - now())::float8 AS until, \
             COALESCE(duration_seconds, 0)::float8 AS duration, visibility <> 'private' AS public FROM media_items WHERE id=$1 AND premiere AND publish_at IS NOT NULL AND deleted_at IS NULL",
            &[id.into()],
        )
        .await?;
    Some(Info { id, user_id: r.i("user_id")?, title: r.s("title")?, at: r.f("at")?, until: r.f("until")?, duration: r.f("duration").unwrap_or(0.0), public: r.b("public") })
}

/// The room of a premiere that is on now (the watch page joins it).
pub async fn live_room(app: &App, id: i64) -> Option<String> {
    let i = info(app, id).await?;
    let over = i.duration > 0.0 && -i.until > i.duration + 60.0;
    if i.until > 0.0 || over || -i.until > 6.0 * 3600.0 {
        return None;
    }
    crate::nocturne::party::server_room_of(id).or_else(|| crate::nocturne::party::server_room(id, &i.title, i.at * 1000.0))
}

/// Upcoming public premieres (next 14 days) for the Home row and the apps.
pub async fn upcoming(app: &App, limit: i64) -> Vec<Value> {
    app.db
        .all(
            "SELECT m.id, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title, extract(epoch FROM m.publish_at)::float8 AS at, u.username, \
             CASE WHEN u.public_profile THEN u.display_name ELSE u.username END AS display_name, \
             (SELECT COUNT(*) FROM premiere_reminders r WHERE r.media_id=m.id) AS reminders FROM media_items m JOIN users u ON u.id=m.user_id \
             WHERE m.premiere AND m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false AND m.publish_at > now() - interval '2 hours' AND m.publish_at < now() + interval '14 days' \
             ORDER BY m.publish_at LIMIT $1",
            &[limit.into()],
        )
        .await
        .into_iter()
        .map(|mut r| {
            let id = r.i("id").unwrap_or(0);
            r["thumb_url"] = json!(format!("/api/media/{id}/thumb.webp?w=640"));
            r["url"] = json!(format!("/media/{id}"));
            r
        })
        .collect()
}

/// GET /api/premieres.
pub async fn list(req: Req) -> R<Reply> {
    Ok(Reply::ok(json!({ "premieres": upcoming(&req.app, 30).await, "server_now": crate::nocturne::now_ms() / 1000.0 })).header("Cache-Control", "public, max-age=30"))
}

/// GET /api/media/{media_id}/premiere -> `{ at, until, live, party, reminded }`.
pub async fn state(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    let i = info(&req.app, id).await.ok_or_else(|| Reply::err(404, "This video isn't a premiere."))?;
    let viewer = req.viewer().await;
    if !i.public && viewer != Some(i.user_id) {
        return Err(Reply::err(404, "This video isn't a premiere."));
    }
    let reminded = match viewer {
        Some(v) => req.app.db.opt("SELECT 1 AS x FROM premiere_reminders WHERE media_id=$1 AND user_id=$2", &[id.into(), v.into()]).await.is_some(),
        None => false,
    };
    let party = live_room(&req.app, id).await;
    Ok(Reply::ok(json!({ "id": id, "title": i.title, "at": i.at, "until": i.until.max(0.0), "live": party.is_some(), "party": party, "reminded": reminded, "server_now": crate::nocturne::now_ms() / 1000.0 })))
}

/// POST /api/media/{media_id}/premiere `{ at: unix seconds }` or `{ off: true }` (the uploader).
pub async fn schedule(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = super::media_id(&req)?;
    let row = req.app.db.opt("SELECT user_id, media_kind FROM media_items WHERE id=$1 AND deleted_at IS NULL", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Media not found."))?;
    if row.i("user_id") != Some(uid(&user)) {
        return Err(Reply::err(403, "Only the uploader can schedule a premiere."));
    }
    if row.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Premieres are for videos."));
    }
    if req.jb("off") {
        // No longer a premiere (the publish time stays as it is).
        let _ = req.app.db.exec("UPDATE media_items SET premiere=false WHERE id=$1", &[id.into()]).await;
        crate::pages::mark_pages_stale();
        return Ok(Reply::ok(json!({ "premiere": false })));
    }
    let now = crate::nocturne::now_ms() / 1000.0;
    let at = req.json.get("at").and_then(Value::as_f64).filter(|a| a.is_finite()).ok_or_else(|| Reply::err(400, "at (a time) is required."))?;
    if at < now + 120.0 || at > now + 30.0 * 86400.0 {
        return Err(Reply::err(400, "Pick a time between 2 minutes and 30 days from now."));
    }
    req.app
        .db
        .exec("UPDATE media_items SET premiere=true, publish_at=to_timestamp($2)::timestamp WHERE id=$1", &[id.into(), at.into()])
        .await
        .map_err(|e| Reply::err(500, e))?;
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "premiere": true, "at": at })))
}

/// POST /api/media/{media_id}/premiere/remind `{ undo? }`.
pub async fn remind(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = super::media_id(&req)?;
    let i = info(&req.app, id).await.filter(|i| i.public && i.until > 0.0).ok_or_else(|| Reply::err(404, "This premiere has started or doesn't exist."))?;
    let p = [i.id.into(), uid(&user).into()];
    if req.jb("undo") {
        let _ = req.app.db.exec("DELETE FROM premiere_reminders WHERE media_id=$1 AND user_id=$2", &p).await;
    } else {
        let _ = req.app.db.exec("INSERT INTO premiere_reminders (media_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &p).await;
    }
    Ok(Reply::ok(json!({ "reminded": !req.jb("undo") })))
}

/// Job `premieres` (every 20 s): opens the room of a premiere that's
/// starting and sends its reminders.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if !app.db.table_exists("premiere_reminders").await {
        return None;
    }
    let starting = app
        .db
        .all(
            "SELECT id, user_id, COALESCE(NULLIF(title, ''), 'Untitled') AS title, extract(epoch FROM publish_at)::float8 AS at FROM media_items \
             WHERE premiere AND deleted_at IS NULL AND publish_at <= now() + interval '5 seconds' AND publish_at > now() - interval '10 minutes'",
            &[],
        )
        .await;
    let (mut sent, mut opened) = (0, 0);
    for m in &starting {
        let (id, at) = (m.i("id").unwrap_or(0), m.f("at").unwrap_or(0.0));
        if crate::nocturne::party::server_room_of(id).is_none() {
            crate::nocturne::party::server_room(id, &m.s("title").unwrap_or_default(), at * 1000.0);
            opened += 1;
        }
        let due = app.db.all("UPDATE premiere_reminders SET notified_at=now() WHERE media_id=$1 AND notified_at IS NULL RETURNING user_id", &[id.into()]).await;
        for r in due {
            if let Some(u) = r.i("user_id") {
                crate::routes::notify::create(&app, u, m.i("user_id"), "premiere", Some(id), None).await;
                sent += 1;
            }
        }
    }
    if opened > 0 {
        // The post now shows in the feeds.
        crate::pages::mark_pages_stale();
    }
    (opened + sent > 0).then(|| json!({ "opened": opened, "reminders": sent }))
}
