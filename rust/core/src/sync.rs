//! Account syncing for the apps (server: rust/server/src/sync/):
//!
//! - signed-in devices: list, sign one out, all others, everywhere;
//! - the live change stream (`/api/me/sync/events`): [`SyncListener`] hears
//!   which kind of thing changed (progress, queue, notes, settings, notify,
//!   messages, profiles, downloads, hidden, collections), handoffs sent to
//!   this device, and being signed out. It reconnects by itself with backoff
//!   and stops on sign-out or [`NyxCore::stop_sync`];
//! - handoff: send what's playing to another device, or pick one up;
//! - offline copies per device: [`NyxCore::report_downloads`] sends this
//!   device's list and returns the ones another device asked to delete;
//! - several accounts on one device (kept through `PlatformStore` values).

use crate::{CoreError, NyxCore, on_rt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What this app tells the server it is (device list labels).
pub(crate) fn client_tag() -> &'static str {
    if cfg!(target_os = "tvos") { "tvos" } else { "ios" }
}

#[derive(uniffi::Record, Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct DeviceSession {
    pub id: String,
    pub device: String,
    pub kind: String,
    pub current: bool,
    pub online: bool,
    pub created_at: Option<String>,
    pub last_seen_at: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Handoff {
    pub media_id: i64,
    pub t: f64,
    pub from: String,
}

#[derive(uniffi::Record, Clone, Debug, Serialize, Deserialize)]
pub struct DownloadReport {
    pub media_id: i64,
    pub quality: String,
    pub bytes: i64,
}

#[derive(uniffi::Record, Clone, Debug, Default, Serialize, Deserialize)]
pub struct SavedAccount {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub current: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredAccount {
    user_id: i64,
    username: String,
    display_name: String,
    token: String,
}

const ACCOUNTS_KEY: &str = "nyx_accounts";
const MAX_ACCOUNTS: usize = 5;

/// Swift hears about changes here (called off the main thread).
#[uniffi::export(with_foreign)]
pub trait SyncListener: Send + Sync {
    /// `kind`: progress, queue, notes, settings, notify, messages, profiles,
    /// downloads, hidden, collections, or "all" (refresh everything).
    fn changed(&self, kind: String, media_id: i64);
    fn handoff(&self, handoff: Handoff);
    /// This device was signed out on the server.
    fn signed_out(&self);
}

/// Bumped to stop the running stream (a new start or stop).
static GENERATION: AtomicU64 = AtomicU64::new(0);
static CURSOR: Mutex<u64> = Mutex::new(0);

/// One `data:` payload of the stream -> (event name, JSON).
pub(crate) fn parse_frames(buf: &mut String) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    while let Some(end) = buf.find("\n\n") {
        let frame: String = buf.drain(..end + 2).collect();
        let (mut event, mut data) = ("message".to_string(), String::new());
        for line in frame.lines() {
            if let Some(e) = line.strip_prefix("event: ") {
                event = e.trim().to_string();
            } else if let Some(d) = line.strip_prefix("data: ") {
                data.push_str(d);
            }
        }
        if !data.is_empty() {
            out.push((event, serde_json::from_str(&data).unwrap_or(Value::Null)));
        }
    }
    // A runaway frame (no blank line) is dropped rather than growing forever.
    if buf.len() > 64 * 1024 {
        buf.clear();
    }
    out
}

#[uniffi::export]
impl NyxCore {
    // ---- devices ---------------------------------------------------------------------------------

    pub async fn sessions(&self) -> Result<Vec<DeviceSession>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::GET, "/api/me/sessions", None).await?;
            Ok(serde_json::from_value(v["sessions"].clone()).unwrap_or_default())
        })
        .await
    }

    /// Signs one device out (the id from `sessions`). Signing this device
    /// out also forgets the token here.
    pub async fn revoke_session(&self, id: String) -> Result<(), CoreError> {
        let i = self.inner.clone();
        let v = on_rt(async move { i.send(reqwest::Method::POST, &format!("/api/me/sessions/{id}/revoke"), Some(json!({}))).await }).await?;
        if v["was_this_device"].as_bool() == Some(true) {
            self.set_token(None);
        }
        Ok(())
    }

    /// Every other device is signed out; this one keeps going on a new token.
    pub async fn sign_out_other_devices(&self) -> Result<(), CoreError> {
        let i = self.inner.clone();
        let v = on_rt(async move { i.send(reqwest::Method::POST, "/api/me/sessions/revoke-others", Some(json!({}))).await }).await?;
        if let Some(t) = v["token"].as_str() {
            self.set_token(Some(t.to_string()));
        }
        Ok(())
    }

    /// Every device, this one included.
    pub async fn sign_out_everywhere(&self) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.send(reqwest::Method::POST, "/api/auth/logout-everywhere", Some(json!({}))).await }).await?;
        self.set_token(None);
        Ok(())
    }

    // ---- handoff -----------------------------------------------------------------------------------

    /// Sends the video at `t` seconds to another of your devices. True when
    /// that device has Nyxframe open right now.
    pub async fn handoff_send(&self, media_id: i64, t: f64, device_id: String) -> Result<bool, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, "/api/me/handoff", Some(json!({ "media_id": media_id, "t": t, "device": device_id }))).await?;
            Ok(v["live"].as_bool().unwrap_or(false))
        })
        .await
    }

    /// A video another device sent here in the last two minutes (once).
    pub async fn handoff_take(&self) -> Result<Option<Handoff>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::GET, "/api/me/handoff", None).await?;
            Ok(serde_json::from_value::<Handoff>(v).ok().filter(|h| h.media_id > 0))
        })
        .await
    }

    // ---- offline copies per device -------------------------------------------------------------------

    /// This device's offline list; returns media ids to delete here.
    pub async fn report_downloads(&self, items: Vec<DownloadReport>) -> Result<Vec<i64>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::PUT, "/api/me/downloads", Some(json!({ "items": items.into_iter().take(500).collect::<Vec<_>>() }))).await?;
            Ok(v["remove"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default())
        })
        .await
    }

    // ---- live stream -----------------------------------------------------------------------------------

    /// Opens the change stream (replacing one already running).
    pub fn start_sync(&self, listener: Arc<dyn SyncListener>) {
        let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
        let i = self.inner.clone();
        crate::RT.spawn(async move {
            let mut wait = 2u64;
            loop {
                if GENERATION.load(Ordering::SeqCst) != generation || i.token.read().unwrap_or_else(|e| e.into_inner()).is_none() {
                    return;
                }
                match run_stream(&i, &listener, generation).await {
                    Ok(true) => return,
                    Ok(false) => wait = 2,
                    Err(_) => {
                        // Catch up on what changed while away (cheap cursor check).
                        catch_up(&i, &listener).await;
                    }
                }
                tokio::time::sleep(Duration::from_secs(wait)).await;
                wait = (wait * 2).min(300);
            }
        });
    }

    pub fn stop_sync(&self) {
        GENERATION.fetch_add(1, Ordering::SeqCst);
    }

    // ---- several accounts ------------------------------------------------------------------------------

    pub fn saved_accounts(&self) -> Vec<SavedAccount> {
        let cur = self.token();
        stored(self).into_iter().map(|a| SavedAccount { current: cur.as_deref() == Some(a.token.as_str()), user_id: a.user_id, username: a.username, display_name: a.display_name }).collect()
    }

    /// Remembers the signed-in account (call after every sign-in).
    pub fn remember_account(&self, user_id: i64, username: String, display_name: String) {
        let Some(token) = self.token() else { return };
        let mut list = stored(self);
        list.retain(|a| a.user_id != user_id);
        list.insert(0, StoredAccount { user_id, username, display_name, token });
        list.truncate(MAX_ACCOUNTS);
        save_stored(self, &list);
    }

    /// Switches to a remembered account. False when it needs signing in again.
    pub async fn switch_account(&self, user_id: i64) -> bool {
        let Some(a) = stored(self).into_iter().find(|a| a.user_id == user_id) else { return false };
        let previous = self.token();
        self.set_token(Some(a.token.clone()));
        self.clear_profile_for_switch();
        let i = self.inner.clone();
        let ok = on_rt(async move { i.send(reqwest::Method::GET, "/api/me", None).await.is_ok() }).await;
        if !ok {
            self.set_token(previous);
            self.forget_account(user_id);
        }
        ok
    }

    pub fn forget_account(&self, user_id: i64) {
        let mut list = stored(self);
        list.retain(|a| a.user_id != user_id);
        save_stored(self, &list);
    }
}

impl NyxCore {
    fn clear_profile_for_switch(&self) {
        *self.inner.profile.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

fn stored(core: &NyxCore) -> Vec<StoredAccount> {
    core.inner.store.load_value(ACCOUNTS_KEY.into()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save_stored(core: &NyxCore, list: &[StoredAccount]) {
    core.inner.store.save_value(ACCOUNTS_KEY.into(), serde_json::to_string(list).ok().filter(|_| !list.is_empty()));
}

async fn catch_up(i: &crate::Inner, listener: &Arc<dyn SyncListener>) {
    let since = *CURSOR.lock().unwrap_or_else(|e| e.into_inner());
    if since == 0 {
        return;
    }
    let Ok(v) = i.send(reqwest::Method::GET, &format!("/api/me/sync?since={since}"), None).await else { return };
    if let Some(c) = v["cursor"].as_u64() {
        *CURSOR.lock().unwrap_or_else(|e| e.into_inner()) = c;
    }
    if v["full"].as_bool() == Some(true) {
        listener.changed("all".into(), 0);
        return;
    }
    for k in v["changed"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        listener.changed(k.to_string(), 0);
    }
}

/// Runs one stream connection. Ok(true): stop for good (signed out).
async fn run_stream(i: &crate::Inner, listener: &Arc<dyn SyncListener>, generation: u64) -> Result<bool, CoreError> {
    let url = i.url("/api/me/sync/events", &Default::default())?;
    let Some(token) = i.bearer_for(&url) else { return Ok(true) };
    let mut resp = i
        .http
        .get(&url)
        .bearer_auth(token)
        .header("Accept", "text/event-stream")
        .header("X-Nyx-Client", client_tag())
        .send()
        .await
        .map_err(|e| CoreError::Network { message: e.to_string() })?;
    match resp.status().as_u16() {
        200 => {}
        401 | 403 => {
            listener.signed_out();
            return Ok(true);
        }
        s => return Err(CoreError::Server { status_code: s, message: "sync unavailable".into() }),
    }
    let mut buf = String::new();
    loop {
        if GENERATION.load(Ordering::SeqCst) != generation {
            return Ok(true);
        }
        // The server pings every 25 s; 60 s of silence means a dead link.
        let chunk = tokio::time::timeout(Duration::from_secs(60), resp.chunk()).await;
        let Ok(Ok(Some(bytes))) = chunk else { return Err(CoreError::Network { message: "stream ended".into() }) };
        buf.push_str(&String::from_utf8_lossy(&bytes));
        for (event, d) in parse_frames(&mut buf) {
            match event.as_str() {
                "hello" => {
                    let before = *CURSOR.lock().unwrap_or_else(|e| e.into_inner());
                    if before > 0 {
                        // Back after a gap: refresh what changed meanwhile.
                        catch_up(i, listener).await;
                    }
                    if let Some(c) = d["cursor"].as_u64() {
                        *CURSOR.lock().unwrap_or_else(|e| e.into_inner()) = c;
                    }
                }
                "resync" => listener.changed("all".into(), 0),
                "change" => {
                    if let Some(c) = d["seq"].as_u64() {
                        *CURSOR.lock().unwrap_or_else(|e| e.into_inner()) = c;
                    }
                    let kind = d["kind"].as_str().unwrap_or("").to_string();
                    match kind.as_str() {
                        "handoff" => listener.handoff(serde_json::from_value(d.clone()).unwrap_or_default()),
                        "signed_out" => {
                            listener.signed_out();
                            return Ok(true);
                        }
                        "" => {}
                        _ => listener.changed(kind, d["media_id"].as_i64().unwrap_or(0)),
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_split_and_parse() {
        let mut b = String::from("event: hello\ndata: {\"cursor\":5}\n\n: ping\n\nevent: change\nid: 6\ndata: {\"seq\":6,\"kind\":\"queue\"}\n\nevent: cha");
        let f = parse_frames(&mut b);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].0, "hello");
        assert_eq!(f[1].1["kind"], "queue");
        assert_eq!(b, "event: cha");
    }

    #[test]
    fn handoff_decodes() {
        let h: Handoff = serde_json::from_value(json!({ "seq": 1, "kind": "handoff", "media_id": 9, "t": 12.5, "from": "Safari on Mac" })).unwrap();
        assert_eq!((h.media_id, h.t), (9, 12.5));
    }
}
