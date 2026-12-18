//! Close friends, presence and watching together.
//!
//! - Close friends: a private list (up to 150) for community posts and
//!   channel shelves marked "close friends".
//! - Presence ("online", "watching <post>") is off until a person turns it
//!   on, and only friends see it.
//! - Friends watching now: friends with presence on who are on a video
//!   right now (from the "watching now" heartbeats), with a one-tap
//!   watch-party invite.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::json;

pub const MAX_CLOSE: i64 = 150;

pub async fn is_close(app: &crate::app::App, owner: i64, viewer: i64) -> bool {
    super::ready() && app.db.opt("SELECT 1 AS x FROM close_friends WHERE user_id=$1 AND friend_id=$2", &[owner.into(), viewer.into()]).await.is_some()
}

/// GET /api/me/close-friends
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if !super::ready() {
        return Ok(Reply::ok(json!({ "people": [] })));
    }
    let rows = req
        .app
        .db
        .all("SELECT u.id, u.username, u.display_name FROM close_friends c JOIN users u ON u.id=c.friend_id WHERE c.user_id=$1 ORDER BY u.username LIMIT 200", &[uid(&user).into()])
        .await;
    Ok(Reply::ok(json!({ "people": rows })).header("Cache-Control", "private, no-store"))
}

/// POST /api/me/close-friends `{ user_id, on }`: only friends can be close friends.
pub async fn set(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("close_friends") {
        return Err(Reply::err(503, "Close friends are switched off right now."));
    }
    req.app.rate_check(&format!("close:{me}"), 120, 3600).await?;
    let other = req.json.get("user_id").and_then(serde_json::Value::as_i64).ok_or_else(|| Reply::err(400, "Pick someone."))?;
    if req.jb("on") {
        let friends = req
            .app
            .db
            .opt("SELECT 1 AS x FROM friend_requests WHERE status='accepted' AND ((requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1))", &[me.into(), other.into()])
            .await
            .is_some();
        if !friends {
            return Err(Reply::err(400, "Close friends have to be friends first."));
        }
        let n = req.app.db.opt("SELECT COUNT(*) AS n FROM close_friends WHERE user_id=$1", &[me.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
        if n >= MAX_CLOSE {
            return Err(Reply::err(400, format!("Close friends can be up to {MAX_CLOSE} people.")));
        }
        let _ = req.app.db.exec("INSERT INTO close_friends (user_id, friend_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[me.into(), other.into()]).await;
    } else {
        let _ = req.app.db.exec("DELETE FROM close_friends WHERE user_id=$1 AND friend_id=$2", &[me.into(), other.into()]).await;
    }
    Ok(Reply::ok(json!({ "ok": true })))
}

/// GET /api/me/friends-watching: friends who share presence and are on a video now.
pub async fn friends_watching(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let rows = watching_now(&req.app, uid(&user)).await;
    Ok(Reply::ok(json!({ "friends": rows })).header("Cache-Control", "private, no-store"))
}

/// Friends who share presence and are on a public video right now.
pub async fn watching_now(app: &crate::app::App, me: i64) -> Vec<serde_json::Value> {
    if super::off("presence") {
        return vec![];
    }
    app
        .db
        .all(
            "SELECT u.id, u.username, u.display_name, a.media_id, m.title FROM friend_requests fr \
             JOIN users u ON u.id = CASE WHEN fr.requester_id=$1 THEN fr.addressee_id ELSE fr.requester_id END \
             JOIN media_active_viewers a ON a.viewer_key = 'user:' || u.id::text AND a.last_seen_at > now() - interval '90 seconds' \
             JOIN media_items m ON m.id=a.media_id AND m.deleted_at IS NULL AND m.visibility='public' \
             WHERE fr.status='accepted' AND (fr.requester_id=$1 OR fr.addressee_id=$1) AND u.social->>'presence' = 'true' \
             ORDER BY a.last_seen_at DESC LIMIT 20",
            &[me.into()],
        )
        .await
}

/// POST /api/me/party-invite `{ user_id, code, media_id }`: a notification with the party code.
pub async fn party_invite(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("party_invites") {
        return Err(Reply::err(503, "Invites are switched off right now."));
    }
    req.app.rate_check(&format!("party-invite:{me}"), 30, 3600).await?;
    let other = req.json.get("user_id").and_then(serde_json::Value::as_i64).ok_or_else(|| Reply::err(400, "Pick a friend."))?;
    let code = crate::util::cut(req.js("code").unwrap_or_default().trim(), 16);
    if code.is_empty() || !code.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(Reply::err(400, "Start a watch party first."));
    }
    let media = req.json.get("media_id").and_then(serde_json::Value::as_i64);
    if let Some(m) = media {
        if !crate::guard::post_for(&req, m, other).await {
            return Err(Reply::err(400, "They can't see this video."));
        }
    }
    crate::routes::notify::create(&req.app, other, Some(me), "party_invite", media, Some(&format!("Join my watch party: {code}"))).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// Presence for a profile: only when that person shares it and the viewer is a friend.
pub async fn presence_visible(app: &crate::app::App, owner: i64, viewer: Option<i64>) -> bool {
    let Some(v) = viewer else { return false };
    if v == owner {
        return true;
    }
    if !super::ready() || !super::prefs::of(app, owner).await.presence {
        return false;
    }
    app.db
        .opt("SELECT 1 AS x FROM friend_requests WHERE status='accepted' AND ((requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1))", &[v.into(), owner.into()])
        .await
        .is_some()
}

/// Creators whose posts look like the ones `user` liked lately (CLIP index,
/// localai.rs), most matches first, leaving out `skip`.
pub async fn look_alike_creators(app: &crate::app::App, user: i64, skip: &[i64], k: usize) -> Vec<i64> {
    if !crate::localai::search_ready() {
        return vec![];
    }
    let liked: Vec<i64> = app
        .db
        .all("SELECT media_id FROM media_likes WHERE user_id=$1 ORDER BY created_at DESC LIMIT 6", &[user.into()])
        .await
        .iter()
        .filter_map(|r| r.i("media_id"))
        .collect();
    if liked.is_empty() {
        return vec![];
    }
    let near: Vec<i64> = tokio::task::spawn_blocking(move || liked.iter().flat_map(|id| crate::localai::neighbours(*id, 15, 0.3)).map(|(i, _)| i).collect())
        .await
        .unwrap_or_default();
    if near.is_empty() {
        return vec![];
    }
    let rows = app
        .db
        .all(
            "SELECT m.user_id, COUNT(*) AS n FROM media_items m JOIN users u ON u.id=m.user_id AND u.public_profile AND u.banned_at IS NULL \
             WHERE m.id = ANY($1) AND m.deleted_at IS NULL AND m.visibility='public' AND m.user_id <> $2 \
               AND m.user_id NOT IN (SELECT followed_id FROM user_follows WHERE follower_id=$2) \
               AND m.user_id NOT IN (SELECT blocked_id FROM user_blocks WHERE blocker_id=$2) AND m.user_id NOT IN (SELECT blocker_id FROM user_blocks WHERE blocked_id=$2 AND kind='block') \
             GROUP BY m.user_id ORDER BY n DESC LIMIT 20",
            &[crate::db::P::IntArray(near), user.into()],
        )
        .await;
    rows.iter().filter_map(|r| r.i("user_id")).filter(|u| !skip.contains(u)).take(k).collect()
}
