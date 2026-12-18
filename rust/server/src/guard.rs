//! One answer to "may this person see this post?" for every feature added
//! from 2026-12-18 on (handoff, mentions, reposts, presence, downloads,
//! comment dots, shared collections...): not deleted, not private unless
//! theirs, not scheduled for later, no 18+ for accounts or profiles that
//! can't see it, and nothing between two people who blocked each other.
//! Keeping it in one place means a new feature can't forget a rule.

use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::Value;

/// The post row when `viewer` may see it, else the reply to send.
pub async fn post(req: &Req, media_id: i64, viewer: Option<i64>) -> R<Value> {
    let item = crate::media::fetch_by_id(req, media_id, viewer).await;
    crate::media::ensure_visible(req, item.as_ref(), viewer).await?;
    let item = item.ok_or_else(|| Reply::err(404, "Media not found."))?;
    let owner = viewer.is_some() && item.i("user_id") == viewer;
    if !owner && item["is_adult"].as_bool().unwrap_or(false) && !req.app.viewer_adult_allowed(viewer).await {
        return Err(Reply::err(403, "This post is for adults."));
    }
    if let (Some(v), Some(o)) = (viewer, item.i("user_id")) {
        if !owner && crate::routes::notify::is_blocked_either_way(&req.app, v, o).await {
            return Err(Reply::err(404, "Media not found."));
        }
    }
    Ok(item)
}

/// Whether `other` may see the post (for things sent *to* someone: a
/// mention, a handoff, a shared card in a message). Uses the other
/// person's own adult setting, never the sender's.
pub async fn post_for(req: &Req, media_id: i64, other: i64) -> bool {
    let Some(item) = crate::media::fetch_by_id(req, media_id, Some(other)).await else { return false };
    if !item["deleted_at"].is_null() {
        return false;
    }
    let owner = item.i("user_id") == Some(other);
    if owner {
        return true;
    }
    if item.s("visibility").as_deref() == Some("private") {
        return false;
    }
    if item["is_adult"].as_bool().unwrap_or(false) {
        let ok = req.app.get_user(other).await.is_some_and(|u| !u["age_verified_at"].is_null() && crate::util::tobool(u.get("adult_content_consent")));
        if !ok {
            return false;
        }
    }
    match item.i("user_id") {
        Some(o) => !crate::routes::notify::is_blocked_either_way(&req.app, other, o).await,
        None => true,
    }
}
