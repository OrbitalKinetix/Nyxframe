//! Apple TV endpoints.
//!
//! - **Sign in with a code** (device link): the TV asks for a short code and
//!   shows it with a QR code; the viewer approves it on a phone or computer
//!   where they are already signed in (`/link`, or the iPhone app), and the
//!   TV's poll picks up a session. Nothing is typed with the Siri Remote and
//!   two-factor was already passed on the approving device. Codes live in
//!   memory for 10 minutes (a restart only means asking for a new one).
//! - **Home in one call** (`/api/tv/home`): every shelf of the TV's Home
//!   screen, built in parallel here instead of 5 + 10 sequential requests
//!   from the TV.
//! - **Unread counts in one call** (`/api/me/unread`): notifications and
//!   messages as two counts, instead of the count plus the whole thread
//!   list every 45 s.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::pages::{self, Head, api};
use crate::routes::{browse as brw, media_actions as ma};
use maud::html;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

// ---- device link ----------------------------------------------------------------------------------
const LINK_TTL: Duration = Duration::from_secs(600);
const POLL_INTERVAL: Duration = Duration::from_secs(2);
const MAX_PENDING: usize = 2000;
/// No vowels (no words), no 0/O/1/I.
const CODE_ALPHABET: &[u8] = b"BCDFGHJKLMNPQRSTVWXZ23456789";

struct Pending {
    user_code: String,
    device: String,
    created: Instant,
    last_poll: Option<Instant>,
    approved_by: Option<i64>,
}

static LINKS: LazyLock<Mutex<HashMap<String, Pending>>> = LazyLock::new(Default::default);

fn links() -> std::sync::MutexGuard<'static, HashMap<String, Pending>> {
    let mut m = LINKS.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|_, p| p.created.elapsed() < LINK_TTL);
    m
}

fn new_user_code() -> String {
    (0..8).map(|_| CODE_ALPHABET[rand::random_range(0..CODE_ALPHABET.len())] as char).collect()
}

/// "abcd-efgh", "ABCD EFGH" -> "ABCDEFGH".
pub fn normalize_code(text: &str) -> String {
    text.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// "ABCDEFGH" -> "ABCD-EFGH".
pub fn display_code(code: &str) -> String {
    if code.len() == 8 { format!("{}-{}", &code[..4], &code[4..]) } else { code.to_string() }
}

/// `POST /api/auth/device/start` {device?}: a code for this TV.
pub async fn device_start(req: Req) -> R<Reply> {
    req.app.rate_check(&format!("devlink:{}", req.client_ip), 20, 600).await?;
    let device = crate::util::cut(req.js("device").unwrap_or_else(|| "Apple TV".into()).trim(), 40).to_string();
    let device_code = crate::auth::random_hex(32);
    let user_code = {
        let mut m = links();
        if m.len() >= MAX_PENDING {
            return Err(Reply::err(503, "Too many sign-ins waiting. Try again in a minute.").header("Retry-After", "30"));
        }
        let mut code = new_user_code();
        while m.values().any(|p| p.user_code == code) {
            code = new_user_code();
        }
        m.insert(device_code.clone(), Pending { user_code: code.clone(), device, created: Instant::now(), last_poll: None, approved_by: None });
        code
    };
    let origin = req.origin();
    Ok(Reply::ok(json!({
        "device_code": device_code,
        "user_code": display_code(&user_code),
        "verify_url": format!("{origin}/link"),
        "verify_url_complete": format!("{origin}/link?code={user_code}"),
        // The website's "Sign in with your phone" draws this.
        "qr_svg": if req.jb("web") { crate::upload_more::qr_svg(&format!("{origin}/link?code={user_code}")) } else { None },
        "expires_in": LINK_TTL.as_secs(),
        "interval": POLL_INTERVAL.as_secs(),
    }))
    .header("Cache-Control", "no-store"))
}

/// `POST /api/auth/device/poll` {device_code}: "pending", "slow_down",
/// "expired", or "approved" with the session token and user.
pub async fn device_poll(req: Req) -> R<Reply> {
    let device_code = req.js("device_code").unwrap_or_default();
    let approved = {
        let mut m = links();
        let Some(p) = m.get_mut(&device_code) else {
            return Ok(Reply::ok(json!({ "status": "expired" })).header("Cache-Control", "no-store"));
        };
        if p.last_poll.is_some_and(|t| t.elapsed() < POLL_INTERVAL / 2) {
            return Ok(Reply::ok(json!({ "status": "slow_down" })).header("Cache-Control", "no-store"));
        }
        p.last_poll = Some(Instant::now());
        match p.approved_by {
            Some(id) => {
                m.remove(&device_code);
                id
            }
            None => return Ok(Reply::ok(json!({ "status": "pending" })).header("Cache-Control", "no-store")),
        }
    };
    let (user, banned) = req.app.get_user_ban(approved).await.ok_or_else(|| Reply::err(401, "That account no longer exists."))?;
    if banned {
        return Err(Reply::err(403, user.s("ban_reason").unwrap_or_else(|| "Your account has been suspended.".into())));
    }
    let _ = req.app.db.exec("UPDATE users SET last_login_at=now(), last_seen_at=now() WHERE id=$1", &[approved.into()]).await;
    req.app.telemetry.count("auth_device_link", 1);
    let token = req.app.issue_session(&user);
    let r = Reply::ok(json!({ "status": "approved", "token": token, "user": req.with_user_urls(user) })).header("Cache-Control", "no-store");
    // The website's "Sign in with your phone" polls this too: it gets the cookie.
    Ok(if req.jb("web") { req.app.with_session(r, &token) } else { r })
}

/// Approves a waiting code for `user_id`; the device's name, or why not.
fn approve(code: &str, user_id: i64) -> Result<String, &'static str> {
    let code = normalize_code(code);
    if code.len() != 8 {
        return Err("Codes have 8 letters and numbers, like ABCD-2345.");
    }
    let mut m = links();
    let Some(p) = m.values_mut().find(|p| p.user_code == code) else {
        return Err("That code has expired or doesn't exist. Ask the TV for a new one.");
    };
    if p.approved_by.is_some_and(|id| id != user_id) {
        return Err("That code was already used.");
    }
    p.approved_by = Some(user_id);
    Ok(p.device.clone())
}

/// `POST /api/auth/device/approve` {code}: signed in (a session, never an
/// API key), approves the TV showing that code.
pub async fn device_approve(req: Req) -> R<Reply> {
    if req.session().is_none() {
        return Err(Reply::err(401, "Login required"));
    }
    let user = req.current_user().await?;
    req.app.rate_check(&format!("devlink-approve:{}", uid(&user)), 20, 600).await?;
    match approve(&req.js("code").unwrap_or_default(), uid(&user)) {
        Ok(device) => Ok(Reply::ok(json!({ "ok": true, "device": device }))),
        Err(msg) => Err(Reply::err(404, msg)),
    }
}

/// A form post from this site (the session cookie is SameSite=None, so a
/// form on another site could otherwise post here as the viewer).
fn same_origin(req: &Req) -> bool {
    let origin = req.origin();
    match (req.header("origin"), req.header("sec-fetch-site"), req.header("referer")) {
        (Some(o), _, _) => o == origin,
        (None, Some(site), _) => site == "same-origin",
        (None, None, Some(r)) => r.starts_with(&format!("{origin}/")),
        _ => false,
    }
}

fn link_page(req: &Req, user: &Value, code: &str, done: Option<Result<String, String>>) -> Reply {
    let body = html! {
        main.auth {
            div.box {
                @match &done {
                    Some(Ok(device)) => {
                        h1 { "You're in" }
                        p { "Your " (device) " is signing in as " b { (user.s("display_name").or(user.s("username")).unwrap_or_default()) } ". You can close this page." }
                        a.btn.primary href="/" style="width:100%;justify-content:center" { "Back to Nyxframe" }
                    }
                    _ => {
                        h1 { "Link a TV" }
                        p { "Enter the code your Apple TV shows to sign it in as " b { (user.s("display_name").or(user.s("username")).unwrap_or_default()) } "." }
                        @if let Some(Err(msg)) = &done { div.err style="display:block;margin-bottom:12px" { (msg) } }
                        form method="post" action="/link" {
                            div.field { label { "Code" } input name="code" value=(display_code(&normalize_code(code))) autocomplete="off" autocapitalize="characters" spellcheck="false" maxlength="12" required style="font-size:24px;letter-spacing:4px;text-align:center"; }
                            button.btn.primary type="submit" style="width:100%;justify-content:center" { "Sign in the TV" }
                        }
                        p style="opacity:.7;font-size:13px;margin-top:14px" { "Only enter a code shown on your own TV. It signs that TV in to your account." }
                    }
                }
            }
        }
    };
    pages::layout(req, Some(user), "", Head::t("Link a TV"), body)
}

/// `GET /link?code=…`: the page the TV's QR code opens.
pub async fn link_get(req: Req) -> R<Reply> {
    let code = req.q("code").unwrap_or_default();
    let Some(user) = pages::signed_in(&req).await.filter(|_| req.session().is_some()) else {
        let next = format!("/link?code={}", normalize_code(&code));
        return Ok(Reply::redirect(&format!("/login?next={}", urlencoding::encode(&next))));
    };
    Ok(link_page(&req, &user, &code, None).header("Cache-Control", "no-store"))
}

/// `POST /link` (form): approves the code.
pub async fn link_post(req: Req) -> R<Reply> {
    if !same_origin(&req) {
        return Err(Reply::err(403, "Open this page from Nyxframe to link a TV."));
    }
    if req.session().is_none() {
        return Ok(Reply::redirect("/login?next=%2Flink"));
    }
    let user = req.current_user().await?;
    let code = req.urlform().get("code").cloned().unwrap_or_default();
    if let Err(e) = req.app.rate_check(&format!("devlink-approve:{}", uid(&user)), 20, 600).await {
        return Err(e);
    }
    let user = req.with_user_urls(user);
    let done = approve(&code, uid(&user)).map_err(str::to_string);
    Ok(link_page(&req, &user, &code, Some(done)).header("Cache-Control", "no-store"))
}

// ---- home -------------------------------------------------------------------------------------------
fn media_of(v: &Value) -> Vec<Value> {
    v["media"].as_array().cloned().unwrap_or_default()
}

fn s(pairs: &[(&'static str, &str)]) -> Vec<(&'static str, String)> {
    pairs.iter().map(|(k, v)| (*k, v.to_string())).collect()
}

/// Signed-out Home is the same for everyone: kept for a minute.
static ANON_HOME: LazyLock<Mutex<Option<(Instant, Value)>>> = LazyLock::new(Default::default);
const ANON_TTL: Duration = Duration::from_secs(60);

/// A video started or finished re-encoding: the signed-out Home is made again.
pub fn forget_anon_home() {
    *ANON_HOME.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `GET /api/tv/home`: {hero, shelves: [{key, title, media}]} in the TV's
/// order: continue watching, your queue, pinned searches, Current
/// Re-Encodes (only while one runs), trending, new arrivals, videos, up to
/// four busy categories, most viewed.
pub async fn home(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    if viewer.is_none() {
        if let Some((at, v)) = ANON_HOME.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            if at.elapsed() < ANON_TTL {
                return Ok(Reply::ok(v.clone()).header("Cache-Control", "private, max-age=30"));
            }
        }
    }
    let (q_trending, q_new, q_videos, q_views, q_resume) = (
        s(&[("days", "14"), ("limit", "20")]),
        s(&[("sort", "new"), ("limit", "20")]),
        s(&[("media_kind", "video"), ("sort", "new"), ("limit", "20")]),
        s(&[("sort", "views"), ("limit", "20")]),
        s(&[("limit", "12")]),
    );
    let reencodes = crate::media::fetch_reencodes(&req, viewer);
    let (trending, fresh, videos, popular, cats, resume) = tokio::join!(
        api(&req, brw::media_trending, &[], &q_trending),
        api(&req, brw::list_media, &[], &q_new),
        api(&req, brw::list_media, &[], &q_videos),
        api(&req, brw::list_media, &[], &q_views),
        api(&req, brw::list_categories, &[], &[]),
        async {
            match viewer {
                Some(_) => api(&req, ma::continue_watching, &[], &q_resume).await,
                None => Value::Null,
            }
        }
    );
    // Watching (2026-12-07): the profile's queue, pinned searches, premieres.
    let (queue, pinned, premieres, reencodes) = tokio::join!(
        async {
            match viewer {
                Some(_) => api(&req, crate::watch::queue::list, &[], &[]).await,
                None => Value::Null,
            }
        },
        async {
            match viewer {
                Some(v) => pages::pinned_rows(&req, v).await,
                None => Vec::new(),
            }
        },
        crate::watch::premieres::upcoming(&req.app, 12),
        reencodes
    );
    let cats: Vec<(i64, String)> = cats["categories"].as_array().into_iter().flatten().take(10).filter_map(|c| Some((c.i("id")?, c.s("name")?))).collect();
    let rows = futures_util::future::join_all(cats.iter().map(|(id, _)| {
        let id = id.to_string();
        let req = &req;
        async move { api(req, brw::list_media, &[], &[("category_id", id), ("sort", "new".into()), ("limit", "20".into())]).await }
    }))
    .await;
    let (trending, fresh) = (media_of(&trending), media_of(&fresh));
    let hero = trending.iter().chain(fresh.iter()).find(|m| m.s("media_kind").as_deref() == Some("video") && m["locked"].as_bool() != Some(true)).or(trending.first()).or(fresh.first()).cloned();
    let mut shelves = Vec::new();
    let mut push = |key: &str, title: &str, media: Vec<Value>| {
        if !media.is_empty() {
            shelves.push(json!({ "key": key, "title": title, "media": media }));
        }
    };
    push("resume", "Continue watching", media_of(&resume));
    push("queue", "Your queue", media_of(&queue));
    // Videos being re-encoded leave their usual rows for this one, and go back after.
    push("reencodes", "Current Re-Encodes", reencodes.unwrap_or_default());
    push("trending", "Trending now", trending);
    push("new", "New arrivals", fresh);
    push("videos", "Videos", media_of(&videos));
    let mut used = 0;
    for ((id, name), row) in cats.iter().zip(rows) {
        let m = media_of(&row);
        if used < 4 && m.len() >= 4 {
            push(&format!("category-{id}"), name, m);
            used += 1;
        }
    }
    push("popular", "Most viewed", media_of(&popular));
    // Pinned saved searches go right after the personal rows.
    let at = shelves.iter().take_while(|s| matches!(s["key"].as_str(), Some("resume" | "queue"))).count();
    for (k, (name, _, rows)) in pinned.into_iter().enumerate().rev() {
        if !rows.is_empty() {
            shelves.insert(at, json!({ "key": format!("pinned-{k}"), "title": name, "media": rows }));
        }
    }
    let out = json!({ "hero": hero, "shelves": shelves, "premieres": premieres });
    if viewer.is_none() {
        *ANON_HOME.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), out.clone()));
    }
    Ok(Reply::ok(out).header("Cache-Control", "private, max-age=30"))
}

// ---- atlas (Browse) -------------------------------------------------------------------------------
/// `GET /api/tv/atlas`: the category tree for Browse on Apple TV:
/// `{categories: [{id, name, count, cover, subcategories: [{id, name, count, cover}]}]}`.
/// Counts and covers are public, all-ages posts only (the cover is the most
/// viewed one), so the answer is the same for everyone and cached 10 minutes.
pub async fn atlas(req: Req) -> R<Reply> {
    static CACHE: LazyLock<Mutex<Option<(Instant, Value)>>> = LazyLock::new(Default::default);
    if let Some((at, v)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if at.elapsed() < Duration::from_secs(600) {
            return Ok(Reply::ok(v.clone()).header("Cache-Control", "public, max-age=300"));
        }
    }
    let db = &req.app.db;
    let visible = "m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false";
    let cats_sql = format!(
        "SELECT c.id, c.name, c.media_kind, COUNT(m.id) AS n, \
                (array_agg(m.id ORDER BY m.views DESC NULLS LAST, m.id DESC))[1] AS cover \
         FROM categories c JOIN {} cl ON cl.category_id=c.id JOIN media_items m ON m.id=cl.media_id AND {visible} \
         GROUP BY c.id HAVING COUNT(m.id) > 0 ORDER BY lower(c.name)",
        crate::media::CATEGORY_LINKS
    );
    let subs_sql = format!(
        "SELECT s.id, s.category_id, s.name, COUNT(m.id) AS n, (array_agg(m.id ORDER BY m.views DESC NULLS LAST, m.id DESC))[1] AS cover \
         FROM subcategories s JOIN media_item_subcategories ms ON ms.subcategory_id=s.id JOIN media_items m ON m.id=ms.media_id AND {visible} \
         GROUP BY s.id HAVING COUNT(m.id) > 0 ORDER BY lower(s.name)"
    );
    let (cats, subs) = tokio::join!(db.all(&cats_sql, &[]), db.all(&subs_sql, &[]));
    let thumb = |id: Option<i64>| id.map(|i| format!("/api/media/{i}/thumb.webp?w=640"));
    let mut grouped: HashMap<i64, Vec<Value>> = HashMap::new();
    for r in &subs {
        grouped.entry(r.i("category_id").unwrap_or(0)).or_default().push(json!({ "id": r.i("id"), "name": r.s("name"), "count": r.i("n").unwrap_or(0), "cover": thumb(r.i("cover")) }));
    }
    let out: Vec<Value> = cats
        .iter()
        .map(|c| {
            let id = c.i("id").unwrap_or(0);
            json!({ "id": id, "name": c.s("name"), "kind": c.s("media_kind"), "count": c.i("n").unwrap_or(0), "cover": thumb(c.i("cover")), "subcategories": grouped.remove(&id).unwrap_or_default() })
        })
        .collect();
    let v = json!({ "categories": out });
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), v.clone()));
    Ok(Reply::ok(v).header("Cache-Control", "public, max-age=300"))
}

// ---- unread -----------------------------------------------------------------------------------------
/// `GET /api/me/unread`: {notifications, messages} (direct messages not
/// read yet).
pub async fn unread(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    // One round trip: both counts are index lookups.
    let row = req
        .app
        .db
        .opt(
            "SELECT (SELECT COUNT(*) FROM notifications WHERE recipient_id=$1 AND read_at IS NULL) AS n, \
                    (SELECT COUNT(*) FROM user_messages WHERE recipient_id=$1 AND read_at IS NULL) AS m",
            &[id.into()],
        )
        .await;
    Ok(Reply::ok(json!({
        "notifications": row.as_ref().and_then(|r| r.i("n")).unwrap_or(0),
        "messages": row.as_ref().and_then(|r| r.i("m")).unwrap_or(0),
    }))
    .header("Cache-Control", "no-store"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_normalize_and_display() {
        assert_eq!(normalize_code(" abcd-2345 "), "ABCD2345");
        assert_eq!(display_code("ABCD2345"), "ABCD-2345");
        let c = new_user_code();
        assert_eq!(c.len(), 8);
        assert!(c.bytes().all(|b| CODE_ALPHABET.contains(&b)));
    }

    #[test]
    fn approve_flow() {
        let code = "BCDF2345".to_string();
        links().insert("dev".into(), Pending { user_code: code.clone(), device: "Apple TV".into(), created: Instant::now(), last_poll: None, approved_by: None });
        assert!(approve("XXXX", 1).is_err());
        assert_eq!(approve("bcdf-2345", 7).as_deref(), Ok("Apple TV"));
        // Another account can't take it over.
        assert!(approve("BCDF2345", 8).is_err());
        assert_eq!(links().get("dev").and_then(|p| p.approved_by), Some(7));
        links().remove("dev");
    }
}
