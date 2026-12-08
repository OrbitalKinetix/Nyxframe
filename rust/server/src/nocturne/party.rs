//! Watch parties: a room code everyone opens to watch one video together.
//!
//! Rooms live in memory and are saved to `<uploads>/_parties.json` (every
//! 10 s while something changes, and at shutdown), so a deploy or restart
//! no longer ends them: after a restart each room comes back paused where
//! it was, its chat intact, and guests' streams reconnect on their own. Each
//! guest holds a Server-Sent Events stream: the room's playback state,
//! the member list, chat and reactions arrive on it. Whoever controls the
//! room (the host, or anyone once the host allows it) posts state changes;
//! guests' players follow with `nyxframe_player::party` (speed nudges for
//! small drift, a seek for big jumps). Signing in is not needed to join.

use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::{ensure_visible, fetch_by_id};
use axum::body::{Body, Bytes};
use nyxframe_player::party::{self, State};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

const MAX_ROOMS: usize = 300;
const MAX_MEMBERS: usize = 50;
const CHAT_KEEP: usize = 60;
const CHAT_MAX_CHARS: usize = 300;
/// A room nobody is in closes after this.
const EMPTY_TTL: Duration = Duration::from_secs(15 * 60);
/// Any room closes after this.
const MAX_AGE: Duration = Duration::from_secs(12 * 3600);
const PING_EVERY: Duration = Duration::from_secs(20);
pub const REACTIONS: &[&str] = &["❤️", "😂", "😮", "🔥", "👏", "😱"];

struct Member {
    name: String,
    token: String,
    host: bool,
    last_chat: Option<Instant>,
}

struct Room {
    media_id: i64,
    title: String,
    host_key: String,
    created: Instant,
    empty_since: Option<Instant>,
    state: State,
    anyone_controls: bool,
    members: BTreeMap<u64, Member>,
    next_member: u64,
    next_chat: u64,
    chat: VecDeque<Value>,
    tx: broadcast::Sender<Arc<String>>,
}

static ROOMS: LazyLock<Mutex<HashMap<String, Room>>> = LazyLock::new(Default::default);
static SWEEPER: Once = Once::new();

fn rooms() -> std::sync::MutexGuard<'static, HashMap<String, Room>> {
    ROOMS.lock().unwrap_or_else(|e| e.into_inner())
}

/// One SSE message.
fn event(name: &str, data: &Value) -> String {
    format!("event: {name}\ndata: {data}\n\n")
}

fn state_json(s: &State) -> Value {
    json!({ "playing": s.playing, "position": s.position, "rate": s.rate, "at_ms": s.at_ms })
}

fn members_json(r: &Room) -> Value {
    Value::Array(r.members.iter().map(|(id, m)| json!({ "id": id, "name": m.name, "host": m.host })).collect())
}

fn snapshot(code: &str, r: &Room) -> Value {
    json!({
        "code": code, "media_id": r.media_id, "title": r.title,
        "state": state_json(&r.state), "anyone_controls": r.anyone_controls,
        "members": members_json(r), "chat": r.chat.iter().collect::<Vec<_>>(),
        "server_now": super::now_ms(),
    })
}

fn send(r: &Room, name: &str, data: &Value) {
    DIRTY.store(true, Ordering::Relaxed);
    let _ = r.tx.send(Arc::new(event(name, data)));
}

// ---- saving rooms across restarts ------------------------------------------------------------
static DIRTY: AtomicBool = AtomicBool::new(false);
static SAVE_PATH: OnceLock<String> = OnceLock::new();

#[derive(serde::Serialize, serde::Deserialize)]
struct SavedRoom {
    code: String,
    media_id: i64,
    title: String,
    host_key: String,
    age_secs: u64,
    position: f64,
    rate: f64,
    anyone_controls: bool,
    next_member: u64,
    next_chat: u64,
    chat: Vec<Value>,
}

/// Where the room playhead is right now (a playing room moves on).
fn position_now(s: &State) -> f64 {
    if s.playing { s.position + ((super::now_ms() - s.at_ms).max(0.0) / 1000.0) * s.rate } else { s.position }
}

/// Writes every room to the save file (atomic rename). Cheap: rooms are small.
pub fn save_now() {
    let Some(path) = SAVE_PATH.get() else { return };
    let saved: Vec<SavedRoom> = rooms()
        .iter()
        .map(|(code, r)| SavedRoom {
            code: code.clone(),
            media_id: r.media_id,
            title: r.title.clone(),
            host_key: r.host_key.clone(),
            age_secs: r.created.elapsed().as_secs(),
            position: position_now(&r.state).clamp(0.0, 86_400.0),
            rate: r.state.rate,
            anyone_controls: r.anyone_controls,
            next_member: r.next_member,
            next_chat: r.next_chat,
            chat: r.chat.iter().cloned().collect(),
        })
        .collect();
    let Ok(body) = serde_json::to_vec(&saved) else { return };
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, body).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// At startup: brings back the rooms saved before the restart, each
/// paused at the moment it was saved, with 15 minutes for people to come
/// back. Rooms past their 12 h limit are dropped.
pub fn restore(path: &str) -> usize {
    let _ = SAVE_PATH.set(path.to_string());
    let saved: Vec<SavedRoom> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut n = 0;
    {
        let mut all = rooms();
        for s in saved {
            let age = Duration::from_secs(s.age_secs);
            if age >= MAX_AGE || party::normalize_code(&s.code).as_deref() != Some(s.code.as_str()) {
                continue;
            }
            let (tx, _) = broadcast::channel(256);
            let server = s.host_key.starts_with("server:");
            let created = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
            all.insert(
                s.code,
                Room {
                    media_id: s.media_id,
                    title: s.title,
                    host_key: s.host_key,
                    created,
                    empty_since: Some(Instant::now()),
                    // A premiere (server-hosted) room has no host to press play: it carries on.
                    state: State { playing: server, position: s.position, rate: s.rate.clamp(0.25, 3.0), at_ms: super::now_ms() },
                    anyone_controls: s.anyone_controls,
                    members: BTreeMap::new(),
                    next_member: s.next_member.max(1),
                    next_chat: s.next_chat.max(1),
                    chat: s.chat.into_iter().rev().take(CHAT_KEEP).rev().collect(),
                    tx,
                },
            );
            n += 1;
        }
    }
    start_sweeper();
    n
}

fn start_sweeper() {
    SWEEPER.call_once(|| {
        tokio::spawn(async {
            loop {
                tokio::time::sleep(Duration::from_secs(10)).await;
                if DIRTY.swap(false, Ordering::Relaxed) {
                    tokio::task::spawn_blocking(save_now).await.ok();
                }
            }
        });
        tokio::spawn(async {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let mut all = rooms();
                all.retain(|_, r| {
                    let keep = r.created.elapsed() < MAX_AGE && r.empty_since.is_none_or(|t| t.elapsed() < EMPTY_TTL);
                    if !keep {
                        send(r, "ended", &json!({ "reason": "closed" }));
                    }
                    keep
                });
                drop(all);
            }
        });
    });
}

fn code_of(req: &Req) -> R<String> {
    party::normalize_code(&req.p("code")).ok_or_else(|| Reply::err(404, "That watch party doesn't exist (or has ended)."))
}

fn gone() -> Reply {
    Reply::err(404, "That watch party doesn't exist (or has ended).")
}

fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64).filter(|f| f.is_finite())
}

/// POST /api/parties `{ media_id, position?, playing? }` -> `{ code, host_key, url }`.
pub async fn create(req: Req) -> R<Reply> {
    let id = req.ji("media_id").ok_or_else(|| Reply::err(400, "media_id is required."))?;
    let viewer = req.viewer().await;
    let item = fetch_by_id(&req, id, viewer).await;
    ensure_visible(&req, item.as_ref(), viewer).await?;
    let item = item.unwrap_or_default();
    if item.s("media_kind").as_deref() != Some("video") {
        return Err(Reply::err(400, "Watch parties are for videos."));
    }
    if crate::util::tobool(item.get("is_adult")) && !req.app.viewer_adult_allowed(viewer).await {
        return Err(Reply::err(403, "Age verification required for this 18+ post."));
    }
    req.app.rate_check(&format!("party:{}", req.client_ip), 20, 3600).await?;
    start_sweeper();
    let position = num(req.json.get("position")).unwrap_or(0.0).clamp(0.0, 86_400.0);
    let host_key = crate::auth::random_hex(16);
    let (tx, _) = broadcast::channel(256);
    let mut all = rooms();
    if all.len() >= MAX_ROOMS {
        return Err(Reply::err(503, "Too many watch parties are running right now. Try again soon."));
    }
    let mut code = party::code_from(rand::random());
    while all.contains_key(&code) {
        code = party::code_from(rand::random());
    }
    all.insert(
        code.clone(),
        Room {
            media_id: id,
            title: item.s("title").unwrap_or_else(|| "Untitled".into()),
            host_key: host_key.clone(),
            created: Instant::now(),
            empty_since: Some(Instant::now()),
            state: State { playing: req.jb("playing"), position, rate: 1.0, at_ms: super::now_ms() },
            anyone_controls: false,
            members: BTreeMap::new(),
            next_member: 1,
            next_chat: 1,
            chat: VecDeque::new(),
            tx,
        },
    );
    DIRTY.store(true, Ordering::Relaxed);
    Ok(Reply::ok(json!({ "code": code, "host_key": host_key, "url": format!("{}/party/{code}", req.origin()), "watch_url": format!("/media/{id}?party={code}") })))
}

/// A room the server hosts (premieres): playing from the top at
/// `start_ms` (server clock), nobody can pause it for everyone, chat and
/// reactions as usual. Returns its code (an existing open room for the
/// same video is reused).
pub fn server_room(media_id: i64, title: &str, start_ms: f64) -> Option<String> {
    start_sweeper();
    let mut all = rooms();
    if let Some((code, _)) = all.iter().find(|(_, r)| r.media_id == media_id && r.host_key.starts_with("server:")) {
        return Some(code.clone());
    }
    if all.len() >= MAX_ROOMS {
        return None;
    }
    let mut code = party::code_from(rand::random());
    while all.contains_key(&code) {
        code = party::code_from(rand::random());
    }
    let (tx, _) = broadcast::channel(256);
    all.insert(
        code.clone(),
        Room {
            media_id,
            title: title.to_string(),
            host_key: format!("server:{}", crate::auth::random_hex(16)),
            created: Instant::now(),
            empty_since: Some(Instant::now()),
            state: State { playing: true, position: 0.0, rate: 1.0, at_ms: start_ms },
            anyone_controls: false,
            members: BTreeMap::new(),
            next_member: 1,
            next_chat: 1,
            chat: VecDeque::new(),
            tx,
        },
    );
    DIRTY.store(true, Ordering::Relaxed);
    Some(code)
}

/// The open server-hosted room of a video, if any.
pub fn server_room_of(media_id: i64) -> Option<String> {
    rooms().iter().find(|(_, r)| r.media_id == media_id && r.host_key.starts_with("server:")).map(|(c, _)| c.clone())
}

/// GET /api/parties/:code -> the room (also the clock-sync ping: `server_now`).
pub async fn get(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let all = rooms();
    let r = all.get(&code).ok_or_else(gone)?;
    Ok(Reply::ok(snapshot(&code, r)).header("Cache-Control", "no-store"))
}

/// Removes a member when their stream closes.
struct Leave {
    code: String,
    member: u64,
}

impl Drop for Leave {
    fn drop(&mut self) {
        let mut all = rooms();
        if let Some(r) = all.get_mut(&self.code) {
            if r.members.remove(&self.member).is_some() {
                if r.members.is_empty() {
                    r.empty_since = Some(Instant::now());
                }
                send(r, "members", &members_json(r));
            }
        }
    }
}

/// GET /api/parties/:code/events?name=&host_key= : the room's live stream.
/// The first event (`hello`) carries this member's id and token.
pub async fn events(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let viewer = req.viewer().await;
    let signed_name = match viewer {
        Some(v) => req.app.get_user(v).await.map(|u| u.s("display_name").filter(|d| !d.trim().is_empty()).or(u.s("username")).unwrap_or_default()),
        None => None,
    };
    let (rx, hello, member) = {
        let mut all = rooms();
        let r = all.get_mut(&code).ok_or_else(gone)?;
        if r.members.len() >= MAX_MEMBERS {
            return Err(Reply::err(409, "This watch party is full."));
        }
        let host = req.q("host_key").is_some_and(|k| !k.is_empty() && k == r.host_key);
        let name = party::clean_name(&signed_name.unwrap_or_else(|| req.q("name").unwrap_or_default()));
        let name = match (name.as_str(), host) {
            ("Guest", true) => "Host".to_string(),
            ("Guest", false) => format!("Guest {}", r.next_member),
            _ => name,
        };
        let member = r.next_member;
        r.next_member += 1;
        let token = crate::auth::random_hex(12);
        r.members.insert(member, Member { name: name.clone(), token: token.clone(), host, last_chat: None });
        r.empty_since = None;
        send(r, "members", &members_json(r));
        let mut hello = snapshot(&code, r);
        hello["member_id"] = json!(member);
        hello["member_token"] = json!(token);
        hello["name"] = json!(name);
        hello["host"] = json!(host);
        (r.tx.subscribe(), event("hello", &hello), member)
    };
    let guard = Leave { code, member };
    let tick = tokio::time::interval_at(tokio::time::Instant::now() + PING_EVERY, PING_EVERY);
    let stream = futures_util::stream::unfold((Some(hello), rx, tick, guard), |(first, mut rx, mut tick, guard)| async move {
        if let Some(h) = first {
            return Some((Ok::<Bytes, Infallible>(Bytes::from(h)), (None, rx, tick, guard)));
        }
        tokio::select! {
            m = rx.recv() => match m {
                Ok(m) => Some((Ok(Bytes::from(m.as_bytes().to_vec())), (None, rx, tick, guard))),
                // Fell behind: the client re-reads the room.
                Err(broadcast::error::RecvError::Lagged(_)) => Some((Ok(Bytes::from_static(b"event: resync\ndata: {}\n\n")), (None, rx, tick, guard))),
                Err(broadcast::error::RecvError::Closed) => None,
            },
            _ = tick.tick() => Some((Ok(Bytes::from_static(b": ping\n\n")), (None, rx, tick, guard))),
        }
    });
    Ok(Reply::stream(200, Body::from_stream(stream), "text/event-stream; charset=utf-8").header("Cache-Control", "no-cache, no-transform").header("X-Accel-Buffering", "no"))
}

/// Who is acting: the host (host_key) or a member (member_id + token).
fn actor<'a>(req: &Req, r: &'a mut Room) -> Option<(bool, Option<&'a mut Member>)> {
    let is_host = req.js("host_key").is_some_and(|k| !k.is_empty() && k == r.host_key);
    let id = req.ji("member_id").map(|i| i as u64);
    let token = req.js("member_token").unwrap_or_default();
    let member = id.and_then(|i| r.members.get_mut(&i)).filter(|m| !token.is_empty() && m.token == token);
    if !is_host && member.is_none() {
        return None;
    }
    let host = is_host || member.as_ref().is_some_and(|m| m.host);
    Some((host, member))
}

/// POST /api/parties/:code/state `{ host_key | member_id+member_token, playing, position, rate }`.
pub async fn set_state(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let playing = req.jb("playing");
    let position = num(req.json.get("position")).ok_or_else(|| Reply::err(400, "position is required."))?.clamp(0.0, 86_400.0);
    let rate = num(req.json.get("rate")).unwrap_or(1.0).clamp(0.25, 3.0);
    let mut all = rooms();
    let r = all.get_mut(&code).ok_or_else(gone)?;
    let anyone = r.anyone_controls;
    let (host, _) = actor(&req, r).ok_or_else(|| Reply::err(403, "Join the party first."))?;
    if !host && !anyone {
        return Err(Reply::err(403, "Only the host controls playback in this party."));
    }
    r.state = State { playing, position, rate, at_ms: super::now_ms() };
    let by = req.ji("member_id");
    let mut data = state_json(&r.state);
    data["by"] = json!(by);
    send(r, "state", &data);
    Ok(Reply::ok(json!({ "state": data })))
}

/// POST /api/parties/:code/chat `{ member_id, member_token, text? , reaction? }`.
pub async fn chat(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let text: String = req.js("text").unwrap_or_default().chars().filter(|c| !c.is_control() || *c == '\n').collect();
    let text = crate::util::cut(text.trim(), CHAT_MAX_CHARS);
    let reaction = req.js("reaction").filter(|r| REACTIONS.contains(&r.as_str()));
    if text.is_empty() && reaction.is_none() {
        return Err(Reply::err(400, "Say something first."));
    }
    let mut all = rooms();
    let r = all.get_mut(&code).ok_or_else(gone)?;
    let seq = r.next_chat;
    let (_, member) = actor(&req, r).ok_or_else(|| Reply::err(403, "Join the party first."))?;
    let member = member.ok_or_else(|| Reply::err(403, "Join the party first."))?;
    let gap = if reaction.is_some() { Duration::from_millis(250) } else { Duration::from_millis(700) };
    if member.last_chat.is_some_and(|t| t.elapsed() < gap) {
        return Err(Reply::err(429, "Slow down a little."));
    }
    member.last_chat = Some(Instant::now());
    let name = member.name.clone();
    let id = req.ji("member_id");
    if let Some(e) = reaction {
        send(r, "react", &json!({ "member": id, "name": name, "emoji": e }));
        return Ok(Reply::ok(json!({ "ok": true })));
    }
    r.next_chat += 1;
    let msg = json!({ "id": seq, "member": id, "name": name, "text": text, "at_ms": super::now_ms() });
    r.chat.push_back(msg.clone());
    while r.chat.len() > CHAT_KEEP {
        r.chat.pop_front();
    }
    send(r, "chat", &msg);
    Ok(Reply::ok(json!({ "message": msg })))
}

/// POST /api/parties/:code/settings `{ host_key, anyone_controls }`.
pub async fn settings(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let mut all = rooms();
    let r = all.get_mut(&code).ok_or_else(gone)?;
    if req.js("host_key").is_none_or(|k| k != r.host_key) {
        return Err(Reply::err(403, "Only the host can change this."));
    }
    r.anyone_controls = req.jb("anyone_controls");
    let data = json!({ "anyone_controls": r.anyone_controls });
    send(r, "settings", &data);
    Ok(Reply::ok(data))
}

/// DELETE /api/parties/:code `{ host_key }`: ends the party for everyone.
pub async fn end(req: Req) -> R<Reply> {
    let code = code_of(&req)?;
    let mut all = rooms();
    let r = all.get(&code).ok_or_else(gone)?;
    if req.js("host_key").or_else(|| req.q("host_key")).is_none_or(|k| k != r.host_key) {
        return Err(Reply::err(403, "Only the host can end the party."));
    }
    send(r, "ended", &json!({ "reason": "host" }));
    all.remove(&code);
    Ok(Reply::ok(json!({ "ended": true })))
}

/// GET /party/:code -> the video's page with the party panel.
pub async fn page(req: Req) -> R<Reply> {
    let Ok(code) = code_of(&req) else { return crate::pages::not_found(&req).await };
    let media = rooms().get(&code).map(|r| r.media_id);
    match media {
        Some(id) => Ok(Reply::redirect(&format!("/media/{id}?party={code}"))),
        None => crate::pages::not_found(&req).await,
    }
}

/// Number of open rooms and people in them (status page).
pub fn stats() -> Value {
    let all = rooms();
    json!({ "rooms": all.len(), "people": all.values().map(|r| r.members.len()).sum::<usize>() })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn events_are_sse_frames() {
        assert_eq!(event("state", &json!({ "a": 1 })), "event: state\ndata: {\"a\":1}\n\n");
    }
}
