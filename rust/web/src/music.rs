//! Background music, rebuilt. The decisions (queue, stations, radio
//! schedule, crossfade points, volumes) are `nyxframe_player::music`, shared
//! with the apps; this is the browser side:
//!
//! * two audio decks that crossfade (equal power) between tracks, trims;
//! * stations (auto = Night after 22:00), radio mode (everyone hears the
//!   same thing; "N listening"), "never play this for me", recently played;
//! * settings follow the account (`/api/me/music`) or stay in this browser;
//! * a Now Playing panel (the music button opens it), lock-screen / media-
//!   key controls (Media Session) while no video is playing;
//! * fades under any media playing with sound, pauses after 5 minutes in a
//!   hidden tab, a sleep timer;
//! * beat detection (Web Audio) for the glow: `--beat` on <html> and
//!   `nyx-beat` events (Night Gallery steps on the beat);
//! * a pop-up card on every new track (notify.rs).
//!
//! Soft navigation (nav.rs) keeps all of it alive between pages; everything
//! here registers with the `*_keep` helpers.

use crate::dom::*;
use crate::util::*;
use nyxframe_player::music::{self, MusicQueue, Track};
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
    station: String,
    muted: bool,
    crossfade: bool,
    radio: bool,
}

impl Prefs {
    fn from(v: &Value) -> Self {
        Prefs {
            volume: v["volume"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0),
            station: v["station"].as_str().filter(|s| !s.is_empty()).unwrap_or("auto").to_string(),
            muted: v["muted"].as_bool().unwrap_or(false),
            crossfade: v["crossfade"].as_bool().unwrap_or(true),
            radio: v["radio"].as_bool().unwrap_or(false),
        }
    }
    fn json(&self) -> Value {
        json!({ "volume": self.volume, "station": self.station, "muted": self.muted, "crossfade": self.crossfade, "radio": self.radio })
    }
}

struct M {
    meta: Vec<Value>,
    tracks: Vec<Track>,
    stations: Vec<Value>,
    hidden: RefCell<Vec<i64>>,
    prefs: RefCell<Prefs>,
    queue: RefCell<MusicQueue>,
    decks: [HtmlAudioElement; 2],
    /// Which deck is the current one.
    front: Cell<usize>,
    current: Cell<Option<usize>>,
    /// Played indexes, newest last (Previous + Recently played).
    history: RefCell<Vec<usize>>,
    btn: Element,
    panel: Element,
    ducked: Cell<bool>,
    /// 0..1 multiplier while a crossfade or the sleep timer fades.
    fade_timer: Cell<i32>,
    xfading: Cell<bool>,
    waiting: Cell<bool>,
    announced: Cell<Option<usize>>,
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

fn station(m: &M) -> String {
    let hour = js_sys::Date::new_0().get_hours();
    let has_night = m.tracks.iter().any(|t| t.in_station("night") && !t.stations.is_empty());
    music::station_for(&m.prefs.borrow().station, hour, has_night)
}

fn allowed(m: &M) -> Vec<usize> {
    music::playable(&m.tracks, &station(m), &m.hidden.borrow())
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

fn vol_for(m: &M, i: Option<usize>) -> f64 {
    let db = i.and_then(|i| m.tracks.get(i)).map(|t| t.volume_db).unwrap_or(0.0);
    music::track_volume(base(m), 1.0, db)
}

fn title_of(m: &M, i: usize) -> String {
    s(&m.meta[i], "title").to_string()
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

fn event(m: &M, i: usize, kind: &'static str) {
    let id = m.tracks[i].id;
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
    m.fade_timer.set(fade_deck(deck(m), vol_for(m, m.current.get()), secs));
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
                let _ = deck(&m2).play();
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

/// Starts track `i` on the front deck at `at` seconds into its playing part
/// (a hard start: first track, skip, station change).
fn play(m: &Rc<M>, i: usize, at: f64) {
    let a = deck(m).clone();
    let _ = other(m).pause();
    m.xfading.set(false);
    stop_every(m.fade_timer.get());
    load(m, &a, i, at);
    a.set_volume(vol_for(m, Some(i)));
    try_play(m, &a);
    started(m, i);
}

fn load(m: &M, a: &HtmlAudioElement, i: usize, at: f64) {
    a.set_src(s(&m.meta[i], "url"));
    let start = m.tracks[i].start() + at.max(0.0);
    if start > 0.0 {
        let a2 = a.clone();
        once(a, "loadedmetadata", move |_| {
            let d = a2.duration();
            a2.set_current_time(if d.is_finite() { start.min(d - 1.0) } else { start });
        });
    }
}

fn started(m: &Rc<M>, i: usize) {
    if m.current.get() != Some(i) {
        m.history.borrow_mut().push(i);
        let len = m.history.borrow().len();
        if len > 50 {
            m.history.borrow_mut().drain(..len - 50);
        }
    }
    m.current.set(Some(i));
    event(m, i, "play");
    media_session(m);
    paint(m);
    render_panel(m);
    remember(m);
}

/// The next index: radio schedule, or the shuffled queue.
fn pick_next(m: &Rc<M>) -> Option<usize> {
    let allowed = allowed(m);
    if m.prefs.borrow().radio {
        // The track the station is on a moment from now.
        let now = js_sys::Date::now() / 1000.0 + music::CROSSFADE_SECONDS + 1.0;
        if let Some((i, _)) = music::radio_position(&m.tracks, &allowed, &station(m), now) {
            if Some(i) != m.current.get() {
                return Some(i);
            }
        }
    }
    let mut q = m.queue.borrow_mut();
    q.restrict(allowed);
    q.next()
}

/// Crossfades into the next track on the other deck.
fn crossfade_next(m: &Rc<M>) {
    let Some(i) = pick_next(m) else { return };
    let crossfade = m.prefs.borrow().crossfade;
    let (out_deck, in_deck) = (deck(m).clone(), other(m).clone());
    load(m, &in_deck, i, 0.0);
    in_deck.set_volume(0.0);
    try_play(m, &in_deck);
    m.front.set(1 - m.front.get());
    let secs = if crossfade { music::CROSSFADE_SECONDS } else { 0.05 };
    m.xfading.set(true);
    stop_every(m.fade_timer.get());
    let (t0, from) = (now_ms(), out_deck.volume());
    let m2 = m.clone();
    let handle = Rc::new(Cell::new(0));
    let h2 = handle.clone();
    handle.set(every_keep(40, move || {
        let p = ((now_ms() - t0) / 1000.0 / secs).clamp(0.0, 1.0);
        let (go, come) = music::crossfade_gains(p);
        out_deck.set_volume((from * go).clamp(0.0, 1.0));
        in_deck.set_volume((vol_for(&m2, Some(i)) * come).clamp(0.0, 1.0));
        if p >= 1.0 {
            stop_every(h2.get());
            let _ = out_deck.pause();
            m2.xfading.set(false);
        }
    }));
    started(m, i);
}

/// Skip / Previous: a short crossfade to the chosen track.
fn jump_to(m: &Rc<M>, i: usize, skipped: bool) {
    if let Some(cur) = m.current.get() {
        if skipped {
            let a = deck(m);
            let len = m.tracks[cur].length();
            let played = a.current_time() - m.tracks[cur].start();
            if len <= 0.0 || played < len * 0.8 {
                event(m, cur, "skip");
            }
        }
    }
    play(m, i, 0.0);
}

fn skip(m: &Rc<M>) {
    if let Some(i) = {
        let allowed = allowed(m);
        let mut q = m.queue.borrow_mut();
        q.restrict(allowed);
        q.next()
    } {
        jump_to(m, i, true);
    }
}

fn previous(m: &Rc<M>) {
    // Restart if more than 4 s in, else the track before.
    if deck(m).current_time() - m.current.get().map(|i| m.tracks[i].start()).unwrap_or(0.0) > 4.0 {
        if let Some(i) = m.current.get() {
            deck(m).set_current_time(m.tracks[i].start());
        }
        return;
    }
    let prev = {
        let mut h = m.history.borrow_mut();
        h.pop();
        h.pop()
    };
    if let Some(i) = prev {
        jump_to(m, i, false);
    }
}

fn set_muted(m: &Rc<M>, muted: bool) {
    m.prefs.borrow_mut().muted = muted;
    save_prefs(m);
    if muted {
        let _ = deck(m).pause();
        let _ = other(m).pause();
    } else {
        if m.current.get().is_none() {
            if let Some(i) = pick_next(m) {
                play(m, i, 0.0);
            }
        } else {
            try_play(m, deck(m));
        }
        init_beat(m);
    }
    paint(m);
    render_panel(m);
}

/// Radio on / station change: jump to what the station is playing.
fn retune(m: &Rc<M>) {
    m.queue.borrow_mut().restrict(allowed(m));
    if m.prefs.borrow().radio {
        if let Some((i, at)) = music::radio_position(&m.tracks, &allowed(m), &station(m), js_sys::Date::now() / 1000.0) {
            play(m, i, at);
            return;
        }
    }
    if m.current.get().is_none_or(|c| !allowed(m).contains(&c)) {
        if let Some(i) = pick_next(m) {
            play(m, i, 0.0);
        }
    }
}

// ---- ticking: crossfade points, hidden tab, sleep timer, listeners ---------------------------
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
    // Hidden tab: pause after a while, resume on return.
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
            try_play(m, deck(m));
            level(m, 2.0);
        }
    }
    // Next track: the crossfade point (or the end).
    let Some(i) = m.current.get() else { return };
    if muted || m.xfading.get() || deck(m).paused() {
        return;
    }
    let t = &m.tracks[i];
    let at = deck(m).current_time();
    let end_at = music::next_at(t, m.prefs.borrow().crossfade).unwrap_or(f64::MAX);
    let dur = deck(m).duration();
    let file_end = if dur.is_finite() { dur - 0.25 } else { f64::MAX };
    if at >= end_at.min(file_end) {
        event(m, i, "complete");
        crossfade_next(m);
    }
    // Panel progress.
    if has_class(&m.panel, "open") {
        if let Some(bar) = qin(&m.panel, ".nxm-prog i") {
            let len = t.length().max(1.0);
            let _ = bar.set_attribute("style", &format!("width:{:.1}%", ((at - t.start()) / len * 100.0).clamp(0.0, 100.0)));
        }
        if let Some(tt) = qin(&m.panel, ".nxm-time") {
            text(&tt, &format!("{} / {}", clock((at - t.start()).max(0.0)), clock(t.length())));
        }
    }
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn heartbeat(m: &Rc<M>) {
    if m.prefs.borrow().muted || deck(m).paused() || document_hidden() {
        return;
    }
    let (m2, st, client) = (m.clone(), station(m), m.client.clone());
    spawn(async move {
        if let Ok(d) = post("/api/background-music/listen", json!({ "client": client, "station": st })).await {
            m2.listening.set(id(&d, "listening"));
            render_panel(&m2);
        }
    });
}

/// Where the music is, for a full page load (soft navigations keep it).
fn remember(m: &M) {
    if let (Some(st), Some(i)) = (win().session_storage().ok().flatten(), m.current.get()) {
        let _ = st.set_item("nyx.music.now", &json!({ "id": m.tracks[i].id, "t": (deck(m).current_time() - m.tracks[i].start()).max(0.0) }).to_string());
    }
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
    let Some(i) = m.current.get() else { return };
    let nav = win().navigator();
    let Ok(ms) = js_sys::Reflect::get(&nav, &"mediaSession".into()) else { return };
    if !ms.is_object() {
        return;
    }
    if let Ok(ctor) = js_sys::Reflect::get(&win(), &"MediaMetadata".into()).and_then(|c| c.dyn_into::<js_sys::Function>()) {
        let init = js_sys::Object::new();
        let t = &m.meta[i];
        let _ = js_sys::Reflect::set(&init, &"title".into(), &s(t, "title").into());
        let _ = js_sys::Reflect::set(&init, &"artist".into(), &s(t, "artist").into());
        let _ = js_sys::Reflect::set(&init, &"album".into(), &"Nyxframe background music".into());
        let art = js_sys::Array::new();
        if let Some(u) = t["art_url"].as_str() {
            art.push(&obj(&[("src", u), ("sizes", "512x512"), ("type", "image/webp")]));
        }
        let _ = js_sys::Reflect::set(&init, &"artwork".into(), &art);
        if let Ok(meta) = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&init)) {
            let _ = js_sys::Reflect::set(&ms, &"metadata".into(), &meta);
        }
    }
    let set = |name: &str, f: Box<dyn FnMut(JsValue)>| {
        let c = Closure::<dyn FnMut(JsValue)>::new(f);
        let _ = call(&ms, "setActionHandler", &[name.into(), c.as_ref().clone()]);
        c.forget();
    };
    let m2 = m.clone();
    set("play", Box::new(move |_| set_muted(&m2, false)));
    let m2 = m.clone();
    set("pause", Box::new(move |_| set_muted(&m2, true)));
    let m2 = m.clone();
    set("nexttrack", Box::new(move |_| skip(&m2)));
    let m2 = m.clone();
    set("previoustrack", Box::new(move |_| previous(&m2)));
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
    if !m.meta.iter().all(|t| s(t, "url").starts_with(&origin) || s(t, "url").starts_with('/')) {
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
    let title = m.current.get().map(|i| title_of(m, i)).unwrap_or_default();
    let _ = m.btn.set_attribute("title", &if muted { "Music off — open the player".to_string() } else { format!("Now playing: {title}") });
    let art = m.current.get().and_then(|i| m.meta[i]["art_url"].as_str().map(str::to_string));
    m.btn.set_inner_html(&format!(
        r#"{}<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>{}</svg><span class="bars"><i></i><i></i><i></i></span>"#,
        art.map(|u| format!(r#"<img class="nxm-btn-art" src="{}" alt="">"#, esc(&u))).unwrap_or_default(),
        if muted { r#"<path d="M3 3l18 18"/>"# } else { "" }
    ));
}

fn art_html(m: &M, i: usize, cls: &str) -> String {
    match m.meta[i]["art_url"].as_str() {
        Some(u) => format!(r#"<img class="{cls}" src="{}" alt="">"#, esc(u)),
        None => format!(r#"<div class="{cls}">{}</div>"#, crate::notify::track_art(&title_of(m, i))),
    }
}

fn render_panel(m: &Rc<M>) {
    if !has_class(&m.panel, "open") {
        return;
    }
    let p = m.prefs.borrow().clone();
    let cur = m.current.get();
    let now = cur.map(|i| {
        let t = &m.meta[i];
        format!(
            r#"{}<div class="nxm-now"><small>{}</small><b>{}</b><span>{}</span><div class="nxm-prog"><i></i></div><span class="nxm-time"></span></div>"#,
            art_html(m, i, "nxm-art"),
            if p.radio { format!("Radio · {} listening", m.listening.get().max(1)) } else { "Now playing".into() },
            esc(s(t, "title")),
            esc(if s(t, "artist").is_empty() { "Nyxframe background music" } else { s(t, "artist") })
        )
    });
    let st_now = station(m);
    let chips: String = std::iter::once(("auto".to_string(), "Auto".to_string(), String::new()))
        .chain(std::iter::once(("all".to_string(), "Everything".to_string(), String::new())))
        .chain(m.stations.iter().filter(|s| n(s, "count") > 0.0).map(|s| (s["slug"].as_str().unwrap_or("").to_string(), s["name"].as_str().unwrap_or("").to_string(), s["color"].as_str().unwrap_or("").to_string())))
        .map(|(slug, name, color)| {
            let on_ = p.station == slug;
            let live = if slug == "auto" && on_ { format!(" · {}", if st_now == "night" { "Night" } else { "Everything" }) } else { String::new() };
            format!(r#"<button class="nxm-chip{}" data-station="{}"{}>{}{}</button>"#, if on_ { " on" } else { "" }, esc(&slug), if color.is_empty() { String::new() } else { format!(r#" style="--c:{}""#, esc(&color)) }, esc(&name), esc(&live))
        })
        .collect();
    let recent: String = m
        .history
        .borrow()
        .iter()
        .rev()
        .skip(1)
        .take(6)
        .map(|i| format!(r#"<button class="nxm-recent" data-play="{i}">{}<span><b>{}</b><em>{}</em></span></button>"#, art_html(m, *i, "nxm-mini"), esc(&title_of(m, *i)), esc(s(&m.meta[*i], "artist"))))
        .collect();
    let sleep_left = (m.sleep_at.get() - now_ms() / 1000.0).max(0.0);
    let sleep_opts: String = [0, 15, 30, 60, 90].iter().map(|v| format!(r#"<option value="{v}"{}>{}</option>"#, if *v == 0 && sleep_left == 0.0 { " selected" } else { "" }, if *v == 0 { "Off".to_string() } else { format!("{v} min") })).collect();
    m.panel.set_inner_html(&format!(
        r#"<div class="nxm-head"><b>Background music</b><button class="nxm-x" aria-label="Close">×</button></div>
        <div class="nxm-card">{}</div>
        <div class="nxm-ctrl"><button data-m="prev" aria-label="Previous">⏮</button><button data-m="toggle" class="big" aria-label="{}">{}</button><button data-m="next" aria-label="Skip">⏭</button></div>
        <label class="nxm-vol">🔈<input type="range" min="0" max="1" step="0.02" value="{:.2}" aria-label="Music volume">🔊</label>
        <div class="nxm-label">Station</div><div class="nxm-chips">{chips}</div>
        <div class="nxm-toggles"><label><input type="checkbox" data-pref="crossfade"{}> Crossfade</label><label title="Everyone hears the same track at the same moment"><input type="checkbox" data-pref="radio"{}> Radio mode</label></div>
        <div class="nxm-row"><button class="nxm-hide"{}>Never play this for me</button><label class="nxm-sleep">Sleep <select>{sleep_opts}</select></label></div>
        {}"#,
        now.unwrap_or_else(|| r#"<div class="nxm-now"><b>Nothing playing</b></div>"#.into()),
        if p.muted { "Play" } else { "Pause" },
        if p.muted { "▶" } else { "⏸" },
        p.volume,
        if p.crossfade { " checked" } else { "" },
        if p.radio { " checked" } else { "" },
        if cur.is_none() { " disabled" } else { "" },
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
                Some("prev") => previous(&m2),
                Some("next") => skip(&m2),
                Some("toggle") => {
                    let muted = !m2.prefs.borrow().muted;
                    set_muted(&m2, muted);
                }
                _ => {}
            }
            render_panel(&m2);
            return;
        }
        if let Some(c) = closest(&e, "[data-station]") {
            m2.prefs.borrow_mut().station = data(&c, "station").unwrap_or_else(|| "auto".into());
            save_prefs(&m2);
            retune(&m2);
            render_panel(&m2);
            return;
        }
        if let Some(r) = closest(&e, "[data-play]") {
            if let Some(i) = data(&r, "play").and_then(|v| v.parse::<usize>().ok()).filter(|i| *i < m2.tracks.len()) {
                jump_to(&m2, i, true);
            }
            return;
        }
        if closest(&e, ".nxm-hide").is_some() {
            if let Some(i) = m2.current.get() {
                let tid = m2.tracks[i].id;
                m2.hidden.borrow_mut().push(tid);
                store_set("nyx.music.hidden", &json!(*m2.hidden.borrow()).to_string());
                if signed_in() {
                    spawn(async move {
                        let _ = post("/api/me/music/hidden", json!({ "track_id": tid, "hidden": true })).await;
                    });
                }
                toast_kind("Won't play that one for you again.", "good");
                skip(&m2);
            }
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
            let on_ = cb.checked();
            match cb.get_attribute("data-pref").as_deref() {
                Some("crossfade") => m2.prefs.borrow_mut().crossfade = on_,
                Some("radio") => {
                    m2.prefs.borrow_mut().radio = on_;
                    retune(&m2);
                    heartbeat(&m2);
                }
                _ => {}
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
fn meta_to_track(t: &Value) -> Track {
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
    let Ok(d) = get("/api/background-music").await else { return };
    let meta = arr(&d["tracks"]);
    if meta.is_empty() {
        return;
    }
    let (Ok(a), Ok(b)) = (HtmlAudioElement::new(), HtmlAudioElement::new()) else { return };
    for x in [&a, &b] {
        x.set_preload("auto");
    }
    let tracks: Vec<Track> = meta.iter().map(meta_to_track).collect();
    // Settings: the account's, else this browser's; hidden likewise.
    let local: Value = store_get("nyx.music.prefs").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_else(|| json!({ "muted": store_get("nyx.player.music.muted").as_deref() == Some("true") }));
    let prefs = if d["prefs"].is_object() { Prefs::from(&d["prefs"]) } else { Prefs::from(&local) };
    let mut hidden: Vec<i64> = arr(&d["hidden"]).iter().filter_map(Value::as_i64).collect();
    if !signed_in() {
        hidden = store_get("nyx.music.hidden").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    }
    let btn = make("button", "nyx-music");
    let _ = btn.set_attribute("aria-label", "Background music");
    let panel = make("div", "nx-panel");
    let _ = panel.set_attribute("role", "dialog");
    let _ = panel.set_attribute("aria-label", "Background music");
    if let Some(body) = doc().body() {
        let _ = body.append_child(&btn);
        let _ = body.append_child(&panel);
    }
    let m = Rc::new(M {
        queue: RefCell::new(MusicQueue::new(tracks.len(), (now_ms() as u64) % 2_147_483_647)),
        meta,
        tracks,
        stations: arr(&d["stations"]),
        hidden: RefCell::new(hidden),
        prefs: RefCell::new(prefs),
        decks: [a, b],
        front: Cell::new(0),
        current: Cell::new(None),
        history: RefCell::new(Vec::new()),
        btn,
        panel,
        ducked: Cell::new(false),
        fade_timer: Cell::new(0),
        xfading: Cell::new(false),
        waiting: Cell::new(false),
        announced: Cell::new(None),
        hidden_since: Cell::new(0.0),
        paused_hidden: Cell::new(false),
        sleep_at: Cell::new(0.0),
        listening: Cell::new(0),
        save_timer: Cell::new(0),
        client: client_id(),
        beat: RefCell::new(None),
    });
    keep(|| wire(&m));
    // Continue where the last full page load left off, else start fresh.
    let saved: Value = win().session_storage().ok().flatten().and_then(|s| s.get_item("nyx.music.now").ok().flatten()).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let at = m.tracks.iter().position(|t| saved["id"].as_i64() == Some(t.id));
    if m.prefs.borrow().radio {
        retune(&m);
    } else if let Some(i) = at.filter(|i| allowed(&m).contains(i)) {
        m.announced.set(Some(i));
        m.queue.borrow_mut().start_at(i);
        play(&m, i, saved["t"].as_f64().unwrap_or(0.0));
    } else if let Some(i) = pick_next(&m) {
        play(&m, i, 0.0);
    }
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
        // A track that won't load: on to the next.
        let m2 = m.clone();
        let d2 = d.clone();
        on(d, "error", move |_| {
            if JsValue::from(d2.clone()) == JsValue::from(deck(&m2).clone()) {
                let m3 = m2.clone();
                after_keep(1500, move || skip(&m3));
            }
        });
        // Ended without reaching the crossfade point (unknown length).
        let m2 = m.clone();
        let d2 = d.clone();
        on(d, "ended", move |_| {
            if JsValue::from(d2.clone()) == JsValue::from(deck(&m2).clone()) && !m2.xfading.get() {
                if let Some(i) = m2.current.get() {
                    event(&m2, i, "complete");
                }
                crossfade_next(&m2);
            }
        });
    }
    // The button opens the panel; the panel holds the controls.
    let m2 = m.clone();
    on(&m.btn, "click", move |e| {
        e.stop_propagation();
        let open = !has_class(&m2.panel, "open");
        class(&m2.panel, "open", open);
        if open {
            render_panel(&m2);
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
    let m2 = m.clone();
    every(60_000, move || heartbeat(&m2));
    let m2 = m.clone();
    every(5_000, move || remember(&m2));
    let m2 = m.clone();
    on(&win(), "pagehide", move |_| remember(&m2));
    after(4_000, {
        let m2 = m.clone();
        move || heartbeat(&m2)
    });
}

/// "Now playing" card for the current track (once per track, never while
/// muted), with Skip and Mute.
fn announce(m: &Rc<M>) {
    let Some(i) = m.current.get() else { return };
    if m.prefs.borrow().muted || m.announced.get() == Some(i) {
        return;
    }
    m.announced.set(Some(i));
    let t = &m.meta[i];
    let title = s(t, "title").to_string();
    let artist = s(t, "artist").to_string();
    let art = match t["art_url"].as_str() {
        Some(u) => format!(r#"<img src="{}" alt="">"#, esc(u)),
        None => crate::notify::track_art(&title),
    };
    let (skip_m, mute_m) = (m.clone(), m.clone());
    crate::notify::pop(crate::notify::Pop {
        art,
        kicker: if m.prefs.borrow().radio { "Radio · now playing".into() } else { "Now playing".into() },
        title: if title.is_empty() { "Background music".into() } else { title },
        body: if artist.is_empty() { format!("Nyxframe background music · {}", station_label(m)) } else { format!("{artist} · {}", station_label(m)) },
        actions: vec![("Skip".into(), Rc::new(move || skip(&skip_m)) as Rc<dyn Fn()>), ("Mute".into(), Rc::new(move || set_muted(&mute_m, true)))],
        key: Some("music".into()),
        ms: 6000,
        ..Default::default()
    });
}

fn station_label(m: &M) -> String {
    let st = station(m);
    m.stations.iter().find(|s| s["slug"].as_str() == Some(st.as_str())).and_then(|s| s["name"].as_str().map(str::to_string)).unwrap_or_else(|| "Everything".into())
}
