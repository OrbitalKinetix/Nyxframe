//! The Nocturne features for the apps: replay heatmap (record + draw),
//! comment moments and scenes (from the playback extras), clip ranges and
//! links, watch parties (event stream, clock sync and drift correction —
//! the app only applies what this decides), the Night Gallery deck,
//! look-alikes and colour palettes. Same rules as the website
//! (`nyxframe-player`).

use crate::{CoreError, FeedItem, Inner, NyxCore, item_of, on_rt};
use nyxframe_player::{clip, heat, party};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

fn q(access_query: &str) -> HashMap<String, String> {
    access_query.trim_start_matches('?').split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), urlencoding::decode(v).map(|c| c.into_owned()).unwrap_or_default())).collect()
}

async fn get_json(i: &Inner, path: &str, query: &HashMap<String, String>) -> Result<Value, CoreError> {
    let b = i.exchange_json("GET", path, query, None).await?;
    Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
}

async fn post_json(i: &Inner, path: &str, body: Value) -> Result<Value, CoreError> {
    let b = i.exchange_json("POST", path, &HashMap::new(), Some(body.to_string().into_bytes())).await?;
    Ok(serde_json::from_slice(&b).unwrap_or(Value::Null))
}

// ---- extras: heatmap, moments, scenes ------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct CommentMoment {
    pub start: f64,
    pub count: u32,
    pub text: String,
    pub author: String,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct SceneTile {
    pub start: f64,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Everything the player draws from the post's playback extras.
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct NocturneExtras {
    /// 100 heights 0..1 (empty until enough people watched).
    pub heat: Vec<f32>,
    /// The most-replayed slice (0..99), if one stands out.
    pub heat_peak: Option<u32>,
    pub moments: Vec<CommentMoment>,
    /// Scene starts on the sprite sheet (empty unless 3 or more).
    pub scenes: Vec<SceneTile>,
    pub sheet_url: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct CurvePoint {
    pub x: f64,
    pub y: f64,
}

fn parse_extras(x: &Value, base: &str) -> NocturneExtras {
    let heat: Vec<f32> = x["heat"]["values"].as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect()).unwrap_or_default();
    let moments = x["moments"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| CommentMoment {
            start: m["start"].as_f64().unwrap_or(0.0),
            count: m["count"].as_u64().unwrap_or(1) as u32,
            text: m["samples"][0]["text"].as_str().unwrap_or("").to_string(),
            author: m["samples"][0]["author"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    let scenes: Vec<SceneTile> = x["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| SceneTile { start: s["start"].as_f64().unwrap_or(0.0), x: s["x"].as_f64().unwrap_or(0.0), y: s["y"].as_f64().unwrap_or(0.0), w: s["w"].as_f64().unwrap_or(0.0), h: s["h"].as_f64().unwrap_or(0.0) })
        .collect();
    let sheet = x["sprite"]["sheet_url"].as_str().map(|u| if u.starts_with("http") { u.to_string() } else { format!("{}{u}", base.trim_end_matches('/')) });
    NocturneExtras {
        heat_peak: heat::peak(&heat).map(|i| i as u32),
        heat,
        moments,
        scenes: if scenes.len() >= 3 { scenes } else { Vec::new() },
        sheet_url: sheet,
    }
}

/// The heatmap as points across a `width` x `height` box (left to right,
/// y down; draw a filled area under them).
#[uniffi::export]
pub fn heat_curve(values: Vec<f32>, width: f64, height: f64) -> Vec<CurvePoint> {
    let n = values.len().max(1) as f64;
    values.iter().enumerate().map(|(i, v)| CurvePoint { x: (i as f64 + 0.5) / n * width, y: height - (*v as f64).clamp(0.0, 1.0) * height * 0.92 }).collect()
}

/// The comment moment nearest `time` (within a tap's reach), if any.
#[uniffi::export]
pub fn moment_near(moments: Vec<CommentMoment>, time: f64, duration: f64) -> Option<CommentMoment> {
    let reach = (duration * 0.01).max(1.5);
    moments.into_iter().filter(|m| (m.start - time).abs() <= reach).min_by(|a, b| (a.start - time).abs().total_cmp(&(b.start - time).abs()))
}

/// Records one viewing session for the heatmap (`nyxframe_player::heat`).
#[derive(uniffi::Object)]
pub struct HeatSession {
    tracker: Mutex<heat::Tracker>,
    sent_once: AtomicBool,
}

#[uniffi::export]
impl HeatSession {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self { tracker: Mutex::new(heat::Tracker::new()), sent_once: AtomicBool::new(false) })
    }

    /// Call a few times a second with the player's state.
    pub fn tick(&self, position: f64, duration: f64, playing: bool) {
        self.tracker.lock().unwrap_or_else(|e| e.into_inner()).tick(position, duration, playing);
    }
}

// ---- clips ----------------------------------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Copy, Debug, Default)]
pub struct ClipRange {
    pub start: f64,
    pub end: f64,
}

#[uniffi::export]
pub fn clip_parse_time(text: String) -> Option<f64> {
    clip::parse_time(&text)
}

#[uniffi::export]
pub fn clip_fit(start: f64, end: f64, duration: f64) -> Option<ClipRange> {
    clip::fit(start, end, Some(duration).filter(|d| d.is_finite() && *d > 0.0)).map(|r| ClipRange { start: r.start, end: r.end })
}

#[uniffi::export]
pub fn clip_from_position(position: f64, duration: f64) -> Option<ClipRange> {
    clip::from_position(position, Some(duration).filter(|d| d.is_finite() && *d > 0.0)).map(|r| ClipRange { start: r.start, end: r.end })
}

#[uniffi::export]
pub fn clip_time_label(seconds: f64) -> String {
    clip::link_time(seconds)
}

#[uniffi::export]
pub fn clip_max_seconds() -> f64 {
    clip::MAX_CLIP_SECONDS
}

// ---- Night Gallery ----------------------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct GalleryPicture {
    pub id: i64,
    pub title: String,
    pub who: String,
    pub src: String,
    pub width: i64,
    pub height: i64,
    pub color: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct GallerySlide {
    /// One picture, or two side by side.
    pub pictures: Vec<GalleryPicture>,
    /// "zoom-in", "zoom-out", "drift-left", "drift-right", "drift-up".
    pub motion: String,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct GalleryDeck {
    pub title: String,
    pub slides: Vec<GallerySlide>,
}

fn parse_deck(d: &Value) -> GalleryDeck {
    let items: Vec<GalleryPicture> = d["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| GalleryPicture {
            id: m["id"].as_i64().unwrap_or(0),
            title: m["title"].as_str().unwrap_or("Untitled").to_string(),
            who: m["who"].as_str().or(m["username"].as_str()).unwrap_or("").to_string(),
            src: m["src"].as_str().unwrap_or("").to_string(),
            width: m["w"].as_i64().unwrap_or(0),
            height: m["h"].as_i64().unwrap_or(0),
            color: m["color"].as_str().map(str::to_string),
        })
        .collect();
    let slides = d["slides"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| GallerySlide { pictures: s["items"].as_array().into_iter().flatten().filter_map(|i| items.get(i.as_u64()? as usize).cloned()).collect(), motion: s["motion"].as_str().unwrap_or("zoom-in").to_string() })
        .filter(|s| !s.pictures.is_empty())
        .collect();
    GalleryDeck { title: d["title"].as_str().unwrap_or("").to_string(), slides }
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct PaletteSwatch {
    pub hex: String,
    pub percent: u32,
}

// ---- watch parties ----------------------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct PartyTicket {
    pub code: String,
    pub host_key: String,
    /// Invite link (opens on the website for people without the app).
    pub url: String,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct PartyMember {
    pub id: i64,
    pub name: String,
    pub host: bool,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct PartyMessage {
    pub member: i64,
    pub name: String,
    pub text: String,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq)]
pub enum PartyCorrection {
    /// In step: play at `rate`.
    Hold { rate: f64 },
    /// Close a small gap by playing at `rate` for a while.
    Nudge { rate: f64 },
    Seek { to: f64 },
    Play,
    Pause { at: f64 },
}

/// What the party tells the app (called on a background thread).
#[uniffi::export(with_foreign)]
pub trait PartyListener: Send + Sync {
    /// Joined: this device's member id, whether it hosts, the room's media.
    fn joined(&self, member_id: i64, host: bool, media_id: i64, anyone_controls: bool);
    /// The room's playback changed (by someone else): apply `correct()` now.
    fn state_changed(&self);
    fn members(&self, members: Vec<PartyMember>);
    fn message(&self, message: PartyMessage);
    fn reaction(&self, emoji: String, name: String);
    fn settings(&self, anyone_controls: bool);
    fn status(&self, text: String);
    fn ended(&self);
}

struct PartyState {
    member_id: Option<i64>,
    token: String,
    host: bool,
    anyone: bool,
    room: Option<party::State>,
    clock: party::ClockSync,
}

#[derive(uniffi::Object)]
pub struct PartySession {
    inner: Arc<Inner>,
    code: String,
    host_key: String,
    name: String,
    listener: Arc<dyn PartyListener>,
    state: Mutex<PartyState>,
    left: AtomicBool,
}

/// One server-sent event: (event name, data).
pub(crate) fn sse_events(buf: &mut String) -> Vec<(String, String)> {
    let mut out = Vec::new();
    while let Some(end) = buf.find("\n\n") {
        let block: String = buf.drain(..end + 2).collect();
        let (mut name, mut data) = (String::from("message"), String::new());
        for line in block.lines() {
            if let Some(v) = line.strip_prefix("event:") {
                name = v.trim().to_string();
            } else if let Some(v) = line.strip_prefix("data:") {
                if !data.is_empty() {
                    data.push('\n');
                }
                data.push_str(v.trim_start());
            }
        }
        if !data.is_empty() || name != "message" {
            out.push((name, data));
        }
    }
    out
}

fn members_of(v: &Value) -> Vec<PartyMember> {
    v.as_array().into_iter().flatten().map(|m| PartyMember { id: m["id"].as_i64().unwrap_or(0), name: m["name"].as_str().unwrap_or("").to_string(), host: m["host"].as_bool() == Some(true) }).collect()
}

fn room_of(v: &Value) -> Option<party::State> {
    v.is_object().then(|| party::State { playing: v["playing"].as_bool() == Some(true), position: v["position"].as_f64().unwrap_or(0.0), rate: v["rate"].as_f64().unwrap_or(1.0), at_ms: v["at_ms"].as_f64().unwrap_or(0.0) })
}

impl PartySession {
    fn handle(self: &Arc<Self>, name: &str, data: &str) {
        let d: Value = serde_json::from_str(data).unwrap_or(Value::Null);
        let l = &self.listener;
        match name {
            "hello" => {
                let media = d["media_id"].as_i64().unwrap_or(0);
                {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.member_id = d["member_id"].as_i64();
                    st.token = d["member_token"].as_str().unwrap_or("").to_string();
                    st.host = d["host"].as_bool() == Some(true);
                    st.anyone = d["anyone_controls"].as_bool() == Some(true);
                    st.room = room_of(&d["state"]);
                }
                let (mid, host, anyone) = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    (st.member_id.unwrap_or(0), st.host, st.anyone)
                };
                l.joined(mid, host, media, anyone);
                l.members(members_of(&d["members"]));
                for m in d["chat"].as_array().into_iter().flatten() {
                    l.message(PartyMessage { member: m["member"].as_i64().unwrap_or(0), name: m["name"].as_str().unwrap_or("").to_string(), text: m["text"].as_str().unwrap_or("").to_string() });
                }
                // Clock sync (shortest round trip wins), then line up.
                let me = self.clone();
                crate::RT.spawn(async move {
                    for _ in 0..4 {
                        let sent = now_ms();
                        if let Ok(v) = get_json(&me.inner, &format!("/api/parties/{}", me.code), &HashMap::new()).await {
                            if let Some(server) = v["server_now"].as_f64() {
                                me.state.lock().unwrap_or_else(|e| e.into_inner()).clock.sample(sent, now_ms(), server);
                            }
                        }
                    }
                    me.listener.state_changed();
                });
            }
            "state" => {
                let by = d["by"].as_i64();
                let mine = {
                    let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.room = room_of(&d);
                    by.is_some() && by == st.member_id
                };
                if !mine {
                    l.state_changed();
                }
            }
            "members" => l.members(members_of(&d)),
            "chat" => l.message(PartyMessage { member: d["member"].as_i64().unwrap_or(0), name: d["name"].as_str().unwrap_or("").to_string(), text: d["text"].as_str().unwrap_or("").to_string() }),
            "react" => l.reaction(d["emoji"].as_str().unwrap_or("").to_string(), d["name"].as_str().unwrap_or("").to_string()),
            "settings" => {
                let on = d["anyone_controls"].as_bool() == Some(true);
                self.state.lock().unwrap_or_else(|e| e.into_inner()).anyone = on;
                l.settings(on);
            }
            "ended" => {
                self.left.store(true, Ordering::SeqCst);
                l.ended();
            }
            _ => {}
        }
    }

    /// Holds the event stream open; reconnects until the party ends or the
    /// app leaves.
    async fn run(self: Arc<Self>) {
        use futures_util_lite::next_chunk;
        let mut backoff = 1u64;
        while !self.left.load(Ordering::SeqCst) {
            let url = {
                let base = self.inner.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/').to_string();
                format!("{base}/api/parties/{}/events?name={}&host_key={}", self.code, urlencoding::encode(&self.name), urlencoding::encode(&self.host_key))
            };
            let mut r = self.inner.http.get(&url).header("Accept", "text/event-stream");
            if let Some(t) = self.inner.bearer_for(&url) {
                r = r.bearer_auth(t);
            }
            match r.send().await {
                Ok(mut resp) if resp.status().is_success() => {
                    backoff = 1;
                    let mut buf = String::new();
                    loop {
                        if self.left.load(Ordering::SeqCst) {
                            return;
                        }
                        match tokio::time::timeout(Duration::from_secs(45), next_chunk(&mut resp)).await {
                            Ok(Some(chunk)) => {
                                buf.push_str(&String::from_utf8_lossy(&chunk));
                                for (name, data) in sse_events(&mut buf) {
                                    self.handle(&name, &data);
                                }
                                // A stream that never ends an event would
                                // grow this forever: reconnect instead.
                                if buf.len() > 256 * 1024 {
                                    break;
                                }
                            }
                            // Closed, failed or silent for 45 s (pings come every 20 s).
                            _ => break,
                        }
                    }
                }
                Ok(resp) if resp.status().as_u16() == 404 => {
                    self.left.store(true, Ordering::SeqCst);
                    self.listener.ended();
                    return;
                }
                _ => {}
            }
            if self.left.load(Ordering::SeqCst) {
                return;
            }
            self.listener.status("Reconnecting…".into());
            tokio::time::sleep(Duration::from_secs(backoff)).await;
            backoff = (backoff * 2).min(15);
        }
    }

    fn actor(&self) -> Value {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut body = json!({ "member_id": st.member_id, "member_token": st.token });
        if st.host {
            body["host_key"] = json!(self.host_key);
        }
        body
    }
}

mod futures_util_lite {
    /// The next body chunk of a streaming reply (None when it ends or fails).
    pub async fn next_chunk(resp: &mut reqwest::Response) -> Option<Vec<u8>> {
        resp.chunk().await.ok().flatten().map(|b| b.to_vec())
    }
}

#[uniffi::export]
impl PartySession {
    pub fn is_host(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).host
    }

    /// Whether this device may move the room's playback.
    pub fn can_control(&self) -> bool {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.host || st.anyone
    }

    pub fn code(&self) -> String {
        self.code.clone()
    }

    /// One correction step for the local player (call every ~0.6 s and on
    /// `state_changed`).
    pub fn correct(&self, local_position: f64, local_playing: bool, duration: f64) -> PartyCorrection {
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(room) = st.room else { return PartyCorrection::Hold { rate: 1.0 } };
        let now = st.clock.server_now(now_ms());
        match party::correct(local_position, local_playing, &room, now, Some(duration).filter(|d| d.is_finite() && *d > 0.0)) {
            party::Correction::Hold { rate } => PartyCorrection::Hold { rate },
            party::Correction::Nudge { rate } => PartyCorrection::Nudge { rate },
            party::Correction::Seek { to } => PartyCorrection::Seek { to },
            party::Correction::Play => PartyCorrection::Play,
            party::Correction::Pause { at } => PartyCorrection::Pause { at },
        }
    }

    /// This device moved the playback (only works for whoever controls).
    pub async fn push_state(&self, playing: bool, position: f64, rate: f64) -> Result<(), CoreError> {
        let mut body = self.actor();
        body["playing"] = json!(playing);
        body["position"] = json!(position);
        body["rate"] = json!(if (rate - 1.0).abs() < 0.08 { 1.0 } else { rate });
        let (i, code) = (self.inner.clone(), self.code.clone());
        let d = on_rt(async move { post_json(&i, &format!("/api/parties/{code}/state"), body).await }).await?;
        self.state.lock().unwrap_or_else(|e| e.into_inner()).room = room_of(&d["state"]);
        Ok(())
    }

    pub async fn send_message(&self, text: String) -> Result<(), CoreError> {
        let mut body = self.actor();
        body["text"] = json!(text);
        let (i, code) = (self.inner.clone(), self.code.clone());
        on_rt(async move { post_json(&i, &format!("/api/parties/{code}/chat"), body).await.map(|_| ()) }).await
    }

    pub async fn react(&self, emoji: String) -> Result<(), CoreError> {
        let mut body = self.actor();
        body["reaction"] = json!(emoji);
        let (i, code) = (self.inner.clone(), self.code.clone());
        on_rt(async move { post_json(&i, &format!("/api/parties/{code}/chat"), body).await.map(|_| ()) }).await
    }

    /// Host: let everyone control playback (or not).
    pub async fn set_anyone_controls(&self, on: bool) -> Result<(), CoreError> {
        let body = json!({ "host_key": self.host_key, "anyone_controls": on });
        let (i, code) = (self.inner.clone(), self.code.clone());
        on_rt(async move { post_json(&i, &format!("/api/parties/{code}/settings"), body).await.map(|_| ()) }).await
    }

    /// Host: end the party for everyone.
    pub async fn end_party(&self) -> Result<(), CoreError> {
        let body = json!({ "host_key": self.host_key });
        let (i, code) = (self.inner.clone(), self.code.clone());
        self.left.store(true, Ordering::SeqCst);
        on_rt(async move { i.exchange_json("DELETE", &format!("/api/parties/{code}"), &HashMap::new(), Some(body.to_string().into_bytes())).await.map(|_| ()) }).await
    }

    /// Leave (the stream closes; others see you go).
    pub fn leave(&self) {
        self.left.store(true, Ordering::SeqCst);
    }
}

/// Moon phase emoji for a time (ms since 1970), as the Night Gallery clock shows it.
#[uniffi::export]
pub fn moon_phase(unix_ms: f64) -> String {
    const MOONS: [&str; 8] = ["🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"];
    const SYNODIC: f64 = 29.530588853;
    let days = (unix_ms - 947_182_440_000.0) / 86_400_000.0;
    MOONS[((days.rem_euclid(SYNODIC) / SYNODIC) * 8.0).round() as usize % 8].to_string()
}

/// Reactions the party accepts.
#[uniffi::export]
pub fn party_reactions() -> Vec<String> {
    ["❤️", "😂", "😮", "🔥", "👏", "😱"].iter().map(|s| s.to_string()).collect()
}

/// A typed room code, cleaned ("ab-c d2e" -> "ABCD2E"), or None.
#[uniffi::export]
pub fn party_code(text: String) -> Option<String> {
    party::normalize_code(&text)
}

#[uniffi::export]
impl NyxCore {
    /// The Nocturne extras for a video (heatmap, moments, scenes).
    pub async fn nocturne_extras(&self, media_id: i64, access_query: String) -> Result<NocturneExtras, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let x = get_json(&i, &format!("/api/media/{media_id}/playback-extras"), &q(&access_query)).await?;
            let base = i.base.read().unwrap_or_else(|e| e.into_inner()).clone();
            Ok(parse_extras(&x, &base))
        })
        .await
    }

    /// Sends the session's heatmap part if it's worth sending (5+ seconds
    /// played). Call every ~90 s and when playback ends / the view closes.
    pub async fn flush_heat(&self, media_id: i64, session: Arc<HeatSession>) -> bool {
        let (bins, first) = {
            let mut t = session.tracker.lock().unwrap_or_else(|e| e.into_inner());
            if !t.worth_sending() {
                return false;
            }
            (t.take(), !session.sent_once.load(Ordering::SeqCst))
        };
        let i = self.inner.clone();
        let saved = on_rt(async move { post_json(&i, &format!("/api/media/{media_id}/heat"), json!({ "bins": bins, "first": first })).await }).await.map(|d| d["saved"].as_bool() == Some(true)).unwrap_or(false);
        if saved {
            session.sent_once.store(true, Ordering::SeqCst);
        }
        saved
    }

    /// A clip link anyone can open (plays and loops that part).
    pub fn clip_link(&self, media_id: i64, start: f64, end: f64) -> String {
        let base = self.inner.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/').to_string();
        format!("{base}/media/{media_id}?{}", clip::query(&clip::Range { start, end }))
    }

    /// Saves the clip as an MP4 at `destination` (downloads must be on).
    pub async fn download_clip(&self, media_id: i64, start: f64, end: f64, access_query: String, destination: String) -> Result<u64, CoreError> {
        let mut path = format!("/api/media/{media_id}/clip.mp4?{}", clip::query(&clip::Range { start, end }).replacen("t=", "start=", 1));
        let extra = access_query.trim_start_matches('?');
        if !extra.is_empty() {
            path.push('&');
            path.push_str(extra);
        }
        self.download_to_file("GET".into(), path, None, destination).await
    }

    /// The Night Gallery deck. `query` is the page's query string
    /// ("tag=…", "collection=…", "user=…", "" for everything).
    pub async fn night_gallery(&self, query: String, landscape: bool) -> Result<GalleryDeck, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut qm = q(&query);
            qm.insert("landscape".into(), if landscape { "1" } else { "0" }.into());
            let d = get_json(&i, "/api/night-gallery", &qm).await?;
            Ok(parse_deck(&d))
        })
        .await
    }

    /// Other versions of a picture (look-alikes).
    pub async fn look_alikes(&self, media_id: i64) -> Result<Vec<FeedItem>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let d = get_json(&i, &format!("/api/media/{media_id}/variants"), &HashMap::new()).await?;
            Ok(d["variants"].as_array().into_iter().flatten().filter_map(|v| item_of(v).ok()).collect())
        })
        .await
    }

    /// A post's colour palette (biggest share first).
    pub async fn palette(&self, media_id: i64) -> Result<Vec<PaletteSwatch>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let d = get_json(&i, &format!("/api/media/{media_id}/palette"), &HashMap::new()).await?;
            Ok(d["palette"].as_array().into_iter().flatten().map(|s| PaletteSwatch { hex: s["hex"].as_str().unwrap_or("").to_string(), percent: s["percent"].as_u64().unwrap_or(0) as u32 }).filter(|s| !s.hex.is_empty()).collect())
        })
        .await
    }

    /// Starts a watch party for a video.
    pub async fn party_create(&self, media_id: i64, position: f64) -> Result<PartyTicket, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let d = post_json(&i, "/api/parties", json!({ "media_id": media_id, "position": position, "playing": false })).await?;
            Ok(PartyTicket { code: d["code"].as_str().unwrap_or("").to_string(), host_key: d["host_key"].as_str().unwrap_or("").to_string(), url: d["url"].as_str().unwrap_or("").to_string() })
        })
        .await
    }

    /// The video a party is watching (to open it before joining), or an error if it ended.
    pub async fn party_media(&self, code: String) -> Result<i64, CoreError> {
        let i = self.inner.clone();
        let code = party::normalize_code(&code).ok_or(CoreError::Server { status_code: 404, message: "That watch party doesn't exist (or has ended).".into() })?;
        on_rt(async move { Ok(get_json(&i, &format!("/api/parties/{code}"), &HashMap::new()).await?["media_id"].as_i64().unwrap_or(0)) }).await
    }

    /// Joins a party (as host when `host_key` is the one `party_create` gave).
    pub fn party_join(&self, code: String, name: String, host_key: String, listener: Arc<dyn PartyListener>) -> Arc<PartySession> {
        let s = Arc::new(PartySession {
            inner: self.inner.clone(),
            code: party::normalize_code(&code).unwrap_or(code),
            host_key,
            name: party::clean_name(&name),
            listener,
            state: Mutex::new(PartyState { member_id: None, token: String::new(), host: false, anyone: false, room: None, clock: party::ClockSync::new() }),
            left: AtomicBool::new(false),
        });
        crate::RT.spawn(s.clone().run());
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sse_blocks() {
        let mut buf = String::from("event: hello\ndata: {\"a\":1}\n\n: ping\n\nevent: chat\ndata: {\"t\":2}\n\nevent: sta");
        let ev = sse_events(&mut buf);
        assert_eq!(ev, vec![("hello".to_string(), "{\"a\":1}".to_string()), ("chat".to_string(), "{\"t\":2}".to_string())]);
        assert_eq!(buf, "event: sta");
    }

    #[test]
    fn extras_and_deck() {
        let x = json!({
            "heat": { "values": [0.0, 1.0, 0.2] }, "sprite": { "sheet_url": "/api/media/1/sprite.jpg" },
            "moments": [{ "start": 5.0, "count": 2, "samples": [{ "text": "wow", "author": "a" }] }],
            "scenes": [{ "start": 0, "x": 0, "y": 0, "w": 160, "h": 90 }, { "start": 30, "x": 160, "y": 0, "w": 160, "h": 90 }, { "start": 60, "x": 320, "y": 0, "w": 160, "h": 90 }],
        });
        let e = parse_extras(&x, "https://nyx.example/");
        assert_eq!(e.heat_peak, Some(1));
        assert_eq!(e.moments[0].text, "wow");
        assert_eq!(e.scenes.len(), 3);
        assert_eq!(e.sheet_url.as_deref(), Some("https://nyx.example/api/media/1/sprite.jpg"));
        assert_eq!(moment_near(e.moments.clone(), 5.5, 100.0).map(|m| m.count), Some(2));
        assert!(moment_near(e.moments, 50.0, 100.0).is_none());
        let d = parse_deck(&json!({ "title": "T", "items": [{ "id": 1, "src": "a", "w": 800, "h": 1200 }, { "id": 2, "src": "b" }], "slides": [{ "items": [0, 1], "motion": "zoom-out" }] }));
        assert_eq!(d.slides[0].pictures.len(), 2);
        assert_eq!(d.slides[0].motion, "zoom-out");
        let c = heat_curve(vec![0.0, 1.0], 100.0, 40.0);
        assert_eq!(c[1].x, 75.0);
        assert!((c[1].y - 3.2).abs() < 1e-9);
    }
}
