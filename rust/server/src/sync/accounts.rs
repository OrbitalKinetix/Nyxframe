//! Several accounts on one browser. The other signed-in accounts' tokens
//! wait in an HttpOnly cookie (`nyx_accounts`, at most 4) next to the
//! active session cookie; switching swaps them. Every stored token is checked
//! like any other (signature, expiry, revoked device), so signing an account
//! out anywhere also takes it out of the switcher. The apps keep their extra
//! accounts in the Keychain through the app core instead.

use crate::app::uid;
use crate::auth;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

pub const COOKIE: &str = "nyx_accounts";
const MAX: usize = 4;

fn stash(req: &Req) -> Vec<(String, i64)> {
    let raw = req.cookies.get(COOKIE).cloned().unwrap_or_default();
    let mut out: Vec<(String, i64)> = Vec::new();
    for t in raw.split('|').filter(|t| !t.is_empty()).take(MAX * 2) {
        let Some(p) = auth::verify_token(req.app.secret(), t).filter(super::sessions::allowed) else { continue };
        let Some(id) = auth::id_of(&p["id"]) else { continue };
        if !out.iter().any(|(_, i)| *i == id) {
            out.push((t.to_string(), id));
        }
    }
    out.truncate(MAX);
    out
}

fn cookie(req: &Req, list: &[(String, i64)]) -> String {
    let v: Vec<&str> = list.iter().map(|(t, _)| t.as_str()).collect();
    let age = if v.is_empty() { 0 } else { req.app.settings.api_token_ttl_seconds };
    format!("{COOKIE}={}; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age={age}", v.join("|"))
}

async fn card(req: &Req, id: i64, current: bool) -> Option<Value> {
    let u = req.app.get_user(id).await?;
    let u = req.with_user_urls(u);
    Some(json!({ "id": id, "username": u["username"], "display_name": u["display_name"], "avatar_url": u["avatar_url"], "current": current }))
}

/// GET /api/auth/accounts -> `{ accounts: [...], max }` (the active one first).
pub async fn list(req: Req) -> R<Reply> {
    let me = req.session_id();
    let mut out = Vec::new();
    if let Some(id) = me {
        out.extend(card(&req, id, true).await);
    }
    for (_, id) in stash(&req) {
        if Some(id) != me {
            out.extend(card(&req, id, false).await);
        }
    }
    Ok(Reply::ok(json!({ "accounts": out, "max": MAX + 1 })).header("Cache-Control", "private, no-store"))
}

/// POST /api/auth/accounts/add: keeps the active account in the switcher
/// and signs this browser out of it, so another can sign in.
pub async fn add(req: Req) -> R<Reply> {
    if super::off("accounts") {
        return Err(Reply::err(503, "Switching accounts is switched off right now."));
    }
    let user = req.current_user().await?;
    let token = req.token().ok_or_else(|| Reply::err(401, "Login required"))?;
    let mut list = stash(&req);
    list.retain(|(_, i)| *i != uid(&user));
    if list.len() >= MAX {
        return Err(Reply::err(400, "This browser already keeps 5 accounts. Remove one first."));
    }
    list.insert(0, (token, uid(&user)));
    Ok(Reply::ok(json!({ "ok": true })).cookie(cookie(&req, &list)).cookie(req.app.session_cookie("", Some(0))).cookie(format!("{}=; Path=/; Max-Age=0", crate::watch::profiles::COOKIE)))
}

/// POST /api/auth/accounts/switch `{ user_id }`.
pub async fn switch(req: Req) -> R<Reply> {
    let to = req.ji("user_id").ok_or_else(|| Reply::err(400, "Which account?"))?;
    let mut list = stash(&req);
    let pos = list.iter().position(|(_, i)| *i == to).ok_or_else(|| Reply::err(404, "That account isn't signed in here any more. Sign in again."))?;
    let (token, _) = list.remove(pos);
    if let (Some(cur), Some(id)) = (req.token(), req.session_id()) {
        if id != to {
            list.insert(0, (cur, id));
        }
    }
    list.truncate(MAX);
    let r = Reply::ok(json!({ "ok": true, "token": token })).cookie(cookie(&req, &list)).cookie(format!("{}=; Path=/; Max-Age=0", crate::watch::profiles::COOKIE));
    Ok(req.app.with_session(r, &token))
}

/// POST /api/auth/accounts/forget `{ user_id }`: takes one out of the switcher.
pub async fn forget(req: Req) -> R<Reply> {
    let id = req.ji("user_id").unwrap_or(0);
    let mut list = stash(&req);
    list.retain(|(_, i)| *i != id);
    Ok(Reply::ok(json!({ "ok": true })).cookie(cookie(&req, &list)))
}
