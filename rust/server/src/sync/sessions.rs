//! Signed-in devices. Every new token carries a random `sid` and its issue
//! time `iat`; the device it lands on is a `user_sessions` row (sid stored
//! hashed). A token stops working when its row is revoked, or when it was
//! issued before the account's `sessions_valid_after` (sign out everywhere,
//! password change). Tokens from before this change have no sid: they keep
//! working until they expire or the account signs out everywhere.
//!
//! The checks run on every request, so they read memory only: the set of
//! revoked sids (rows revoked in the last token lifetime) and the per-account
//! cut-off, both loaded at start and kept up to date here (one server
//! process). Devices also pin a kids profile here (`profile_lock`): a device
//! that switched to a kids profile stays on it, whatever cookie or header it
//! sends, until someone switches away with the PIN.

use crate::app::{App, AppRef, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, RwLock};
use std::time::{Duration, Instant};

#[derive(Default)]
struct State {
    revoked: HashSet<String>,
    valid_after: HashMap<i64, i64>,
    locks: HashMap<String, i64>,
    touched: HashMap<String, Instant>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(Default::default);

fn read() -> std::sync::RwLockReadGuard<'static, State> {
    STATE.read().unwrap_or_else(|e| e.into_inner())
}
fn write() -> std::sync::RwLockWriteGuard<'static, State> {
    STATE.write().unwrap_or_else(|e| e.into_inner())
}

/// A fresh session id for a token.
pub fn new_sid() -> String {
    crate::auth::random_hex(16)
}

/// How a sid is stored and looked up (never the raw value).
pub fn hash(sid: &str) -> String {
    crate::auth::sha256_hex(sid)
}

/// The sid hash of a verified token payload.
pub fn sid_hash_of(payload: &Value) -> Option<String> {
    payload.get("sid").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 64).map(hash)
}

/// Whether a verified token payload is still allowed (memory only).
pub fn allowed(payload: &Value) -> bool {
    let st = read();
    if let Some(h) = sid_hash_of(payload) {
        if st.revoked.contains(&h) {
            return false;
        }
    }
    let Some(user) = crate::auth::id_of(&payload["id"]) else { return true };
    match st.valid_after.get(&user) {
        Some(cut) => payload.get("iat").and_then(Value::as_i64).unwrap_or(0) > *cut,
        None => true,
    }
}

/// Loads revoked sids and cut-offs at start.
pub async fn load(app: &AppRef) {
    let ttl = [(app.settings.api_token_ttl_seconds.max(3600) as f64).into()];
    let (revoked, cuts, locks) = tokio::join!(
        app.db.all("SELECT sid_hash FROM user_sessions WHERE revoked_at IS NOT NULL AND revoked_at > now() - make_interval(secs => $1)", &ttl),
        app.db.all("SELECT id, sessions_valid_after FROM users WHERE sessions_valid_after IS NOT NULL", &[]),
        app.db.all("SELECT sid_hash, profile_lock FROM user_sessions WHERE profile_lock IS NOT NULL AND revoked_at IS NULL", &[])
    );
    let mut st = write();
    st.revoked = revoked.iter().filter_map(|r| r.s("sid_hash")).collect();
    st.valid_after = cuts.iter().filter_map(|r| Some((r.i("id")?, r.i("sessions_valid_after")?))).collect();
    st.locks = locks.iter().filter_map(|r| Some((r.s("sid_hash")?, r.i("profile_lock")?))).collect();
    println!("[nyxframe] sessions: {} revoked, {} cut-offs, {} profile locks", st.revoked.len(), st.valid_after.len(), st.locks.len());
}

/// Records a token's device row (the device label is filled on its first request).
pub fn record_issue(app: &App, user_id: i64, sid: &str) {
    if super::off("sessions") || user_id <= 0 {
        return;
    }
    let db = app.db.clone();
    let h = hash(sid);
    tokio::spawn(async move {
        let _ = db.exec("INSERT INTO user_sessions (sid_hash, user_id) VALUES ($1, $2) ON CONFLICT (sid_hash) DO NOTHING", &[h.into(), user_id.into()]).await;
        // Keep the table small: rows of tokens that have expired anyway.
        if rand::random_range(0..50u32) == 0 {
            let _ = db.exec("DELETE FROM user_sessions WHERE last_seen_at < now() - interval '45 days'", &[]).await;
        }
    });
}

/// "Safari on iPhone", "Nyxframe for Apple TV"... from the app header or User-Agent.
pub fn device_label(client: Option<&str>, ua: &str) -> (String, &'static str) {
    match client.map(|c| c.split_whitespace().next().unwrap_or("").to_ascii_lowercase()) {
        Some(c) if c == "tvos" => return ("Nyxframe for Apple TV".into(), "tvos"),
        Some(c) if c == "ios" => return ("Nyxframe for iPhone".into(), "ios"),
        Some(c) if c == "ipados" => return ("Nyxframe for iPad".into(), "ios"),
        _ => {}
    }
    if ua.contains("AppleTV") || ua.contains("tvOS") {
        return ("Nyxframe for Apple TV".into(), "tvos");
    }
    if ua.contains("CFNetwork") || ua.starts_with("Nyxframe") {
        return ("Nyxframe for iPhone".into(), "ios");
    }
    let browser = if ua.contains("Edg/") {
        "Edge"
    } else if ua.contains("OPR/") {
        "Opera"
    } else if ua.contains("Firefox/") || ua.contains("FxiOS") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("CriOS") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "A browser"
    };
    let os = if ua.contains("iPhone") {
        "iPhone"
    } else if ua.contains("iPad") {
        "iPad"
    } else if ua.contains("Android") {
        "Android"
    } else if ua.contains("Mac OS X") || ua.contains("Macintosh") {
        "Mac"
    } else if ua.contains("Windows") {
        "Windows"
    } else if ua.contains("CrOS") {
        "ChromeOS"
    } else if ua.contains("Linux") {
        "Linux"
    } else {
        "a computer"
    };
    (format!("{browser} on {os}"), "web")
}

/// Marks the request's device as seen (at most every 5 minutes per device).
/// The first time a device shows up its label is saved, and when the account
/// already had other devices it gets a "new sign-in" notification.
pub fn touch(req: &Req, user_id: i64) {
    if super::off("sessions") {
        return;
    }
    let Some(h) = req.session().as_ref().and_then(sid_hash_of) else { return };
    {
        let mut st = write();
        if st.touched.get(&h).is_some_and(|t| t.elapsed() < Duration::from_secs(300)) {
            return;
        }
        if st.touched.len() > 20_000 {
            st.touched.retain(|_, t| t.elapsed() < Duration::from_secs(300));
        }
        st.touched.insert(h.clone(), Instant::now());
    }
    let (label, kind) = device_label(req.header("x-nyx-client"), req.header("user-agent").unwrap_or(""));
    let app = req.app.clone();
    tokio::spawn(async move {
        let db = &app.db;
        let p = [h.as_str().into(), user_id.into(), label.as_str().into(), kind.into()];
        // The device's first request fills in its label (exactly once).
        let first = db.opt("UPDATE user_sessions SET last_seen_at=now(), device=$3, kind=$4 WHERE sid_hash=$1 AND user_id=$2 AND device IS NULL RETURNING 1 AS x", &p).await.is_some();
        if !first {
            let _ = db.exec("UPDATE user_sessions SET last_seen_at=now() WHERE sid_hash=$1 AND user_id=$2", &p[..2]).await;
        }
        if !first || super::off("new_device_alert") {
            return;
        }
        // Seen this kind of device before on the account: no alert.
        let known = db
            .opt("SELECT 1 AS x FROM user_sessions WHERE user_id=$1 AND sid_hash<>$2 AND device=$3 LIMIT 1", &[user_id.into(), h.as_str().into(), label.as_str().into()])
            .await
            .is_some();
        let others = db.opt("SELECT 1 AS x FROM user_sessions WHERE user_id=$1 AND sid_hash<>$2 LIMIT 1", &[user_id.into(), h.as_str().into()]).await.is_some();
        if !known && others {
            crate::routes::notify::create(&app, user_id, None, "new_sign_in", None, Some(&format!("New sign-in: {label}. Not you? Sign it out in Settings > Devices."))).await;
        }
    });
}

fn revoke_mem(hashes: &[String]) {
    let mut st = write();
    for h in hashes {
        st.revoked.insert(h.clone());
        st.locks.remove(h);
        st.touched.remove(h);
    }
}

/// Ends one device's session. Returns whether a row was changed.
pub async fn revoke(app: &App, user_id: i64, sid_hash: &str) -> bool {
    let n = app.db.exec("UPDATE user_sessions SET revoked_at=now() WHERE sid_hash=$1 AND user_id=$2 AND revoked_at IS NULL", &[sid_hash.into(), user_id.into()]).await.unwrap_or(0);
    revoke_mem(&[sid_hash.to_string()]);
    super::hub::kick(user_id, Some(sid_hash));
    n > 0
}

/// Ends every session of the account except `keep` (the device asking).
/// With no device to keep, every token issued so far stops working.
pub async fn revoke_all(app: &App, user_id: i64, keep: Option<&str>) {
    let rows = app
        .db
        .all(
            "UPDATE user_sessions SET revoked_at=now() WHERE user_id=$1 AND revoked_at IS NULL AND ($2::text IS NULL OR sid_hash<>$2) RETURNING sid_hash",
            &[user_id.into(), keep.map(str::to_string).into()],
        )
        .await;
    let hashes: Vec<String> = rows.iter().filter_map(|r| r.s("sid_hash")).collect();
    revoke_mem(&hashes);
    // Old tokens without a device row can't be told apart, so every token
    // issued until now ends; a device that keeps going gets a fresh token
    // (see `sign_out_others`), issued after this cut-off.
    let cut = crate::util::now() - 1;
    let _ = app.db.exec("UPDATE users SET sessions_valid_after=$2 WHERE id=$1", &[user_id.into(), cut.into()]).await;
    write().valid_after.insert(user_id, cut);
    super::hub::kick(user_id, None);
    app.invalidate_user(user_id);
}

/// The kids profile a device is pinned to (by token), for the middleware.
pub fn locked_profile(headers: &axum::http::HeaderMap) -> Option<i64> {
    if read().locks.is_empty() {
        return None;
    }
    let token = crate::auth::bearer(headers.get("authorization").and_then(|v| v.to_str().ok())).or_else(|| {
        let c = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
        c.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == crate::app::SESSION_COOKIE).map(|(_, v)| v.to_string())
    })?;
    // Unverified decode is fine here: a forged token is refused later anyway,
    // and the lock only ever narrows what a request can see.
    let part = token.split('.').next()?;
    let raw = base64::Engine::decode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, part).ok()?;
    let payload: Value = serde_json::from_slice(&raw).ok()?;
    let h = sid_hash_of(&payload)?;
    read().locks.get(&h).copied()
}

/// Pins (Some) or frees (None) the request's device to a profile.
pub async fn set_lock(req: &Req, profile: Option<i64>) {
    let Some(h) = req.session().as_ref().and_then(sid_hash_of) else { return };
    let _ = req.app.db.exec("UPDATE user_sessions SET profile_lock=$2 WHERE sid_hash=$1", &[h.as_str().into(), profile.into()]).await;
    let mut st = write();
    match profile {
        Some(p) => st.locks.insert(h, p),
        None => st.locks.remove(&h),
    };
}

/// The request's own sid hash.
pub fn current(req: &Req) -> Option<String> {
    req.session().as_ref().and_then(sid_hash_of)
}

// ---- API --------------------------------------------------------------------------------------------

/// GET /api/me/sessions -> `{ sessions: [{id, device, kind, current, created_at, last_seen_at, online}], legacy }`.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if super::off("sessions") {
        return Ok(Reply::ok(json!({ "sessions": [], "off": true })));
    }
    let me = current(&req);
    let rows = req
        .app
        .db
        .all(
            "SELECT sid_hash, device, kind, created_at, last_seen_at FROM user_sessions WHERE user_id=$1 AND revoked_at IS NULL \
             AND last_seen_at > now() - make_interval(secs => $2) ORDER BY last_seen_at DESC LIMIT 50",
            &[uid(&user).into(), (req.app.settings.api_token_ttl_seconds as f64).into()],
        )
        .await;
    let online = super::hub::online(uid(&user));
    let list: Vec<Value> = rows
        .iter()
        .map(|r| {
            let h = r.s("sid_hash").unwrap_or_default();
            json!({
                "id": &h[..h.len().min(16)],
                "device": r.s("device").unwrap_or_else(|| "A device".into()),
                "kind": r.s("kind").unwrap_or_else(|| "web".into()),
                "current": me.as_deref() == Some(h.as_str()),
                "online": online.contains(&h),
                "created_at": r["created_at"],
                "last_seen_at": r["last_seen_at"],
            })
        })
        .collect();
    Ok(Reply::ok(json!({ "sessions": list, "legacy": me.is_none() })).header("Cache-Control", "private, no-store"))
}

/// Full sid hash of the caller's device from the 16-character id the list shows.
async fn resolve(app: &App, user_id: i64, short: &str) -> Option<String> {
    if short.len() < 16 || !short.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    app.db.opt("SELECT sid_hash FROM user_sessions WHERE user_id=$1 AND sid_hash LIKE $2 || '%' AND revoked_at IS NULL LIMIT 1", &[user_id.into(), short.into()]).await.and_then(|r| r.s("sid_hash"))
}

/// POST /api/me/sessions/{session_id}/revoke: signs one device out.
pub async fn revoke_one(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("sessions:{id}"), 30, 600).await?;
    let h = resolve(&req.app, id, &req.p("session_id")).await.ok_or_else(|| Reply::err(404, "That device is already signed out."))?;
    let me = current(&req).as_deref() == Some(h.as_str());
    revoke(&req.app, id, &h).await;
    let r = Reply::ok(json!({ "revoked": true, "was_this_device": me }));
    Ok(if me { r.cookie(req.app.session_cookie("", Some(0))) } else { r })
}

/// Signs every other device out and gives this one a fresh token (after a
/// password or two-factor change). Returns the reply with the new token.
pub async fn keep_only_this(req: &Req, user_id: i64, mut body: Value) -> Reply {
    let me = current(req);
    revoke_all(&req.app, user_id, Some(me.as_deref().unwrap_or("-"))).await;
    if let Some(h) = &me {
        let _ = req.app.db.exec("UPDATE user_sessions SET revoked_at=now() WHERE sid_hash=$1", &[h.as_str().into()]).await;
        revoke_mem(std::slice::from_ref(h));
    }
    req.app.invalidate_user(user_id);
    let Some(fresh) = req.app.get_user(user_id).await else { return Reply::ok(body) };
    let token = req.app.issue_session(&fresh);
    body["token"] = json!(token);
    body["other_devices_signed_out"] = json!(true);
    req.app.with_session(Reply::ok(body), &token)
}

/// POST /api/me/sessions/revoke-others: every other device is signed out;
/// this one gets a fresh token (old tokens without a device row end too).
pub async fn sign_out_others(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("sessions:{id}"), 30, 600).await?;
    Ok(keep_only_this(&req, id, json!({ "ok": true })).await)
}

/// POST /api/auth/logout-everywhere: every device, this one included.
pub async fn sign_out_everywhere(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    revoke_all(&req.app, uid(&user), None).await;
    Ok(Reply::ok(json!({ "ok": true })).cookie(req.app.session_cookie("", Some(0))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        let ua = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
        assert_eq!(device_label(None, ua).0, "Safari on iPhone");
        let ff = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        assert_eq!(device_label(None, ff).0, "Firefox on Linux");
        assert_eq!(device_label(Some("tvos 1.63"), "").1, "tvos");
        assert_eq!(device_label(Some("ios 1.63"), "").0, "Nyxframe for iPhone");
        let edge = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36 Edg/131.0";
        assert_eq!(device_label(None, edge).0, "Edge on Windows");
    }

    #[test]
    fn revocation_and_cutoff() {
        let sid = new_sid();
        let p = json!({ "id": "777001", "sid": sid, "iat": 100 });
        assert!(allowed(&p));
        revoke_mem(&[hash(&sid)]);
        assert!(!allowed(&p));
        let q = json!({ "id": "777002", "sid": new_sid(), "iat": 100 });
        write().valid_after.insert(777002, 150);
        assert!(!allowed(&q));
        let r = json!({ "id": "777002", "sid": new_sid(), "iat": 151 });
        assert!(allowed(&r));
        // Tokens from before sids: refused once the account has a cut-off.
        assert!(!allowed(&json!({ "id": "777002" })));
        assert!(allowed(&json!({ "id": "777003" })));
    }
}
