//! Comment tools for creators: heart a comment, pin one to the top, and
//! hold comments for review (held words, restricted people). Slow mode and
//! followers-only reject instead. Mentions are capped at 20 notifications
//! an hour per person and only reach people who can see the post.

use super::prefs;
use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::notify;
use serde_json::{Value, json};

pub enum Verdict {
    Post,
    /// Saved but only the author and the creator see it until approved.
    Hold,
}

/// Rules the creator set for comments on their posts.
pub async fn check(req: &Req, owner: i64, author: i64, media_id: i64, text: &str) -> R<Verdict> {
    if super::off("comment_controls") || owner == author {
        return Ok(Verdict::Post);
    }
    let s = prefs::of(&req.app, owner).await;
    if s.comments_followers_only && req.app.db.opt("SELECT 1 AS x FROM user_follows WHERE follower_id=$1 AND followed_id=$2", &[author.into(), owner.into()]).await.is_none() {
        return Err(Reply::err(403, "Only followers can comment on this creator's posts."));
    }
    if s.comments_slow_secs > 0 {
        let recent = req
            .app
            .db
            .opt(
                "SELECT EXTRACT(EPOCH FROM (now() - MAX(created_at)))::bigint AS ago FROM media_comments WHERE media_id=$1 AND user_id=$2",
                &[media_id.into(), author.into()],
            )
            .await
            .and_then(|r| r.i("ago"));
        if let Some(ago) = recent.filter(|a| *a < s.comments_slow_secs) {
            return Err(Reply::err(429, format!("Slow mode is on: you can comment again in {} s.", s.comments_slow_secs - ago)));
        }
    }
    let restricted = req.app.db.opt("SELECT 1 AS x FROM user_blocks WHERE blocker_id=$1 AND blocked_id=$2 AND kind='restrict'", &[owner.into(), author.into()]).await.is_some();
    if restricted || s.held_word(text).is_some() {
        return Ok(Verdict::Hold);
    }
    Ok(Verdict::Post)
}

/// Mention notifications: visible post, no block, 20 an hour per sender.
pub async fn may_mention(req: &Req, from: i64, to: i64, media_id: i64) -> bool {
    if notify::is_blocked_either_way(&req.app, from, to).await {
        return false;
    }
    if super::ready() && !crate::guard::post_for(req, media_id, to).await {
        return false;
    }
    req.app.rate_check(&format!("mention-out:{from}"), 20, 3600).await.is_ok()
}

async fn comment_and_owner(req: &Req) -> R<(i64, i64, i64, i64)> {
    let cid = req.pi("comment_id").ok_or_else(|| Reply::err(404, "Comment not found."))?;
    let r = req
        .app
        .db
        .opt("SELECT cm.id, cm.media_id, cm.user_id, m.user_id AS owner FROM media_comments cm JOIN media_items m ON m.id=cm.media_id WHERE cm.id=$1", &[cid.into()])
        .await
        .ok_or_else(|| Reply::err(404, "Comment not found."))?;
    Ok((cid, r.i("media_id").unwrap_or(0), r.i("user_id").unwrap_or(0), r.i("owner").unwrap_or(0)))
}

/// POST /api/comments/{id}/heart: the creator's heart (toggle).
pub async fn heart(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("comment_hearts") {
        return Err(Reply::err(503, "Hearts are switched off right now."));
    }
    let (cid, media, author, owner) = comment_and_owner(&req).await?;
    if owner != me {
        return Err(Reply::err(403, "Only the creator can heart comments on this post."));
    }
    req.app.rate_check(&format!("heart:{me}"), 300, 3600).await?;
    let r = req
        .app
        .db
        .opt("UPDATE media_comments SET hearted_at = CASE WHEN hearted_at IS NULL THEN now() ELSE NULL END WHERE id=$1 RETURNING hearted_at IS NOT NULL AS on", &[cid.into()])
        .await;
    let on = r.map(|r| r.b("on")).unwrap_or(false);
    if on && author != me {
        notify::create(&req.app, author, Some(me), "comment_reaction", Some(media), Some("❤️ The creator loved your comment")).await;
    }
    Ok(Reply::ok(json!({ "hearted": on })))
}

/// POST /api/comments/{id}/pin: pin to the top of the post (toggle; one per post).
pub async fn pin(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("comment_pins") {
        return Err(Reply::err(503, "Pinning is switched off right now."));
    }
    let (cid, media, _, owner) = comment_and_owner(&req).await?;
    if owner != me {
        return Err(Reply::err(403, "Only the creator can pin comments on this post."));
    }
    let r = req
        .app
        .db
        .opt("UPDATE media_items SET pinned_comment_id = CASE WHEN pinned_comment_id=$2 THEN NULL ELSE $2 END WHERE id=$1 RETURNING pinned_comment_id", &[media.into(), cid.into()])
        .await;
    Ok(Reply::ok(json!({ "pinned": r.and_then(|r| r.i("pinned_comment_id")) == Some(cid) })))
}

/// GET /api/me/held-comments: comments waiting for you on your posts.
pub async fn held(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if !super::ready() {
        return Ok(Reply::ok(json!({ "comments": [] })));
    }
    let rows = req
        .app
        .db
        .all(
            "SELECT cm.id, cm.media_id, cm.body, cm.created_at, u.username, m.title FROM media_comments cm JOIN media_items m ON m.id=cm.media_id JOIN users u ON u.id=cm.user_id \
             WHERE m.user_id=$1 AND cm.held_at IS NOT NULL ORDER BY cm.created_at DESC LIMIT 100",
            &[uid(&user).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "comments": rows })).header("Cache-Control", "private, no-store"))
}

/// POST /api/comments/{id}/approve: shows a held comment to everyone.
pub async fn approve(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    let (cid, media, author, owner) = comment_and_owner(&req).await?;
    if owner != me {
        return Err(Reply::err(403, "Only the creator can approve comments on this post."));
    }
    let _ = req.app.db.exec("UPDATE media_comments SET held_at=NULL WHERE id=$1", &[cid.into()]).await;
    crate::nocturne::moments::forget(media);
    let _ = author;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// The comment list's extra columns and filter (held ones only for their
/// author and the creator), or nothing before the schema is in.
pub fn list_sql(viewer_bind: &str, owner_bind: &str) -> (String, String) {
    if !super::ready() {
        return (String::new(), String::new());
    }
    (
        ", cm.hearted_at IS NOT NULL AS hearted, cm.held_at IS NOT NULL AS held".into(),
        format!(" AND (cm.held_at IS NULL OR cm.user_id::text={viewer_bind} OR {owner_bind}::text={viewer_bind})"),
    )
}

/// Puts the pinned comment first and marks it.
pub fn pin_first(comments: &mut Vec<Value>, pinned: Option<i64>) {
    let Some(p) = pinned else { return };
    if let Some(i) = comments.iter().position(|c| c.i("id") == Some(p)) {
        let mut c = comments.remove(i);
        c["pinned"] = json!(true);
        comments.insert(0, c);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pinned_goes_first() {
        let mut v = vec![serde_json::json!({ "id": 1 }), serde_json::json!({ "id": 2 })];
        super::pin_first(&mut v, Some(2));
        assert_eq!(v[0]["id"], 2);
        assert_eq!(v[0]["pinned"], true);
    }
}
