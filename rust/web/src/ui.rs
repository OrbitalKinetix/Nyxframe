//! The website's video player. Three ways to play: the Rust engine through
//! Media Source (`stream.rs`), Safari's native HLS, or the stored file.
//! Controls, settings menu (quality, speed, chapters, captions, playback
//! toggles), chapters on the bar, A-B repeat, frame steps, snapshots,
//! scrub thumbnails, ambient glow, mini player, stats, keyboard shortcuts,
//! media session, playback telemetry, recovery, and the Nocturne add-ons
//! (`addons.rs`).

use crate::addons;
use crate::dom::*;
use crate::engine::Engine;
use crate::stream::Stream;
use crate::util::s;
use nyxframe_player::chapters::{self, Chapter};
use nyxframe_player::policy;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, HtmlVideoElement, KeyboardEvent, MouseEvent, PointerEvent};

fn icon(n: &str) -> String {
    let d = match n {
        "play" => "M8 5v14l11-7z",
        "pause" => "M7 5h4v14H7zM13 5h4v14h-4z",
        "back" => "M11 7 6 12l5 5M18 7l-5 5 5 5",
        "fwd" => "M13 7l5 5-5 5M6 7l5 5-5 5",
        "vol" => "M5 9v6h4l5 4V5L9 9zM16 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11",
        "mute" => "M5 9v6h4l5 4V5L9 9zM17 9l5 6M22 9l-5 6",
        "cc" => "M4 6h16v12H4zM10 10.5a2 2 0 1 0 0 3M16 10.5a2 2 0 1 0 0 3",
        "gear" => "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM19 12l2-1-1-3-2 .2-1.3-1.3L17 5l-3-1-1 2h-2L10 4 7 5l.3 2L6 8.3 4 8l-1 3 2 1v1.5L3 15l1 3 2-.2L7.3 19 7 21l3 1 1-2h2l1 2 3-1-.3-2 1.3-1.3 2 .3 1-3-2-1z",
        "pip" => "M4 5h16v14H4zM12 12h6v5h-6z",
        "theater" => "M3 7h18v10H3z",
        "full" => "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
        "exit" => "M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5",
        "replay" => "M4 12a8 8 0 1 0 2.3-5.6M4 4v5h5",
        _ => "",
    };
    format!(r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{d}"/></svg>"#)
}

thread_local! {
    /// The viewer's own keys (Settings > Player): (their key, the built-in key it stands for).
    static KEYMAP: std::cell::RefCell<Vec<(String, String)>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Low-power mode (Settings > Player): 720p at most, no glow, no scrub pictures.
    static LOW_POWER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The built-in key for an action, as the account stores it (`player_keys`).
fn builtin_key(action: &str) -> Option<&'static str> {
    Some(match action {
        "play" => "k",
        "back" => "j",
        "forward" => "l",
        "frame_back" => ",",
        "frame_forward" => ".",
        "loop" => "r",
        "mute" => "m",
        "fullscreen" => "f",
        "captions" => "c",
        "faster" => ">",
        "slower" => "<",
        _ => return None,
    })
}

fn remap(key: String) -> String {
    KEYMAP.with(|m| m.borrow().iter().find(|(k, _)| *k == key).map(|(_, d)| d.clone())).unwrap_or(key)
}

pub(crate) fn low_power() -> bool {
    LOW_POWER.with(|l| l.get())
}

fn pref_get(k: &str) -> Option<Value> {
    store_get(&format!("nyx.player.{k}")).and_then(|v| serde_json::from_str(&v).ok())
}
fn pref_bool(k: &str, d: bool) -> bool {
    pref_get(k).and_then(|v| v.as_bool()).unwrap_or(d)
}
fn pref_f64(k: &str, d: f64) -> f64 {
    pref_get(k).and_then(|v| v.as_f64()).unwrap_or(d)
}
fn pref_str(k: &str, d: &str) -> String {
    pref_get(k).and_then(|v| v.as_str().map(str::to_string)).unwrap_or_else(|| d.to_string())
}
fn pref_set(k: &str, v: Value) {
    store_set(&format!("nyx.player.{k}"), &v.to_string());
}

fn fmt(t: f64) -> String {
    policy::format_time(t)
}

#[derive(Default)]
struct Stats {
    t0: f64,
    first_frame: Option<f64>,
    stalls: u32,
    stall_ms: f64,
    stall_at: f64,
    fallbacks: u32,
    recoveries: u32,
    error_code: Option<u16>,
    sent: bool,
}

#[derive(Clone, Copy)]
struct SkipRun {
    dir: f64,
    n: u32,
    at: f64,
    total: f64,
}

#[derive(Clone, Copy)]
struct KeyHold {
    rate: f64,
    timer: i32,
}

pub struct P {
    root: Element,
    pub v: HtmlVideoElement,
    o: Value,
    last_save: Cell<f64>,
    quality_names: RefCell<Vec<String>>,
    active: Cell<Option<usize>>,
    stream: RefCell<Option<Rc<Stream>>>,
    native: Cell<bool>,
    direct: Cell<bool>,
    stats: RefCell<Stats>,
    recover_tries: Cell<u32>,
    chapters: RefCell<Vec<Chapter>>,
    pending_chapters: RefCell<Vec<Chapter>>,
    chapter_index: Cell<Option<usize>>,
    ab_a: Cell<Option<f64>>,
    ab_b: Cell<Option<f64>>,
    thumbs: RefCell<Option<Engine>>,
    stats_on: Cell<bool>,
    stats_timer: Cell<i32>,
    ambient_timer: Cell<i32>,
    idle_timer: Cell<i32>,
    toast_timer: Cell<i32>,
    stuck_timer: Cell<i32>,
    healthy_timer: Cell<i32>,
    recover_timer: Cell<i32>,
    holding: Cell<Option<f64>>,
    swallow_click: Cell<f64>,
    touched: Cell<bool>,
    scrub_to: Cell<Option<f64>>,
    skip_run: Cell<Option<SkipRun>>,
    played_seconds: Cell<f64>,
    fps: Cell<f64>,
    last_time: Cell<f64>,
    want_play: Cell<bool>,
    mini_dismissed: Cell<bool>,
    key_hold: Cell<Option<KeyHold>>,
    key_hold_held: Cell<bool>,
    addons: RefCell<Option<Rc<addons::State>>>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<P>>> = const { RefCell::new(None) };
}

/// Soft navigation: stop the old page's player (its stream loop, its sound).
pub(crate) fn teardown() {
    if let Some(p) = CURRENT.with(|c| c.borrow_mut().take()) {
        if let Some(st) = p.stream.borrow_mut().take() {
            st.stop();
        }
        let _ = p.v.pause();
        p.v.set_muted(true);
    }
}

pub fn current() -> Option<Rc<P>> {
    CURRENT.with(|c| c.borrow().clone())
}

/// Seek the page's player (timestamp links); false without a player.
pub fn seek_current(t: f64, play: bool) -> bool {
    match current() {
        Some(p) => {
            p.seek_to(t, play);
            true
        }
        None => false,
    }
}

fn sel(p: &P, s: &str) -> Option<Element> {
    qin(&p.root, s)
}

/// Builds the player in `#nyx-player` from its `data-config`.
pub fn start() {
    let Some(root) = q("#nyx-player") else { return };
    let o: Value = root.get_attribute("data-config").and_then(|c| serde_json::from_str(&c).ok()).unwrap_or_default();
    class(&root, "nyxp", true);
    KEYMAP.with(|m| *m.borrow_mut() = o["keys"].as_object().into_iter().flatten().filter_map(|(a, k)| Some((k.as_str()?.to_string(), builtin_key(a)?.to_string()))).collect());
    LOW_POWER.with(|l| l.set(o["lowPower"].as_bool() == Some(true)));
    let poster = s(&o, "poster");
    root.set_inner_html(&format!(
        r#"
      <video playsinline preload="metadata"{}></video>
      <div class="nyxp-shade"></div>
      <div class="nyxp-mark" aria-hidden="true"><svg viewBox="0 0 64 64"><path d="M19 45V19l26 26V19"/></svg><span>Nyxframe</span></div>
      <div class="nyxp-spin" hidden></div>
      <button class="nyxp-big" aria-label="Play">{}</button>
      <div class="nyxp-flash" aria-hidden="true"></div>
      <div class="nyxp-toast" hidden></div>
      <div class="nyxp-error" hidden><p></p><button class="nyxp-retry">{} Try again</button></div>
      <div class="nyxp-next" hidden></div>
      <div class="nyxp-ui">
        <div class="nyxp-bar" role="slider" aria-label="Seek" tabindex="0">
          <div class="nyxp-track"><div class="nyxp-buf"></div><div class="nyxp-played"></div><div class="nyxp-ab" hidden></div></div>
          <div class="nyxp-marks"></div>
          <div class="nyxp-knob"></div>
          <div class="nyxp-hover" hidden><div class="nyxp-thumb"></div><em></em><span></span></div>
        </div>
        <div class="nyxp-row">
          <button data-a="play" aria-label="Play">{}</button>
          <button data-a="back" aria-label="Back 10 seconds">{}</button>
          <button data-a="fwd" aria-label="Forward 10 seconds">{}</button>
          <div class="nyxp-vol"><button data-a="mute" aria-label="Mute">{}</button><input type="range" min="0" max="1" step="0.05" aria-label="Volume"></div>
          <span class="nyxp-time">0:00 / 0:00</span>
          <button class="nyxp-chname" data-a="chapters" hidden></button>
          <span class="nyxp-grow"></span>
          <button data-a="cc" aria-label="Captions" hidden>{}</button>
          <div class="nyxp-menuwrap"><button data-a="settings" aria-label="Settings">{}<b class="nyxp-badge"></b></button><div class="nyxp-menu" hidden></div></div>
          <button data-a="pip" aria-label="Picture in picture">{}</button>
          <button data-a="theater" aria-label="Theater mode">{}</button>
          <button data-a="full" aria-label="Full screen">{}</button>
        </div>
      </div>"#,
        if poster.is_empty() { String::new() } else { format!(r#" poster="{}""#, esc(poster)) },
        icon("play"),
        icon("replay"),
        icon("play"),
        icon("back"),
        icon("fwd"),
        icon("vol"),
        icon("cc"),
        icon("gear"),
        icon("pip"),
        icon("theater"),
        icon("full"),
    ));
    let Some(v) = qin(&root, "video").and_then(|v| v.dyn_into::<HtmlVideoElement>().ok()) else { return };
    let p = Rc::new(P {
        root: root.clone(),
        v: v.clone(),
        o: o.clone(),
        last_save: Cell::new(0.0),
        quality_names: RefCell::new(Vec::new()),
        active: Cell::new(None),
        stream: RefCell::new(None),
        native: Cell::new(false),
        direct: Cell::new(false),
        stats: RefCell::new(Stats { t0: now_ms(), ..Default::default() }),
        recover_tries: Cell::new(0),
        chapters: RefCell::new(Vec::new()),
        pending_chapters: RefCell::new(Vec::new()),
        chapter_index: Cell::new(None),
        ab_a: Cell::new(None),
        ab_b: Cell::new(None),
        thumbs: RefCell::new(None),
        stats_on: Cell::new(false),
        stats_timer: Cell::new(0),
        ambient_timer: Cell::new(0),
        idle_timer: Cell::new(0),
        toast_timer: Cell::new(0),
        stuck_timer: Cell::new(0),
        healthy_timer: Cell::new(0),
        recover_timer: Cell::new(0),
        holding: Cell::new(None),
        swallow_click: Cell::new(0.0),
        touched: Cell::new(false),
        scrub_to: Cell::new(None),
        skip_run: Cell::new(None),
        played_seconds: Cell::new(0.0),
        fps: Cell::new(0.0),
        last_time: Cell::new(0.0),
        want_play: Cell::new(false),
        mini_dismissed: Cell::new(false),
        key_hold: Cell::new(None),
        key_hold_held: Cell::new(false),
        addons: RefCell::new(None),
    });
    v.set_volume(pref_f64("volume", 1.0));
    v.set_muted(pref_bool("muted", false));
    v.set_playback_rate(pref_f64("speed", 1.0));
    let pip_ok = js_sys::Reflect::get(&doc(), &"pictureInPictureEnabled".into()).is_ok_and(|x| x.is_truthy());
    if !pip_ok {
        if let Some(b) = sel(&p, "[data-a=pip]") {
            set_hidden(&b, true);
        }
    }
    v.set_loop(pref_bool("loop", false));
    if o["embed"].as_bool() == Some(true) {
        class(&root, "embedded", true);
        if let Some(b) = sel(&p, "[data-a=theater]") {
            set_hidden(&b, true);
        }
    }
    CURRENT.with(|c| *c.borrow_mut() = Some(p.clone()));
    bind(&p);
    *p.addons.borrow_mut() = Some(addons::attach(root.dyn_ref::<web_sys::HtmlElement>().unwrap(), &v, &o));
    crate::watchx::attach(&root, &v, &o);
    crate::playerx::attach(&root, &v, &o);
    // Cast asks for the stored file (a Media Source stream can't be cast).
    {
        let p2 = p.clone();
        on(&root, "nyxp:direct", move |_| {
            if p2.direct.get() {
                return;
            }
            if p2.direct_url().is_some() {
                let _ = p2.play_direct();
            } else if !p2.v.can_play_type("application/vnd.apple.mpegurl").is_empty() {
                // No plain file: the browser's own HLS (Safari, Chrome on Android), which casts.
                p2.play_native_hls();
            }
        });
    }
    spawn(load(p.clone()));
    setup_ambient(&p);
    setup_mini(&p);
    setup_media_session(&p);
    p.render_menu();
}

impl P {
    fn id(&self) -> i64 {
        self.o["id"].as_i64().unwrap_or(0)
    }

    fn qs(&self) -> String {
        s(&self.o, "qs").to_string()
    }

    fn master_url(&self) -> String {
        // v=3: the ladder changed (browsers held the old master for a year).
        // v=4 (2026-12-06): its playlist URLs carry pv=2, past the short
        // playlists browsers kept for a year (server video::ready_playlist).
        let qs = self.qs();
        // v=5 (2026-12-22): the original is named Nyx Origin; skips masters cached with its old name.
        format!("/api/media/{}/hls/master.m3u8{qs}{}v=5", self.id(), if qs.is_empty() { "?" } else { "&" })
    }

    fn native_url(&self, quality: &str) -> String {
        let names = self.quality_names.borrow();
        match names.iter().position(|n| n.eq_ignore_ascii_case(quality)) {
            None => self.master_url(),
            Some(i) => {
                // The first name is the full-quality stream copy.
                let key = if i == 0 { "original".to_string() } else { names[i].to_lowercase() };
                let qs = self.qs();
                format!("/api/media/{}/hls/{key}/playlist.m3u8{qs}{}pv=2", self.id(), if qs.is_empty() { "?" } else { "&" })
            }
        }
    }

    fn direct_url(&self) -> Option<String> {
        self.o["direct"].as_str().filter(|d| !d.is_empty()).map(str::to_string)
    }

    fn play_direct(self: &Rc<Self>) -> Result<(), String> {
        let src = self.direct_url().ok_or("No playable source.")?;
        if let Some(st) = self.stream.borrow_mut().take() {
            st.stop();
        }
        let t = self.v.current_time();
        self.v.set_src(&src);
        if t > 0.0 {
            let v = self.v.clone();
            once(&self.v, "loadedmetadata", move |_| v.set_current_time(t));
        }
        self.direct.set(true);
        self.render_menu();
        Ok(())
    }

    /// The stream handed to the browser's own HLS player (it can go to
    /// AirPlay / a cast device, a Media Source stream can't).
    fn play_native_hls(self: &Rc<Self>) {
        if let Some(st) = self.stream.borrow_mut().take() {
            st.stop();
        }
        let t = self.v.current_time();
        self.v.set_src(&self.master_url());
        if t > 0.0 {
            let v = self.v.clone();
            once(&self.v, "loadedmetadata", move |_| v.set_current_time(t));
        }
        self.direct.set(true);
        self.render_menu();
    }

    fn report(&self, outcome: &str, error: Option<&str>) {
        let mut st = self.stats.borrow_mut();
        if st.sent || self.id() == 0 {
            return;
        }
        st.sent = true;
        if st.stall_at > 0.0 {
            st.stall_ms += now_ms() - st.stall_at;
            st.stall_at = 0.0;
        }
        let name = if self.direct.get() {
            "direct".to_string()
        } else {
            self.active.get().and_then(|i| self.quality_names.borrow().get(i).cloned()).unwrap_or_else(|| if self.native.get() { "native".into() } else { "auto".into() })
        };
        let body = json!({
            // URL keys, as before Nyx Origin had its own name.
            "outcome": outcome, "quality": if name == nyxframe_player::m3u8::ORIGIN_NAME { "original".to_string() } else { name.to_lowercase() }, "error": error.map(|e| e.chars().take(200).collect::<String>()),
            "time_to_first_frame_ms": st.first_frame, "stall_count": st.stalls, "stall_total_ms": st.stall_ms.round(),
            "quality_downgrade_count": st.fallbacks, "recoveries": st.recoveries, "media_error_code": st.error_code, "using_hls_js": false, "client": "web",
        })
        .to_string();
        let url = format!("/api/media/{}/diagnostics/playback", self.id());
        let parts = js_sys::Array::of1(&JsValue::from_str(&body));
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type("application/json");
        let sent = web_sys::Blob::new_with_str_sequence_and_options(&parts, &bag).ok().is_some_and(|b| win().navigator().send_beacon_with_opt_blob(&url, Some(&b)).unwrap_or(false));
        if !sent {
            keepalive_post(&url, &body);
        }
    }

    /// The file (or Safari's own HLS) dropped out: reload the same source
    /// at the same spot after 1, 2, then 4 s; false once the tries are used.
    fn recover(self: &Rc<Self>) -> bool {
        if self.stream.borrow().is_some() || self.recover_tries.get() >= 3 {
            return false;
        }
        let src = Some(self.v.current_src()).filter(|s| !s.is_empty()).unwrap_or_else(|| self.v.src());
        if src.is_empty() {
            return false;
        }
        self.recover_tries.set(self.recover_tries.get() + 1);
        self.stats.borrow_mut().recoveries += 1;
        let at = Some(self.v.current_time()).filter(|t| *t > 0.0).or(Some(self.last_time.get()).filter(|t| *t > 0.0)).unwrap_or(self.o["resume"].as_f64().unwrap_or(0.0));
        let play = !self.v.paused() || self.want_play.get();
        if let Some(sp) = sel(self, ".nyxp-spin") {
            set_hidden(&sp, false);
        }
        cancel(self.recover_timer.get());
        let v = self.v.clone();
        self.recover_timer.set(after(1000 * 2i32.pow(self.recover_tries.get() - 1), move || {
            let v2 = v.clone();
            once(&v, "loadedmetadata", move |_| {
                if at > 0.0 {
                    v2.set_current_time(at);
                }
                if play {
                    let _ = v2.play();
                }
            });
            v.set_src(&src);
            v.load();
        }));
        true
    }

    fn fallback(self: &Rc<Self>, err: &str) {
        self.stats.borrow_mut().fallbacks += 1;
        // The stored file is locked too: nothing else to try.
        if err == nyxframe_player::REENCODING_MSG {
            self.show_error(err);
            return;
        }
        if !self.direct.get() && self.direct_url().is_some() && self.o["directPlay"].as_bool() == Some(true) && self.play_direct().is_ok() {
            let _ = self.v.play();
            return;
        }
        self.show_error(if err.is_empty() { "This video couldn't load." } else { err });
    }

    fn show_error(&self, msg: &str) {
        self.report("error", Some(msg));
        if let Some(p) = sel(self, ".nyxp-error p") {
            text(&p, msg);
        }
        if let Some(e) = sel(self, ".nyxp-error") {
            set_hidden(&e, false);
        }
        if let Some(sp) = sel(self, ".nyxp-spin") {
            set_hidden(&sp, true);
        }
    }

    /// Jump to `t` seconds (timestamps in the description call this).
    pub fn seek_to(self: &Rc<Self>, t: f64, play: bool) {
        if !t.is_finite() {
            return;
        }
        let v = self.v.clone();
        let go = move || {
            let d = v.duration();
            let end = if d.is_finite() && d > 0.0 { d } else { t + 1.0 };
            v.set_current_time(t.min(end - 0.1).max(0.0));
            if play {
                let _ = v.play();
            }
        };
        if self.v.ready_state() >= 1 {
            go();
        } else {
            once(&self.v, "loadedmetadata", move |_| go());
        }
        self.poke();
    }

    fn set_chapters(self: &Rc<Self>, list: Vec<Chapter>) {
        if list.len() < 2 {
            return;
        }
        *self.pending_chapters.borrow_mut() = list;
        self.fit_chapters();
    }

    fn fit_chapters(self: &Rc<Self>) {
        let d = self.v.duration();
        if self.pending_chapters.borrow().is_empty() || !d.is_finite() || d <= 0.0 {
            return;
        }
        let list = chapters::fit(std::mem::take(&mut *self.pending_chapters.borrow_mut()), d);
        if list.is_empty() {
            return;
        }
        if let Some(marks) = sel(self, ".nyxp-marks") {
            marks.set_inner_html("");
            for c in list.iter().skip(1) {
                let m = make("i", "");
                style(&m, "left", &format!("{}%", c.start / d * 100.0));
                let _ = marks.append_child(&m);
            }
        }
        *self.chapters.borrow_mut() = list;
        class(&self.root, "has-chapters", true);
        if let Some(c) = sel(self, ".nyxp-chname") {
            set_hidden(&c, false);
        }
        self.chapter_index.set(None);
        self.paint_chapter();
        self.render_menu();
    }

    fn paint_chapter(&self) {
        let chs = self.chapters.borrow();
        if chs.is_empty() {
            return;
        }
        let i = chapters::at(&chs, self.v.current_time());
        if i == self.chapter_index.get() && self.chapter_index.get().is_some() {
            return;
        }
        self.chapter_index.set(i);
        if let Some(c) = sel(self, ".nyxp-chname") {
            text(&c, &i.map(|i| format!("· {}", chs[i].title)).unwrap_or_default());
        }
        // The chapter list on the watch page follows along.
        for (k, b) in qall(".chapters [data-seek]").iter().enumerate() {
            class(b, "on", Some(k) == i);
        }
    }

    fn chapter_jump(&self, dir: i32) -> bool {
        let chs = self.chapters.borrow();
        if chs.is_empty() {
            return false;
        }
        let now = self.v.current_time();
        let t = if dir > 0 { chapters::next_start(&chs, now) } else { chapters::previous_start(&chs, now) };
        let Some(t) = t else { return false };
        self.v.set_current_time(t);
        let i = chapters::at(&chs, t);
        drop(chs);
        self.flash(&i.and_then(|i| self.chapters.borrow().get(i).map(|c| c.title.clone())).unwrap_or_else(|| fmt(t)));
        true
    }

    fn ab_step(self: &Rc<Self>) {
        let t = self.v.current_time();
        match (self.ab_a.get(), self.ab_b.get()) {
            (None, _) => {
                self.ab_a.set(Some(t));
                self.ab_b.set(None);
                self.flash(&format!("Repeat from {}…", fmt(t)));
            }
            (Some(a), None) if t > a + 0.5 => {
                self.ab_b.set(Some(t));
                self.flash(&format!("Repeating {}–{}", fmt(a), fmt(t)));
            }
            _ => {
                self.ab_a.set(None);
                self.ab_b.set(None);
                self.flash("Repeat off");
            }
        }
        self.paint_ab();
        self.render_menu();
    }

    fn paint_ab(&self) {
        let Some(el) = sel(self, ".nyxp-ab") else { return };
        let d = self.v.duration();
        let Some(a) = self.ab_a.get().filter(|_| d.is_finite() && d > 0.0) else {
            // The add-ons draw clip ranges into the same strip.
            if !addons::has_clip(self.addons.borrow().as_ref()) {
                set_hidden(&el, true);
            }
            return;
        };
        let b = self.ab_b.get().unwrap_or(self.v.current_time());
        set_hidden(&el, false);
        style(&el, "left", &format!("{}%", a / d * 100.0));
        style(&el, "width", &format!("{}%", (b - a).max(0.0) / d * 100.0));
        class(&el, "open", self.ab_b.get().is_none());
    }

    fn frame_step(&self, dir: f64) {
        let v = &self.v;
        if !v.paused() {
            let _ = v.pause();
        }
        let frames = js_sys::Reflect::get(v, &"getVideoPlaybackQuality".into()).ok().filter(|f| f.is_function()).and_then(|_| call(v, "getVideoPlaybackQuality", &[])).and_then(|q| js_sys::Reflect::get(&q, &"totalVideoFrames".into()).ok()).and_then(|f| f.as_f64());
        let fps = frames.map(|f| policy::estimate_fps(f, self.played_seconds.get())).unwrap_or(0.0);
        if fps > 0.0 {
            self.fps.set(fps);
        }
        let step = policy::frame_seconds(if fps > 0.0 { fps } else { self.fps.get() });
        let d = v.duration();
        v.set_current_time((v.current_time() + dir * step).min(if d.is_finite() { d - 0.01 } else { 1e9 }).max(0.0));
        self.flash(if dir > 0.0 { "Next frame" } else { "Previous frame" });
    }

    fn snapshot(self: &Rc<Self>) {
        let v = &self.v;
        if v.video_width() == 0 {
            return;
        }
        let Ok(c) = make("canvas", "").dyn_into::<web_sys::HtmlCanvasElement>() else { return };
        c.set_width(v.video_width());
        c.set_height(v.video_height());
        let ctx: Option<web_sys::CanvasRenderingContext2d> = c.get_context("2d").ok().flatten().and_then(|x| x.dyn_into().ok());
        let Some(ctx) = ctx else { return };
        if ctx.draw_image_with_html_video_element(v, 0.0, 0.0).is_err() {
            self.flash("Can't save this frame");
            return;
        }
        let title: String = s(&self.o, "title").chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ').collect();
        let base: String = title.split_whitespace().collect::<Vec<_>>().join("-").chars().take(60).collect();
        let base = if base.is_empty() { "nyxframe".to_string() } else { base };
        let name = format!("{base}-{}.png", fmt(v.current_time()).replace(':', "-"));
        let me = self.clone();
        let cb = Closure::once_into_js(move |b: JsValue| {
            let Ok(b) = b.dyn_into::<web_sys::Blob>() else { return };
            let url = web_sys::Url::create_object_url_with_blob(&b).unwrap_or_default();
            let a = make("a", "");
            let _ = a.set_attribute("href", &url);
            let _ = a.set_attribute("download", &name);
            if let Some(body) = doc().body() {
                let _ = body.append_child(&a);
            }
            crate::util::click(&a);
            a.remove();
            after(4000, move || {
                let _ = web_sys::Url::revoke_object_url(&url);
            });
            me.flash("Frame saved");
        });
        if c.to_blob_with_type(cb.unchecked_ref(), "image/png").is_err() {
            self.flash("Can't save this frame");
        }
    }

    fn set_caption_size(&self, size: &str) {
        pref_set("ccsize", json!(size));
        let _ = self.root.set_attribute("data-cc", size);
        self.render_menu();
    }

    fn resume(self: &Rc<Self>, saved: f64) {
        let d = self.v.duration();
        let at = crate::playerx::after_break(self.id(), policy::resume_position(saved, if d.is_finite() { d } else { 0.0 }));
        if at > 0.0 {
            if (self.v.current_time() - at).abs() > 1.0 {
                self.v.set_current_time(at);
            }
            let v = self.v.clone();
            self.toast(&format!("Resumed at {}", fmt(at)), Some("Start over"), Some(Rc::new(move || v.set_current_time(0.0))));
        }
    }

    // ---- quality ----------------------------------------------------------------------------------
    fn apply_quality_pref(&self) {
        let mut q_ = pref_str("quality", "auto");
        if q_ == "auto" && crate::watchx::data_saver() {
            if let Some(cap) = crate::watchx::saver_quality(&self.quality_names.borrow()) {
                q_ = cap;
            }
        }
        if q_ == "auto" && low_power() {
            if let Some(cap) = crate::watchx::cap_quality(&self.quality_names.borrow(), 720) {
                q_ = cap;
            }
        }
        if q_ == "auto" {
            return;
        }
        let st = self.stream.borrow();
        let Some(st) = st.as_ref() else { return };
        let i = st.engine.borrow().as_ref().and_then(|e| e.quality_index(&q_));
        if let (Some(i), Some(e)) = (i, st.engine.borrow_mut().as_mut()) {
            e.set_quality(Some(i));
        }
    }

    fn set_quality(self: &Rc<Self>, name: &str) {
        pref_set("quality", json!(name));
        crate::watchx::changed("quality", json!(name));
        self.switch_quality(name);
    }

    /// A creator's remembered quality: played, not saved as the default.
    pub(crate) fn use_quality(self: &Rc<Self>, name: &str) {
        if self.quality_names.borrow().iter().any(|n| n.eq_ignore_ascii_case(name)) {
            self.switch_quality(name);
        }
    }

    /// Data saver turned on or off.
    pub(crate) fn apply_saver(self: &Rc<Self>, on_: bool) {
        let names = self.quality_names.borrow().clone();
        match (on_, crate::watchx::saver_quality(&names)) {
            (true, Some(q)) => self.switch_quality(&q),
            _ => self.switch_quality(&pref_str("quality", "auto")),
        }
    }

    /// Audio only: the picture hidden; Safari plays the sound-only stream,
    /// the Media Source player drops to the smallest rung.
    pub(crate) fn audio_only(self: &Rc<Self>, on_: bool, url: &str) {
        if self.native.get() && !url.is_empty() {
            let (t, playing) = (self.v.current_time(), !self.v.paused());
            self.v.set_src(&if on_ { url.to_string() } else { self.native_url(&pref_str("quality", "auto")) });
            let v = self.v.clone();
            once(&self.v, "loadedmetadata", move |_| {
                v.set_current_time(t);
                if playing {
                    let _ = v.play();
                }
            });
            return;
        }
        let names = self.quality_names.borrow().clone();
        let smallest = names.iter().filter(|n| n.chars().next().is_some_and(|c| c.is_ascii_digit())).min_by_key(|n| n.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<i64>().unwrap_or(i64::MAX)).cloned();
        match (on_, smallest) {
            (true, Some(q)) => self.switch_quality(&q),
            _ => self.switch_quality(&pref_str("quality", "auto")),
        }
    }

    pub(crate) fn use_captions(&self, on_: bool) {
        if self.caption_track().is_some() && self.captions_on() != on_ {
            self.set_captions_inner(on_);
        }
    }

    pub(crate) fn toast_pub(&self, msg: &str, action: Option<&str>, f: Option<Rc<dyn Fn()>>) {
        self.toast(msg, action, f);
    }

    pub(crate) fn swallow_click_now(&self) {
        self.swallow_click.set(now_ms());
    }

    fn switch_quality(self: &Rc<Self>, name: &str) {
        if self.native.get() {
            let (t, playing) = (self.v.current_time(), !self.v.paused());
            self.v.set_src(&self.native_url(name));
            let v = self.v.clone();
            once(&self.v, "loadedmetadata", move |_| {
                v.set_current_time(t);
                if playing {
                    let _ = v.play();
                }
            });
        } else if self.direct.get() || self.stream.borrow().is_none() {
            let _ = win().location().reload();
            return;
        } else {
            let st = self.stream.borrow().clone();
            if let Some(st) = st {
                let idx = if name == "auto" { None } else { st.engine.borrow().as_ref().and_then(|e| e.quality_index(name)) };
                spawn(async move { st.set_quality(idx).await });
            }
        }
        self.render_menu();
        self.update_badge();
    }

    fn update_badge(&self) {
        let Some(b) = sel(self, ".nyxp-badge") else { return };
        let names = self.quality_names.borrow();
        let name = if self.direct.get() { names.first().cloned().unwrap_or_default() } else { self.active.get().and_then(|i| names.get(i).cloned()).unwrap_or_default() };
        let lines: i64 = name.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().unwrap_or(0);
        text(&b, if lines >= 2160 { "4K" } else if lines >= 1080 { "HD" } else { "" });
    }

    pub fn render_menu(&self) {
        let Some(menu) = sel(self, ".nyxp-menu") else { return };
        let q_ = pref_str("quality", "auto");
        let names = self.quality_names.borrow().clone();
        let active_name = self.active.get().and_then(|i| names.get(i).cloned());
        let chs = self.chapters.borrow();
        let chapter_list = if chs.is_empty() {
            String::new()
        } else {
            format!(
                r#"<div class="nyxp-mhead">Chapters</div><div class="nyxp-chlist">{}</div>"#,
                chs.iter().enumerate().map(|(i, c)| format!(r#"<button data-ch="{i}" class="{}"><span>{}</span>{}</button>"#, if Some(i) == self.chapter_index.get() { "on" } else { "" }, fmt(c.start), c.title.replace('&', "&amp;").replace('<', "&lt;"))).collect::<String>()
            )
        };
        let ab = match (self.ab_a.get(), self.ab_b.get()) {
            (None, _) => "Repeat a section".to_string(),
            (Some(a), None) => format!("Repeat from {} (set the end)", fmt(a)),
            (Some(a), Some(b)) => format!("Repeating {}–{}", fmt(a), fmt(b)),
        };
        let has_cc = sel(self, "[data-a=cc]").is_some_and(|c| !is_hidden(&c));
        let cc = self.root.get_attribute("data-cc").unwrap_or_else(|| "m".into());
        let mut qualities = vec![("auto".to_string(), format!("Auto{}", if q_ == "auto" { active_name.map(|n| format!(" ({n})")).unwrap_or_default() } else { String::new() }))];
        qualities.extend(names.iter().map(|n| (n.clone(), n.clone())));
        let rate = self.v.playback_rate();
        let tog = |k: &str, on_: bool, label: &str| format!(r#"<button data-t="{k}" class="nyxp-tog {}"><span>{label}</span><i></i></button>"#, if on_ { "on" } else { "" });
        let mut addons_html = self.addons.borrow().as_ref().map(|a| addons::menu_html(a)).unwrap_or_default();
        if let Some(w) = crate::watchx::current() {
            addons_html.push_str(&crate::watchx::menu_html(&w));
        }
        menu.set_inner_html(&format!(
            r#"<div class="nyxp-mhead">Quality</div>{}<div class="nyxp-mhead">Speed</div><div class="nyxp-speeds">{}</div>{chapter_list}{}<div class="nyxp-mhead">Playback</div><button data-t="ab" class="{}"><span>{ab}</span></button><button data-t="snap"><span>Save this frame</span></button>{}{}{}{}<button data-t="keys"><span>Keyboard shortcuts</span></button>{addons_html}"#,
            qualities.iter().map(|(k, l)| format!(r#"<button data-q="{}" class="{}">{}</button>"#, esc(k), if q_ == *k { "on" } else { "" }, esc(l))).collect::<String>(),
            policy::SPEEDS.iter().map(|sp| format!(r#"<button data-s="{sp}" class="{}">{sp}×</button>"#, if (rate - sp).abs() < 1e-9 { "on" } else { "" })).collect::<String>(),
            if has_cc {
                format!(
                    r#"<div class="nyxp-mhead">Caption size</div><div class="nyxp-speeds">{}</div>"#,
                    [("s", "Small"), ("m", "Normal"), ("l", "Large"), ("xl", "Huge")].iter().map(|(k, l)| format!(r#"<button data-cc="{k}" class="{}">{l}</button>"#, if cc == *k { "on" } else { "" })).collect::<String>()
                )
            } else {
                String::new()
            },
            if self.ab_a.get().is_some() { "on" } else { "" },
            tog("loop", self.v.loop_(), "Loop"),
            tog("autonext", pref_bool("autonext", true), "Autoplay next"),
            tog("ambient", pref_bool("ambient", true), "Ambient glow"),
            tog("stats", self.stats_on.get(), "Stats for nerds"),
        ));
    }

    fn toggle(self: &Rc<Self>, name: &str) {
        if crate::watchx::menu_action(name) {
            self.render_menu();
            return;
        }
        let a = self.addons.borrow().clone();
        if let Some(a) = a {
            if addons::menu_action(&a, name) {
                self.render_menu();
                return;
            }
        }
        match name {
            "loop" => {
                self.v.set_loop(!self.v.loop_());
                pref_set("loop", json!(self.v.loop_()));
                self.flash(if self.v.loop_() { "Loop on" } else { "Loop off" });
            }
            "autonext" => {
                let on_ = !pref_bool("autonext", true);
                pref_set("autonext", json!(on_));
                self.flash(if on_ { "Autoplay next on" } else { "Autoplay next off" });
            }
            "ambient" => {
                pref_set("ambient", json!(!pref_bool("ambient", true)));
                setup_ambient(self);
            }
            "stats" => set_stats(self, !self.stats_on.get()),
            "keys" => self.show_keys(),
            "ab" => {
                self.ab_step();
                return;
            }
            "snap" => {
                self.snapshot();
                return;
            }
            _ => {}
        }
        self.render_menu();
    }

    fn show_keys(&self) {
        if let Some(b) = sel(self, ".nyxp-keys") {
            b.remove();
            return;
        }
        let bx = make("div", "nyxp-keys");
        let keys = [
            ("Space / K", "Play or pause (hold for 2×)"),
            ("J / L", "Back / forward 10 s (press again for more)"),
            ("← / →", "Back / forward 5 s"),
            ("Shift + ← / →", "Previous / next chapter"),
            (", / .", "Previous / next frame (paused)"),
            ("↑ / ↓", "Volume"),
            ("M", "Mute"),
            ("F", "Full screen"),
            ("T", "Theater mode"),
            ("I", "Picture in picture"),
            ("C", "Captions"),
            ("R", "Repeat a section (press at the start, then the end)"),
            ("< / >", "Slower / faster"),
            ("[ / ]", "Slower / faster by 0.05×"),
            ("0–9", "Jump to 0–90%"),
            ("?", "This list"),
        ];
        bx.set_inner_html(&format!(
            r#"<h3>Keyboard shortcuts</h3>{}<button class="nyxp-keys-x">Close</button>"#,
            keys.iter().chain(crate::watchx::KEYS.iter()).map(|(k, d)| format!("<div><kbd>{k}</kbd><span>{d}</span></div>")).collect::<String>()
        ));
        let b2 = bx.clone();
        on(&bx, "click", move |e| {
            e.stop_propagation();
            if closest(&e, ".nyxp-keys-x").is_some() {
                b2.remove();
            }
        });
        let _ = self.root.append_child(&bx);
    }

    /// Skip `secs`; with `grow`, quick repeats skip further (10, 20, 30 s…).
    fn skip(&self, secs: f64, grow: bool) {
        let now = now_ms();
        let dir = secs.signum();
        let mut amount = secs.abs();
        if grow {
            let mut r = self.skip_run.get().filter(|r| r.dir == dir && now - r.at < 700.0).unwrap_or(SkipRun { dir, n: 0, at: now, total: 0.0 });
            if self.skip_run.get().is_some_and(|x| x.dir == dir && now - x.at < 700.0) {
                r.n += 1;
            }
            r.at = now;
            amount = policy::skip_amount(r.n);
            r.total += amount;
            self.skip_run.set(Some(r));
        } else {
            self.skip_run.set(None);
        }
        let d = self.v.duration();
        self.v.set_current_time((self.v.current_time() + dir * amount).max(0.0).min(if d.is_finite() { d - 0.1 } else { 1e9 }));
        let total = self.skip_run.get().map(|r| r.total).unwrap_or(amount);
        self.flash(&if dir > 0.0 { format!("+{total}s") } else { format!("−{total}s") });
    }

    fn speed(&self, dir: i32) {
        let next = policy::step_speed(self.v.playback_rate(), dir);
        self.v.set_playback_rate(next);
        pref_set("speed", json!(next));
        crate::watchx::changed("speed", json!(next));
        self.flash(&format!("{next}×"));
        self.render_menu();
    }

    fn caption_track(&self) -> Option<web_sys::TextTrack> {
        self.v.text_tracks().and_then(|l| l.get(0))
    }

    fn captions_on(&self) -> bool {
        self.caption_track().is_some_and(|t| t.mode() == web_sys::TextTrackMode::Showing)
    }

    fn set_captions(&self, on_: bool) {
        crate::watchx::changed("captions", json!(on_));
        self.set_captions_inner(on_);
    }

    fn set_captions_inner(&self, on_: bool) {
        let Some(t) = self.caption_track() else { return };
        t.set_mode(if on_ { web_sys::TextTrackMode::Showing } else { web_sys::TextTrackMode::Hidden });
        pref_set("captions", json!(on_));
        if let Some(b) = sel(self, "[data-a=cc]") {
            class(&b, "on", on_);
        }
        self.flash(if on_ { "Captions on" } else { "Captions off" });
    }

    fn toggle_full(&self) {
        let d = doc();
        if d.fullscreen_element().is_some() {
            d.exit_fullscreen();
        } else if js_sys::Reflect::get(&self.root, &"requestFullscreen".into()).is_ok_and(|f| f.is_function()) {
            let _ = call(&self.root, "requestFullscreen", &[]);
        } else {
            let _ = call(&self.v, "webkitEnterFullscreen", &[]);
        }
    }

    pub fn flash(&self, msg: &str) {
        let Some(f) = sel(self, ".nyxp-flash") else { return };
        text(&f, msg);
        class(&f, "show", false);
        let _ = f.dyn_ref::<web_sys::HtmlElement>().map(|h| h.offset_width());
        class(&f, "show", true);
    }

    fn toast(&self, msg: &str, action: Option<&str>, f: Option<Rc<dyn Fn()>>) {
        let Some(t) = sel(self, ".nyxp-toast") else { return };
        t.set_inner_html(&format!("<span>{}</span>{}", esc(msg), action.map(|a| format!("<button>{}</button>", esc(a))).unwrap_or_default()));
        set_hidden(&t, false);
        if let (Some(b), Some(f)) = (qin(&t, "button"), f) {
            let t2 = t.clone();
            on(&b, "click", move |e| {
                e.stop_propagation();
                f();
                set_hidden(&t2, true);
            });
        }
        cancel(self.toast_timer.get());
        let t2 = t.clone();
        self.toast_timer.set(after(6000, move || set_hidden(&t2, true)));
    }

    fn poke(self: &Rc<Self>) {
        class(&self.root, "idle", false);
        cancel(self.idle_timer.get());
        let me = self.clone();
        self.idle_timer.set(after(2800, move || {
            let menu_closed = sel(&me, ".nyxp-menu").is_none_or(|m| is_hidden(&m));
            if !me.v.paused() && menu_closed {
                class(&me.root, "idle", true);
            }
        }));
    }

    fn paint(&self, scrub: Option<f64>) {
        let v = &self.v;
        let d = v.duration();
        let t = scrub.or(self.scrub_to.get()).unwrap_or(v.current_time());
        let pct = if d.is_finite() && d > 0.0 { t / d * 100.0 } else { 0.0 };
        if let Some(e) = sel(self, ".nyxp-played") {
            style(&e, "width", &format!("{pct}%"));
        }
        if let Some(e) = sel(self, ".nyxp-knob") {
            style(&e, "left", &format!("{pct}%"));
        }
        let b = v.buffered();
        let mut end: f64 = 0.0;
        for i in 0..b.length() {
            if b.start(i).unwrap_or(0.0) <= v.current_time() + 0.5 {
                end = end.max(b.end(i).unwrap_or(0.0));
            }
        }
        if let Some(e) = sel(self, ".nyxp-buf") {
            style(&e, "width", &if d.is_finite() && d > 0.0 { format!("{}%", (end / d * 100.0).min(100.0)) } else { "0".into() });
        }
        if let Some(e) = sel(self, ".nyxp-time") {
            text(&e, &format!("{} / {}", fmt(t), if d.is_finite() { fmt(d) } else { "--:--".into() }));
        }
        if let Some(e) = sel(self, ".nyxp-bar") {
            let _ = e.set_attribute("aria-valuenow", &(t.round() as i64).to_string());
        }
    }

    fn save(&self, force: bool) {
        if self.o["signedIn"].as_bool() != Some(true) || self.id() == 0 {
            return;
        }
        let d = self.v.duration();
        if !d.is_finite() || d <= 0.0 {
            return;
        }
        let pos = self.v.current_time();
        let ok = policy::should_save(pos, self.last_save.get(), !force && !self.v.paused());
        if !(ok || force) || (pos - self.last_save.get()).abs() < 1.0 {
            return;
        }
        self.last_save.set(pos);
        keepalive_post(&format!("/api/media/{}/watch-progress", self.id()), &json!({ "position_seconds": pos, "duration_seconds": d }).to_string());
    }

    fn up_next(self: &Rc<Self>) {
        // Playing all from a page: its next video, before the usual pick.
        let run = crate::context::run_next(self.id()).map(|h| serde_json::json!({ "href": h, "title": "Next from your run", "why": "run" }));
        let n = run.as_ref().unwrap_or(&self.o["next"]);
        let href = s(n, "href").to_string();
        if href.is_empty() || self.v.loop_() || !pref_bool("autonext", true) || self.root.has_attribute("data-sleep-end") {
            return;
        }
        let Some(bx) = sel(self, ".nyxp-next") else { return };
        // Binge (series): the next episode after 3 s instead of 8.
        let wait = if crate::watchx::binge() && n["why"] == "episode" { 3 } else { 8 };
        let left = Rc::new(Cell::new(wait));
        bx.set_inner_html(&format!(
            r#"<div class="nyxp-ncard">{}<div><small>{} in <b>{wait}</b></small><strong></strong><div class="nyxp-nacts"><button class="play">{} Play now</button><button class="cancel">Cancel</button></div></div></div>"#,
            if s(n, "thumb").is_empty() { String::new() } else { format!(r#"<img src="{}" alt="">"#, esc(s(n, "thumb"))) },
            match s(n, "why") {
                "queue" => "From your queue",
                "episode" => "Next episode",
                "run" => "Playing all",
                _ => "Up next",
            },
            icon("play")
        ));
        if let Some(st) = qin(&bx, "strong") {
            text(&st, n["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Next video"));
        }
        set_hidden(&bx, false);
        let timer = Rc::new(Cell::new(0));
        {
            let (bx2, left, href, timer2) = (bx.clone(), left.clone(), href.clone(), timer.clone());
            timer.set(every_handle(1000, move || {
                left.set(left.get() - 1);
                if let Some(b) = qin(&bx2, "b") {
                    text(&b, &left.get().to_string());
                }
                if left.get() <= 0 {
                    stop_every(timer2.get());
                    go(&href);
                }
            }));
        }
        if let Some(pl) = qin(&bx, ".play") {
            let (timer, href) = (timer.clone(), href.clone());
            on(&pl, "click", move |e| {
                e.stop_propagation();
                stop_every(timer.get());
                go(&href);
            });
        }
        if let Some(c) = qin(&bx, ".cancel") {
            let (timer, bx2) = (timer.clone(), bx.clone());
            on(&c, "click", move |e| {
                e.stop_propagation();
                stop_every(timer.get());
                set_hidden(&bx2, true);
            });
        }
    }
}

fn keepalive_post(url: &str, body: &str) {
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &JsValue::TRUE);
    if let Ok(h) = web_sys::Headers::new() {
        let _ = h.set("Content-Type", "application/json");
        init.set_headers(&h);
    }
    init.set_body(&JsValue::from_str(body));
    let _ = win().fetch_with_str_and_init(url, &init);
}

async fn load(p: Rc<P>) {
    // Being re-encoded right now (the server's playback URLs answer 423).
    if p.o["reencoding"].as_bool() == Some(true) {
        p.show_error(nyxframe_player::REENCODING_MSG);
        return;
    }
    let explicit = p.o["start"].as_f64().filter(|t| t.is_finite());
    let start_at = explicit.unwrap_or(p.o["resume"].as_f64().unwrap_or(0.0));
    // Saved under an old name: "direct" (the old "Source file") is Auto,
    // the original's size ("1080p") is Nyx Origin, retired 480p is 360p.
    let saved = pref_str("quality", "auto");
    let now = if saved == "direct" { "auto".to_string() } else { nyxframe_player::m3u8::current_quality_name(&saved) };
    if now != saved {
        pref_set("quality", json!(now));
    }
    let r: Result<(), String> = async {
        if Stream::supported() {
            let st = Stream::new(&p.v, &p.master_url());
            {
                let w = Rc::downgrade(&p);
                *st.on_qualities.borrow_mut() = Some(Rc::new(move |names: Vec<String>| {
                    if let Some(p) = w.upgrade() {
                        *p.quality_names.borrow_mut() = names;
                        // The stream isn't stored yet on the first call: apply after.
                        let p2 = p.clone();
                        after(0, move || {
                            p2.apply_quality_pref();
                            p2.render_menu();
                        });
                    }
                }));
                let w = Rc::downgrade(&p);
                *st.on_active.borrow_mut() = Some(Rc::new(move |i| {
                    if let Some(p) = w.upgrade() {
                        p.active.set(i);
                        p.update_badge();
                    }
                }));
                let w = Rc::downgrade(&p);
                *st.on_error.borrow_mut() = Some(Rc::new(move |e: String| {
                    if let Some(p) = w.upgrade() {
                        p.fallback(&e);
                    }
                }));
                // Full quality = the stored file when it plays as is.
                if p.direct_url().is_some() && p.o["directPlay"].as_bool() == Some(true) {
                    let w = Rc::downgrade(&p);
                    *st.on_top.borrow_mut() = Some(Rc::new(move || {
                        if let Some(p) = w.upgrade() {
                            let playing = !p.v.paused();
                            let _ = p.play_direct();
                            if playing {
                                let _ = p.v.play();
                            }
                            p.update_badge();
                        }
                    }));
                }
            }
            *p.stream.borrow_mut() = Some(st.clone());
            st.start(start_at).await
        } else if !p.v.can_play_type("application/vnd.apple.mpegurl").is_empty() {
            // Safari: its own HLS, our quality names on top (from the master).
            p.native.set(true);
            let names = match crate::util::get_text(&p.master_url()).await {
                // Once per name: Safari's master can list a size twice (H.264 + HEVC).
                Some(t) => {
                    let mut names: Vec<String> = Vec::new();
                    for n in t.lines().filter(|l| l.starts_with("#EXT-X-STREAM-INF")).filter_map(|l| l.split("NAME=\"").nth(1).and_then(|r| r.split('"').next()).map(str::to_string)) {
                        if !names.contains(&n) {
                            names.push(n);
                        }
                    }
                    names
                }
                None => Vec::new(),
            };
            *p.quality_names.borrow_mut() = names;
            p.v.set_src(&p.native_url(&pref_str("quality", "auto")));
            p.render_menu();
            Ok(())
        } else {
            p.play_direct()
        }
    }
    .await;
    if let Err(e) = r {
        p.fallback(&e);
    }
    let p2 = p.clone();
    once(&p.v, "loadedmetadata", move |_| match explicit {
        Some(t) => p2.seek_to(t, false),
        None => p2.resume(start_at),
    });
    load_extras(p).await;
}

async fn load_extras(p: Rc<P>) {
    let Ok(x) = crate::util::get(&format!("/api/media/{}/playback-extras{}", p.id(), p.qs())).await else { return };
    if let Some(a) = p.addons.borrow().clone() {
        addons::extras(&a, &x);
    }
    if let Some(w) = crate::watchx::current() {
        crate::watchx::extras(&w, &x);
    }
    let chs: Vec<Chapter> = x["chapters"].as_array().into_iter().flatten().map(|c| Chapter { start: c["start"].as_f64().unwrap_or(0.0), title: s(c, "title").to_string() }).collect();
    if chs.len() > 1 {
        p.set_chapters(chs);
    }
    if !low_power() && s(&x["sprite"], "status") == "ready" && !s(&x["sprite"], "vtt_url").is_empty() {
        let vtt_url = s(&x["sprite"], "vtt_url").to_string();
        if let Some(t) = crate::util::get_text(&vtt_url).await {
            let base = web_sys::Url::new_with_base(&vtt_url, &win().location().href().unwrap_or_default()).map(|u| u.href()).unwrap_or(vtt_url);
            let mut e = Engine::thumbnails_only();
            e.load_thumbnails(&t, &base);
            *p.thumbs.borrow_mut() = Some(e);
        }
    }
    if s(&x["captions"], "status") == "ready" && !s(&x["captions"], "vtt_url").is_empty() {
        let tr = make("track", "");
        for (k, v) in [("kind", "subtitles"), ("label", "English (auto)"), ("srclang", "en"), ("src", s(&x["captions"], "vtt_url"))] {
            let _ = tr.set_attribute(k, v);
        }
        let _ = p.v.append_child(&tr);
        if let Some(b) = sel(&p, "[data-a=cc]") {
            set_hidden(&b, false);
        }
        if pref_bool("captions", false) {
            let p2 = p.clone();
            after(300, move || p2.set_captions_inner(true));
        }
        p.render_menu();
    }
}

fn setup_ambient(p: &Rc<P>) {
    let Some(theatre) = p.root.closest(".theatre").ok().flatten() else { return };
    let existing = qin(&theatre, ".nyxp-ambient");
    stop_every(p.ambient_timer.get());
    if !pref_bool("ambient", true) || low_power() {
        if let Some(c) = existing {
            c.remove();
        }
        return;
    }
    let c = existing.unwrap_or_else(|| {
        let c = make("canvas", "nyxp-ambient");
        let _ = c.set_attribute("width", "32");
        let _ = c.set_attribute("height", "18");
        let _ = theatre.prepend_with_node_1(&c);
        c
    });
    let Some(ctx) = c.dyn_ref::<web_sys::HtmlCanvasElement>().and_then(|cv| cv.get_context("2d").ok().flatten()).and_then(|x| x.dyn_into::<web_sys::CanvasRenderingContext2d>().ok()) else { return };
    let draw = {
        let (v, c) = (p.v.clone(), c.clone());
        Rc::new(move || {
            if v.ready_state() >= 2 && !doc().hidden() && ctx.draw_image_with_html_video_element_and_dw_and_dh(&v, 0.0, 0.0, 32.0, 18.0).is_ok() {
                class(&c, "on", true);
            }
        })
    };
    let d2 = draw.clone();
    p.ambient_timer.set(every_handle(600, move || d2()));
    on(&p.v, "seeked", move |_| draw());
}

fn setup_mini(p: &Rc<P>) {
    let Some(stage) = p.root.closest(".stage").ok().flatten() else { return };
    let small = win().match_media("(max-width: 640px)").ok().flatten().is_some_and(|m| m.matches());
    if small || !js_sys::Reflect::has(&win(), &"IntersectionObserver".into()).unwrap_or(false) {
        return;
    }
    let close = make("button", "nyxp-mini-close");
    let _ = close.set_attribute("aria-label", "Close mini player");
    text(&close, "×");
    let _ = p.root.append_child(&close);
    {
        let p2 = p.clone();
        on(&close, "click", move |e| {
            e.stop_propagation();
            p2.mini_dismissed.set(true);
            let _ = p2.v.pause();
            class(&p2.root, "mini", false);
        });
    }
    let p2 = p.clone();
    let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>::new(move |entries: js_sys::Array, _| {
        let Some(en) = entries.get(0).dyn_into::<web_sys::IntersectionObserverEntry>().ok() else { return };
        let out = !en.is_intersecting() && !p2.v.paused() && !p2.mini_dismissed.get() && doc().fullscreen_element().is_none();
        class(&p2.root, "mini", out);
        if en.is_intersecting() {
            p2.mini_dismissed.set(false);
        }
    });
    let init = web_sys::IntersectionObserverInit::new();
    init.set_threshold(&JsValue::from_f64(0.25));
    if let Ok(io) = web_sys::IntersectionObserver::new_with_options(cb.as_ref().unchecked_ref(), &init) {
        io.observe(&stage);
    }
    cb.forget();
    let (root, st) = (p.root.clone(), stage.clone());
    on_capture(&p.root, "dblclick", move |e| {
        if has_class(&root, "mini") {
            e.stop_propagation();
            let o = web_sys::ScrollIntoViewOptions::new();
            o.set_behavior(web_sys::ScrollBehavior::Smooth);
            o.set_block(web_sys::ScrollLogicalPosition::Center);
            st.scroll_into_view_with_scroll_into_view_options(&o);
        }
    });
}

fn set_stats(p: &Rc<P>, on_: bool) {
    p.stats_on.set(on_);
    let existing = sel(p, ".nyxp-stats");
    stop_every(p.stats_timer.get());
    if !on_ {
        if let Some(b) = existing {
            b.remove();
        }
        return;
    }
    let bx = existing.unwrap_or_else(|| {
        let b = make("div", "nyxp-stats");
        let _ = p.root.append_child(&b);
        b
    });
    let tick = {
        let (p, bx) = (p.clone(), bx.clone());
        Rc::new(move || {
            let v = &p.v;
            let quality = call(v, "getVideoPlaybackQuality", &[]);
            let frames = |k: &str| quality.as_ref().and_then(|q| js_sys::Reflect::get(q, &k.into()).ok()).and_then(|x| x.as_f64()).unwrap_or(0.0);
            let b = v.buffered();
            let mut ahead: f64 = 0.0;
            for i in 0..b.length() {
                if b.start(i).unwrap_or(0.0) <= v.current_time() + 0.3 {
                    ahead = ahead.max(b.end(i).unwrap_or(0.0) - v.current_time());
                }
            }
            let st = p.stream.borrow().clone();
            let (q_name, bw, codecs) = match &st {
                Some(st) => {
                    let e = st.engine.borrow();
                    let active = e.as_ref().and_then(|e| e.active_quality());
                    let name = active.and_then(|i| p.quality_names.borrow().get(i).cloned()).unwrap_or_else(|| "-".into());
                    (format!("{name}{}", if pref_str("quality", "auto") == "auto" { " (auto)" } else { "" }), e.as_ref().map(|e| e.bandwidth()).unwrap_or(0.0), st.codecs.borrow().clone())
                }
                None => (pref_str("quality", "auto"), 0.0, String::new()),
            };
            let rows = [
                ("Mode", if p.direct.get() { "Direct file".to_string() } else if p.native.get() { "Native HLS".into() } else { "Rust engine (MSE)".into() }),
                ("Quality", q_name),
                ("Resolution", format!("{}×{}", v.video_width(), v.video_height())),
                ("Bandwidth", if bw > 0.0 { format!("{:.1} Mb/s", bw / 1e6) } else { "-".into() }),
                ("Buffer", format!("{ahead:.1} s")),
                ("Dropped frames", if quality.is_some() { format!("{} / {}", frames("droppedVideoFrames"), frames("totalVideoFrames")) } else { "-".into() }),
                ("Codecs", if codecs.is_empty() { "-".into() } else { codecs }),
            ];
            bx.set_inner_html(&format!(r#"{}<button class="nyxp-stats-x" aria-label="Close">×</button>"#, rows.iter().map(|(k, v)| format!("<div><span>{k}</span><b>{}</b></div>", esc(v))).collect::<String>()));
            if let Some(x) = qin(&bx, ".nyxp-stats-x") {
                let p2 = p.clone();
                on(&x, "click", move |e| {
                    e.stop_propagation();
                    set_stats(&p2, false);
                    p2.render_menu();
                });
            }
        })
    };
    tick();
    p.stats_timer.set(every_handle(1000, move || tick()));
}

fn setup_media_session(p: &Rc<P>) {
    let nav = win().navigator();
    let Ok(ms) = js_sys::Reflect::get(&nav, &"mediaSession".into()) else { return };
    if !ms.is_object() {
        return;
    }
    let poster = s(&p.o, "poster");
    if let Ok(ctor) = js_sys::Reflect::get(&win(), &"MediaMetadata".into()).and_then(|c| c.dyn_into::<js_sys::Function>()) {
        let init = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&init, &"title".into(), &p.o["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Nyxframe").into());
        let _ = js_sys::Reflect::set(&init, &"artist".into(), &p.o["creator"].as_str().filter(|t| !t.is_empty()).unwrap_or("Nyxframe").into());
        let _ = js_sys::Reflect::set(&init, &"album".into(), &"Nyxframe".into());
        let art = js_sys::Array::new();
        if !poster.is_empty() {
            art.push(&obj(&[("src", poster), ("sizes", "1280x720"), ("type", "image/webp")]));
        }
        let _ = js_sys::Reflect::set(&init, &"artwork".into(), &art);
        if let Ok(meta) = js_sys::Reflect::construct(&ctor, &js_sys::Array::of1(&init)) {
            let _ = js_sys::Reflect::set(&ms, &"metadata".into(), &meta);
        }
    }
    let set_handler = |name: &str, f: Box<dyn FnMut(JsValue)>| {
        let c = Closure::<dyn FnMut(JsValue)>::new(f);
        let _ = call(&ms, "setActionHandler", &[name.into(), c.as_ref().clone()]);
        c.forget();
    };
    let v = p.v.clone();
    set_handler("play", Box::new(move |_| {
        let _ = v.play();
    }));
    let v = p.v.clone();
    set_handler("pause", Box::new(move |_| {
        let _ = v.pause();
    }));
    let p2 = p.clone();
    set_handler("seekbackward", Box::new(move |d| {
        let off = js_sys::Reflect::get(&d, &"seekOffset".into()).ok().and_then(|x| x.as_f64()).unwrap_or(10.0);
        p2.skip(-off, false);
    }));
    let p2 = p.clone();
    set_handler("seekforward", Box::new(move |d| {
        let off = js_sys::Reflect::get(&d, &"seekOffset".into()).ok().and_then(|x| x.as_f64()).unwrap_or(10.0);
        p2.skip(off, false);
    }));
    let v = p.v.clone();
    set_handler("seekto", Box::new(move |d| {
        if let Some(t) = js_sys::Reflect::get(&d, &"seekTime".into()).ok().and_then(|x| x.as_f64()) {
            v.set_current_time(t);
        }
    }));
    let next = s(&p.o["next"], "href").to_string();
    if !next.is_empty() {
        set_handler("nexttrack", Box::new(move |_| go(&next)));
    }
    let pos = {
        let (v, ms) = (p.v.clone(), ms.clone());
        move || {
            let d = v.duration();
            if d.is_finite() && d > 0.0 {
                let st = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&st, &"duration".into(), &d.into());
                let _ = js_sys::Reflect::set(&st, &"position".into(), &v.current_time().min(d).into());
                let _ = js_sys::Reflect::set(&st, &"playbackRate".into(), &v.playback_rate().into());
                let _ = call(&ms, "setPositionState", &[st.into()]);
            }
        }
    };
    let n = Rc::new(Cell::new(0u32));
    let pos2 = pos.clone();
    on(&p.v, "timeupdate", move |_| {
        n.set(n.get() + 1);
        if n.get() % 8 == 0 {
            pos2();
        }
    });
    let ms2 = ms.clone();
    on(&p.v, "play", move |_| {
        let _ = js_sys::Reflect::set(&ms2, &"playbackState".into(), &"playing".into());
        pos();
    });
    on(&p.v, "pause", move |_| {
        let _ = js_sys::Reflect::set(&ms, &"playbackState".into(), &"paused".into());
    });
}

fn act(p: &Rc<P>, a: &str) {
    let v = &p.v;
    match a {
        "play" => {
            if v.paused() || v.ended() {
                let _ = v.play();
            } else {
                let _ = v.pause();
            }
        }
        "back" => p.skip(-10.0, false),
        "fwd" => p.skip(10.0, false),
        "mute" => v.set_muted(!v.muted()),
        "cc" => p.set_captions(!p.captions_on()),
        "settings" => {
            if let Some(m) = sel(p, ".nyxp-menu") {
                let open = is_hidden(&m);
                set_hidden(&m, !open);
                class(&p.root, "menu-open", open);
            }
        }
        "pip" => {
            if js_sys::Reflect::get(&doc(), &"pictureInPictureElement".into()).is_ok_and(|e| !e.is_null() && !e.is_undefined()) {
                let _ = call(&doc(), "exitPictureInPicture", &[]);
            } else {
                let _ = call(v, "requestPictureInPicture", &[]);
            }
        }
        "theater" => {
            if let Some(b) = doc().body() {
                let on_ = !b.class_list().contains("theater");
                class(&b, "theater", on_);
                pref_set("theater", json!(on_));
            }
        }
        "full" => p.toggle_full(),
        "chapters" => {
            if sel(p, ".nyxp-menu").is_some_and(|m| is_hidden(&m)) {
                act(p, "settings");
            }
            if let Some(l) = sel(p, ".nyxp-chlist .on").or_else(|| sel(p, ".nyxp-chlist button")) {
                crate::util::scroll_nearest(&l);
            }
        }
        _ => {}
    }
}

fn bind(p: &Rc<P>) {
    let v = p.v.clone();
    let root = p.root.clone();
    let _ = root.set_attribute("data-cc", &pref_str("ccsize", "m"));
    if pref_bool("theater", false) {
        if let Some(b) = doc().body() {
            class(&b, "theater", true);
        }
    }
    {
        let p2 = p.clone();
        on(&root, "click", move |e| {
            if let Some(b) = closest(&e, "[data-a]") {
                e.stop_propagation();
                act(&p2, &data(&b, "a").unwrap_or_default());
                p2.poke();
                return;
            }
            if let Some(q_) = closest(&e, "[data-q]") {
                e.stop_propagation();
                p2.set_quality(&data(&q_, "q").unwrap_or_default());
                return;
            }
            if let Some(t) = closest(&e, "[data-t]") {
                e.stop_propagation();
                p2.toggle(&data(&t, "t").unwrap_or_default());
                return;
            }
            if let Some(sp) = closest(&e, "[data-s]") {
                e.stop_propagation();
                let r: f64 = data(&sp, "s").and_then(|x| x.parse().ok()).unwrap_or(1.0);
                p2.v.set_playback_rate(r);
                pref_set("speed", json!(r));
                crate::watchx::changed("speed", json!(r));
                p2.render_menu();
                return;
            }
            if let Some(ch) = closest(&e, "[data-ch]") {
                e.stop_propagation();
                let i: usize = data(&ch, "ch").and_then(|x| x.parse().ok()).unwrap_or(0);
                let start = p2.chapters.borrow().get(i).map(|c| c.start);
                if let Some(t) = start {
                    p2.v.set_current_time(t);
                    act(&p2, "settings");
                }
                return;
            }
            if let Some(cc) = closest(&e, "[data-cc]") {
                e.stop_propagation();
                p2.set_caption_size(&data(&cc, "cc").unwrap_or_default());
                return;
            }
            if closest(&e, ".nyxp-retry").is_some() {
                let _ = win().location().reload();
                return;
            }
            if closest(&e, ".nyxp-ui, .nyxp-next, .nyxp-toast, .nyxp-menu, .nyxp-clipper").is_some() {
                return;
            }
            if p2.swallow_click.get() > 0.0 && now_ms() - p2.swallow_click.get() < 400.0 {
                p2.swallow_click.set(0.0);
                return;
            }
            if sel(&p2, ".nyxp-menu").is_some_and(|m| !is_hidden(&m)) {
                act(&p2, "settings");
                return;
            }
            // Taps toggle the controls on touch; clicks toggle playback.
            let touch = e.dyn_ref::<PointerEvent>().is_some_and(|pe| pe.pointer_type() == "touch") || js_sys::Reflect::get(&e, &"pointerType".into()).ok().and_then(|x| x.as_string()).as_deref() == Some("touch");
            if touch || p2.touched.get() {
                p2.touched.set(false);
                let idle = !has_class(&p2.root, "idle");
                class(&p2.root, "idle", idle);
                if !idle {
                    p2.poke();
                }
                return;
            }
            act(&p2, "play");
        });
    }
    if let Some(big) = sel(p, ".nyxp-big") {
        let v2 = v.clone();
        on(&big, "click", move |e| {
            e.stop_propagation();
            let _ = v2.play();
        });
    }
    {
        let p2 = p.clone();
        on_passive(&root, "touchstart", move |_| p2.touched.set(true));
    }
    // Double-tap the left/right third to skip; keep tapping to skip more.
    {
        let p2 = p.clone();
        let (last_tap, tap_run_at) = (Rc::new(Cell::new(0.0)), Rc::new(Cell::new(0.0)));
        on(&root, "touchend", move |e| {
            if closest(&e, ".nyxp-ui, .nyxp-menu, .nyxp-next, .nyxp-clipper").is_some() || p2.holding.get().is_some() {
                return;
            }
            let now = now_ms();
            if now - last_tap.get() < 300.0 || now - tap_run_at.get() < 700.0 {
                let Some(t) = e.dyn_ref::<web_sys::TouchEvent>().and_then(|t| t.changed_touches().get(0)) else { return };
                let x = t.client_x() as f64 - p2.root.get_bounding_client_rect().left();
                let w = p2.root.client_width() as f64;
                tap_run_at.set(now);
                if x < w / 3.0 {
                    p2.skip(-10.0, true);
                } else if x > 2.0 * w / 3.0 {
                    p2.skip(10.0, true);
                }
                last_tap.set(0.0);
            } else {
                last_tap.set(now);
            }
        });
    }
    // Press and hold the picture to watch at 2× until you let go.
    {
        let hold_timer = Rc::new(Cell::new(0));
        {
            let (p2, ht) = (p.clone(), hold_timer.clone());
            on(&root, "pointerdown", move |e| {
                let btn = e.dyn_ref::<MouseEvent>().map(|m| m.button()).unwrap_or(0);
                if btn > 0 || closest(&e, ".nyxp-ui, .nyxp-menu, .nyxp-next, .nyxp-toast, .nyxp-big, .nyxp-clipper").is_some() || p2.v.paused() {
                    return;
                }
                cancel(ht.get());
                let p3 = p2.clone();
                ht.set(after(450, move || {
                    p3.holding.set(Some(p3.v.playback_rate()));
                    p3.v.set_playback_rate(policy::HOLD_SPEED);
                    class(&p3.root, "holding", true);
                }));
            });
        }
        for ev in ["pointerup", "pointercancel", "pointerleave"] {
            let (p2, ht) = (p.clone(), hold_timer.clone());
            on(&root, ev, move |_| {
                cancel(ht.get());
                let Some(rate) = p2.holding.get() else { return };
                p2.v.set_playback_rate(rate);
                class(&p2.root, "holding", false);
                // Swallow the click that ends the hold (it would pause).
                p2.swallow_click.set(now_ms());
                let p3 = p2.clone();
                after(50, move || p3.holding.set(None));
            });
        }
    }
    {
        let p2 = p.clone();
        on(&root, "dblclick", move |e| {
            if closest(&e, ".nyxp-ui, .nyxp-clipper").is_none() {
                p2.toggle_full();
            }
        });
    }
    {
        let p2 = p.clone();
        on(&root, "pointermove", move |_| p2.poke());
    }
    {
        let (r2, v2) = (root.clone(), v.clone());
        on(&root, "pointerleave", move |_| {
            if !v2.paused() {
                class(&r2, "idle", true);
            }
        });
    }
    // Volume.
    if let (Some(volbox), Some(vol)) = (sel(p, ".nyxp-vol"), sel(p, ".nyxp-vol input")) {
        crate::util::set_value(&vol, &(if v.muted() { 0.0 } else { v.volume() }).to_string());
        {
            let p2 = p.clone();
            let c = Closure::<dyn FnMut(web_sys::WheelEvent)>::new(move |e: web_sys::WheelEvent| {
                e.prevent_default();
                let nv = (p2.v.volume() + if e.delta_y() < 0.0 { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
                p2.v.set_volume(nv);
                p2.v.set_muted(nv == 0.0);
                p2.flash(&format!("{}%", (nv * 100.0).round()));
            });
            let o = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&o, &"passive".into(), &JsValue::FALSE);
            let _ = call(&volbox, "addEventListener", &["wheel".into(), c.as_ref().clone(), o.into()]);
            c.forget();
        }
        {
            let (v2, vol2) = (v.clone(), vol.clone());
            on(&vol, "input", move |_| {
                let nv: f64 = crate::util::value(&vol2).parse().unwrap_or(1.0);
                v2.set_volume(nv);
                v2.set_muted(nv == 0.0);
            });
        }
        let p2 = p.clone();
        on(&v, "volumechange", move |_| {
            crate::util::set_value(&vol, &(if p2.v.muted() { 0.0 } else { p2.v.volume() }).to_string());
            if let Some(b) = sel(&p2, "[data-a=mute]") {
                b.set_inner_html(&icon(if p2.v.muted() || p2.v.volume() == 0.0 { "mute" } else { "vol" }));
            }
            pref_set("volume", json!(p2.v.volume()));
            pref_set("muted", json!(p2.v.muted()));
        });
    }
    let play_icon = {
        let p2 = p.clone();
        Rc::new(move || {
            let paused = p2.v.paused() || p2.v.ended();
            if let Some(b) = sel(&p2, "[data-a=play]") {
                b.set_inner_html(&icon(if paused { "play" } else { "pause" }));
                let _ = b.set_attribute("aria-label", if paused { "Play" } else { "Pause" });
            }
            class(&p2.root, "paused", paused);
            if paused {
                class(&p2.root, "idle", false);
            }
        })
    };
    {
        let (p2, pi) = (p.clone(), play_icon.clone());
        on(&v, "play", move |_| {
            pi();
            if let Some(n) = sel(&p2, ".nyxp-next") {
                set_hidden(&n, true);
            }
            p2.want_play.set(true);
            p2.poke();
        });
    }
    {
        let (p2, pi) = (p.clone(), play_icon.clone());
        on(&v, "pause", move |_| {
            pi();
            p2.save(true);
            if !p2.v.seeking() && p2.v.ready_state() >= 3 {
                p2.want_play.set(false);
            }
        });
    }
    {
        let (p2, pi) = (p.clone(), play_icon.clone());
        on(&v, "ended", move |_| {
            pi();
            p2.save(true);
            p2.up_next();
        });
    }
    let stuck = {
        let p2 = p.clone();
        Rc::new(move || {
            cancel(p2.stuck_timer.get());
            if p2.stream.borrow().is_some() {
                return;
            }
            let p3 = p2.clone();
            p2.stuck_timer.set(after(15_000, move || {
                if !p3.v.paused() && p3.v.ready_state() < 3 && !p3.v.seeking() {
                    p3.recover();
                }
            }));
        })
    };
    {
        let (p2, stuck) = (p.clone(), stuck.clone());
        on(&v, "waiting", move |_| {
            if let Some(sp) = sel(&p2, ".nyxp-spin") {
                set_hidden(&sp, false);
            }
            {
                let mut st = p2.stats.borrow_mut();
                if st.first_frame.is_some() && st.stall_at == 0.0 && !p2.v.seeking() {
                    st.stalls += 1;
                    st.stall_at = now_ms();
                }
            }
            stuck();
        });
    }
    {
        let stuck = stuck.clone();
        on(&v, "stalled", move |_| stuck());
    }
    {
        let p2 = p.clone();
        on(&v, "playing", move |_| {
            for s_ in [".nyxp-spin", ".nyxp-error"] {
                if let Some(e) = sel(&p2, s_) {
                    set_hidden(&e, true);
                }
            }
            {
                let mut st = p2.stats.borrow_mut();
                if st.first_frame.is_none() {
                    st.first_frame = Some((now_ms() - st.t0).round());
                }
                if st.stall_at > 0.0 {
                    st.stall_ms += now_ms() - st.stall_at;
                    st.stall_at = 0.0;
                }
            }
            cancel(p2.stuck_timer.get());
            // Played fine for 20 s: the next hiccup gets all three tries again.
            cancel(p2.healthy_timer.get());
            let p3 = p2.clone();
            p2.healthy_timer.set(after(20_000, move || p3.recover_tries.set(0)));
        });
    }
    {
        let p2 = p.clone();
        on(&v, "canplay", move |_| {
            if let Some(sp) = sel(&p2, ".nyxp-spin") {
                set_hidden(&sp, true);
            }
            cancel(p2.stuck_timer.get());
        });
    }
    {
        let p2 = p.clone();
        let last_t = Rc::new(Cell::new(0.0));
        on(&v, "timeupdate", move |_| {
            let v = &p2.v;
            // Seconds actually played (for the frame-rate estimate).
            let dt = v.current_time() - last_t.get();
            if dt > 0.0 && dt < 1.5 && !v.paused() {
                p2.played_seconds.set(p2.played_seconds.get() + dt / v.playback_rate().max(0.01));
            }
            last_t.set(v.current_time());
            if v.current_time() > 0.0 {
                p2.last_time.set(v.current_time());
            }
            if let (Some(a), Some(b)) = (p2.ab_a.get(), p2.ab_b.get()) {
                if let Some(back) = policy::ab_jump(v.current_time(), a, b) {
                    v.set_current_time(back);
                }
            }
            p2.paint(None);
            p2.paint_chapter();
            if p2.ab_a.get().is_some() {
                p2.paint_ab();
            }
            p2.save(false);
        });
    }
    {
        let p2 = p.clone();
        on(&v, "progress", move |_| p2.paint(None));
    }
    {
        let p2 = p.clone();
        on(&v, "durationchange", move |_| {
            p2.paint(None);
            p2.fit_chapters();
        });
    }
    {
        let p2 = p.clone();
        on(&v, "error", move |_| {
            if p2.stream.borrow().is_some() {
                return;
            }
            let code = p2.v.error().map(|e| e.code()).unwrap_or(0);
            p2.stats.borrow_mut().error_code = (code > 0).then_some(code);
            if code == 1 {
                return; // aborted on purpose (a new source)
            }
            if p2.recover() {
                return;
            }
            let first = p2.stats.borrow().first_frame.is_none();
            let msg = if code == 4 && first { "This video can't play in this browser." } else { "This video couldn't load." };
            // Locked for a re-encode since the page opened (Safari's own HLS
            // and the stored file only report a media error): ask the server.
            let p3 = p2.clone();
            wasm_bindgen_futures::spawn_local(async move {
                let locked = crate::util::status_of(&p3.master_url()).await == Some(nyxframe_player::REENCODING_STATUS);
                p3.fallback(if locked { nyxframe_player::REENCODING_MSG } else { msg });
            });
        });
    }
    {
        let p2 = p.clone();
        on(&doc(), "fullscreenchange", move |_| {
            let on_ = doc().fullscreen_element().as_ref() == Some(&p2.root);
            class(&p2.root, "full", on_);
            if let Some(b) = sel(&p2, "[data-a=full]") {
                b.set_inner_html(&icon(if on_ { "exit" } else { "full" }));
            }
        });
    }
    {
        let p2 = p.clone();
        on(&win(), "pagehide", move |_| {
            p2.save(true);
            let played = p2.stats.borrow().first_frame.is_some();
            p2.report(if played { "played" } else { "abandoned" }, None);
        });
    }
    {
        let p2 = p.clone();
        every(20_000, move || {
            if !p2.v.paused() && p2.id() > 0 {
                keepalive_post(&format!("/api/media/{}/viewing", p2.id()), "{}");
            }
        });
    }
    play_icon();
    // Scrubbing with hover previews.
    if let (Some(bar), Some(hover)) = (sel(p, ".nyxp-bar"), sel(p, ".nyxp-hover")) {
        let at = {
            let (bar, v) = (bar.clone(), v.clone());
            Rc::new(move |x: f64| {
                let r = bar.get_bounding_client_rect();
                let d = v.duration();
                ((x - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0) * if d.is_finite() { d } else { 0.0 }
            })
        };
        let preview = {
            let (p2, bar, hover, at) = (p.clone(), bar.clone(), hover.clone(), at.clone());
            Rc::new(move |x: f64| {
                let d = p2.v.duration();
                if !d.is_finite() || d <= 0.0 {
                    return;
                }
                let t = at(x);
                let r = bar.get_bounding_client_rect();
                set_hidden(&hover, false);
                if let Some(sp) = qin(&hover, "span") {
                    text(&sp, &fmt(t));
                }
                let chs = p2.chapters.borrow();
                if let Some(em) = qin(&hover, "em") {
                    text(&em, &chapters::at(&chs, t).map(|i| chs[i].title.clone()).unwrap_or_default());
                }
                if let Some(bx) = qin(&hover, ".nyxp-thumb") {
                    match p2.thumbs.borrow().as_ref().and_then(|e| e.thumbnail(t)) {
                        Some(th) => {
                            set_hidden(&bx, false);
                            style(&bx, "width", &format!("{}px", th.w));
                            style(&bx, "height", &format!("{}px", th.h));
                            style(&bx, "background-image", &format!("url(\"{}\")", th.url));
                            style(&bx, "background-position", &format!("-{}px -{}px", th.x, th.y));
                        }
                        None => set_hidden(&bx, true),
                    }
                }
                let w = hover.dyn_ref::<web_sys::HtmlElement>().map(|h| h.offset_width() as f64).unwrap_or(0.0);
                style(&hover, "left", &format!("{}px", (x - r.left()).max(w / 2.0).min(r.width() - w / 2.0)));
            })
        };
        let dragging = Rc::new(Cell::new(false));
        {
            let (p2, bar2, preview, at, dragging) = (p.clone(), bar.clone(), preview.clone(), at.clone(), dragging.clone());
            on(&bar, "pointerdown", move |e| {
                let Some(pe) = e.dyn_ref::<PointerEvent>() else { return };
                dragging.set(true);
                let _ = bar2.set_pointer_capture(pe.pointer_id());
                class(&p2.root, "scrubbing", true);
                let x = pe.client_x() as f64;
                preview(x);
                p2.scrub_to.set(Some(at(x)));
                p2.paint(p2.scrub_to.get());
            });
        }
        {
            let (p2, preview, at, dragging) = (p.clone(), preview.clone(), at.clone(), dragging.clone());
            on(&bar, "pointermove", move |e| {
                let Some(m) = e.dyn_ref::<MouseEvent>() else { return };
                let x = m.client_x() as f64;
                preview(x);
                if dragging.get() {
                    p2.scrub_to.set(Some(at(x)));
                    p2.paint(p2.scrub_to.get());
                }
            });
        }
        {
            let (p2, at, dragging) = (p.clone(), at.clone(), dragging.clone());
            on(&bar, "pointerup", move |e| {
                if !dragging.get() {
                    return;
                }
                dragging.set(false);
                if let Some(m) = e.dyn_ref::<MouseEvent>() {
                    p2.v.set_current_time(at(m.client_x() as f64));
                }
                p2.scrub_to.set(None);
                class(&p2.root, "scrubbing", false);
            });
        }
        {
            let (hover, dragging) = (hover.clone(), dragging.clone());
            on(&bar, "pointerleave", move |_| {
                if !dragging.get() {
                    set_hidden(&hover, true);
                }
            });
        }
        let p2 = p.clone();
        on(&bar, "keydown", move |e| {
            match e.dyn_ref::<KeyboardEvent>().map(|k| k.key()).as_deref() {
                Some("ArrowLeft") => p2.skip(-5.0, false),
                Some("ArrowRight") => p2.skip(5.0, false),
                _ => return,
            }
            e.prevent_default();
        });
    }
    // Keyboard shortcuts while the page (not a text field) has focus.
    {
        let p2 = p.clone();
        on(&doc(), "keyup", move |e| {
            let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
            let key = k.key().to_lowercase();
            if (key == " " || key == "k") && p2.key_hold.get().is_some() {
                let h = p2.key_hold.take().unwrap();
                cancel(h.timer);
                let held = p2.key_hold_held.get();
                if held {
                    p2.v.set_playback_rate(h.rate);
                    class(&p2.root, "holding", false);
                } else {
                    act(&p2, "play");
                }
                p2.key_hold_held.set(false);
                p2.poke();
            }
        });
    }
    {
        let p2 = p.clone();
        on(&doc(), "keydown", move |e| {
            let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
            if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.closest("input, textarea, select, [contenteditable], .nsel, [role=combobox]").ok().flatten().is_some()) {
                return;
            }
            if k.meta_key() || k.ctrl_key() || k.alt_key() {
                return;
            }
            let key = remap(k.key().to_lowercase());
            let v = &p2.v;
            if key == " " || key == "k" {
                e.prevent_default();
                if k.repeat() || p2.key_hold.get().is_some() {
                    return;
                }
                if v.paused() {
                    act(&p2, "play");
                    return;
                }
                let p3 = p2.clone();
                let timer = after(450, move || {
                    if p3.key_hold.get().is_none() {
                        return;
                    }
                    p3.key_hold_held.set(true);
                    p3.v.set_playback_rate(policy::HOLD_SPEED);
                    class(&p3.root, "holding", true);
                });
                p2.key_hold.set(Some(KeyHold { rate: v.playback_rate(), timer }));
                return;
            }
            if k.shift_key() && (key == "arrowleft" || key == "arrowright") {
                if p2.chapter_jump(if key == "arrowright" { 1 } else { -1 }) {
                    e.prevent_default();
                    p2.poke();
                }
                return;
            }
            if crate::watchx::key(&key) {
                e.prevent_default();
                p2.poke();
                return;
            }
            let handled = match key.as_str() {
                "j" => {
                    p2.skip(-10.0, true);
                    true
                }
                "l" => {
                    p2.skip(10.0, true);
                    true
                }
                "," => {
                    if v.paused() {
                        p2.frame_step(-1.0);
                    }
                    true
                }
                "." => {
                    if v.paused() {
                        p2.frame_step(1.0);
                    }
                    true
                }
                "r" => {
                    p2.ab_step();
                    true
                }
                "arrowleft" => {
                    p2.skip(-5.0, false);
                    true
                }
                "arrowright" => {
                    p2.skip(5.0, false);
                    true
                }
                "arrowup" => {
                    v.set_volume((v.volume() + 0.1).min(1.0));
                    v.set_muted(false);
                    p2.flash(&format!("{}%", (v.volume() * 100.0).round()));
                    true
                }
                "arrowdown" => {
                    v.set_volume((v.volume() - 0.1).max(0.0));
                    p2.flash(&format!("{}%", (v.volume() * 100.0).round()));
                    true
                }
                "m" => {
                    act(&p2, "mute");
                    true
                }
                "f" => {
                    act(&p2, "full");
                    true
                }
                "c" => {
                    if sel(&p2, "[data-a=cc]").is_some_and(|c| !is_hidden(&c)) {
                        act(&p2, "cc");
                    }
                    true
                }
                "t" => {
                    act(&p2, "theater");
                    true
                }
                "i" => {
                    act(&p2, "pip");
                    true
                }
                ">" => {
                    p2.speed(1);
                    true
                }
                "<" => {
                    p2.speed(-1);
                    true
                }
                // Fine steps of 0.05× (pitch stays as it is).
                "[" | "]" => {
                    let next = policy::fine_speed(v.playback_rate(), if key == "]" { 1 } else { -1 });
                    v.set_playback_rate(next);
                    pref_set("speed", json!(next));
                    p2.flash(&format!("{next}×"));
                    true
                }
                "?" => {
                    p2.show_keys();
                    true
                }
                d if d.len() == 1 && d.as_bytes()[0].is_ascii_digit() => {
                    let dur = v.duration();
                    v.set_current_time(if dur.is_finite() { dur } else { 0.0 } * (d.parse::<f64>().unwrap_or(0.0) / 10.0));
                    true
                }
                _ => false,
            };
            if handled {
                e.prevent_default();
                p2.poke();
            }
        });
    }
}
