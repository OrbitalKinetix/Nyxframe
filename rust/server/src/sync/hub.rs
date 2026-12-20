//! One live change stream per signed-in device (`GET /api/me/sync/events`,
//! server-sent events) and a cursor for devices that only check now and then
//! (`GET /api/me/sync?since=`).
//!
//! An event only says *what kind* of thing changed (progress, queue, notes,
//! settings, notifications, messages, profiles, downloads) plus a small hint
//! (a media id); the device then fetches just that part. Nothing private
//! travels twice, and a missed event costs one refetch, never wrong data.
//!
//! Memory: one small entry per account that had a change or a listener in
//! the last hour (the 64 newest change kinds), at most 5,000 accounts;
//! streams are capped per account (8) and for the whole site (3,000).

use crate::app::uid;
use crate::http::{R, Reply, Req};
use axum::body::{Body, Bytes};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

const RING: usize = 64;
const MAX_ACCOUNTS: usize = 5_000;
const PER_ACCOUNT: usize = 8;
const SITE_WIDE: usize = 3_000;
const PING: Duration = Duration::from_secs(25);

#[derive(Debug)]
pub struct Event {
    pub seq: u64,
    pub kind: &'static str,
    /// Only this device (sid hash) should act on it; None = every device.
    pub target: Option<String>,
    pub data: Value,
}

struct Hub {
    tx: broadcast::Sender<Arc<Event>>,
    recent: VecDeque<(u64, &'static str)>,
    devices: HashMap<String, usize>,
    used: Instant,
}

impl Hub {
    fn new() -> Self {
        Self { tx: broadcast::channel(32).0, recent: VecDeque::new(), devices: HashMap::new(), used: Instant::now() }
    }
}

static HUBS: LazyLock<Mutex<HashMap<i64, Hub>>> = LazyLock::new(Default::default);
/// Cursors start at the boot time in ms, so a cursor from before a restart
/// is always older than anything kept and gets a full refresh.
static SEQ: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(1) * 1000));
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn hubs() -> std::sync::MutexGuard<'static, HashMap<i64, Hub>> {
    HUBS.lock().unwrap_or_else(|e| e.into_inner())
}

fn hub(m: &mut HashMap<i64, Hub>, user: i64) -> &mut Hub {
    if m.len() >= MAX_ACCOUNTS && !m.contains_key(&user) {
        m.retain(|_, h| h.tx.receiver_count() > 0 || h.used.elapsed() < Duration::from_secs(3600));
        if m.len() >= MAX_ACCOUNTS {
            // Still full: drop the quietest entry without listeners.
            if let Some(k) = m.iter().filter(|(_, h)| h.tx.receiver_count() == 0).min_by_key(|(_, h)| h.used).map(|(k, _)| *k) {
                m.remove(&k);
            }
        }
    }
    let h = m.entry(user).or_insert_with(Hub::new);
    h.used = Instant::now();
    h
}

fn send(user: i64, kind: &'static str, target: Option<String>, data: Value) {
    if user <= 0 || crate::upgrades::off("sync_stream") {
        return;
    }
    let seq = SEQ.fetch_add(1, Ordering::Relaxed) + 1;
    let mut m = hubs();
    let h = hub(&mut m, user);
    if target.is_none() {
        h.recent.push_back((seq, kind));
        while h.recent.len() > RING {
            h.recent.pop_front();
        }
    }
    let _ = h.tx.send(Arc::new(Event { seq, kind, target, data }));
}

/// Tells every device of `user` that `kind` changed.
pub fn emit(user: i64, kind: &'static str, data: Value) {
    send(user, kind, None, data);
}

/// Tells one device (sid hash) something (handoff).
pub fn emit_to(user: i64, sid_hash: &str, kind: &'static str, data: Value) {
    send(user, kind, Some(sid_hash.to_string()), data);
}

/// A signed-out device (or all of them) closes its stream and forgets the session.
pub fn kick(user: i64, sid_hash: Option<&str>) {
    send(user, "signed_out", sid_hash.map(str::to_string), json!({}));
}

/// Sid hashes of the account's devices that have a stream open now.
pub fn online(user: i64) -> HashSet<String> {
    hubs().get(&user).map(|h| h.devices.iter().filter(|(_, n)| **n > 0).map(|(k, _)| k.clone()).collect()).unwrap_or_default()
}

/// The signed-in account behind a write request (verified token), if any.
pub fn writer(app: &crate::app::App, headers: &axum::http::HeaderMap) -> Option<i64> {
    let token = crate::auth::bearer(headers.get("authorization").and_then(|v| v.to_str().ok())).or_else(|| {
        let c = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
        c.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == crate::app::SESSION_COOKIE).map(|(_, v)| v.to_string())
    })?;
    let p = crate::auth::verify_token(app.secret(), &token).filter(super::sessions::allowed)?;
    crate::auth::id_of(&p["id"])
}

/// The kind of synced thing a successful write to `path` changed.
pub fn kind_for(path: &str) -> Option<&'static str> {
    let p = path.trim_end_matches('/');
    let seg: Vec<&str> = p.split('/').collect();
    Some(match seg.as_slice() {
        ["", "api", "media", _, "watch-progress" | "watched"] => "progress",
        ["", "api", "me", "queue", ..] => "queue",
        ["", "api", "me", "offline-queue", ..] => "offline_queue",
        ["", "api", "media", _, "notes"] | ["", "api", "notes", ..] => "notes",
        ["", "api", "me", "settings" | "profile" | "creator-prefs", ..] => "settings",
        ["", "api", "me", "profiles", ..] => "profiles",
        ["", "api", "media", _, "hide"] | ["", "api", "me", "muted-tags" | "muted-creators" | "hidden", ..] => "hidden",
        ["", "api", "messages", ..] | ["", "api", "threads", ..] => "messages",
        ["", "api", "notifications", ..] => "notify",
        ["", "api", "collections", ..] | ["", "api", "media", _, "bookmark" | "collections"] => "collections",
        _ => return None,
    })
}

/// After a successful write: tell the account's devices.
pub fn after_write(user: i64, path: &str) {
    if let Some(k) = kind_for(path) {
        let media = path.split('/').nth(3).and_then(|s| s.parse::<i64>().ok());
        emit(user, k, media.map(|m| json!({ "media_id": m })).unwrap_or_else(|| json!({})));
    }
}

/// What changed after `since` (kinds, oldest first) or None when the cursor
/// is older than what is kept (the device refreshes everything).
pub fn since(user: i64, since: u64) -> (u64, Option<Vec<&'static str>>) {
    let cur = SEQ.load(Ordering::Relaxed);
    let m = hubs();
    let Some(h) = m.get(&user) else { return (cur, if since >= boot_floor() { Some(vec![]) } else { None }) };
    let oldest = h.recent.front().map(|(s, _)| *s).unwrap_or(cur);
    if since + 1 < oldest && h.recent.len() >= RING {
        return (cur, None);
    }
    if since < boot_floor() {
        return (cur, None);
    }
    let mut kinds: Vec<&'static str> = Vec::new();
    for (s, k) in &h.recent {
        if *s > since && !kinds.contains(k) {
            kinds.push(k);
        }
    }
    (cur, Some(kinds))
}

fn boot_floor() -> u64 {
    static FLOOR: LazyLock<u64> = LazyLock::new(|| SEQ.load(Ordering::Relaxed));
    *FLOOR
}

/// GET /api/me/sync?since=N -> `{ cursor, changed: [kinds] }` or `{ cursor, full: true }`.
pub async fn poll(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let _ = boot_floor();
    let s = req.q("since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let (cursor, kinds) = since(uid(&user), s);
    let body = match kinds {
        Some(k) => json!({ "cursor": cursor, "changed": k, "full": false }),
        None => json!({ "cursor": cursor, "changed": [], "full": true }),
    };
    Ok(Reply::ok(body).header("Cache-Control", "private, no-store"))
}

struct Leave {
    user: i64,
    sid: String,
}

impl Drop for Leave {
    fn drop(&mut self) {
        OPEN.fetch_sub(1, Ordering::Relaxed);
        let mut m = hubs();
        if let Some(h) = m.get_mut(&self.user) {
            if let Some(n) = h.devices.get_mut(&self.sid) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    h.devices.remove(&self.sid);
                }
            }
        }
    }
}

fn frame(e: &Event) -> Bytes {
    let mut d = json!({ "seq": e.seq, "kind": e.kind });
    if let (Some(o), Some(extra)) = (d.as_object_mut(), e.data.as_object()) {
        for (k, v) in extra {
            o.insert(k.clone(), v.clone());
        }
    }
    Bytes::from(format!("event: change\nid: {}\ndata: {d}\n\n", e.seq))
}

/// GET /api/me/sync/events: the device's change stream.
pub async fn events(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    if crate::upgrades::off("sync_stream") {
        return Err(Reply::err(503, "Live sync is switched off right now.").header("Retry-After", "300"));
    }
    let id = uid(&user);
    let sid = super::sessions::current(&req).unwrap_or_else(|| format!("legacy-{}", req.client_ip));
    if OPEN.load(Ordering::Relaxed) >= SITE_WIDE {
        return Err(Reply::err(503, "Too many devices are listening right now.").header("Retry-After", "60"));
    }
    let rx = {
        let mut m = hubs();
        let h = hub(&mut m, id);
        let n = h.devices.values().sum::<usize>();
        if n >= PER_ACCOUNT {
            return Err(Reply::err(429, "Too many open windows are listening for changes.").header("Retry-After", "60"));
        }
        *h.devices.entry(sid.clone()).or_insert(0) += 1;
        h.tx.subscribe()
    };
    OPEN.fetch_add(1, Ordering::Relaxed);
    let guard = Leave { user: id, sid: sid.clone() };
    let hello = Bytes::from(format!("event: hello\ndata: {}\n\n", json!({ "cursor": SEQ.load(Ordering::Relaxed) })));
    let tick = tokio::time::interval_at(tokio::time::Instant::now() + PING, PING);
    let state = (Some(hello), rx, tick, guard, sid, false);
    let stream = futures_util::stream::unfold(state, |(first, mut rx, mut tick, guard, sid, done)| async move {
        if done {
            return None;
        }
        if let Some(h) = first {
            return Some((Ok::<Bytes, Infallible>(h), (None, rx, tick, guard, sid, false)));
        }
        loop {
            tokio::select! {
                m = rx.recv() => match m {
                    Ok(e) => {
                        if e.target.as_deref().is_some_and(|t| t != sid) {
                            continue;
                        }
                        let end = e.kind == "signed_out";
                        return Some((Ok(frame(&e)), (None, rx, tick, guard, sid, end)));
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => return Some((Ok(Bytes::from_static(b"event: resync\ndata: {}\n\n")), (None, rx, tick, guard, sid, false))),
                    Err(broadcast::error::RecvError::Closed) => return None,
                },
                _ = tick.tick() => return Some((Ok(Bytes::from_static(b": ping\n\n")), (None, rx, tick, guard, sid, false))),
            }
        }
    });
    Ok(Reply::stream(200, Body::from_stream(stream), "text/event-stream; charset=utf-8").header("Cache-Control", "no-cache, no-transform").header("X-Accel-Buffering", "no"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_lists_kinds_once() {
        let _ = boot_floor();
        let user = 990_001;
        let (start, k) = since(user, SEQ.load(Ordering::Relaxed));
        assert_eq!(k, Some(vec![]));
        emit(user, "queue", json!({}));
        emit(user, "progress", json!({ "media_id": 3 }));
        emit(user, "queue", json!({}));
        let (_, k) = since(user, start);
        assert_eq!(k, Some(vec!["queue", "progress"]));
        // A cursor from before the boot: full refresh.
        assert_eq!(since(user, 5).1, None);
    }

    #[test]
    fn paths_to_kinds() {
        assert_eq!(kind_for("/api/media/12/watch-progress"), Some("progress"));
        assert_eq!(kind_for("/api/me/queue/reorder"), Some("queue"));
        assert_eq!(kind_for("/api/notes/4"), Some("notes"));
        assert_eq!(kind_for("/api/me/settings"), Some("settings"));
        assert_eq!(kind_for("/api/me/muted-tags"), Some("hidden"));
        assert_eq!(kind_for("/api/upload"), None);
        assert_eq!(kind_for("/api/media/12/like"), None);
    }

    #[test]
    fn targeted_events_skip_the_cursor() {
        let _ = boot_floor();
        let user = 990_002;
        let (start, _) = since(user, SEQ.load(Ordering::Relaxed));
        emit_to(user, "abc", "handoff", json!({ "media_id": 1 }));
        assert_eq!(since(user, start).1, Some(vec![]));
    }
}
