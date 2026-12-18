//! Direct messages, part 2: emoji reactions, replying to a message, read
//! receipts only for people who turn them on, and quiet delivery (no
//! notification, folded away) for messages with your muted words or from
//! people you restricted. Video-at-a-moment cards are links
//! (`/media/<id>?t=<s>`) the website and apps draw as cards; the server
//! checks the recipient may see the post before it says so.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Map, Value, json};

/// Whether a new message from `from` to `to` arrives quietly.
pub async fn quiet(app: &crate::app::App, from: i64, to: i64, body: &str) -> bool {
    if super::off("dm_filters") {
        return false;
    }
    let s = super::prefs::of(app, to).await;
    if super::prefs::contains_word(&s.dm_muted_words, body).is_some() {
        return true;
    }
    app.db.opt("SELECT 1 AS x FROM user_blocks WHERE blocker_id=$1 AND blocked_id=$2 AND kind='restrict'", &[to.into(), from.into()]).await.is_some()
}

/// The reply target when it is a message of this conversation.
pub async fn reply_target(app: &crate::app::App, a: i64, b: i64, id: Option<i64>) -> Option<i64> {
    let id = id.filter(|i| *i > 0 && super::ready())?;
    app.db
        .opt("SELECT id FROM user_messages WHERE id=$1 AND ((sender_id=$2 AND recipient_id=$3) OR (sender_id=$3 AND recipient_id=$2))", &[id.into(), a.into(), b.into()])
        .await
        .and_then(|r| r.i("id"))
}

/// Adds reactions and the reply preview to a page of messages, and hides
/// `read_at` on your own messages unless the other person shares read receipts.
pub async fn decorate(app: &crate::app::App, viewer: i64, other: i64, rows: &mut [Value]) {
    if !super::ready() || rows.is_empty() {
        return;
    }
    let receipts = super::prefs::of(app, other).await.read_receipts;
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.i("id")).collect();
    let reacts = app.db.all("SELECT message_id, user_id, emoji FROM message_reactions WHERE message_id = ANY($1)", &[crate::db::P::IntArray(ids.clone())]).await;
    let reply_ids: Vec<i64> = rows.iter().filter_map(|r| r.i("reply_to_id")).collect();
    let replies = if reply_ids.is_empty() {
        vec![]
    } else {
        app.db.all("SELECT id, sender_id, left(body, 120) AS body FROM user_messages WHERE id = ANY($1)", &[crate::db::P::IntArray(reply_ids)]).await
    };
    for r in rows.iter_mut() {
        let id = r.i("id").unwrap_or(0);
        let mut counts = Map::new();
        let mut mine = None;
        for x in reacts.iter().filter(|x| x.i("message_id") == Some(id)) {
            let e = x.s("emoji").unwrap_or_default();
            let n = counts.get(&e).and_then(Value::as_i64).unwrap_or(0) + 1;
            counts.insert(e.clone(), json!(n));
            if x.i("user_id") == Some(viewer) {
                mine = Some(e);
            }
        }
        r["reactions"] = json!({ "counts": counts, "my_reaction": mine });
        if let Some(rt) = r.i("reply_to_id") {
            r["reply_to"] = replies.iter().find(|x| x.i("id") == Some(rt)).cloned().unwrap_or(Value::Null);
        }
        if r.i("sender_id") == Some(viewer) && !receipts {
            if let Some(o) = r.as_object_mut() {
                o.remove("read_at");
            }
        }
    }
}

/// POST /api/messages/react/{message_id} `{ emoji }` (same emoji again removes it).
pub async fn react(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("dm_reactions") {
        return Err(Reply::err(503, "Reactions are switched off right now."));
    }
    req.app.rate_check(&format!("dm-react:{me}"), 300, 3600).await?;
    let id = req.pi("message_id").ok_or_else(|| Reply::err(404, "Message not found."))?;
    let emoji = crate::util::cut(req.js("emoji").unwrap_or_default().trim(), 16);
    if emoji.is_empty() {
        return Err(Reply::err(400, "Pick an emoji."));
    }
    let m = req
        .app
        .db
        .opt("SELECT sender_id, recipient_id FROM user_messages WHERE id=$1 AND (sender_id=$2 OR recipient_id=$2)", &[id.into(), me.into()])
        .await
        .ok_or_else(|| Reply::err(404, "Message not found."))?;
    let same = req.app.db.opt("SELECT emoji FROM message_reactions WHERE message_id=$1 AND user_id=$2", &[id.into(), me.into()]).await.and_then(|r| r.s("emoji")).as_deref() == Some(emoji.as_str());
    if same {
        let _ = req.app.db.exec("DELETE FROM message_reactions WHERE message_id=$1 AND user_id=$2", &[id.into(), me.into()]).await;
    } else {
        let _ = req
            .app
            .db
            .exec("INSERT INTO message_reactions (message_id, user_id, emoji) VALUES ($1, $2, $3) ON CONFLICT (message_id, user_id) DO UPDATE SET emoji=EXCLUDED.emoji, created_at=now()", &[id.into(), me.into(), emoji.as_str().into()])
            .await;
    }
    let other = if m.i("sender_id") == Some(me) { m.i("recipient_id") } else { m.i("sender_id") }.unwrap_or(0);
    crate::sync::hub::emit(other, "messages", json!({}));
    Ok(Reply::ok(json!({ "emoji": if same { Value::Null } else { json!(emoji) } })))
}

/// GET /api/messages/card?media_id=&t=&to= : what a shared video card may show the recipient.
pub async fn card(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    let id = req.qi("media_id").unwrap_or(0);
    let item = crate::guard::post(&req, id, Some(me)).await?;
    Ok(Reply::ok(json!({
        "id": id,
        "title": item["title"],
        "thumb_url": format!("/api/media/{id}/thumb"),
        "t": req.qi("t").unwrap_or(0).max(0),
        "duration": item["duration_seconds"],
    })))
}
