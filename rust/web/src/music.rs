//! Background music as ONE site radio (2026-12-08). The server decides what
//! is on the air (`broadcast.rs`, `nyxframe_player::music::OnAir`); every
//! visitor, on every device, plays that track at that moment. This is the
//! browser side:
//!
//! * follows the broadcast: `GET /api/background-music/now` on start, the
//!   `listen` heartbeat every 30 s while playing (same answer + listener
//!   count), and the hand-over to the next track at the server's time
//!   (clock skew measured on every answer); drifts over
//!   `AIR_DRIFT_SECONDS` are pulled back in step;
//! * two audio decks that crossfade (equal power) at each hand-over, trims;
//! * the listener's own volume, mute, crossfade and sleep timer (settings
//!   follow the account through `/api/me/music` or stay in this browser);
//! * the site owner gets Skip (for everyone); station and "play this" are in
//!   Admin > Music;
//! * a Now Playing panel (Live · N listening, Up next, Recently played),
//!   lock-screen / media keys while no video plays, fades under any media
//!   playing with sound, pauses after 5 minutes in a hidden tab (rejoining
//!   live on return);
//! * beat detection (Web Audio) for the glow: `--beat` on <html> and
//!   `nyx-beat` events (Night Gallery steps on the beat);
//! * a pop-up card on every new track (notify.rs).
//!
//! Soft navigation (nav.rs) keeps all of it alive between pages; everything
//! here registers with the `*_keep` helpers.

use crate::dom::*;
use crate::util::*;
use nyxframe_player::music::{self, Track};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, HtmlAudioElement, HtmlMediaElement};

thread_local! {
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

#[derive(Clone, PartialEq)]
struct Prefs {
    volume: f64,
    muted: bool,
    crossfade: bool,
}

impl Prefs {
    fn from(v: &Value) -> Self {
        Prefs { volume: v["volume"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0), muted: v["muted"].as_bool().unwrap_or(false), crossfade: v["crossfade"].as_bool().unwrap_or(true) }
    }
    fn json(&self) -> Value {
        json!({ "volume": self.volume, "muted": self.muted, "crossfade": self.crossfade })
    }
}

/// A track as the broadcast describes it.
#[derive(Clone)]
struct OnAirTrack {
    info: Value,
    track: Track,
    /// When it went / goes on the air (server ms).
    started_ms: f64,
}

impl OnAirTrack {
    fn from(v: &Value, started_ms: f64) -> Self {
        OnAirTrack { info: v.clone(), track: to_track(v), started_ms }
    }
    fn id(&self) -> i64 {
        self.track.id
    }
    fn ends_ms(&self) -> f64 {
        self.started_ms + music::air_slot(&self.track) * 1000.0
    }
}

struct M {
    prefs: RefCell<Prefs>,
    decks: [HtmlAudioElement; 2],
    /// Which deck is the current one.
    front: Cell<usize>,
    /// What this browser plays (the broadcast's current track once in step).
    cur: RefCell<Option<OnAirTrack>>,
    /// The broadcast: up next (first = the hand-over), recently played.
    next: RefCell<Vec<Value>>,
    recent: RefCell<Vec<Value>>,
    station_name: RefCell<String>,
    can_control: Cell<bool>,
    track_count: Cell<i64>,
    /// Server clock minus this browser's (ms).
    skew: Cell<f64>,
    synced_at: Cell<f64>,
    syncing: Cell<bool>,
    btn: Element,
    panel: Element,
    ducked: Cell<bool>,
    fade_timer: Cell<i32>,
    xfading: Cell<bool>,
    waiting: Cell<bool>,
    announced: Cell<i64>,
    hidden_since: Cell<f64>,
    paused_hidden: Cell<bool>,
    sleep_at: Cell<f64>,
    listening: Cell<i64>,
    save_timer: Cell<i32>,
    client: String,
    beat: RefCell<Option<Beat>>,
}

struct Beat {
    analyser: web_sys::AnalyserNode,
    bins: RefCell<Vec<u8>>,
    avg: Cell<f64>,
    last_onset: Cell<f64>,
}

fn deck(m: &M) -> &HtmlAudioElement {
    &m.decks[m.front.get()]
}

fn other(m: &M) -> &HtmlAudioElement {
    &m.decks[1 - m.front.get()]
}

fn server_now(m: &M) -> f64 {
    now_ms() + m.skew.get()
}

fn base(m: &M) -> f64 {
    let p = m.prefs.borrow();
    let mut b = if m.ducked.get() { music::DUCK_VOLUME } else { music::NORMAL_VOLUME };
    let left = m.sleep_at.get() - now_ms() / 1000.0;
    if m.sleep_at.get() > 0.0 {
        b *= music::sleep_factor(left);
    }
    b * p.volume.clamp(0.0, 1.0)
}

fn vol_for(m: &M, t: Option<&Track>) -> f64 {
    music::track_volume(base(m), 1.0, t.map(|t| t.volume_db).unwrap_or(0.0))
}

fn cur_vol(m: &M) -> f64 {
    let c = m.cur.borrow();
    vol_for(m, c.as_ref().map(|c| &c.track))
}

fn cur_title(m: &M) -> String {
    m.cur.borrow().as_ref().map(|c| s(&c.info, "title").to_string()).unwrap_or_default()
}

// ---- persistence ---------------------------------------------------------------------------------
fn save_prefs(m: &Rc<M>) {
    let p = m.prefs.borrow().clone();
    store_set("nyx.music.prefs", &p.json().to_string());
    store_set("nyx.player.music.muted", if p.muted { "true" } else { "false" });
    if !signed_in() {
        return;
    }
    cancel(m.save_timer.get());
    m.save_timer.set(after_keep(800, move || {
        spawn(async move {
            let _ = api("PUT", "/api/me/music", Body::Json(p.json())).await;
        });
    }));
}

fn event(id: i64, kind: &'static str) {
    spawn(async move {
        let _ = post(&format!("/api/background-music/{id}/event"), json!({ "kind": kind })).await;
    });
}

// ---- playing ---------------------------------------------------------------------------------------
fn fade_deck(a: &HtmlAudioElement, to: f64, secs: f64) -> i32 {
    let from = a.volume();
    let t0 = now_ms();
    let a2 = a.clone();
    let handle = Rc::new(Cell::new(0));
    let h2 = handle.clone();
    handle.set(every_keep(30, move || {
        let t = (now_ms() - t0) / 1000.0;
        a2.set_volume(music::fade_over(from, to, t, secs).clamp(0.0, 1.0));
        if t >= secs {
            stop_every(h2.get());
        }
    }));
    handle.get()
}

/// Volume back to where it should be (duck / unduck / settings change).
fn level(m: &Rc<M>, secs: f64) {
    if m.xfading.get() {
        return;
    }
    stop_every(m.fade_timer.get());
    m.fade_timer.set(fade_deck(deck(m), cur_vol(m), secs));
}

fn wait_for_gesture(m: &Rc<M>) {
    if m.waiting.replace(true) {
        return;
    }
    for t in ["pointerdown", "keydown", "touchend"] {
        let m2 = m.clone();
        on_capture_keep(&doc(), t, move |_| {
            if !m2.waiting.replace(false) {
                return;
            }
            if !m2.prefs.borrow().muted {
                // Join the broadcast where it is now, not where the page loaded.
                follow(&m2, true);
                init_beat(&m2);
                paint(&m2);
            }
        });
    }
}

fn try_play(m: &Rc<M>, a: &HtmlAudioElement) {
    if m.prefs.borrow().muted {
        return;
    }
    let m2 = m.clone();
    match a.play() {
        Ok(p) => spawn(async move {
            if wasm_bindgen_futures::JsFuture::from(p).await.is_err() {
                wait_for_gesture(&m2);
            } else {
                init_beat(&m2);
            }
        }),
        Err(_) => wait_for_gesture(m),
    }
}

/// Puts `t` on audio element `a`, `at` seconds into its playing part.
fn load(a: &HtmlAudioElement, t: &OnAirTrack, at: f64) {
    if a.get_attribute("data-track").as_deref() != Some(&t.id().to_string()) {
        let _ = a.set_attribute("data-track", &t.id().to_string());
        a.set_src(s(&t.info, "url"));
    }
    let start = t.track.start() + at.max(0.0);
    if a.ready_state() >= 1 {
        let d = a.duration();
        a.set_current_time(if d.is_finite() { start.min((d - 1.0).max(0.0)) } else { start });
    } else {
        let a2 = a.clone();
        once(a, "loadedmetadata", move |_| {
            let d = a2.duration();
            a2.set_current_time(if d.is_finite() { start.min((d - 1.0).max(0.0)) } else { start });
        });
    }
}

/// Hard start of `t` at the live position (joining, unmuting, out of step).
fn play_live(m: &Rc<M>, t: OnAirTrack) {
    let a = deck(m).clone();
    let _ = other(m).pause();
    m.xfading.set(false);
    stop_every(m.fade_timer.get());
    let at = music::air_position(t.started_ms as i64, server_now(m) as i64);
    load(&a, &t, at);
    a.set_volume(vol_for(m, Some(&t.track)));
    let id = t.id();
    *m.cur.borrow_mut() = Some(t);
    try_play(m, &a);
    started(m, id);
}

fn started(m: &Rc<M>, id: i64) {
    event(id, "play");
    media_session(m);
    paint(m);
    render_panel(m);
}

/// The hand-over: crossfade into the broadcast's next track on the other deck.
fn crossfade_to(m: &Rc<M>, t: OnAirTrack) {
    let crossfade = m.prefs.borrow().crossfade;
    let (out_deck, in_deck) = (deck(m).clone(), other(m).clone());
    let at = music::air_position(t.started_ms as i64, server_now(m) as i64);
    load(&in_deck, &t, at);
    in_deck.set_volume(0.0);
    try_play(m, &in_deck);
    m.front.set(1 - m.front.get());
    let secs = if crossfade { music::CROSSFADE_SECONDS } else { 0.05 };
    m.xfading.set(true);
    stop_every(m.fade_timer.get());
    let (t0, from) = (now_ms(), out_deck.volume());
    let id = t.id();
    *m.cur.borrow_mut() = Some(t);
    let m2 = m.clone();
    let handle = Rc::new(Cell::new(0));
    let h2 = handle.clone();
    handle.set(every_keep(40, move || {
        let p = ((now_ms() - t0) / 1000.0 / secs).clamp(0.0, 1.0);
        let (go, come) = music::crossfade_gains(p);
        out_deck.set_volume((from * go).clamp(0.0, 1.0));
        in_deck.set_volume((cur_vol(&m2) * come).clamp(0.0, 1.0));
        if p >= 1.0 {
            stop_every(h2.get());
            let _ = out_deck.pause();
            m2.xfading.set(false);
        }
    }));
    started(m, id);
}

/// Plays what the broadcast says, in step. `hard`: restart the deck even
/// when it's on the right track (joining after a pause).
fn follow(m: &Rc<M>, hard: bool) {
    if m.prefs.borrow().muted {
        return;
    }
    let want = m.cur.borrow().clone();
    let Some(t) = want else {
        let _ = deck(m).pause();
        paint(m);
        return;
    };
    let on_deck = deck(m).get_attribute("data-track").and_then(|v| v.parse::<i64>().ok());
    if hard || on_deck != Some(t.id()) || deck(m).paused() {
        play_live(m, t);
        return;
    }
    if m.xfading.get() {
        return;
    }
    // Same track: pull a drifting deck back in step.
    let expected = t.track.start() + music::air_position(t.started_ms as i64, server_now(m) as i64);
    if (deck(m).current_time() - expected).abs() > music::AIR_DRIFT_SECONDS {
        deck(m).set_current_time(expected);
    }
}

/// Takes a `/now` (or `listen`) answer.
fn apply_air(m: &Rc<M>, d: &Value, sent_at: f64) {
    let rtt = (now_ms() - sent_at).max(0.0);
    if let Some(sv) = d["server_ms"].as_f64() {
        m.skew.set(sv + rtt / 2.0 - now_ms());
    }
    m.synced_at.set(now_ms());
    m.can_control.set(truthy(&d["can_control"]));
    m.track_count.set(id(d, "track_count"));
    if let Some(l) = d["listening"].as_i64() {
        m.listening.set(l);
    }
    *m.station_name.borrow_mut() = d["station"]["name"].as_str().unwrap_or("Everything").to_string();
    *m.next.borrow_mut() = arr(&d["next"]);
    *m.recent.borrow_mut() = arr(&d["recent"]);
    let want = d["current"].as_object().map(|_| OnAirTrack::from(&d["current"], n(&d["current"], "started_ms")));
    let changed = m.cur.borrow().as_ref().map(|c| (c.id(), c.started_ms as i64)) != want.as_ref().map(|c| (c.id(), c.started_ms as i64));
    if changed {
        *m.cur.borrow_mut() = want;
        // Not what this browser plays (an admin skip or replay, or it fell
        // behind): straight to the broadcast.
        if !m.prefs.borrow().muted && !m.xfading.get() {
            follow(m, true);
        }
    } else {
        follow(m, false);
    }
    paint(m);
    render_panel(m);
}

fn sync(m: &Rc<M>) {
    if m.syncing.replace(true) {
        return;
    }
    let m2 = m.clone();
    spawn(async move {
        let t0 = now_ms();
        let playing = !m2.prefs.borrow().muted && !deck(&m2).paused() && !document_hidden();
        let r = if playing { post("/api/background-music/listen", json!({ "client": m2.client })).await } else { get("/api/background-music/now").await };
        m2.syncing.set(false);
        if let Ok(d) = r {
            apply_air(&m2, &d, t0);
        }
    });
}

fn skip(m: &Rc<M>) {
    if !m.can_control.get() {
        return;
    }
    if let Some(id) = m.cur.borrow().as_ref().map(|c| c.id()) {
        event(id, "skip");
    }
    let m2 = m.clone();
    guard(async move {
        let t0 = now_ms();
        let d = post("/api/admin/background-music/air", json!({ "action": "skip" })).await?;
        apply_air(&m2, &d, t0);
        toast_kind("Skipped for everyone.", "good");
        Ok(())
    });
}

fn set_muted(m: &Rc<M>, muted: bool) {
    m.prefs.borrow_mut().muted = muted;
    save_prefs(m);
    if muted {
        let _ = deck(m).pause();
        let _ = other(m).pause();
    } else {
        // Rejoin live: what's on the air right now, where it is now.
        follow(m, true);
        sync(m);
        init_beat(m);
    }
    paint(m);
    render_panel(m);
}

// ---- ticking: hand-overs, hidden tab, sleep timer, panel ---------------------------------------------
fn tick(m: &Rc<M>) {
    let muted = m.prefs.borrow().muted;
    // Sleep timer.
    if m.sleep_at.get() > 0.0 {
        let left = m.sleep_at.get() - now_ms() / 1000.0;
        if left <= 0.0 {
            m.sleep_at.set(0.0);
            set_muted(m, true);
            return;
        }
        level(m, 0.5);
    }
    // Hidden tab: pause after a while, rejoin live on return.
    if document_hidden() {
        if m.hidden_since.get() == 0.0 {
            m.hidden_since.set(now_ms());
        } else if !muted && !m.paused_hidden.get() && (now_ms() - m.hidden_since.get()) / 1000.0 > music::HIDDEN_PAUSE_SECONDS {
            m.paused_hidden.set(true);
            let _ = deck(m).pause();
        }
    } else {
        m.hidden_since.set(0.0);
        if m.paused_hidden.replace(false) && !muted {
            deck(m).set_volume(0.0);
            follow(m, true);
            level(m, 2.0);
            sync(m);
        }
    }
    let cur = m.cur.borrow().clone();
    // The hand-over at the server's time: the next track, for everyone at once.
    if let Some(c) = &cur {
        let now = server_now(m);
        if now >= c.ends_ms() && !m.xfading.get() {
            let next = m.next.borrow().first().cloned();
            match next {
                Some(nx) if !muted => {
                    m.next.borrow_mut().remove(0);
                    event(c.id(), "complete");
                    crossfade_to(m, OnAirTrack::from(&nx, c.ends_ms()));
                    // The new "up next" comes from the server in a moment.
                    let m2 = m.clone();
                    after_keep(2500, move || sync(&m2));
                }
                Some(nx) => {
                    m.next.borrow_mut().remove(0);
                    *m.cur.borrow_mut() = Some(OnAirTrack::from(&nx, c.ends_ms()));
                    paint(m);
                    render_panel(m);
                }
                None => {
                    if now_ms() - m.synced_at.get() > 5000.0 {
                        sync(m);
                    }
                }
            }
            return;
        }
    } else if now_ms() - m.synced_at.get() > 30_000.0 && !document_hidden() {
        sync(m);
    }
    // Panel progress.
    if has_class(&m.panel, "open") {
        if let Some(c) = &cur {
            let pos = music::air_position(c.started_ms as i64, server_now(m) as i64);
            let len = c.track.length().max(1.0);
            if let Some(bar) = qin(&m.panel, ".nxm-prog i") {
                let _ = bar.set_attribute("style", &format!("width:{:.1}%", (pos / len * 100.0).clamp(0.0, 100.0)));
            }
            if let Some(tt) = qin(&m.panel, ".nxm-time") {
                text(&tt, &format!("{} / {}", clock(pos.min(len)), clock(len)));
            }
        }
    }
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

// ---- ducking --------------------------------------------------------------------------------------
fn audible(m: &M) -> bool {
    let mine = |e: &Element| m.decks.iter().any(|d| JsValue::from(d.clone()) == JsValue::from(e.clone()));
    qall("video, audio").iter().filter(|e| !mine(e)).filter_map(|v| v.dyn_ref::<HtmlMediaElement>()).any(|v| !v.paused() && !v.muted() && v.volume() > 0.0)
}

// ---- Media Session (lock screen / media keys) --------------------------------------------------------
fn media_session(m: &Rc<M>) {
    if m.ducked.get() {
        return; // a video owns the controls
    }
    let Some(c) = m.cur.borrow().clone() else { return };
    let nav = win().navigator();
    let Ok(ms) = js_sys::Reflect::get(&nav, &"mediaSession".into()) else { return };
    if !ms.is_object() {
        return;
    }
    if let Ok(ctor) = js_sys::Reflect::get(&win(), &"MediaMetadata".into()).and_then(|c| c.dyn_into::<js_sys::Function>()) {
        let init = js_sys::Object::new();
        let t = &c.info;
        let _ = js_sys::Reflect::set(&init, &"title".into(), &s(t, "title").into());
        let _ = js_sys::Reflect::set(&init, &"artist".into(), &s(t, "artist").into());
        let _ = js_sys::Reflect::set(&init, &"album".into(), &"Nyxframe Radio".into());
        let art = js_sys::Array::new();
        if let Some(u) = t["art_url"].as_str() {
            art.push(&obj(&[("src", u), ("sizes", "512x512"), ("type", "image/webp")]));
        }
        let _ = js_sys::Reflect::set(&init, &"artwork".into(), &art);
        if let Ok(meta) = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&init)) {
            let _ = js_sys::Reflect::set(&ms, &"metadata".into(), &meta);
        }
    }
    let set = |name: &str, f: Option<Box<dyn FnMut(JsValue)>>| match f {
        Some(f) => {
            let c = Closure::<dyn FnMut(JsValue)>::new(f);
            let _ = call(&ms, "setActionHandler", &[name.into(), c.as_ref().clone()]);
            c.forget();
        }
        None => {
            let _ = call(&ms, "setActionHandler", &[name.into(), JsValue::NULL]);
        }
    };
    let m2 = m.clone();
    set("play", Some(Box::new(move |_| set_muted(&m2, false))));
    let m2 = m.clone();
    set("pause", Some(Box::new(move |_| set_muted(&m2, true))));
    if m.can_control.get() {
        let m2 = m.clone();
        set("nexttrack", Some(Box::new(move |_| skip(&m2))));
    } else {
        set("nexttrack", None);
    }
    set("previoustrack", None);
}

// ---- beat glow (Web Audio) ---------------------------------------------------------------------------
fn init_beat(m: &Rc<M>) {
    if m.beat.borrow().is_some() || win().match_media("(prefers-reduced-motion: reduce)").ok().flatten().is_some_and(|q| q.matches()) {
        return;
    }
    // Only after a click (an AudioContext started earlier stays silent),
    // and only for same-origin files (others would play silent through it).
    if m.waiting.get() {
        return;
    }
    let origin = win().location().origin().unwrap_or_default();
    let url = m.cur.borrow().as_ref().map(|c| s(&c.info, "url").to_string()).unwrap_or_default();
    if !(url.starts_with(&origin) || url.starts_with('/')) {
        return;
    }
    let Ok(ctx) = web_sys::AudioContext::new() else { return };
    let Ok(analyser) = ctx.create_analyser() else { return };
    analyser.set_fft_size(256);
    for d in &m.decks {
        if let Ok(src) = ctx.create_media_element_source(d) {
            let _ = src.connect_with_audio_node(&analyser);
        }
    }
    let _ = analyser.connect_with_audio_node(&ctx.destination());
    let _ = ctx.resume();
    let bins = vec![0u8; analyser.frequency_bin_count() as usize];
    *m.beat.borrow_mut() = Some(Beat { analyser, bins: RefCell::new(bins), avg: Cell::new(0.0), last_onset: Cell::new(0.0) });
    let m2 = m.clone();
    every_keep(33, move || beat_frame(&m2));
}

fn beat_frame(m: &M) {
    let b = m.beat.borrow();
    let Some(b) = b.as_ref() else { return };
    let root = doc().document_element();
    if deck(m).paused() || document_hidden() {
        if let Some(r) = &root {
            let _ = r.style_set("--beat", "0");
        }
        return;
    }
    let mut bins = b.bins.borrow_mut();
    b.analyser.get_byte_frequency_data(&mut bins);
    // Bass energy (lowest eighth of the spectrum).
    let n = (bins.len() / 8).max(1);
    let e = bins[..n].iter().map(|x| *x as f64).sum::<f64>() / (n as f64 * 255.0);
    let avg = b.avg.get() * 0.92 + e * 0.08;
    b.avg.set(avg);
    let level = ((e - avg) * 4.0).clamp(0.0, 1.0);
    if let Some(r) = &root {
        let _ = r.style_set("--beat", &format!("{level:.3}"));
    }
    let now = now_ms();
    if e > avg * 1.35 && e > 0.25 && now - b.last_onset.get() > 280.0 {
        b.last_onset.set(now);
        if let Ok(ev) = web_sys::CustomEvent::new("nyx-beat") {
            let _ = doc().dispatch_event(&ev);
        }
    }
}

trait StyleSet {
    fn style_set(&self, k: &str, v: &str) -> Result<(), JsValue>;
}

impl StyleSet for Element {
    fn style_set(&self, k: &str, v: &str) -> Result<(), JsValue> {
        match self.dyn_ref::<web_sys::HtmlElement>() {
            Some(h) => h.style().set_property(k, v),
            None => Ok(()),
        }
    }
}

// ---- button + Now Playing panel -------------------------------------------------------------------------
fn paint(m: &M) {
    let muted = m.prefs.borrow().muted;
    class(&m.btn, "off", muted);
    class(&m.btn, "playing", !muted && !deck(m).paused());
    let title = cur_title(m);
    let _ = m.btn.set_attribute("title", &if muted { "Nyxframe Radio is off — open the player".to_string() } else { format!("On the radio: {title}") });
    let art = m.cur.borrow().as_ref().and_then(|c| c.info["art_url"].as_str().map(str::to_string));
    m.btn.set_inner_html(&format!(
        r#"{}<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>{}</svg><span class="bars"><i></i><i></i><i></i></span>"#,
        art.map(|u| format!(r#"<img class="nxm-btn-art" src="{}" alt="">"#, esc(&u))).unwrap_or_default(),
        if muted { r#"<path d="M3 3l18 18"/>"# } else { "" }
    ));
}

fn art_html(t: &Value, cls: &str) -> String {
    match t["art_url"].as_str() {
        Some(u) => format!(r#"<img class="{cls}" src="{}" alt="">"#, esc(u)),
        None => format!(r#"<div class="{cls}">{}</div>"#, crate::notify::track_art(s(t, "title"))),
    }
}

fn mini_list(items: &[Value]) -> String {
    items.iter().map(|t| format!(r#"<div class="nxm-recent">{}<span><b>{}</b><em>{}</em></span></div>"#, art_html(t, "nxm-mini"), esc(s(t, "title")), esc(s(t, "artist")))).collect()
}

fn render_panel(m: &Rc<M>) {
    if !has_class(&m.panel, "open") {
        return;
    }
    let p = m.prefs.borrow().clone();
    let cur = m.cur.borrow().clone();
    let now = cur.as_ref().map(|c| {
        let t = &c.info;
        format!(
            r#"{}<div class="nxm-now"><small>Live · {} listening · {}</small><b>{}</b><span>{}</span><div class="nxm-prog"><i></i></div><span class="nxm-time"></span></div>"#,
            art_html(t, "nxm-art"),
            m.listening.get().max(1),
            esc(&m.station_name.borrow()),
            esc(s(t, "title")),
            esc(if s(t, "artist").is_empty() { "Nyxframe Radio" } else { s(t, "artist") })
        )
    });
    let next = mini_list(&m.next.borrow().iter().take(3).cloned().collect::<Vec<_>>());
    let recent = mini_list(&m.recent.borrow().iter().take(6).cloned().collect::<Vec<_>>());
    let sleep_left = (m.sleep_at.get() - now_ms() / 1000.0).max(0.0);
    let sleep_opts: String = [0, 15, 30, 60, 90].iter().map(|v| format!(r#"<option value="{v}"{}>{}</option>"#, if *v == 0 && sleep_left == 0.0 { " selected" } else { "" }, if *v == 0 { "Off".to_string() } else { format!("{v} min") })).collect();
    let skip_btn = if m.can_control.get() { r#"<button data-m="next" aria-label="Skip for everyone" title="Skip for everyone">⏭</button>"# } else { "" };
    m.panel.set_inner_html(&format!(
        r#"<div class="nxm-head"><b>Nyxframe Radio</b><button class="nxm-x" aria-label="Close">×</button></div>
        <div class="nxm-card">{}</div>
        <div class="nxm-ctrl"><button data-m="toggle" class="big" aria-label="{}">{}</button>{skip_btn}</div>
        <label class="nxm-vol">🔈<input type="range" min="0" max="1" step="0.02" value="{:.2}" aria-label="Music volume">🔊</label>
        <p class="nxm-label">One soundtrack for the whole site: everyone hears the same song, on every device.{}</p>
        <div class="nxm-toggles"><label><input type="checkbox" data-pref="crossfade"{}> Crossfade</label><label class="nxm-sleep">Sleep <select>{sleep_opts}</select></label></div>
        {}{}"#,
        now.unwrap_or_else(|| if m.track_count.get() == 0 { r#"<div class="nxm-now"><b>Off the air</b><span>No tracks yet.</span></div>"#.to_string() } else { r#"<div class="nxm-now"><b>Tuning in…</b></div>"#.to_string() }),
        if p.muted { "Play" } else { "Pause" },
        if p.muted { "▶" } else { "⏸" },
        p.volume,
        if m.can_control.get() { r#" <a href="/admin#music">Station &amp; requests</a>"# } else { "" },
        if p.crossfade { " checked" } else { "" },
        if next.is_empty() { String::new() } else { format!(r#"<div class="nxm-label">Up next</div><div class="nxm-recents">{next}</div>"#) },
        if recent.is_empty() { String::new() } else { format!(r#"<div class="nxm-label">Recently played</div><div class="nxm-recents">{recent}</div>"#) }
    ));
    tick(m);
}

fn wire_panel(m: &Rc<M>) {
    let m2 = m.clone();
    on(&m.panel, "click", move |e| {
        e.stop_propagation();
        if closest(&e, ".nxm-x").is_some() {
            class(&m2.panel, "open", false);
            return;
        }
        if let Some(b) = closest(&e, "[data-m]") {
            match data(&b, "m").as_deref() {
                Some("next") => skip(&m2),
                Some("toggle") => {
                    let muted = !m2.prefs.borrow().muted;
                    set_muted(&m2, muted);
                }
                _ => {}
            }
            render_panel(&m2);
        }
    });
    let m2 = m.clone();
    on(&m.panel, "input", move |e| {
        let Some(t) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else { return };
        if t.type_() == "range" {
            m2.prefs.borrow_mut().volume = t.value_as_number().clamp(0.0, 1.0);
            level(&m2, 0.15);
            save_prefs(&m2);
        }
    });
    let m2 = m.clone();
    on(&m.panel, "change", move |e| {
        let Some(t) = e.target() else { return };
        if let Some(cb) = t.dyn_ref::<web_sys::HtmlInputElement>().filter(|c| c.type_() == "checkbox") {
            if cb.get_attribute("data-pref").as_deref() == Some("crossfade") {
                m2.prefs.borrow_mut().crossfade = cb.checked();
            }
            save_prefs(&m2);
            render_panel(&m2);
        } else if let Some(sel) = t.dyn_ref::<web_sys::HtmlSelectElement>() {
            let mins: f64 = sel.value().parse().unwrap_or(0.0);
            m2.sleep_at.set(if mins > 0.0 { now_ms() / 1000.0 + mins * 60.0 } else { 0.0 });
            if mins == 0.0 {
                level(&m2, 0.5);
            }
            toast_kind(&if mins > 0.0 { format!("Music stops in {mins} minutes.") } else { "Sleep timer off.".into() }, "good");
        }
    });
}

// ---- start ------------------------------------------------------------------------------------------------
fn to_track(t: &Value) -> Track {
    Track {
        id: id(t, "id"),
        duration: n(t, "duration"),
        trim_start: n(t, "trim_start"),
        trim_end: n(t, "trim_end"),
        volume_db: n(t, "volume_db"),
        stations: arr(&t["stations"]).iter().filter_map(|s| s.as_str().map(str::to_string)).collect(),
    }
}

fn client_id() -> String {
    if let Some(c) = store_get("nyx.client").filter(|c| c.len() >= 8) {
        return c;
    }
    let c = format!("{:016x}{:08x}", (js_sys::Math::random() * 1e16) as u64, (now_ms() as u64) & 0xffff_ffff);
    store_set("nyx.client", &c);
    c
}

pub async fn start() {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    let t0 = now_ms();
    let Ok(d) = get("/api/background-music/now").await else { return };
    if id(&d, "track_count") == 0 {
        return;
    }
    let (Ok(a), Ok(b)) = (HtmlAudioElement::new(), HtmlAudioElement::new()) else { return };
    for x in [&a, &b] {
        x.set_preload("auto");
    }
    // Settings: the account's, else this browser's.
    let local: Value = store_get("nyx.music.prefs").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_else(|| json!({ "muted": store_get("nyx.player.music.muted").as_deref() == Some("true") }));
    let prefs = if signed_in() {
        match get("/api/me/music").await {
            Ok(p) if p["prefs"].is_object() => Prefs::from(&p["prefs"]),
            _ => Prefs::from(&local),
        }
    } else {
        Prefs::from(&local)
    };
    let btn = make("button", "nyx-music");
    let _ = btn.set_attribute("aria-label", "Nyxframe Radio");
    let panel = make("div", "nx-panel");
    let _ = panel.set_attribute("role", "dialog");
    let _ = panel.set_attribute("aria-label", "Nyxframe Radio");
    if let Some(body) = doc().body() {
        let _ = body.append_child(&btn);
        let _ = body.append_child(&panel);
    }
    let m = Rc::new(M {
        prefs: RefCell::new(prefs),
        decks: [a, b],
        front: Cell::new(0),
        cur: RefCell::new(None),
        next: RefCell::new(Vec::new()),
        recent: RefCell::new(Vec::new()),
        station_name: RefCell::new(String::new()),
        can_control: Cell::new(false),
        track_count: Cell::new(0),
        skew: Cell::new(0.0),
        synced_at: Cell::new(0.0),
        syncing: Cell::new(false),
        btn,
        panel,
        ducked: Cell::new(false),
        fade_timer: Cell::new(0),
        xfading: Cell::new(false),
        waiting: Cell::new(false),
        announced: Cell::new(0),
        hidden_since: Cell::new(0.0),
        paused_hidden: Cell::new(false),
        sleep_at: Cell::new(0.0),
        listening: Cell::new(0),
        save_timer: Cell::new(0),
        client: client_id(),
        beat: RefCell::new(None),
    });
    keep(|| wire(&m));
    apply_air(&m, &d, t0);
    paint(&m);
}

fn wire(m: &Rc<M>) {
    for d in &m.decks {
        for ev in ["play", "pause"] {
            let m2 = m.clone();
            on(d, ev, move |_| paint(&m2));
        }
        // A new track actually starting: its card.
        let m2 = m.clone();
        let d2 = d.clone();
        on(d, "playing", move |_| {
            if JsValue::from(d2.clone()) == JsValue::from(deck(&m2).clone()) {
                announce(&m2);
            }
        });
        // A track that won't load or ends early: ask the broadcast again.
        for ev in ["error", "ended"] {
            let m2 = m.clone();
            let d2 = d.clone();
            on(d, ev, move |_| {
                if JsValue::from(d2.clone()) == JsValue::from(deck(&m2).clone()) && !m2.xfading.get() {
                    let m3 = m2.clone();
                    after_keep(1500, move || sync(&m3));
                }
            });
        }
    }
    // The button opens the panel; the panel holds the controls.
    let m2 = m.clone();
    on(&m.btn, "click", move |e| {
        e.stop_propagation();
        let open = !has_class(&m2.panel, "open");
        class(&m2.panel, "open", open);
        if open {
            render_panel(&m2);
            sync(&m2);
        }
    });
    wire_panel(m);
    let m2 = m.clone();
    on(&doc(), "click", move |e| {
        if has_class(&m2.panel, "open") && closest(&e, ".nx-panel, .nyx-music").is_none() {
            class(&m2.panel, "open", false);
        }
    });
    // Fade under any media playing with sound.
    for ev in ["play", "pause", "ended", "volumechange", "emptied"] {
        let m2 = m.clone();
        on_capture(&doc(), ev, move |e| {
            let is_media = e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| matches!(t.tag_name().as_str(), "VIDEO" | "AUDIO"));
            if !is_media {
                return;
            }
            let d = audible(&m2);
            if d != m2.ducked.get() {
                m2.ducked.set(d);
                level(&m2, if d { 0.4 } else { 1.2 });
                if !d {
                    media_session(&m2);
                }
            }
        });
    }
    let m2 = m.clone();
    every(500, move || tick(&m2));
    // In step with the broadcast (and counted as listening) every 30 s.
    let m2 = m.clone();
    every(30_000, move || {
        if !m2.prefs.borrow().muted && !document_hidden() {
            sync(&m2);
        }
    });
}

/// "Now playing" card for the current track (once per track, never while
/// muted), with Mute (and Skip for the site owner).
fn announce(m: &Rc<M>) {
    let Some(c) = m.cur.borrow().clone() else { return };
    if m.prefs.borrow().muted || m.announced.get() == c.id() {
        return;
    }
    m.announced.set(c.id());
    let t = &c.info;
    let title = s(t, "title").to_string();
    let artist = s(t, "artist").to_string();
    let art = match t["art_url"].as_str() {
        Some(u) => format!(r#"<img src="{}" alt="">"#, esc(u)),
        None => crate::notify::track_art(&title),
    };
    let mute_m = m.clone();
    let mut actions: Vec<(String, Rc<dyn Fn()>)> = Vec::new();
    if m.can_control.get() {
        let skip_m = m.clone();
        actions.push(("Skip for everyone".into(), Rc::new(move || skip(&skip_m)) as Rc<dyn Fn()>));
    }
    actions.push(("Mute".into(), Rc::new(move || set_muted(&mute_m, true))));
    let station = m.station_name.borrow().clone();
    crate::notify::pop(crate::notify::Pop {
        art,
        kicker: "Nyxframe Radio · live".into(),
        title: if title.is_empty() { "Background music".into() } else { title },
        body: if artist.is_empty() { station } else { format!("{artist} · {station}") },
        actions,
        key: Some("music".into()),
        ms: 6000,
        ..Default::default()
    });
}
