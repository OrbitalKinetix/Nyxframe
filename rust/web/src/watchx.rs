//! The player's watching add-on (2026-12-07): skip intro / recap / credits,
//! SponsorBlock, even volume and night mode (Web Audio), smart speed
//! (silences played faster), timestamp notes, the interactive transcript
//! with "find in this video", translated captions and caption styles,
//! audio only, data saver, speed / quality / captions remembered per
//! creator, binge mode for series and swipe-for-volume on phones.
//!
//! `ui.rs` attaches it to the player and calls the hooks; the data comes
//! from the playback extras (shareable) and `/api/media/:id/mine` (the
//! viewer's own: notes, prefs, watched).

use crate::dom::*;
use nyxframe_player::policy;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement, HtmlVideoElement, TouchEvent};

#[derive(Clone)]
struct Seg {
    kind: String,
    start: f64,
    end: f64,
    /// SponsorBlock: skipped by itself (its category is on).
    auto: bool,
}

struct Note {
    at: f64,
    label: String,
}

struct Chain {
    ctx: web_sys::AudioContext,
    src: web_sys::MediaElementAudioSourceNode,
    gain: web_sys::GainNode,
    comp: web_sys::DynamicsCompressorNode,
}

#[derive(Default)]
struct Inner {
    segs: Vec<Seg>,
    done: Vec<usize>,
    silences: Vec<(f64, f64)>,
    gain_db: Option<f64>,
    chain: Option<Chain>,
    notes: Vec<Note>,
    lines: Vec<(f64, f64, String)>,
    lines_loaded: bool,
    transcript_url: String,
    find: Vec<f64>,
    translation: Value,
    audio_only_url: String,
    boost: Option<(f64, f64)>,
    saved: f64,
    smart_timer: i32,
    pref_timer: i32,
    pending: serde_json::Map<String, Value>,
    last_t: f64,
    binge_fired: bool,
    prefetched: bool,
    line_on: Option<usize>,
    user_scrolled: f64,
}

pub(crate) struct State {
    root: Element,
    video: HtmlVideoElement,
    id: i64,
    qs: String,
    signed: bool,
    creator: i64,
    next: Value,
    series: bool,
    inner: RefCell<Inner>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
}

pub(crate) fn reset() {
    if let Some(s) = CURRENT.with(|c| c.borrow_mut().take()) {
        if let Some(c) = s.inner.borrow_mut().chain.take() {
            let _ = c.ctx.close();
        }
    }
}

pub(crate) fn current() -> Option<Rc<State>> {
    CURRENT.with(|c| c.borrow().clone())
}

// ---- preferences (this browser) -------------------------------------------------------------------
fn pref(k: &str, d: bool) -> bool {
    store_get(&format!("nyx.wx.{k}")).map(|v| v == "1").unwrap_or(d)
}
fn set_pref(k: &str, on_: bool) {
    store_set(&format!("nyx.wx.{k}"), if on_ { "1" } else { "0" });
}
fn pref_s(k: &str, d: &str) -> String {
    store_get(&format!("nyx.wx.{k}")).unwrap_or_else(|| d.to_string())
}

/// Binge mode (series): next episode right away, credits skipped.
pub(crate) fn binge() -> bool {
    pref("binge", false)
}

/// Data saver: on, off, or "auto" (the browser asks to save data, or a slow / cellular link).
pub(crate) fn data_saver() -> bool {
    match pref_s("saver", "auto").as_str() {
        "on" => true,
        "off" => false,
        _ => {
            let c = js_sys::Reflect::get(&win().navigator(), &"connection".into()).ok().filter(|c| c.is_object());
            c.is_some_and(|c| {
                let get = |k: &str| js_sys::Reflect::get(&c, &k.into()).ok();
                get("saveData").is_some_and(|v| v.is_truthy())
                    || get("type").and_then(|v| v.as_string()).as_deref() == Some("cellular")
                    || get("effectiveType").and_then(|v| v.as_string()).is_some_and(|t| t.contains("2g") || t == "3g")
            })
        }
    }
}

/// The quality data saver plays: the biggest name at or under 480 lines.
pub(crate) fn saver_quality(names: &[String]) -> Option<String> {
    cap_quality(names, 480)
}

/// The biggest quality name at or under `max` lines.
pub(crate) fn cap_quality(names: &[String], max: i64) -> Option<String> {
    names.iter().filter(|n| lines(n).is_some_and(|l| l <= max)).max_by_key(|n| lines(n)).cloned()
}

fn lines(n: &str) -> Option<i64> {
    n.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
}

fn label(kind: &str) -> String {
    match kind {
        "intro" => "Skip intro".into(),
        "recap" => "Skip recap".into(),
        "credits" => "Skip credits".into(),
        "sponsor" => "Skip sponsor".into(),
        "selfpromo" => "Skip self-promotion".into(),
        "interaction" => "Skip subscribe reminder".into(),
        "intro_sb" => "Skip intro".into(),
        "outro" => "Skip end cards".into(),
        "preview" => "Skip preview".into(),
        "filler" => "Skip tangent".into(),
        "music_offtopic" => "Skip non-music".into(),
        other => format!("Skip {}", other.replace('_', " ")),
    }
}

fn player() -> Option<Rc<crate::ui::P>> {
    crate::ui::current()
}

fn flash(msg: &str) {
    if let Some(p) = player() {
        p.flash(msg);
    }
}

// ---- attach ---------------------------------------------------------------------------------------
pub(crate) fn attach(root: &Element, video: &HtmlVideoElement, cfg: &Value) -> Rc<State> {
    let s = Rc::new(State {
        root: root.clone(),
        video: video.clone(),
        id: cfg["id"].as_i64().unwrap_or(0),
        qs: cfg["qs"].as_str().unwrap_or("").to_string(),
        signed: cfg["signedIn"].as_bool() == Some(true),
        creator: cfg["creatorId"].as_i64().unwrap_or(0),
        next: cfg["next"].clone(),
        series: cfg["series"].is_object(),
        inner: RefCell::new(Inner::default()),
    });
    if let Some(bar) = qin(root, ".nyxp-bar") {
        let _ = bar.insert_adjacent_html("beforeend", r#"<div class="wx-marks"></div>"#);
    }
    let _ = root.insert_adjacent_html("beforeend", r#"<div class="wx-skip" hidden><button type="button"></button></div>"#);
    if let Some(b) = qin(root, ".wx-skip button") {
        let st = s.clone();
        on(&b, "click", move |e| {
            e.stop_propagation();
            skip_now(&st);
        });
    }
    if cfg["premiere"].as_bool() == Some(true) {
        let _ = root.insert_adjacent_html("beforeend", r#"<div class="wx-premiere-pill">Premiere · watching together</div>"#);
    }
    let _ = root.set_attribute("data-ccstyle", &pref_s("ccstyle", "default"));
    class(root, "wx-audio-only", pref("audioonly", false));
    {
        let st = s.clone();
        on(&s.video, "timeupdate", move |_| tick(&st));
    }
    {
        let st = s.clone();
        on(&s.video, "play", move |_| {
            audio_chain(&st);
            smart(&st);
        });
    }
    {
        let st = s.clone();
        on(&s.video, "pause", move |_| {
            stop_every(st.inner.borrow().smart_timer);
            end_boost(&st);
        });
    }
    for ev in ["durationchange", "loadedmetadata"] {
        let st = s.clone();
        on(&s.video, ev, move |_| paint(&st));
    }
    swipe_volume(&s);
    transcript_button(&s);
    CURRENT.with(|c| *c.borrow_mut() = Some(s.clone()));
    if s.signed && s.id > 0 {
        let st = s.clone();
        spawn(async move { load_mine(&st).await });
    }
    s
}

async fn load_mine(s: &Rc<State>) {
    let Ok(m) = crate::util::get(&format!("/api/media/{}/mine", s.id)).await else { return };
    {
        let mut i = s.inner.borrow_mut();
        i.notes = m["notes"].as_array().into_iter().flatten().map(|n| Note { at: n["at_seconds"].as_f64().unwrap_or(0.0), label: n["label"].as_str().unwrap_or("").to_string() }).collect();
    }
    paint(s);
    // This creator's speed / quality / captions, if picked before.
    let prefs = &m["prefs"];
    if let Some(sp) = prefs["speed"].as_f64() {
        s.video.set_playback_rate(sp);
    }
    if let (Some(q), Some(p)) = (prefs["quality"].as_str().filter(|q| *q != "auto"), player()) {
        let q = q.to_string();
        after(800, move || p.use_quality(&q));
    }
    if let (Some(c), Some(p)) = (prefs["captions"].as_bool(), player()) {
        after(1200, move || p.use_captions(c));
    }
    if m["watched"].as_bool() == Some(true) && m["resume"].as_f64().unwrap_or(0.0) <= 0.0 {
        flash("Watched before");
    }
    if let Some(p) = player() {
        p.render_menu();
    }
}

/// The playback extras arrived.
pub(crate) fn extras(s: &Rc<State>, x: &Value) {
    {
        let mut i = s.inner.borrow_mut();
        let mut segs: Vec<Seg> = x["skips"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| Seg { kind: k["kind"].as_str().unwrap_or("intro").to_string(), start: k["start"].as_f64().unwrap_or(0.0), end: k["end"].as_f64().unwrap_or(0.0), auto: false })
            .collect();
        let defaults: Vec<String> = x["sponsor"]["defaults"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        let sb_on = pref("sb", true);
        for g in x["sponsor"]["segments"].as_array().into_iter().flatten() {
            let cat = g["category"].as_str().unwrap_or("sponsor");
            let kind = if cat == "intro" { "intro_sb" } else { cat };
            segs.push(Seg { kind: kind.to_string(), start: g["start"].as_f64().unwrap_or(0.0), end: g["end"].as_f64().unwrap_or(0.0), auto: sb_on && defaults.iter().any(|d| d == cat) });
        }
        segs.retain(|g| g.end - g.start >= 1.0);
        segs.sort_by(|a, b| a.start.total_cmp(&b.start));
        i.segs = segs;
        i.silences = x["audio"]["silences"].as_array().into_iter().flatten().filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?))).collect();
        i.gain_db = x["audio"]["gain_db"].as_f64();
        i.transcript_url = x["transcript_url"].as_str().unwrap_or("").to_string();
        i.translation = x["translation"].clone();
        i.audio_only_url = x["audio_only_url"].as_str().unwrap_or("").to_string();
    }
    if s.inner.borrow().transcript_url.is_empty() {
        if let Some(b) = q("[data-wx-transcript]") {
            set_hidden(&b, true);
        }
    } else if let Some(b) = q("[data-wx-transcript]") {
        set_hidden(&b, false);
    }
    if s.inner.borrow().translation["status"] == "ready" {
        add_translated_track(s);
    }
    set_gain(s);
    paint(s);
    if !s.video.paused() {
        smart(s);
    }
}

fn add_translated_track(s: &State) {
    let url = s.inner.borrow().translation["vtt_url"].as_str().unwrap_or("").to_string();
    if url.is_empty() || qin(s.video.as_ref(), "track[srclang=en-x]").is_some() {
        return;
    }
    let tr = make("track", "");
    for (k, v) in [("kind", "subtitles"), ("label", "English (translated)"), ("srclang", "en-x"), ("src", url.as_str())] {
        let _ = tr.set_attribute(k, v);
    }
    let _ = s.video.append_child(&tr);
}

// ---- the seek bar ---------------------------------------------------------------------------------
fn paint(s: &State) {
    let Some(layer) = qin(&s.root, ".wx-marks") else { return };
    let d = s.video.duration();
    if !d.is_finite() || d <= 0.0 {
        return;
    }
    let pct = |t: f64| (t / d * 100.0).clamp(0.0, 100.0);
    let i = s.inner.borrow();
    let mut h = String::new();
    for g in &i.segs {
        h.push_str(&format!(r#"<i class="wx-seg wx-{}" style="left:{:.3}%;width:{:.3}%" title="{}"></i>"#, esc(&g.kind), pct(g.start), (pct(g.end) - pct(g.start)).max(0.3), esc(&label(&g.kind).replacen("Skip ", "", 1))));
    }
    for n in &i.notes {
        h.push_str(&format!(r#"<b class="wx-note" data-seek="{}" style="left:{:.3}%" title="{} · {}"></b>"#, n.at, pct(n.at), policy::format_time(n.at), esc(if n.label.is_empty() { "Note" } else { &n.label })));
    }
    for t in &i.find {
        h.push_str(&format!(r#"<u class="wx-find" style="left:{:.3}%"></u>"#, pct(*t)));
    }
    layer.set_inner_html(&h);
    for n in qall_in(&layer, ".wx-note") {
        on(&n, "click", |e| {
            e.stop_propagation();
            if let Some(t) = closest(&e, ".wx-note").and_then(|n| data(&n, "seek")).and_then(|t| t.parse::<f64>().ok()) {
                crate::ui::seek_current(t, true);
            }
        });
    }
}

// ---- skips, binge, prefetch -----------------------------------------------------------------------
fn active_seg(s: &State, t: f64) -> Option<(usize, Seg)> {
    let i = s.inner.borrow();
    i.segs.iter().enumerate().find(|(_, g)| t >= g.start && t < g.end - 0.8).map(|(k, g)| (k, g.clone()))
}

fn tick(s: &Rc<State>) {
    let t = s.video.current_time();
    let jumped = (t - s.inner.borrow().last_t).abs() > 2.0;
    s.inner.borrow_mut().last_t = t;
    let seg = active_seg(s, t);
    let btn = qin(&s.root, ".wx-skip");
    match &seg {
        Some((k, g)) => {
            let done = s.inner.borrow().done.contains(k);
            if g.auto && !done && !jumped {
                // SponsorBlock: skipped, with undo.
                s.inner.borrow_mut().done.push(*k);
                let (start, end) = (g.start, g.end);
                s.video.set_current_time(end);
                if let Some(p) = player() {
                    let v = s.video.clone();
                    p.toast_pub(&format!("{} skipped", label(&g.kind).replacen("Skip ", "", 1)), Some("Undo"), Some(Rc::new(move || v.set_current_time(start))));
                }
                return;
            }
            if jumped && g.auto {
                // Sought into it on purpose: leave it playing.
                s.inner.borrow_mut().done.push(*k);
            }
            if g.kind == "credits" && binge() && s.series && !s.inner.borrow().binge_fired {
                if let Some(href) = s.next["href"].as_str().filter(|_| s.next["why"] == "episode") {
                    s.inner.borrow_mut().binge_fired = true;
                    flash("Next episode…");
                    let href = href.to_string();
                    after(1200, move || go(&href));
                    return;
                }
            }
            if let Some(b) = &btn {
                let txt = if g.kind == "credits" && s.next["href"].is_string() { if s.next["why"] == "episode" { "Next episode".to_string() } else { "Skip credits".to_string() } } else { label(&g.kind) };
                if let Some(bt) = qin(b, "button") {
                    if bt.text_content().as_deref() != Some(txt.as_str()) {
                        text(&bt, &txt);
                    }
                }
                set_hidden(b, false);
            }
        }
        None => {
            if let Some(b) = &btn {
                set_hidden(b, true);
            }
        }
    }
    // Warm the next video's start once three quarters in (instant start).
    let d = s.video.duration();
    if d.is_finite() && d > 0.0 && t / d > 0.75 && !s.inner.borrow().prefetched {
        s.inner.borrow_mut().prefetched = true;
        if let Some(id) = s.next["href"].as_str().and_then(|h| h.strip_prefix("/media/")).and_then(|i| i.parse::<i64>().ok()) {
            if let Some(head) = doc().head() {
                let l = make("link", "");
                let _ = l.set_attribute("rel", "prefetch");
                let _ = l.set_attribute("href", &format!("/api/media/{id}/hls/master.m3u8?v=5"));
                let _ = head.append_child(&l);
            }
        }
    }
    follow_transcript(s, t);
}

fn skip_now(s: &Rc<State>) {
    let t = s.video.current_time();
    let Some((k, g)) = active_seg(s, t) else { return };
    s.inner.borrow_mut().done.push(k);
    if g.kind == "credits" {
        if let Some(href) = s.next["href"].as_str() {
            go(href);
            return;
        }
    }
    s.video.set_current_time(g.end);
}

// ---- even volume, night mode ----------------------------------------------------------------------
fn native_hls(s: &State) -> bool {
    // Safari plays HLS itself: its sound can't go through Web Audio (silence).
    let src = s.video.current_src();
    src.contains(".m3u8")
}

fn audio_chain(s: &State) {
    let want = pref("evenvol", true) || pref("night", false);
    if !want || s.inner.borrow().chain.is_some() || native_hls(s) {
        if let Some(c) = &s.inner.borrow().chain {
            let _ = c.ctx.resume();
        }
        return;
    }
    let Ok(ctx) = web_sys::AudioContext::new() else { return };
    let (Ok(src), Ok(gain), Ok(comp)) = (ctx.create_media_element_source(&s.video), ctx.create_gain(), ctx.create_dynamics_compressor()) else { return };
    comp.threshold().set_value(-30.0);
    comp.knee().set_value(18.0);
    comp.ratio().set_value(6.0);
    comp.attack().set_value(0.004);
    comp.release().set_value(0.25);
    let _ = src.connect_with_audio_node(&gain);
    s.inner.borrow_mut().chain = Some(Chain { ctx, src, gain, comp });
    route(s);
    set_gain(s);
}

fn route(s: &State) {
    let i = s.inner.borrow();
    let Some(c) = &i.chain else { return };
    let _ = c.gain.disconnect();
    let _ = c.comp.disconnect();
    let dest = c.ctx.destination();
    if pref("night", false) {
        let _ = c.gain.connect_with_audio_node(&c.comp);
        let _ = c.comp.connect_with_audio_node(&dest);
    } else {
        let _ = c.gain.connect_with_audio_node(&dest);
    }
    let _ = &c.src;
}

fn set_gain(s: &State) {
    let i = s.inner.borrow();
    let Some(c) = &i.chain else { return };
    let mut db = if pref("evenvol", true) { i.gain_db.unwrap_or(0.0) } else { 0.0 };
    if pref("night", false) {
        // Quiet parts (speech) up, the compressor keeps the loud ones down.
        db += 6.0;
    }
    c.gain.gain().set_value(10f32.powf(db as f32 / 20.0));
}

// ---- smart speed ----------------------------------------------------------------------------------
fn smart(s: &Rc<State>) {
    stop_every(s.inner.borrow().smart_timer);
    if !pref("smart", false) || s.inner.borrow().silences.is_empty() {
        return;
    }
    let st = s.clone();
    let h = every_handle(100, move || {
        let t = st.video.current_time();
        let inside = {
            let i = st.inner.borrow();
            let k = i.silences.partition_point(|x| x.0 <= t);
            k.checked_sub(1).map(|k| i.silences[k]).filter(|x| t < x.1 - 0.25)
        };
        let boosting = st.inner.borrow().boost.is_some();
        match (inside, boosting) {
            (Some(_), false) => {
                let rate = st.video.playback_rate();
                st.inner.borrow_mut().boost = Some((rate, t));
                st.video.set_playback_rate((rate * 2.5).min(4.0));
                class(&st.root, "wx-boost", true);
            }
            (None, true) => end_boost(&st),
            _ => {}
        }
    });
    s.inner.borrow_mut().smart_timer = h;
}

fn end_boost(s: &State) {
    let b = s.inner.borrow_mut().boost.take();
    if let Some((rate, from)) = b {
        let span = (s.video.current_time() - from).max(0.0);
        s.inner.borrow_mut().saved += span * (1.0 - 1.0 / 2.5);
        s.video.set_playback_rate(rate);
        class(&s.root, "wx-boost", false);
    }
}

// ---- creator prefs --------------------------------------------------------------------------------
/// The viewer changed speed / quality / captions: remembered for this creator (debounced).
pub(crate) fn changed(key: &str, v: Value) {
    let Some(s) = current() else { return };
    if !s.signed || s.creator <= 0 {
        return;
    }
    s.inner.borrow_mut().pending.insert(key.to_string(), v);
    cancel(s.inner.borrow().pref_timer);
    let st = s.clone();
    let h = after(1500, move || {
        let body = Value::Object(std::mem::take(&mut st.inner.borrow_mut().pending));
        let url = format!("/api/me/creator-prefs/{}", st.creator);
        spawn(async move {
            let _ = crate::util::post(&url, body).await;
        });
    });
    s.inner.borrow_mut().pref_timer = h;
}

// ---- notes ----------------------------------------------------------------------------------------
fn add_note(s: &Rc<State>) {
    if !s.signed {
        crate::util::need_login();
        return;
    }
    let at = s.video.current_time();
    let was_playing = !s.video.paused();
    let _ = s.video.pause();
    let label = crate::util::prompt(&format!("Note at {} (optional)", policy::format_time(at)));
    if was_playing {
        let _ = s.video.play();
    }
    let Some(label) = label else { return };
    let st = s.clone();
    spawn(async move {
        match crate::util::post(&format!("/api/media/{}/notes", st.id), json!({ "at": at, "label": label })).await {
            Ok(_) => {
                st.inner.borrow_mut().notes.push(Note { at, label });
                paint(&st);
                flash("Note added");
                if let Some(p) = player() {
                    p.render_menu();
                }
            }
            Err(e) => toast(&e.msg),
        }
    });
}

// ---- transcript -----------------------------------------------------------------------------------
fn transcript_button(s: &Rc<State>) {
    let Some(byline) = q(".watch .byline") else { return };
    if qin(&byline, "[data-wx-transcript]").is_some() {
        return;
    }
    let b = make("button", "btn");
    let _ = b.set_attribute("data-wx-transcript", "");
    let _ = b.set_attribute("hidden", "");
    b.set_inner_html(r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 6h14M5 10h14M5 14h9M5 18h6"/></svg>Transcript"#);
    let _ = byline.append_child(&b);
    let st = s.clone();
    on(&b, "click", move |_| toggle_transcript(&st));
}

fn toggle_transcript(s: &Rc<State>) {
    if let Some(p) = q(".wx-transcript") {
        let hide = !is_hidden(&p);
        set_hidden(&p, hide);
        return;
    }
    let Some(side) = q("aside.side") else { return };
    let panel = make("section", "wx-transcript");
    panel.set_inner_html(
        r#"<div class="side-head"><h3>Transcript</h3><button class="iconbtn sm wx-tx-close" aria-label="Close">×</button></div>
        <label class="wx-find-box"><input type="search" placeholder="Find in this video" aria-label="Find in this video" autocomplete="off"><span class="dim"></span></label>
        <div class="wx-lines"><p class="dim">Loading…</p></div>"#,
    );
    let _ = side.insert_adjacent_element("afterbegin", &panel);
    if let Some(x) = qin(&panel, ".wx-tx-close") {
        let p2 = panel.clone();
        on(&x, "click", move |_| set_hidden(&p2, true));
    }
    if let Some(list) = qin(&panel, ".wx-lines") {
        let st = s.clone();
        on(&list, "click", move |e| {
            if let Some(t) = closest(&e, "[data-t]").and_then(|b| data(&b, "t")).and_then(|t| t.parse::<f64>().ok()) {
                crate::ui::seek_current(t, true);
            }
            let _ = &st;
        });
        let st = s.clone();
        on_passive(&list, "wheel", move |_| st.inner.borrow_mut().user_scrolled = now_ms());
    }
    if let Some(inp) = qin(&panel, "input") {
        let st = s.clone();
        let timer = Rc::new(std::cell::Cell::new(0));
        on(&inp, "input", move |_| {
            cancel(timer.get());
            let st = st.clone();
            timer.set(after(150, move || find(&st)));
        });
        let st = s.clone();
        on(&inp, "keydown", move |e| {
            if e.dyn_ref::<web_sys::KeyboardEvent>().is_some_and(|k| k.key() == "Enter") {
                e.prevent_default();
                let t = st.video.current_time();
                let hits = st.inner.borrow().find.clone();
                if let Some(next) = hits.iter().copied().find(|h| *h > t + 0.5).or_else(|| hits.first().copied()) {
                    crate::ui::seek_current(next, true);
                }
            }
        });
    }
    let st = s.clone();
    spawn(async move {
        let url = st.inner.borrow().transcript_url.clone();
        let Ok(v) = crate::util::get(&url).await else { return };
        let lines: Vec<(f64, f64, String)> = v["segments"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|g| Some((g["start"].as_f64()?, g["end"].as_f64()?, g["text"].as_str()?.trim().to_string())))
            .filter(|l| !l.2.is_empty())
            .collect();
        let html: String = lines.iter().enumerate().map(|(k, (a, _, t))| format!(r#"<button class="wx-line" data-t="{a}" data-k="{k}"><span>{}</span>{}</button>"#, policy::format_time(*a), esc(t))).collect();
        if let Some(list) = q(".wx-transcript .wx-lines") {
            list.set_inner_html(if html.is_empty() { r#"<p class="dim">No transcript for this video.</p>"# } else { &html });
        }
        let mut i = st.inner.borrow_mut();
        i.lines = lines;
        i.lines_loaded = true;
    });
}

fn find(s: &Rc<State>) {
    let needle = q(".wx-transcript input").and_then(|i| i.dyn_into::<HtmlInputElement>().ok()).map(|i| i.value().trim().to_lowercase()).unwrap_or_default();
    let hits: Vec<f64> = if needle.chars().count() < 2 { Vec::new() } else { s.inner.borrow().lines.iter().filter(|l| l.2.to_lowercase().contains(&needle)).map(|l| l.0).collect() };
    if let Some(c) = q(".wx-find-box span") {
        text(&c, &if needle.chars().count() < 2 { String::new() } else { format!("{} match{}", hits.len(), if hits.len() == 1 { "" } else { "es" }) });
    }
    for l in qall(".wx-transcript .wx-line") {
        let hit = needle.chars().count() >= 2 && l.text_content().unwrap_or_default().to_lowercase().contains(&needle);
        class(&l, "hit", hit);
    }
    s.inner.borrow_mut().find = hits;
    paint(s);
}

fn follow_transcript(s: &State, t: f64) {
    let (k, scrolled) = {
        let i = s.inner.borrow();
        if !i.lines_loaded || i.lines.is_empty() {
            return;
        }
        let k = i.lines.partition_point(|l| l.0 <= t).checked_sub(1);
        if k == i.line_on {
            return;
        }
        (k, now_ms() - i.user_scrolled < 4000.0)
    };
    s.inner.borrow_mut().line_on = k;
    if let Some(old) = q(".wx-transcript .wx-line.on") {
        class(&old, "on", false);
    }
    let Some(k) = k else { return };
    if let Some(l) = q(&format!(".wx-transcript .wx-line[data-k=\"{k}\"]")) {
        class(&l, "on", true);
        if !scrolled && q(".wx-transcript").is_some_and(|p| !is_hidden(&p)) {
            if let (Some(list), Some(h)) = (q(".wx-transcript .wx-lines"), l.dyn_ref::<web_sys::HtmlElement>()) {
                list.set_scroll_top((h.offset_top() - 60).max(0));
            }
        }
    }
}

// ---- swipe volume (phones) ------------------------------------------------------------------------
fn swipe_volume(s: &Rc<State>) {
    let start: Rc<RefCell<Option<(f64, f64, f64, bool)>>> = Rc::new(RefCell::new(None));
    {
        let (st, start) = (s.clone(), start.clone());
        on_passive(&s.root, "touchstart", move |e| {
            let Some(t) = e.dyn_ref::<TouchEvent>().and_then(|t| t.touches().get(0)) else { return };
            let r = st.root.get_bounding_client_rect();
            let right = (t.client_x() as f64) > r.left() + r.width() / 2.0;
            let inside_ui = closest(&e, ".nyxp-ui, .nyxp-menu, .wx-skip, .nyxp-next").is_some();
            *start.borrow_mut() = (right && !inside_ui).then(|| (t.client_x() as f64, t.client_y() as f64, st.video.volume(), false));
        });
    }
    {
        let (st, start) = (s.clone(), start.clone());
        on(&s.root, "touchmove", move |e| {
            let Some(t) = e.dyn_ref::<TouchEvent>().and_then(|t| t.touches().get(0)) else { return };
            let mut b = start.borrow_mut();
            let Some((x0, y0, v0, active)) = b.as_mut() else { return };
            let (dx, dy) = (t.client_x() as f64 - *x0, *y0 - t.client_y() as f64);
            if !*active && dy.abs() > 14.0 && dy.abs() > dx.abs() * 1.5 {
                *active = true;
            }
            if *active {
                e.prevent_default();
                let h = st.root.get_bounding_client_rect().height().max(100.0);
                let v = (*v0 + dy / (h * 0.8)).clamp(0.0, 1.0);
                st.video.set_volume(v);
                st.video.set_muted(false);
                flash(&format!("Volume {}%", (v * 100.0).round()));
            }
        });
    }
    {
        let start = start.clone();
        on_passive(&s.root, "touchend", move |_| {
            if start.borrow_mut().take().is_some_and(|b| b.3) {
                if let Some(p) = player() {
                    p.swallow_click_now();
                }
            }
        });
    }
}

// ---- keys -----------------------------------------------------------------------------------------
/// Player shortcuts this add-on owns; true if handled.
pub(crate) fn key(k: &str) -> bool {
    let Some(s) = current() else { return false };
    match k {
        "n" => {
            add_note(&s);
            true
        }
        "s" => {
            let shown = qin(&s.root, ".wx-skip").is_some_and(|b| !is_hidden(&b));
            if shown {
                skip_now(&s);
            }
            shown
        }
        "x" if !s.inner.borrow().transcript_url.is_empty() => {
            toggle_transcript(&s);
            true
        }
        _ => false,
    }
}

pub(crate) const KEYS: [(&str, &str); 3] = [("N", "Add a note at this moment"), ("S", "Skip the intro / credits / sponsor shown"), ("X", "Transcript")];

// ---- menu -----------------------------------------------------------------------------------------
pub(crate) fn menu_html(s: &State) -> String {
    let i = s.inner.borrow();
    let tog = |k: &str, on_: bool, l: &str| format!(r#"<button data-t="{k}" class="nyxp-tog {}"><span>{l}</span><i></i></button>"#, if on_ { "on" } else { "" });
    let mut h = String::from(r#"<div class="nyxp-mhead">Sound</div>"#);
    if !native_hls(s) {
        h.push_str(&tog("wx-evenvol", pref("evenvol", true), if i.gain_db.is_some() { "Even volume" } else { "Even volume (measuring…)" }));
        h.push_str(&tog("wx-night", pref("night", false), "Night mode (quiet loud parts)"));
    }
    if !i.silences.is_empty() {
        let saved = if i.saved >= 1.0 { format!(" · saved {}", policy::format_time(i.saved)) } else { String::new() };
        h.push_str(&tog("wx-smart", pref("smart", false), &format!("Smart speed (skip silences){saved}")));
    }
    h.push_str(&tog("wx-audioonly", pref("audioonly", false), "Audio only"));
    h.push_str(r#"<div class="nyxp-mhead">Watching</div>"#);
    h.push_str(&tog("wx-saver", data_saver(), "Data saver (480p max)"));
    if i.segs.iter().any(|g| !matches!(g.kind.as_str(), "intro" | "recap" | "credits")) {
        h.push_str(&tog("wx-sb", pref("sb", true), "Skip sponsors automatically"));
    }
    if s.series {
        h.push_str(&tog("wx-binge", binge(), "Binge (next episode right away)"));
    }
    if s.signed {
        h.push_str(r#"<button data-t="wx-note"><span>Add a note here (N)</span></button>"#);
        if !i.notes.is_empty() {
            h.push_str(&format!(
                r#"<div class="nyxp-chlist">{}</div>"#,
                i.notes.iter().map(|n| format!(r#"<button data-t="wx-seek-{}"><span>{}</span>{}</button>"#, n.at, policy::format_time(n.at), esc(if n.label.is_empty() { "Note" } else { &n.label }))).collect::<String>()
            ));
        }
        h.push_str(r#"<button data-t="wx-watched"><span>Mark as watched</span></button>"#);
    }
    // Captions: the translated track and the look.
    match i.translation["status"].as_str() {
        Some("ready") => h.push_str(&tog("wx-translated", translated_showing(s), "Captions in English (translated)")),
        Some("available") | Some("failed") if s.signed => h.push_str(&format!(r#"<button data-t="wx-translate"><span>Translate captions to English (from {})</span></button>"#, esc(i.translation["from_label"].as_str().unwrap_or("another language")))),
        Some("queued") => h.push_str(r#"<button data-t="wx-noop" disabled><span>Translating captions…</span></button>"#),
        _ => {}
    }
    let style = pref_s("ccstyle", "default");
    h.push_str(&format!(
        r#"<div class="nyxp-mhead">Caption style</div><div class="nyxp-speeds">{}</div>"#,
        [("default", "Default"), ("outline", "Outline"), ("yellow", "Yellow"), ("box", "Boxed")].iter().map(|(k, l)| format!(r#"<button data-t="wx-cc-{k}" class="{}">{l}</button>"#, if style == *k { "on" } else { "" })).collect::<String>()
    ));
    h
}

fn translated_showing(s: &State) -> bool {
    let Some(list) = s.video.text_tracks() else { return false };
    (0..list.length()).filter_map(|k| list.get(k)).any(|t| t.language() == "en-x" && t.mode() == web_sys::TextTrackMode::Showing)
}

fn show_translated(s: &State, on_: bool) {
    let Some(list) = s.video.text_tracks() else { return };
    for k in 0..list.length() {
        if let Some(t) = list.get(k) {
            let mine = t.language() == "en-x";
            if mine {
                t.set_mode(if on_ { web_sys::TextTrackMode::Showing } else { web_sys::TextTrackMode::Hidden });
            } else if on_ {
                t.set_mode(web_sys::TextTrackMode::Hidden);
            }
        }
    }
}

/// A menu entry was picked; true if it was one of ours.
pub(crate) fn menu_action(name: &str) -> bool {
    let Some(s) = current() else { return false };
    let Some(rest) = name.strip_prefix("wx-") else { return false };
    match rest {
        "evenvol" | "night" => {
            let on_ = !pref(rest, rest == "evenvol");
            set_pref(rest, on_);
            if s.inner.borrow().chain.is_none() {
                audio_chain(&s);
            }
            route(&s);
            set_gain(&s);
            flash(match (rest, on_) {
                ("evenvol", true) => "Even volume on",
                ("evenvol", false) => "Even volume off",
                (_, true) => "Night mode on",
                _ => "Night mode off",
            });
        }
        "smart" => {
            let on_ = !pref("smart", false);
            set_pref("smart", on_);
            if on_ {
                smart(&s);
            } else {
                stop_every(s.inner.borrow().smart_timer);
                end_boost(&s);
            }
            flash(if on_ { "Smart speed on" } else { "Smart speed off" });
        }
        "audioonly" => set_audio_only(&s, !pref("audioonly", false)),
        "saver" => {
            let on_ = !data_saver();
            store_set("nyx.wx.saver", if on_ { "on" } else { "off" });
            if let Some(p) = player() {
                p.apply_saver(on_);
            }
            flash(if on_ { "Data saver on" } else { "Data saver off" });
        }
        "sb" => {
            let on_ = !pref("sb", true);
            set_pref("sb", on_);
            for g in s.inner.borrow_mut().segs.iter_mut().filter(|g| !matches!(g.kind.as_str(), "intro" | "recap" | "credits")) {
                g.auto = on_ && matches!(g.kind.as_str(), "sponsor" | "selfpromo" | "interaction");
            }
            flash(if on_ { "Sponsors skipped" } else { "Sponsors shown" });
        }
        "binge" => {
            let on_ = !binge();
            set_pref("binge", on_);
            for b in qall("[data-binge]") {
                crate::util::set_checked(&b, on_);
            }
            flash(if on_ { "Binge on" } else { "Binge off" });
        }
        "note" => add_note(&s),
        "watched" => {
            let id = s.id;
            spawn(async move {
                if crate::util::post(&format!("/api/media/{id}/watched"), json!({})).await.is_ok() {
                    flash("Marked as watched");
                }
            });
        }
        "translated" => {
            let on_ = !translated_showing(&s);
            show_translated(&s, on_);
            flash(if on_ { "English captions" } else { "Captions off" });
        }
        "translate" => request_translation(&s),
        r if r.starts_with("seek-") => {
            if let Ok(t) = r[5..].parse::<f64>() {
                crate::ui::seek_current(t, true);
            }
        }
        r if r.starts_with("cc-") => {
            let style = &r[3..];
            store_set("nyx.wx.ccstyle", style);
            let _ = s.root.set_attribute("data-ccstyle", style);
        }
        _ => {}
    }
    true
}

fn set_audio_only(s: &Rc<State>, on_: bool) {
    set_pref("audioonly", on_);
    class(&s.root, "wx-audio-only", on_);
    if let Some(p) = player() {
        p.audio_only(on_, &s.inner.borrow().audio_only_url);
    }
    flash(if on_ { "Audio only" } else { "Video back on" });
}

fn request_translation(s: &Rc<State>) {
    let st = s.clone();
    spawn(async move {
        match crate::util::post(&format!("/api/media/{}/captions/translate{}", st.id, st.qs), json!({})).await {
            Ok(v) => {
                st.inner.borrow_mut().translation = v.clone();
                if v["status"] == "ready" {
                    add_translated_track(&st);
                    show_translated(&st, true);
                } else {
                    toast("Translating the captions. They'll appear in the menu when they're ready.");
                    poll_translation(st.clone(), 0);
                }
                if let Some(p) = player() {
                    p.render_menu();
                }
            }
            Err(e) => toast(&e.msg),
        }
    });
}

fn poll_translation(s: Rc<State>, n: u32) {
    if n > 40 || current().is_none_or(|c| !Rc::ptr_eq(&c, &s)) {
        return;
    }
    after(30_000, move || {
        let st = s.clone();
        spawn(async move {
            let Ok(x) = crate::util::get(&format!("/api/media/{}/playback-extras{}", st.id, st.qs)).await else { return };
            st.inner.borrow_mut().translation = x["translation"].clone();
            if x["translation"]["status"] == "ready" {
                add_translated_track(&st);
                if let Some(p) = player() {
                    p.render_menu();
                    p.flash("English captions ready");
                }
            } else if x["translation"]["status"] == "queued" {
                poll_translation(st, n + 1);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saver_picks_480_or_below() {
        let names: Vec<String> = ["1080p (original)", "720p", "480p", "360p"].iter().map(|s| s.to_string()).collect();
        assert_eq!(saver_quality(&names).as_deref(), Some("480p"));
        // Nyx Origin has no size in its name: never picked by a cap.
        let names: Vec<String> = ["Nyx Origin", "720p", "360p", "144p"].iter().map(|s| s.to_string()).collect();
        assert_eq!(saver_quality(&names).as_deref(), Some("360p"));
        assert_eq!(cap_quality(&names, 720).as_deref(), Some("720p"));
        let names: Vec<String> = ["1080p", "720p"].iter().map(|s| s.to_string()).collect();
        assert_eq!(saver_quality(&names), None);
    }
}
