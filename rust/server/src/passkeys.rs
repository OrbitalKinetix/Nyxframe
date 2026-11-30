//! Passkeys (WebAuthn, discoverable credentials) and the iPhone / Apple TV
//! app hand-off (2026-11-30, ported from SwarmPanel's signin.rs).
//!
//! * Account settings and `/app-auth` create passkeys; the sign-in page and
//!   `/app-auth` sign in with one, no username or password needed -- the way
//!   back in for someone who forgot their password.
//! * Apps can't use passkeys in-app: a sideloaded app (free Apple ID) can't
//!   carry the Associated Domains entitlement the in-app passkey API needs.
//!   So the app opens `/app-auth?state=..&challenge=..` in Apple's sign-in
//!   sheet (ASWebAuthenticationSession), where Safari's own passkey support
//!   (iCloud Keychain) works; the page redirects to
//!   `nyxframe://auth?code=..&state=..` and the app trades the one-time code
//!   plus its PKCE verifier for a session (`POST /api/auth/app-code`).
//!
//! Table: nyx_passkeys. Challenges and hand-off codes live in memory for a
//! few minutes (a restart just means trying again).

use crate::app::{App, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};
use webauthn_rs::prelude::*;

const CHALLENGE_TTL: Duration = Duration::from_secs(300);
const APP_CODE_TTL: Duration = Duration::from_secs(120);
/// Only these callbacks may receive a hand-off code.
pub const APP_REDIRECTS: &[&str] = &["nyxframe://auth", "nyxframetv://auth"];
/// High half of the WebAuthn user handle: "NYXFRAME".
const HANDLE_TAG: u64 = 0x4e59_5846_5241_4d45;

struct Expiring<T> {
    at: Instant,
    ttl: Duration,
    v: T,
}

struct Store<T>(Mutex<HashMap<String, Expiring<T>>>);

impl<T> Default for Store<T> {
    fn default() -> Self {
        Store(Mutex::new(HashMap::new()))
    }
}

impl<T> Store<T> {
    fn put(&self, k: String, v: T, ttl: Duration) {
        let mut m = self.0.lock().unwrap();
        m.retain(|_, e| e.at.elapsed() < e.ttl);
        if m.len() < 5000 {
            m.insert(k, Expiring { at: Instant::now(), ttl, v });
        }
    }
    fn take(&self, k: &str) -> Option<T> {
        self.0.lock().unwrap().remove(k).filter(|e| e.at.elapsed() < e.ttl).map(|e| e.v)
    }
}

static REG: LazyLock<Store<(i64, PasskeyRegistration)>> = LazyLock::new(Default::default);
static AUTH: LazyLock<Store<DiscoverableAuthentication>> = LazyLock::new(Default::default);
static APP_CODES: LazyLock<Store<(i64, String)>> = LazyLock::new(Default::default);
static WEBAUTHN: LazyLock<Mutex<Option<std::sync::Arc<Webauthn>>>> = LazyLock::new(Default::default);
static TABLES: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

fn rand_token(bytes: usize) -> String {
    let v: Vec<u8> = (0..bytes).map(|_| rand::random::<u8>()).collect();
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, v)
}

pub fn pkce_challenge(verifier: &str) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, Sha256::digest(verifier.as_bytes()))
}

fn origin(app: &App) -> String {
    std::env::var("GALLERY_PASSKEY_ORIGIN").ok().filter(|o| !o.is_empty()).unwrap_or_else(|| app.settings.public_origin.trim_end_matches('/').to_string())
}

fn webauthn(app: &App) -> R<std::sync::Arc<Webauthn>> {
    if let Some(w) = WEBAUTHN.lock().unwrap().as_ref() {
        return Ok(w.clone());
    }
    let o = origin(app);
    let url = Url::parse(&o).map_err(|_| Reply::err(503, "Passkeys aren't set up on this server (no public URL)."))?;
    let rp = url.host_str().ok_or_else(|| Reply::err(503, "Passkeys aren't set up on this server (no public host)."))?.to_string();
    let w = WebauthnBuilder::new(&rp, &url).and_then(|b| b.rp_name("Nyxframe").build()).map_err(|e| Reply::err(503, format!("Passkeys unavailable: {e}")))?;
    let w = std::sync::Arc::new(w);
    *WEBAUTHN.lock().unwrap() = Some(w.clone());
    Ok(w)
}

async fn tables(app: &App) {
    TABLES
        .get_or_init(|| async {
            let _ = app
                .db
                .batch(
                    "CREATE TABLE IF NOT EXISTS nyx_passkeys (id BIGSERIAL PRIMARY KEY, user_id BIGINT NOT NULL, cred_id TEXT NOT NULL UNIQUE, passkey JSONB NOT NULL, \
                     name TEXT NOT NULL DEFAULT 'Passkey', created_at TIMESTAMPTZ NOT NULL DEFAULT now(), last_used_at TIMESTAMPTZ);
                     CREATE INDEX IF NOT EXISTS nyx_passkeys_user_idx ON nyx_passkeys (user_id);",
                )
                .await;
        })
        .await;
}

fn user_uuid(id: i64) -> Uuid {
    Uuid::from_u64_pair(HANDLE_TAG, id as u64)
}

fn uuid_user(u: &Uuid) -> Option<i64> {
    let (hi, lo) = u.as_u64_pair();
    (hi == HANDLE_TAG).then_some(lo as i64)
}

fn cred_key(id: &CredentialID) -> String {
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, id.as_ref())
}

async fn passkeys_of(app: &App, user: i64) -> Vec<(i64, Passkey)> {
    app.db
        .all("SELECT id, passkey::text AS pk FROM nyx_passkeys WHERE user_id = $1", &[user.into()])
        .await
        .into_iter()
        .filter_map(|r| Some((r.i("id")?, serde_json::from_str::<Passkey>(&r.s("pk")?).ok()?)))
        .collect()
}

async fn list_rows(app: &App, user: i64) -> Vec<Value> {
    app.db.all("SELECT id, name, created_at, last_used_at FROM nyx_passkeys WHERE user_id = $1 ORDER BY created_at", &[user.into()]).await
}

/// Discoverable (resident) credentials: sign-in needs no username.
fn discoverable(mut opts: Value) -> Value {
    if let Some(pk) = opts.get_mut("publicKey") {
        pk["authenticatorSelection"]["residentKey"] = json!("required");
        pk["authenticatorSelection"]["requireResidentKey"] = json!(true);
    }
    opts
}

async fn me(req: &Req) -> R<(Value, i64)> {
    let user = req.current_user().await?;
    tables(&req.app).await;
    let id = uid(&user);
    Ok((user, id))
}

/// GET /api/passkeys
pub async fn list(req: Req) -> R<Reply> {
    let (_, id) = me(&req).await?;
    Ok(Reply::ok(json!({ "passkeys": list_rows(&req.app, id).await })))
}

/// POST /api/passkeys/register/start
pub async fn register_start(req: Req) -> R<Reply> {
    let (user, id) = me(&req).await?;
    req.app.rate_check(&format!("passkey-reg:{id}"), 20, 600).await?;
    let w = webauthn(&req.app)?;
    let existing: Vec<CredentialID> = passkeys_of(&req.app, id).await.into_iter().map(|(_, p)| p.cred_id().clone()).collect();
    let name = user.s("username").unwrap_or_else(|| format!("user{id}"));
    let display = user.s("display_name").filter(|d| !d.is_empty()).unwrap_or_else(|| name.clone());
    let (ccr, state) = w.start_passkey_registration(user_uuid(id), &name, &display, Some(existing)).map_err(|e| Reply::err(400, format!("Could not start: {e}")))?;
    let challenge = rand_token(18);
    REG.put(challenge.clone(), (id, state), CHALLENGE_TTL);
    Ok(Reply::ok(json!({ "challenge_id": challenge, "options": discoverable(serde_json::to_value(&ccr).unwrap_or(Value::Null)) })))
}

/// POST /api/passkeys/register/finish {challenge_id, credential, name}
pub async fn register_finish(req: Req) -> R<Reply> {
    let (_, id) = me(&req).await?;
    let (owner, state) = REG.take(&req.js("challenge_id").unwrap_or_default()).ok_or_else(|| Reply::err(400, "That passkey request expired. Try again."))?;
    if owner != id {
        return Err(Reply::err(403, "That passkey request belongs to another account."));
    }
    let cred: RegisterPublicKeyCredential = serde_json::from_value(req.json.get("credential").cloned().unwrap_or(Value::Null)).map_err(|e| Reply::err(400, format!("Bad credential: {e}")))?;
    let pk = webauthn(&req.app)?.finish_passkey_registration(&cred, &state).map_err(|e| Reply::err(400, format!("The passkey couldn't be verified: {e}")))?;
    let name: String = req.js("name").map(|n| n.trim().chars().take(60).collect()).filter(|n: &String| !n.is_empty()).unwrap_or_else(|| "Passkey".into());
    req.app
        .db
        .exec("INSERT INTO nyx_passkeys (user_id, cred_id, passkey, name) VALUES ($1, $2, $3::jsonb, $4)", &[id.into(), cred_key(pk.cred_id()).into(), serde_json::to_string(&pk).unwrap_or_default().into(), name.into()])
        .await
        .map_err(|e| Reply::err(400, if e.contains("duplicate") { "This passkey is already registered.".to_string() } else { e }))?;
    req.app.telemetry.count("passkey_added", 1);
    Ok(Reply::ok(json!({ "ok": true, "passkeys": list_rows(&req.app, id).await })))
}

/// POST /api/passkeys/{id}/delete
pub async fn delete(req: Req) -> R<Reply> {
    let (_, id) = me(&req).await?;
    let pid = req.pi("id").ok_or_else(|| Reply::err(400, "Bad id"))?;
    let n = req.app.db.exec("DELETE FROM nyx_passkeys WHERE id = $1 AND user_id = $2", &[pid.into(), id.into()]).await.map_err(|e| Reply::err(500, e))?;
    if n == 0 {
        return Err(Reply::err(404, "Passkey not found."));
    }
    Ok(Reply::ok(json!({ "ok": true, "passkeys": list_rows(&req.app, id).await })))
}

/// POST /api/passkeys/login/start
pub async fn login_start(req: Req) -> R<Reply> {
    tables(&req.app).await;
    req.app.rate_check(&format!("passkey-login:{}", req.client_ip), 30, 600).await?;
    let (rcr, state) = webauthn(&req.app)?.start_discoverable_authentication().map_err(|e| Reply::err(400, format!("Could not start: {e}")))?;
    let challenge = rand_token(18);
    AUTH.put(challenge.clone(), state, CHALLENGE_TTL);
    let mut options = serde_json::to_value(&rcr).unwrap_or(Value::Null);
    if let Some(o) = options.as_object_mut() {
        o.remove("mediation"); // a button wants the modal prompt, not autofill
    }
    Ok(Reply::ok(json!({ "challenge_id": challenge, "options": options })))
}

async fn verify_assertion(req: &Req) -> R<i64> {
    let state = AUTH.take(&req.js("challenge_id").unwrap_or_default()).ok_or_else(|| Reply::err(400, "That sign-in request expired. Try again."))?;
    let cred: PublicKeyCredential = serde_json::from_value(req.json.get("credential").cloned().unwrap_or(Value::Null)).map_err(|e| Reply::err(400, format!("Bad credential: {e}")))?;
    let w = webauthn(&req.app)?;
    let (handle, cred_id) = w.identify_discoverable_authentication(&cred).map_err(|_| Reply::err(401, "Unknown passkey."))?;
    let user = uuid_user(&handle).ok_or_else(|| Reply::err(401, "This passkey belongs to another site."))?;
    let Some((row, mut pk)) = passkeys_of(&req.app, user).await.into_iter().find(|(_, p)| p.cred_id().as_ref() == cred_id) else {
        req.app.telemetry.count("passkey_login_unknown", 1);
        return Err(Reply::err(401, "This passkey isn't registered (it may have been removed)."));
    };
    let res = w.finish_discoverable_authentication(&cred, state, &[DiscoverableKey::from(&pk)]).map_err(|_| {
        req.app.telemetry.count("passkey_login_failed", 1);
        Reply::err(401, "The passkey couldn't be verified.")
    })?;
    if res.needs_update() {
        pk.update_credential(&res);
    }
    let _ = req.app.db.exec("UPDATE nyx_passkeys SET passkey = $1::jsonb, last_used_at = now() WHERE id = $2", &[serde_json::to_string(&pk).unwrap_or_default().into(), row.into()]).await;
    Ok(user)
}

/// A passkey is something you have and are: no second factor on top.
async fn session_for(req: &Req, user: i64) -> R<(Value, String)> {
    req.app.invalidate_user(user);
    let (u, banned) = req.app.get_user_ban(user).await.ok_or_else(|| Reply::err(401, "Account not found."))?;
    if banned {
        return Err(Reply::err(403, u.s("ban_reason").unwrap_or_else(|| "Your account has been suspended.".into())));
    }
    let _ = req.app.db.exec("UPDATE users SET last_login_at=now(), last_seen_at=now() WHERE id=$1", &[user.into()]).await;
    let token = req.app.issue_session(&u);
    Ok((u, token))
}

/// The app's request carried through `/app-auth`.
pub struct AppRequest {
    pub state: String,
    pub challenge: String,
    pub redirect: String,
}

impl AppRequest {
    pub fn from_map(m: &HashMap<String, String>) -> Option<Self> {
        let g = |k: &str| m.get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let r = AppRequest { state: g("state")?, challenge: g("challenge")?, redirect: g("redirect").unwrap_or_else(|| APP_REDIRECTS[0].into()) };
        (APP_REDIRECTS.contains(&r.redirect.as_str()) && (8..=128).contains(&r.state.len()) && (43..=128).contains(&r.challenge.len())).then_some(r)
    }
    pub fn json(&self) -> Value {
        json!({ "state": self.state, "challenge": self.challenge, "redirect": self.redirect })
    }
}

/// One-time code + the callback URL for the app.
pub fn finish_app(user: i64, r: &AppRequest) -> String {
    let code = rand_token(24);
    APP_CODES.put(code.clone(), (user, r.challenge.clone()), APP_CODE_TTL);
    format!("{}?code={}&state={}", r.redirect, urlencoding::encode(&code), urlencoding::encode(&r.state))
}

fn app_request(v: &Value) -> Option<AppRequest> {
    let m: HashMap<String, String> = v.as_object()?.iter().filter_map(|(k, x)| x.as_str().map(|s| (k.clone(), s.to_string()))).collect();
    AppRequest::from_map(&m)
}

/// POST /api/passkeys/login/finish {challenge_id, credential, app?}
pub async fn login_finish(req: Req) -> R<Reply> {
    let user = verify_assertion(&req).await?;
    req.app.telemetry.count("passkey_login", 1);
    if let Some(a) = req.json.get("app").filter(|v| v.is_object()) {
        let r = app_request(a).ok_or_else(|| Reply::err(400, "This app sign-in link is not valid."))?;
        return Ok(Reply::ok(json!({ "ok": true, "redirect": finish_app(user, &r) })));
    }
    let (u, token) = session_for(&req, user).await?;
    Ok(req.app.with_session(Reply::ok(json!({ "user": req.with_user_urls(u), "token": token })), &token))
}

/// POST /api/auth/app-handoff {app}: a signed-in browser (password just
/// typed, or a passkey just made on /app-auth) hands its account to the app.
pub async fn app_handoff(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let r = req.json.get("app").and_then(app_request).ok_or_else(|| Reply::err(400, "This app sign-in link is not valid."))?;
    Ok(Reply::ok(json!({ "ok": true, "redirect": finish_app(uid(&user), &r) })))
}

/// POST /api/auth/app-code {code, code_verifier}
pub async fn app_code(req: Req) -> R<Reply> {
    req.app.rate_check(&format!("app-code:{}", req.client_ip), 30, 600).await?;
    let (user, challenge) = APP_CODES.take(&req.js("code").unwrap_or_default()).ok_or_else(|| Reply::err(400, "This sign-in code expired or was already used."))?;
    if pkce_challenge(&req.js("code_verifier").unwrap_or_default()) != challenge {
        return Err(Reply::err(400, "This sign-in code doesn't match the app that asked for it."));
    }
    let (u, token) = session_for(&req, user).await?;
    Ok(Reply::ok(json!({ "user": req.with_user_urls(u), "token": token })))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_handles_round_trip() {
        assert_eq!(uuid_user(&user_uuid(42)), Some(42));
        assert_eq!(uuid_user(&Uuid::from_u64_pair(1, 42)), None);
    }
    #[test]
    fn app_requests_are_checked() {
        let ch = pkce_challenge("verifier-verifier-verifier-verifier-verifier");
        let mut m = HashMap::from([("state".to_string(), "abcdefgh12".to_string()), ("challenge".to_string(), ch.clone())]);
        assert!(AppRequest::from_map(&m).is_some());
        m.insert("redirect".into(), "https://evil.example/cb".into());
        assert!(AppRequest::from_map(&m).is_none());
        m.insert("redirect".into(), "nyxframe://auth".into());
        let r = AppRequest::from_map(&m).unwrap();
        let url = finish_app(7, &r);
        assert!(url.starts_with("nyxframe://auth?code="));
    }
}
