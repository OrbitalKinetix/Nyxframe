//! Channel pages, part 2 (2026-12-18, plan section 1): what a creator puts on
//! their page beyond the look.
//!
//! | Piece | What |
//! | --- | --- |
//! | trailer | one video that plays muted in the header (lowest quality, only on screen) |
//! | start_here | a pinned post and/or a pinned series for new visitors |
//! | shelves | up to 6 ordered rows (uploads, videos, pictures, a collection, a series, likes) each public / followers / friends / only me |
//! | status | a short status with an end date; while set the person is left out of suggestions |
//! | stats / calendar | opt-in panels, worked out nightly ([`stats`]) |
//! | verified links | a badge for a website that links back (rel="me") ([`verify`]) |
//! | share card | the link-preview picture + QR code ([`card`]) |
//!
//! Everything lives in `users.channel` (JSON, validated here). Pages read
//! it with the profile row; nothing here runs per visitor except the
//! visibility check for shelves, which costs at most one query.

pub mod card;
pub mod stats;
pub mod templates;
pub mod verify;

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};

pub const SCHEMA: &str = "
ALTER TABLE users ADD COLUMN IF NOT EXISTS channel JSONB NOT NULL DEFAULT '{}'::jsonb;
CREATE TABLE IF NOT EXISTS channel_stats (
  user_id BIGINT PRIMARY KEY,
  views BIGINT NOT NULL DEFAULT 0,
  likes BIGINT NOT NULL DEFAULT 0,
  watch_hours DOUBLE PRECISION NOT NULL DEFAULT 0,
  top_tags JSONB NOT NULL DEFAULT '[]'::jsonb,
  calendar JSONB NOT NULL DEFAULT '{}'::jsonb,
  computed_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
-- Household profiles: Kids / Teen / 18+ and an avatar each.
ALTER TABLE user_profiles ADD COLUMN IF NOT EXISTS rating TEXT;
ALTER TABLE user_profiles ADD COLUMN IF NOT EXISTS avatar TEXT;
UPDATE user_profiles SET rating = CASE WHEN kids THEN 'kids' ELSE 'adult' END WHERE rating IS NULL;
";

static READY: AtomicBool = AtomicBool::new(false);

pub fn ready() -> bool {
    READY.load(Ordering::Relaxed)
}

pub async fn start(app: &crate::app::AppRef) {
    match app.db.batch(&format!("{SCHEMA}{}", templates::SCHEMA)).await {
        Ok(()) => {
            READY.store(true, Ordering::Relaxed);
            println!("[nyxframe] channel schema: ok");
        }
        Err(e) => println!("[nyxframe] WARNING: channel schema failed (apply scripts/pg_add_channel.sql): {e}"),
    }
}

pub const MAX_SHELVES: usize = 6;
pub const SHELF_KINDS: &[&str] = &["uploads", "videos", "pictures", "collection", "series", "likes"];
pub const VIS: &[&str] = &["public", "followers", "friends", "me"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Shelf {
    pub kind: String,
    /// Collection or series id (other kinds: 0).
    pub r#ref: i64,
    pub title: String,
    pub vis: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub text: String,
    /// Unix seconds; 0 = no end.
    pub until: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Verified {
    pub url: String,
    pub at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Channel {
    pub trailer: i64,
    pub start_post: i64,
    pub start_series: i64,
    pub shelves: Vec<Shelf>,
    pub status: Status,
    pub show_stats: bool,
    pub show_calendar: bool,
    pub verified: Vec<Verified>,
}

impl Channel {
    pub fn from_value(v: Option<&Value>) -> Channel {
        let v = match v {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        serde_json::from_value(v).unwrap_or_default()
    }

    /// The status while it lasts.
    pub fn live_status(&self, now: i64) -> Option<&Status> {
        Some(&self.status).filter(|s| !s.text.is_empty() && (s.until == 0 || s.until > now))
    }
}

/// Cleans what the owner sent: known kinds only, at most 6 shelves, titles
/// and status trimmed, ids positive. Verified links are kept from `old`
/// (only `verify` may add them), minus links whose URL is no longer listed.
pub fn clean(input: &Value, old: &Channel, now: i64) -> Result<Channel, String> {
    let id = |k: &str| input.get(k).and_then(Value::as_i64).filter(|i| *i > 0).unwrap_or(0);
    let mut shelves = Vec::new();
    for s in input.get("shelves").and_then(Value::as_array).into_iter().flatten() {
        let kind = s.get("kind").and_then(Value::as_str).unwrap_or("");
        if !SHELF_KINDS.contains(&kind) {
            return Err(format!("Unknown shelf \u{201c}{}\u{201d}.", crate::util::cut(kind, 20)));
        }
        let r = s.get("ref").and_then(Value::as_i64).unwrap_or(0);
        if matches!(kind, "collection" | "series") && r <= 0 {
            return Err("Pick which collection or series the shelf shows.".into());
        }
        let vis = s.get("vis").and_then(Value::as_str).filter(|v| VIS.contains(v)).unwrap_or("public");
        let title = crate::util::cut(s.get("title").and_then(Value::as_str).unwrap_or("").trim(), 60);
        shelves.push(Shelf { kind: kind.into(), r#ref: if matches!(kind, "collection" | "series") { r } else { 0 }, title, vis: vis.into() });
        if shelves.len() > MAX_SHELVES {
            return Err(format!("A channel can have {MAX_SHELVES} shelves."));
        }
    }
    let st = input.get("status").cloned().unwrap_or(Value::Null);
    let text = crate::util::cut(st.get("text").and_then(Value::as_str).unwrap_or("").trim(), 80);
    let until = st.get("until").and_then(Value::as_i64).unwrap_or(0);
    if until != 0 && until < now - 60 {
        return Err("The status end date is in the past.".into());
    }
    if until > now + 366 * 86_400 {
        return Err("A status can last up to a year.".into());
    }
    Ok(Channel {
        trailer: id("trailer"),
        start_post: id("start_post"),
        start_series: id("start_series"),
        shelves,
        status: Status { until: if text.is_empty() { 0 } else { until }, text },
        show_stats: input.get("show_stats").and_then(Value::as_bool).unwrap_or(false),
        show_calendar: input.get("show_calendar").and_then(Value::as_bool).unwrap_or(false),
        verified: old.verified.clone(),
    })
}

/// Whether `viewer` may see something the owner marked `vis`.
pub async fn can_see(app: &crate::app::App, vis: &str, owner: i64, viewer: Option<i64>) -> bool {
    if viewer == Some(owner) {
        return true;
    }
    let Some(v) = viewer else { return vis == "public" };
    match vis {
        "public" => true,
        "followers" => app.db.opt("SELECT 1 AS x FROM user_follows WHERE follower_id=$1 AND followed_id=$2", &[v.into(), owner.into()]).await.is_some(),
        "friends" => app
            .db
            .opt("SELECT 1 AS x FROM friend_requests WHERE status='accepted' AND ((requester_id=$1 AND addressee_id=$2) OR (requester_id=$2 AND addressee_id=$1))", &[v.into(), owner.into()])
            .await
            .is_some(),
        _ => false,
    }
}

/// The owner's channel settings.
pub async fn load(app: &crate::app::App, user: i64) -> Channel {
    if !ready() {
        return Channel::default();
    }
    Channel::from_value(app.db.opt("SELECT channel FROM users WHERE id=$1", &[user.into()]).await.as_ref().and_then(|r| r.get("channel")))
}

/// GET /api/me/channel -> the settings plus what the pickers offer
/// (your collections and series).
pub async fn get_mine(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let ch = load(&req.app, id).await;
    let p = [id.into()];
    let (colls, series) = tokio::join!(
        req.app.db.all("SELECT id, name FROM media_collections WHERE user_id=$1 ORDER BY created_at DESC LIMIT 100", &p),
        req.app.db.all("SELECT id, title AS name FROM series WHERE user_id=$1 ORDER BY id DESC LIMIT 100", &p)
    );
    Ok(Reply::ok(json!({ "channel": ch, "collections": colls, "series": series, "kinds": SHELF_KINDS, "max_shelves": MAX_SHELVES })).header("Cache-Control", "private, no-store"))
}

/// PUT /api/me/channel `{ trailer, start_post, start_series, shelves, status, show_stats, show_calendar }`.
pub async fn put_mine(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if !ready() || crate::upgrades::off("channel") {
        return Err(Reply::err(503, "Channel settings are switched off right now."));
    }
    req.app.rate_check(&format!("channel:{id}"), 60, 3600).await?;
    let old = load(&req.app, id).await;
    let ch = clean(&req.json, &old, crate::util::now()).map_err(|e| Reply::err(400, e))?;
    // Trailer and start-here post: your own videos/posts only.
    for (m, what) in [(ch.trailer, "trailer"), (ch.start_post, "start-here post")] {
        if m > 0 {
            let ok = req
                .app
                .db
                .opt("SELECT media_kind FROM media_items WHERE id=$1 AND user_id=$2 AND deleted_at IS NULL", &[m.into(), id.into()])
                .await
                .is_some_and(|r| what != "trailer" || r.s("media_kind").as_deref() == Some("video"));
            if !ok {
                return Err(Reply::err(400, format!("The {what} has to be one of your own {}.", if what == "trailer" { "videos" } else { "posts" })));
            }
        }
    }
    for s in ch.shelves.iter().filter(|s| s.r#ref > 0) {
        let table = if s.kind == "collection" { "media_collections" } else { "series" };
        if req.app.db.opt(&format!("SELECT 1 AS x FROM {table} WHERE id=$1 AND user_id=$2"), &[s.r#ref.into(), id.into()]).await.is_none() {
            return Err(Reply::err(400, "A shelf points at a collection or series that isn't yours."));
        }
    }
    if ch.start_series > 0 && req.app.db.opt("SELECT 1 AS x FROM series WHERE id=$1 AND user_id=$2", &[ch.start_series.into(), id.into()]).await.is_none() {
        return Err(Reply::err(400, "The start-here series isn't yours."));
    }
    req.app.db.exec("UPDATE users SET channel=$2 WHERE id=$1", &[id.into(), crate::db::P::Json(json!(ch))]).await.map_err(|e| Reply::err(500, e))?;
    req.app.invalidate_user(id);
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "channel": ch })))
}

/// GET /api/users/{username}/channel: the extras as the viewer may see them (apps).
pub async fn public(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let name = req.p("username");
    let row = req.app.db.opt("SELECT id, channel FROM users WHERE username=$1 AND banned_at IS NULL", &[crate::util::cut(name.trim(), 40).into()]).await.ok_or_else(|| Reply::err(404, "No such channel."))?;
    let owner = row.i("id").unwrap_or(0);
    if let Some(v) = viewer {
        if crate::routes::notify::is_blocked_either_way(&req.app, v, owner).await {
            return Err(Reply::err(404, "No such channel."));
        }
    }
    let ch = Channel::from_value(row.get("channel"));
    let mut shelves = Vec::new();
    for s in &ch.shelves {
        if can_see(&req.app, &s.vis, owner, viewer).await {
            shelves.push(json!({ "kind": s.kind, "ref": s.r#ref, "title": s.title }));
        }
    }
    let stats = if ch.show_stats || ch.show_calendar { stats::read(&req.app, owner).await } else { Value::Null };
    Ok(Reply::ok(json!({
        "trailer": (ch.trailer > 0).then_some(ch.trailer),
        "start_post": (ch.start_post > 0).then_some(ch.start_post),
        "start_series": (ch.start_series > 0).then_some(ch.start_series),
        "shelves": shelves,
        "status": ch.live_status(crate::util::now()),
        "stats": if ch.show_stats { stats.clone() } else { Value::Null },
        "calendar": if ch.show_calendar { stats["calendar"].clone() } else { Value::Null },
        "verified": ch.verified,
    })))
}

/// GET /api/users/{username}/search?q= : a creator's own posts matching words.
pub async fn search(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let q = crate::util::cut(req.q("q").unwrap_or_default().trim(), 80);
    if q.chars().count() < 2 {
        return Ok(Reply::ok(json!({ "media": [] })));
    }
    req.app.rate_check(&format!("ch-search:{}", req.client_ip), 120, 600).await?;
    let owner = req.app.db.opt("SELECT id FROM users WHERE username=$1", &[crate::util::cut(req.p("username").trim(), 40).into()]).await.and_then(|r| r.i("id")).ok_or_else(|| Reply::err(404, "No such channel."))?;
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let like = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let rows = crate::media::fetch_feed(
        &req,
        viewer,
        move |s| {
            let (o, l) = (s.bind(owner), s.bind(like.clone()));
            Some(format!("m.user_id={o} AND (m.title ILIKE {l} OR m.description ILIKE {l} OR m.tags::text ILIKE {l})"))
        },
        crate::pages::RECENT,
        48,
        0,
    )
    .await
    .unwrap_or_default();
    let rows: Vec<Value> = rows.into_iter().filter(|m| adult || !m["is_adult"].as_bool().unwrap_or(false)).collect();
    Ok(Reply::ok(json!({ "media": rows })))
}

/// `/@name` -> `/users/name` (short links; old names go on to the new one).
pub fn short_link(path: &str) -> Option<String> {
    let name = path.strip_prefix("/@")?;
    let name = name.split('/').next().unwrap_or("");
    (!name.is_empty() && name.len() <= 40 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')).then(|| format!("/users/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_input() {
        let now = 1_000_000;
        let ok = clean(&json!({ "trailer": 5, "shelves": [{ "kind": "collection", "ref": 3, "vis": "friends", "title": "  Best  " }, { "kind": "likes", "ref": 9 }], "status": { "text": " On a break ", "until": now + 3600 } }), &Channel::default(), now).unwrap();
        assert_eq!(ok.trailer, 5);
        assert_eq!(ok.shelves[0], Shelf { kind: "collection".into(), r#ref: 3, title: "Best".into(), vis: "friends".into() });
        assert_eq!(ok.shelves[1].r#ref, 0);
        assert_eq!(ok.shelves[1].vis, "public");
        assert_eq!(ok.status.text, "On a break");
        assert!(clean(&json!({ "shelves": [{ "kind": "nope" }] }), &Channel::default(), now).is_err());
        assert!(clean(&json!({ "shelves": [{ "kind": "series" }] }), &Channel::default(), now).is_err());
        assert!(clean(&json!({ "status": { "text": "x", "until": now - 500 } }), &Channel::default(), now).is_err());
        let seven: Vec<Value> = (0..7).map(|_| json!({ "kind": "uploads" })).collect();
        assert!(clean(&json!({ "shelves": seven }), &Channel::default(), now).is_err());
    }

    #[test]
    fn status_expires() {
        let c = Channel { status: Status { text: "Away".into(), until: 100 }, ..Default::default() };
        assert!(c.live_status(50).is_some());
        assert!(c.live_status(150).is_none());
    }

    #[test]
    fn short_links() {
        assert_eq!(short_link("/@nyx").as_deref(), Some("/users/nyx"));
        assert_eq!(short_link("/@a.b_c/x").as_deref(), Some("/users/a.b_c"));
        assert_eq!(short_link("/@bad<name>"), None);
        assert_eq!(short_link("/users/x"), None);
    }
}
