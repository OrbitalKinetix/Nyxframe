//! Hide & mute: "Not interested" on a post, muted tags and muted creators.
//! Every feed (Home rows, Browse, categories, search, For You, Trending,
//! Up next) leaves them out for that profile; Settings lists them with
//! undo.
//!
//! What a profile hid is kept in memory (one lookup per profile per 10
//! minutes, refreshed on every change), so feeds of people who never hid
//! anything get no extra SQL at all.

use crate::app::App;
use crate::db::{J, P, Sql};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const TTL: Duration = Duration::from_secs(600);
const MAX_MUTED: i64 = 200;

#[derive(Default, Clone)]
pub struct Filters {
    pub hidden: bool,
    pub tags: Vec<String>,
    pub creators: Vec<i64>,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        !self.hidden && self.tags.is_empty() && self.creators.is_empty()
    }
}

static CACHE: LazyLock<Mutex<HashMap<(i64, i64), (Instant, Arc<Filters>)>>> = LazyLock::new(Default::default);

pub fn forget(user: i64, profile: i64) {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).remove(&(user, profile));
}

pub async fn filters(app: &App, user: i64, profile: i64) -> Arc<Filters> {
    if let Some((_, f)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&(user, profile)).filter(|(t, _)| t.elapsed() < TTL) {
        return f.clone();
    }
    let p = [user.into(), profile.into()];
    let (hidden, tags, creators) = tokio::join!(
        app.db.opt("SELECT 1 AS x FROM hidden_media WHERE user_id=$1 AND profile_id=$2 LIMIT 1", &p),
        app.db.all("SELECT tag FROM muted_tags WHERE user_id=$1 AND profile_id=$2", &p),
        app.db.all("SELECT creator_id FROM muted_creators WHERE user_id=$1 AND profile_id=$2", &p)
    );
    let f = Arc::new(Filters { hidden: hidden.is_some(), tags: tags.iter().filter_map(|r| r.s("tag")).collect(), creators: creators.iter().filter_map(|r| r.i("creator_id")).collect() });
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 5000 {
        c.retain(|_, (t, _)| t.elapsed() < TTL);
    }
    c.insert((user, profile), (Instant::now(), f.clone()));
    f
}

/// SQL clauses (on `m`, the media row) that leave out what the viewer's
/// profile hid or muted. Empty for visitors and for profiles with nothing hidden.
pub async fn clauses(app: &App, q: &mut Sql, viewer: Option<i64>) -> Vec<String> {
    let Some(v) = viewer else { return Vec::new() };
    let prof = super::profiles::active(app, Some(v)).await;
    let f = filters(app, v, prof.id).await;
    let mut c = Vec::new();
    if f.is_empty() {
        return c;
    }
    if f.hidden {
        let (u, p) = (q.bind(v), q.bind(prof.id));
        c.push(format!("NOT EXISTS (SELECT 1 FROM hidden_media hm WHERE hm.media_id=m.id AND hm.user_id={u} AND hm.profile_id={p})"));
    }
    if !f.creators.is_empty() {
        c.push(format!("NOT (m.user_id = ANY({}))", q.bind(P::IntArray(f.creators.clone()))));
    }
    if !f.tags.is_empty() {
        let arr = f.tags.iter().map(|t| q.bind(t.as_str())).collect::<Vec<_>>().join(",");
        c.push(format!("NOT COALESCE(NULLIF(m.tags, '')::jsonb ?| ARRAY[{arr}]::text[], false)"));
    }
    c
}

/// Drops hidden/muted posts from rows that were fetched another way
/// (similar posts, look-alikes): no SQL beyond the cached filters.
pub async fn retain(app: &App, viewer: Option<i64>, rows: &mut Vec<Value>) {
    let Some(v) = viewer else { return };
    let prof = super::profiles::active(app, Some(v)).await;
    let f = filters(app, v, prof.id).await;
    if f.is_empty() {
        return;
    }
    let hidden: Vec<i64> = if f.hidden {
        let ids: Vec<i64> = rows.iter().filter_map(|r| r.i("id")).collect();
        app.db
            .all("SELECT media_id FROM hidden_media WHERE user_id=$1 AND profile_id=$2 AND media_id = ANY($3)", &[v.into(), prof.id.into(), P::IntArray(ids)])
            .await
            .iter()
            .filter_map(|r| r.i("media_id"))
            .collect()
    } else {
        Vec::new()
    };
    rows.retain(|r| {
        let id = r.i("id").unwrap_or(0);
        let creator = r.i("user_id").unwrap_or(0);
        let tags = crate::util::json_list(r.get("tags"));
        let muted_tag = tags.as_array().is_some_and(|a| a.iter().any(|t| t.as_str().is_some_and(|t| f.tags.iter().any(|m| m.eq_ignore_ascii_case(t)))));
        !hidden.contains(&id) && !f.creators.contains(&creator) && !muted_tag
    });
}

fn clean_tag(t: &str) -> String {
    crate::util::cut(t.trim().trim_start_matches('#').to_lowercase().as_str(), 60)
}

/// POST /api/media/{media_id}/hide `{ undo? }`: "Not interested".
pub async fn hide_post(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = super::media_id(&req)?;
    let db = &req.app.db;
    if req.jb("undo") {
        let _ = db.exec("DELETE FROM hidden_media WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &[uid.into(), prof.id.into(), id.into()]).await;
    } else {
        db.exec("INSERT INTO hidden_media (user_id, profile_id, media_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING", &[uid.into(), prof.id.into(), id.into()]).await.map_err(|e| Reply::err(500, e))?;
        // A hidden post leaves the queue too.
        let _ = db.exec("DELETE FROM play_queue WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &[uid.into(), prof.id.into(), id.into()]).await;
    }
    forget(uid, prof.id);
    Ok(Reply::ok(json!({ "hidden": !req.jb("undo") })))
}

/// POST /api/me/muted-tags `{ tag, undo? }`.
pub async fn mute_tag(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let tag = clean_tag(&req.js("tag").unwrap_or_default());
    if tag.is_empty() {
        return Err(Reply::err(400, "Which tag?"));
    }
    let db = &req.app.db;
    if req.jb("undo") {
        let _ = db.exec("DELETE FROM muted_tags WHERE user_id=$1 AND profile_id=$2 AND tag=$3", &[uid.into(), prof.id.into(), tag.clone().into()]).await;
    } else {
        let n = db.opt("SELECT COUNT(*) AS n FROM muted_tags WHERE user_id=$1 AND profile_id=$2", &[uid.into(), prof.id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
        if n >= MAX_MUTED {
            return Err(Reply::err(400, format!("You can mute up to {MAX_MUTED} tags.")));
        }
        db.exec("INSERT INTO muted_tags (user_id, profile_id, tag) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING", &[uid.into(), prof.id.into(), tag.clone().into()]).await.map_err(|e| Reply::err(500, e))?;
    }
    forget(uid, prof.id);
    Ok(Reply::ok(json!({ "tag": tag, "muted": !req.jb("undo") })))
}

/// POST /api/me/muted-creators `{ creator_id, undo? }`.
pub async fn mute_creator(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let cid = req.ji("creator_id").filter(|c| *c > 0).ok_or_else(|| Reply::err(400, "Which creator?"))?;
    if cid == uid {
        return Err(Reply::err(400, "You can't mute yourself."));
    }
    let db = &req.app.db;
    if req.jb("undo") {
        let _ = db.exec("DELETE FROM muted_creators WHERE user_id=$1 AND profile_id=$2 AND creator_id=$3", &[uid.into(), prof.id.into(), cid.into()]).await;
    } else {
        db.exec("INSERT INTO muted_creators (user_id, profile_id, creator_id) SELECT $1, $2, $3 WHERE EXISTS (SELECT 1 FROM users WHERE id=$3) ON CONFLICT DO NOTHING", &[uid.into(), prof.id.into(), cid.into()])
            .await
            .map_err(|e| Reply::err(500, e))?;
    }
    forget(uid, prof.id);
    Ok(Reply::ok(json!({ "creator_id": cid, "muted": !req.jb("undo") })))
}

/// GET /api/me/hidden -> hidden posts, muted tags and creators (Settings, with undo).
pub async fn list(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let p = [uid.into(), prof.id.into()];
    let db = &req.app.db;
    let (posts, tags, creators) = tokio::join!(
        db.all(
            "SELECT h.media_id AS id, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title, m.media_kind, h.created_at FROM hidden_media h JOIN media_items m ON m.id=h.media_id \
             WHERE h.user_id=$1 AND h.profile_id=$2 ORDER BY h.created_at DESC LIMIT 200",
            &p
        ),
        db.all("SELECT tag, created_at FROM muted_tags WHERE user_id=$1 AND profile_id=$2 ORDER BY tag", &p),
        db.all(
            "SELECT c.creator_id AS id, u.username, u.display_name, c.created_at FROM muted_creators c JOIN users u ON u.id=c.creator_id WHERE c.user_id=$1 AND c.profile_id=$2 ORDER BY lower(u.username)",
            &p
        )
    );
    let posts: Vec<Value> = posts.into_iter().map(|mut r| {
        let id = r.i("id").unwrap_or(0);
        r["thumb_url"] = json!(format!("/api/media/{id}/thumb.webp?w=320"));
        r
    }).collect();
    Ok(Reply::ok(json!({ "posts": posts, "tags": tags, "creators": creators })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn tags_are_cleaned() {
        assert_eq!(super::clean_tag("  #Minecraft "), "minecraft");
    }
}
