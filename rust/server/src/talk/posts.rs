//! Community posts: a short text, optionally one of your own pictures or
//! videos, optionally a poll (2-4 choices, open for up to 7 days), for
//! everyone, followers, friends or close friends. Shown on the channel's
//! Community tab and to followers on Home; votes are one per person.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

pub const MAX_BODY: usize = 1000;
pub const VIS: &[&str] = &["public", "followers", "friends", "close"];

/// Validated poll: `{ choices: [..], closes: unix }`.
pub fn clean_poll(v: Option<&Value>, now: i64) -> Result<Option<Value>, String> {
    let Some(p) = v.filter(|p| !p.is_null()) else { return Ok(None) };
    let choices: Vec<String> = p.get("choices").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(|c| crate::util::cut(c.trim(), 60)).filter(|c| !c.is_empty()).collect();
    if choices.is_empty() {
        return Ok(None);
    }
    if !(2..=4).contains(&choices.len()) {
        return Err("A poll has 2 to 4 choices.".into());
    }
    let days = p.get("days").and_then(Value::as_i64).unwrap_or(1).clamp(1, 7);
    Ok(Some(json!({ "choices": choices, "closes": now + days * 86_400 })))
}

/// Whether `viewer` may see a post with `vis` by `owner`.
pub async fn can_see(app: &crate::app::App, vis: &str, owner: i64, viewer: Option<i64>) -> bool {
    if vis == "close" {
        return viewer == Some(owner) || viewer.is_some_and(|_| true) && super::circle::is_close(app, owner, viewer.unwrap_or(0)).await;
    }
    crate::channel::can_see(app, vis, owner, viewer).await
}

/// POST /api/community `{ body, media_id?, poll?: { choices, days }, vis }`.
pub async fn create(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("community_posts") {
        return Err(Reply::err(503, "Community posts are switched off right now."));
    }
    if crate::watch::profiles::strict(&req.app, Some(me)).await {
        return Err(Reply::err(403, "Kids profiles can't post."));
    }
    req.app.rate_check(&format!("community:{me}"), 20, 3600).await?;
    let body = crate::util::cut(req.js("body").unwrap_or_default().trim(), MAX_BODY);
    let poll = clean_poll(req.json.get("poll"), crate::util::now()).map_err(|e| Reply::err(400, e))?;
    let media = req.json.get("media_id").and_then(Value::as_i64).filter(|m| *m > 0);
    if let Some(m) = media {
        let ok = req.app.db.opt("SELECT 1 AS x FROM media_items WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL", &[m.into(), me.into()]).await.is_some();
        if !ok {
            return Err(Reply::err(400, "Attach one of your own posts."));
        }
    }
    if body.is_empty() && poll.is_none() && media.is_none() {
        return Err(Reply::err(400, "Write something, add a picture or a poll."));
    }
    let vis = req.js("vis").filter(|v| VIS.contains(&v.as_str())).unwrap_or_else(|| "public".into());
    let row = req
        .app
        .db
        .opt(
            "INSERT INTO community_posts (user_id, body, media_id, poll, vis) VALUES ($1, $2, $3, $4, $5) RETURNING id",
            &[me.into(), body.as_str().into(), media.into(), poll.map(crate::db::P::Json).unwrap_or(crate::db::P::Null), vis.as_str().into()],
        )
        .await
        .ok_or_else(|| Reply::err(500, "Couldn't post."))?;
    let id = row.i("id").unwrap_or(0);
    // Followers hear about public posts (capped by the usual notification rules).
    if vis == "public" {
        let app = req.app.clone();
        let preview = crate::util::cut(&body, 120);
        tokio::spawn(async move {
            for f in app.db.all("SELECT follower_id FROM user_follows WHERE followed_id=$1 AND NOT COALESCE(notifications_muted, false) LIMIT 2000", &[me.into()]).await {
                if let Some(fid) = f.i("follower_id") {
                    crate::routes::notify::create(&app, fid, Some(me), "community", media, Some(&preview)).await;
                }
            }
        });
    }
    Ok(Reply::ok(json!({ "id": id })))
}

/// GET /api/users/{username}/community: what the viewer may see, newest first, with poll results.
pub async fn list(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    if super::off("community_posts") {
        return Ok(Reply::ok(json!({ "posts": [] })));
    }
    let owner = req.app.db.opt("SELECT id FROM users WHERE username=$1 AND banned_at IS NULL", &[crate::util::cut(req.p("username").trim(), 40).into()]).await.and_then(|r| r.i("id")).ok_or_else(|| Reply::err(404, "No such channel."))?;
    if let Some(v) = viewer {
        if crate::routes::notify::is_blocked_either_way(&req.app, v, owner).await {
            return Err(Reply::err(404, "No such channel."));
        }
    }
    Ok(Reply::ok(json!({ "posts": for_channel(&req, owner, viewer, 30).await })))
}

pub async fn for_channel(req: &Req, owner: i64, viewer: Option<i64>, limit: i64) -> Vec<Value> {
    if !super::ready() {
        return vec![];
    }
    let rows = req
        .app
        .db
        .all("SELECT id, body, media_id, poll, vis, created_at FROM community_posts WHERE user_id=$1 AND deleted_at IS NULL ORDER BY created_at DESC LIMIT $2", &[owner.into(), limit.into()])
        .await;
    let mut out = Vec::new();
    let now = crate::util::now();
    for mut r in rows {
        let vis = r.s("vis").unwrap_or_else(|| "public".into());
        if !can_see(&req.app, &vis, owner, viewer).await {
            continue;
        }
        // An attached post only when the viewer may see it.
        if let Some(m) = r.i("media_id") {
            let ok = match viewer {
                Some(v) => crate::guard::post_for(req, m, v).await,
                None => crate::media::fetch_by_id(req, m, None).await.is_some_and(|i| i.s("visibility").as_deref() == Some("public") && !crate::util::tobool(i.get("is_adult"))),
            };
            if ok {
                r["media_thumb"] = json!(format!("/api/media/{m}/thumb"));
            } else if let Some(o) = r.as_object_mut() {
                o.remove("media_id");
            }
        }
        let poll = crate::util::json_obj(r.get("poll"));
        if poll.get("choices").is_some() {
            let id = r.i("id").unwrap_or(0);
            let counts = req.app.db.all("SELECT choice, COUNT(*) AS n FROM community_votes WHERE post_id=$1 GROUP BY choice", &[id.into()]).await;
            let mine = match viewer {
                Some(v) => req.app.db.opt("SELECT choice FROM community_votes WHERE post_id=$1 AND user_id=$2", &[id.into(), v.into()]).await.and_then(|x| x.i("choice")),
                None => None,
            };
            let n = poll["choices"].as_array().map(Vec::len).unwrap_or(0);
            let tally: Vec<i64> = (0..n as i64).map(|c| counts.iter().find(|x| x.i("choice") == Some(c)).and_then(|x| x.i("n")).unwrap_or(0)).collect();
            let closed = poll["closes"].as_i64().unwrap_or(0) <= now;
            // Results show once you voted, when it closed, or to the creator.
            let show = mine.is_some() || closed || viewer == Some(owner);
            r["poll"] = json!({ "choices": poll["choices"], "closes": poll["closes"], "closed": closed, "my_choice": mine, "votes": if show { json!(tally) } else { Value::Null }, "total": tally.iter().sum::<i64>() });
        }
        out.push(r);
    }
    out
}

/// POST /api/community/{post_id}/vote `{ choice }`
pub async fn vote(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let me = uid(&user);
    if super::off("community_posts") {
        return Err(Reply::err(503, "Polls are switched off right now."));
    }
    req.app.rate_check(&format!("vote:{me}"), 120, 3600).await?;
    let id = req.pi("post_id").ok_or_else(|| Reply::err(404, "Post not found."))?;
    let p = req.app.db.opt("SELECT user_id, poll, vis FROM community_posts WHERE id=$1 AND deleted_at IS NULL", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Post not found."))?;
    let owner = p.i("user_id").unwrap_or(0);
    if !can_see(&req.app, &p.s("vis").unwrap_or_default(), owner, Some(me)).await || crate::routes::notify::is_blocked_either_way(&req.app, me, owner).await {
        return Err(Reply::err(404, "Post not found."));
    }
    let poll = crate::util::json_obj(p.get("poll"));
    let n = poll["choices"].as_array().map(Vec::len).unwrap_or(0) as i64;
    if n == 0 || poll["closes"].as_i64().unwrap_or(0) <= crate::util::now() {
        return Err(Reply::err(400, "This poll is closed."));
    }
    let choice = req.json.get("choice").and_then(Value::as_i64).filter(|c| (0..n).contains(c)).ok_or_else(|| Reply::err(400, "Pick a choice."))?;
    let _ = req
        .app
        .db
        .exec("INSERT INTO community_votes (post_id, user_id, choice) VALUES ($1, $2, $3) ON CONFLICT (post_id, user_id) DO UPDATE SET choice=EXCLUDED.choice", &[id.into(), me.into(), choice.into()])
        .await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// DELETE /api/community/{post_id}
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = req.pi("post_id").ok_or_else(|| Reply::err(404, "Post not found."))?;
    let _ = req.app.db.exec("UPDATE community_posts SET deleted_at=now() WHERE id=$1 AND user_id=$2", &[id.into(), uid(&user).into()]).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn polls_are_checked() {
        assert!(super::clean_poll(None, 0).unwrap().is_none());
        assert!(super::clean_poll(Some(&json!({ "choices": ["a"] })), 0).is_err());
        assert!(super::clean_poll(Some(&json!({ "choices": ["a", "b", "c", "d", "e"] })), 0).is_err());
        let p = super::clean_poll(Some(&json!({ "choices": [" a ", "b", ""], "days": 30 })), 100).unwrap().unwrap();
        assert_eq!(p["choices"], json!(["a", "b"]));
        assert_eq!(p["closes"], 100 + 7 * 86_400);
    }
}
