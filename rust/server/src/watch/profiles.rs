//! Profiles: one account, several people. Each profile has its own
//! continue-watching, watched marks, queue, notes, hidden posts, muted tags
//! and creators, and remembered player choices; a kids profile never sees
//! 18+ posts whatever the account allows. Profile 0 is the account itself
//! (the main profile, named after the account).
//!
//! The site keeps the active profile in the `nyx_profile` cookie, the apps
//! send `X-Nyx-Profile`; the middleware puts the raw value in
//! [`super::PROFILE_HINT`] and [`active`] checks it belongs to the account
//! (a cached lookup: no query on most requests). A profile can have a
//! 4-digit PIN that is asked when switching to it (the main profile's PIN
//! keeps a kid on the kids profile).

use crate::app::{App, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const COOKIE: &str = "nyx_profile";
/// Most profiles per account (Netflix-style).
pub const MAX_PROFILES: usize = 6;
const CACHE_TTL: Duration = Duration::from_secs(300);
const COLORS: &[&str] = &["#7c5cff", "#ff5c8a", "#2fd4c4", "#ffb547", "#5ca8ff", "#9be15d"];

#[derive(Debug, Clone, PartialEq)]
pub struct Profile {
    pub id: i64,
    /// No 18+ (kids and teen profiles).
    pub kids: bool,
    /// Kids rating: no comments, replies or messages either.
    pub strict: bool,
}

impl Profile {
    pub const MAIN: Profile = Profile { id: 0, kids: false, strict: false };
}

#[derive(Clone)]
struct Row {
    id: i64,
    name: String,
    color: String,
    kids: bool,
    has_pin: bool,
    /// "kids" (no 18+, no comments or messages), "teen" (no 18+) or "adult".
    rating: String,
    /// An emoji shown instead of the initial.
    avatar: String,
}

pub const RATINGS: &[&str] = &["kids", "teen", "adult"];

struct Cached {
    at: Instant,
    rows: Vec<Row>,
    main_pin: bool,
}

static CACHE: LazyLock<Mutex<HashMap<i64, Cached>>> = LazyLock::new(Default::default);

fn forget(user: i64) {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
}

async fn rows(app: &App, user: i64) -> (Vec<Row>, bool) {
    if let Some(c) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&user).filter(|c| c.at.elapsed() < CACHE_TTL) {
        return (c.rows.clone(), c.main_pin);
    }
    let p = [user.into()];
    let sql = if crate::channel::ready() {
        "SELECT id, name, color, kids, pin_hash IS NOT NULL AS has_pin, rating, avatar FROM user_profiles WHERE user_id=$1 ORDER BY id"
    } else {
        "SELECT id, name, color, kids, pin_hash IS NOT NULL AS has_pin FROM user_profiles WHERE user_id=$1 ORDER BY id"
    };
    let (list, main) = tokio::join!(
        app.db.all(sql, &p),
        app.db.opt("SELECT profile_pin_hash IS NOT NULL AS has_pin FROM users WHERE id=$1", &p)
    );
    let rows: Vec<Row> = list
        .iter()
        .map(|r| {
            let kids = r.b("kids");
            let rating = r.s("rating").filter(|x| RATINGS.contains(&x.as_str())).unwrap_or_else(|| if kids { "kids".into() } else { "adult".into() });
            Row { id: r.i("id").unwrap_or(0), name: r.s("name").unwrap_or_default(), color: r.s("color").unwrap_or_else(|| COLORS[0].into()), kids: kids || rating == "teen", has_pin: r.b("has_pin"), rating, avatar: r.s("avatar").unwrap_or_default() }
        })
        .collect();
    let main_pin = main.is_some_and(|r| r.b("has_pin"));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 5000 {
        c.retain(|_, v| v.at.elapsed() < CACHE_TTL);
    }
    c.insert(user, Cached { at: Instant::now(), rows: rows.clone(), main_pin });
    (rows, main_pin)
}

/// The request's active profile for `viewer` (main for visitors or an id
/// that isn't theirs).
pub async fn active(app: &App, viewer: Option<i64>) -> Profile {
    let hint = super::profile_hint();
    let Some(v) = viewer.filter(|_| hint > 0) else { return Profile::MAIN };
    match rows(app, v).await.0.into_iter().find(|r| r.id == hint) {
        Some(r) => Profile { id: r.id, kids: r.kids, strict: r.rating == "kids" },
        None => Profile::MAIN,
    }
}

/// True when the request runs as a kids profile (no 18+ anywhere).
pub async fn kids(app: &App, viewer: Option<i64>) -> bool {
    viewer.is_some() && super::profile_hint() > 0 && active(app, viewer).await.kids
}

fn profile_json(r: &Row, current: i64) -> Value {
    json!({ "id": r.id, "name": r.name, "color": r.color, "kids": r.kids, "rating": r.rating, "avatar": r.avatar, "has_pin": r.has_pin, "current": r.id == current })
}

/// True when the request runs as a Kids-rated profile (no comments or messages).
pub async fn strict(app: &App, viewer: Option<i64>) -> bool {
    viewer.is_some() && super::profile_hint() > 0 && active(app, viewer).await.strict
}

/// One emoji (or nothing).
fn clean_avatar(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() <= 4 && t.chars().all(|c| !c.is_ascii() || c == '\u{200d}') { t.to_string() } else { String::new() }
}

fn rating_of(req: &Req) -> Option<String> {
    req.js("rating").filter(|r| RATINGS.contains(&r.as_str()))
}

fn main_json(user: &Value, main_pin: bool, current: i64) -> Value {
    let name = user.s("display_name").filter(|n| !n.trim().is_empty()).or(user.s("username")).unwrap_or_else(|| "Me".into());
    json!({ "id": 0, "name": name, "color": user["user_settings"]["accent_color"].as_str().unwrap_or(COLORS[0]), "kids": false, "has_pin": main_pin, "current": current == 0, "main": true })
}

/// GET /api/me/profiles -> `{ profiles: [main, ...], current }`.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let cur = active(&req.app, Some(id)).await;
    let (rows, main_pin) = rows(&req.app, id).await;
    let mut out = vec![main_json(&user, main_pin, cur.id)];
    out.extend(rows.iter().map(|r| profile_json(r, cur.id)));
    Ok(Reply::ok(json!({ "profiles": out, "current": cur.id, "kids": cur.kids, "can_manage": !cur.kids, "max": MAX_PROFILES })).header("Cache-Control", "private, no-store"))
}

fn clean_name(s: &str) -> String {
    crate::util::cut(s.chars().filter(|c| !c.is_control()).collect::<String>().trim(), 30)
}

fn valid_pin(p: &str) -> bool {
    p.len() == 4 && p.chars().all(|c| c.is_ascii_digit())
}

fn color_or(v: Option<String>, i: usize) -> String {
    v.filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())).unwrap_or_else(|| COLORS[i % COLORS.len()].to_string())
}

/// A kids profile can't manage profiles (or it could make itself an adult one).
async fn not_from_kids(req: &Req, user: i64) -> R<()> {
    if active(&req.app, Some(user)).await.kids {
        return Err(Reply::err(403, "Switch to a grown-up profile to change profiles."));
    }
    Ok(())
}

/// POST /api/me/profiles `{ name, color?, kids?, pin? }`.
pub async fn create(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    not_from_kids(&req, id).await?;
    let name = clean_name(&req.js("name").unwrap_or_default());
    if name.is_empty() {
        return Err(Reply::err(400, "Give the profile a name."));
    }
    let (rows, _) = rows(&req.app, id).await;
    if rows.len() + 1 >= MAX_PROFILES {
        return Err(Reply::err(400, format!("An account can have {MAX_PROFILES} profiles.")));
    }
    let pin = req.js("pin").filter(|p| !p.is_empty());
    if pin.as_deref().is_some_and(|p| !valid_pin(p)) {
        return Err(Reply::err(400, "A PIN is 4 digits."));
    }
    let rating = rating_of(&req).unwrap_or_else(|| if req.jb("kids") { "kids".into() } else { "adult".into() });
    let row = req
        .app
        .db
        .opt(
            "INSERT INTO user_profiles (user_id, name, color, kids, pin_hash) VALUES ($1, $2, $3, $4, $5) RETURNING id",
            &[id.into(), name.into(), color_or(req.js("color"), rows.len() + 1).into(), (rating != "adult").into(), pin.map(|p| crate::auth::password_hash(&p)).into()],
        )
        .await
        .ok_or_else(|| Reply::err(500, "Could not save the profile."))?;
    if crate::channel::ready() {
        let _ = req.app.db.exec("UPDATE user_profiles SET rating=$2, avatar=$3 WHERE id=$1", &[row.i("id").unwrap_or(0).into(), rating.into(), clean_avatar(&req.js("avatar").unwrap_or_default()).into()]).await;
    }
    forget(id);
    Ok(Reply::ok(json!({ "id": row.i("id") })))
}

/// PATCH /api/me/profiles/{profile_id} `{ name?, color?, kids?, pin? ("" clears) }`
/// (profile 0: only `pin`).
pub async fn update(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    not_from_kids(&req, id).await?;
    let pid = req.pi("profile_id").unwrap_or(-1);
    let pin = req.js("pin");
    if pin.as_deref().is_some_and(|p| !p.is_empty() && !valid_pin(p)) {
        return Err(Reply::err(400, "A PIN is 4 digits."));
    }
    let hash = |p: &str| if p.is_empty() { None } else { Some(crate::auth::password_hash(p)) };
    let db = &req.app.db;
    if pid == 0 {
        if let Some(p) = &pin {
            db.exec("UPDATE users SET profile_pin_hash=$2 WHERE id=$1", &[id.into(), hash(p).into()]).await.map_err(|e| Reply::err(500, e))?;
        }
    } else {
        let exists = db.opt("SELECT id FROM user_profiles WHERE id=$1 AND user_id=$2", &[pid.into(), id.into()]).await.is_some();
        if !exists {
            return Err(Reply::err(404, "No such profile."));
        }
        if let Some(n) = req.js("name") {
            let n = clean_name(&n);
            if n.is_empty() {
                return Err(Reply::err(400, "Give the profile a name."));
            }
            let _ = db.exec("UPDATE user_profiles SET name=$2 WHERE id=$1", &[pid.into(), n.into()]).await;
        }
        if req.json.get("color").is_some() {
            let _ = db.exec("UPDATE user_profiles SET color=$2 WHERE id=$1", &[pid.into(), color_or(req.js("color"), 0).into()]).await;
        }
        if let Some(k) = req.json.get("kids").and_then(Value::as_bool) {
            let _ = db.exec("UPDATE user_profiles SET kids=$2 WHERE id=$1", &[pid.into(), k.into()]).await;
            if crate::channel::ready() && rating_of(&req).is_none() {
                let _ = db.exec("UPDATE user_profiles SET rating=$2 WHERE id=$1", &[pid.into(), if k { "kids" } else { "adult" }.into()]).await;
            }
        }
        if let (Some(r), true) = (rating_of(&req), crate::channel::ready()) {
            let _ = db.exec("UPDATE user_profiles SET rating=$2, kids=$3 WHERE id=$1", &[pid.into(), r.as_str().into(), (r != "adult").into()]).await;
        }
        if let (Some(a), true) = (req.js("avatar"), crate::channel::ready()) {
            let _ = db.exec("UPDATE user_profiles SET avatar=$2 WHERE id=$1", &[pid.into(), clean_avatar(&a).into()]).await;
        }
        if let Some(p) = &pin {
            let _ = db.exec("UPDATE user_profiles SET pin_hash=$2 WHERE id=$1", &[pid.into(), hash(p).into()]).await;
        }
    }
    forget(id);
    Ok(Reply::ok(json!({ "saved": true })))
}

/// DELETE /api/me/profiles/{profile_id}: the profile and everything it kept.
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    not_from_kids(&req, id).await?;
    let pid = req.pi("profile_id").filter(|p| *p > 0).ok_or_else(|| Reply::err(400, "The main profile can't be removed."))?;
    let db = &req.app.db;
    if db.exec("DELETE FROM user_profiles WHERE id=$1 AND user_id=$2", &[pid.into(), id.into()]).await.unwrap_or(0) == 0 {
        return Err(Reply::err(404, "No such profile."));
    }
    for t in ["media_watch_progress", "media_watched", "play_queue", "media_notes", "hidden_media", "muted_tags", "muted_creators", "creator_prefs"] {
        let _ = db.exec(&format!("DELETE FROM {t} WHERE user_id=$1 AND profile_id=$2"), &[id.into(), pid.into()]).await;
    }
    forget(id);
    super::hide::forget(id, pid);
    Ok(Reply::ok(json!({ "removed": true })))
}

fn cookie(req: &Req, pid: i64) -> String {
    let secure = req.origin().starts_with("https://");
    format!("{COOKIE}={pid}; Path=/; Max-Age=31536000; HttpOnly; SameSite=Lax{}", if secure { "; Secure" } else { "" })
}

/// POST /api/me/profiles/{profile_id}/switch `{ pin? }`: sets the cookie
/// (the apps keep the id themselves and send it as `X-Nyx-Profile`).
pub async fn switch(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let pid = req.pi("profile_id").unwrap_or(-1);
    let (rows, _) = rows(&req.app, id).await;
    let needs_pin = if pid == 0 {
        req.app.db.opt("SELECT profile_pin_hash FROM users WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("profile_pin_hash"))
    } else {
        if !rows.iter().any(|r| r.id == pid) {
            return Err(Reply::err(404, "No such profile."));
        }
        req.app.db.opt("SELECT pin_hash FROM user_profiles WHERE id=$1", &[pid.into()]).await.and_then(|r| r.s("pin_hash"))
    };
    // Already on it: no PIN needed (e.g. a page re-confirming).
    let current = active(&req.app, Some(id)).await.id;
    if let Some(h) = needs_pin.filter(|_| current != pid) {
        req.app.rate_check(&format!("profile-pin:{id}"), 10, 600).await?;
        let pin = req.js("pin").unwrap_or_default();
        if pin.is_empty() {
            return Err(Reply::json(409, json!({ "detail": "This profile has a PIN.", "pin_required": true })));
        }
        if !crate::auth::verify_password_hash(&pin, &h) {
            return Err(Reply::err(403, "That PIN isn't right."));
        }
    }
    let kids = rows.iter().find(|r| r.id == pid).is_some_and(|r| r.kids);
    // A kids profile pins this device on the server: clearing the cookie or
    // an old app sending another profile id can't leave it (sync/sessions.rs).
    crate::sync::sessions::set_lock(&req, kids.then_some(pid)).await;
    Ok(Reply::ok(json!({ "current": pid, "kids": kids })).cookie(cookie(&req, pid)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pins_and_names() {
        assert!(valid_pin("0420"));
        assert!(!valid_pin("042"));
        assert!(!valid_pin("04a0"));
        assert_eq!(clean_name("  Kid\u{7}s  "), "Kids");
        assert_eq!(color_or(Some("#abcdef".into()), 0), "#abcdef");
        assert_eq!(color_or(Some("red".into()), 1), COLORS[1]);
        assert_eq!(clean_avatar(" 🦊 "), "🦊");
        assert_eq!(clean_avatar("abc"), "");
    }
}
