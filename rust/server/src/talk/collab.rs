//! Shared collections: the owner invites up to 20 friends; once they accept
//! they can add and remove posts (each still has to be visible to them).
//! Only the owner renames, deletes or invites.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

pub const MAX_MEMBERS: i64 = 20;

/// Owner or an accepted member.
pub async fn can_edit(app: &crate::app::App, collection: i64, user: i64) -> bool {
    let owner = app.db.opt("SELECT user_id FROM media_collections WHERE id=$1", &[collection.into()]).await.and_then(|r| r.i("user_id"));
    if owner == Some(user) {
        return true;
    }
    super::ready() && app.db.opt("SELECT 1 AS x FROM collection_members WHERE collection_id=$1 AND user_id=$2 AND accepted_at IS NOT NULL", &[collection.into(), user.into()]).await.is_some()
}

/// POST /api/collections/{collection_id}/members `{ user_id }`: invite a friend.
pub async fn invite(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("shared_collections") {
        return Err(Reply::err(503, "Shared collections are switched off right now."));
    }
    req.app.rate_check(&format!("coll-invite:{me}"), 40, 3600).await?;
    let cid = req.pi("collection_id").ok_or_else(|| Reply::err(404, "Collection not found."))?;
    let c = req.app.db.opt("SELECT name FROM media_collections WHERE id=$1 AND user_id=$2", &[cid.into(), me.into()]).await.ok_or_else(|| Reply::err(404, "Collection not found."))?;
    let other = match req.json.get("user_id").and_then(Value::as_i64) {
        Some(u) => u,
        None => {
            let name = req.js("username").unwrap_or_default();
            let name = crate::util::cut(name.trim().trim_start_matches('@'), 40);
            req.app.db.opt("SELECT id FROM users WHERE LOWER(username)=LOWER($1)", &[name.into()]).await.and_then(|r| r.i("id")).ok_or_else(|| Reply::err(400, "No one by that name."))?
        }
    };
    let friends = req
        .app
        .db
        .opt("SELECT 1 AS x FROM friend_requests WHERE status='accepted' AND ((requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1))", &[me.into(), other.into()])
        .await
        .is_some();
    if !friends {
        return Err(Reply::err(400, "You can share a collection with friends."));
    }
    let n = req.app.db.opt("SELECT COUNT(*) AS n FROM collection_members WHERE collection_id=$1", &[cid.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if n >= MAX_MEMBERS {
        return Err(Reply::err(400, format!("A collection can be shared with {MAX_MEMBERS} people.")));
    }
    let _ = req.app.db.exec("INSERT INTO collection_members (collection_id, user_id, invited_by) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING", &[cid.into(), other.into(), me.into()]).await;
    crate::routes::notify::create(&req.app, other, Some(me), "collection_invite", None, Some(&format!("Add to \u{201c}{}\u{201d} with me|{cid}", c.s("name").unwrap_or_default()))).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// POST /api/collections/{collection_id}/join `{ accept }`: answer an invite (false also leaves).
pub async fn join(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    let cid = req.pi("collection_id").ok_or_else(|| Reply::err(404, "Collection not found."))?;
    if req.jb("accept") {
        let r = req.app.db.opt("UPDATE collection_members SET accepted_at=COALESCE(accepted_at, now()) WHERE collection_id=$1 AND user_id=$2 RETURNING 1 AS x", &[cid.into(), me.into()]).await;
        if r.is_none() {
            return Err(Reply::err(404, "No invite for this collection."));
        }
    } else {
        let _ = req.app.db.exec("DELETE FROM collection_members WHERE collection_id=$1 AND user_id=$2", &[cid.into(), me.into()]).await;
    }
    Ok(Reply::ok(json!({ "ok": true })))
}

/// DELETE /api/collections/{collection_id}/members/{user_id}: the owner removes someone.
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    let cid = req.pi("collection_id").ok_or_else(|| Reply::err(404, "Collection not found."))?;
    let other = req.pi("user_id").unwrap_or(0);
    let _ = req
        .app
        .db
        .exec("DELETE FROM collection_members cm USING media_collections c WHERE c.id=cm.collection_id AND c.user_id=$3 AND cm.collection_id=$1 AND cm.user_id=$2", &[cid.into(), other.into(), me.into()])
        .await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// GET /api/collections/{collection_id}/members
pub async fn members(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    let cid = req.pi("collection_id").ok_or_else(|| Reply::err(404, "Collection not found."))?;
    if !can_edit(&req.app, cid, me).await || !super::ready() {
        return Ok(Reply::ok(json!({ "members": [] })));
    }
    let rows = req
        .app
        .db
        .all("SELECT u.id, u.username, u.display_name, cm.accepted_at IS NOT NULL AS accepted FROM collection_members cm JOIN users u ON u.id=cm.user_id WHERE cm.collection_id=$1 ORDER BY cm.created_at", &[cid.into()])
        .await;
    Ok(Reply::ok(json!({ "members": rows })))
}

/// GET /api/me/shared-collections: collections others shared with you (and invites).
pub async fn shared_with_me(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if !super::ready() {
        return Ok(Reply::ok(json!({ "collections": [] })));
    }
    let rows = req
        .app
        .db
        .all(
            "SELECT c.id, c.name, u.username AS owner, cm.accepted_at IS NOT NULL AS accepted FROM collection_members cm JOIN media_collections c ON c.id=cm.collection_id JOIN users u ON u.id=c.user_id \
             WHERE cm.user_id=$1 ORDER BY cm.created_at DESC LIMIT 100",
            &[uid(&user).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "collections": rows })).header("Cache-Control", "private, no-store"))
}
