//! Background music: the admin's soundtrack, shuffled by
//! `nyxframe_player::music`, playing quietly while people browse. Browsers
//! only allow sound after an interaction, so it starts on the first click /
//! key if autoplay is refused. It fades down under any video playing with
//! sound, remembers mute, and carries the track and position across pages.

use crate::dom::*;
use crate::util::*;
use nyxframe_player::music::{self, MusicQueue};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlAudioElement, HtmlVideoElement};

thread_local! {
    static STARTED: Cell<bool> = const { Cell::new(false) };
}

struct M {
    tracks: Vec<Value>,
    queue: RefCell<MusicQueue>,
    audio: HtmlAudioElement,
    btn: Element,
    muted: Cell<bool>,
    ducked: Cell<bool>,
    current: Cell<Option<usize>>,
    fade: Cell<i32>,
    waiting: Cell<bool>,
    /// The track the last "Now playing" card was for (one card per track;
    /// the track carried over from the previous page gets none).
    announced: Cell<Option<usize>>,
}

fn pref_muted() -> bool {
    store_get("nyx.player.music.muted").as_deref() == Some("true")
}

fn paint(m: &M) {
    class(&m.btn, "off", m.muted.get());
    class(&m.btn, "playing", !m.muted.get() && !m.audio.paused());
    let title = m.current.get().and_then(|i| m.tracks.get(i)).map(|t| s(t, "title").to_string()).unwrap_or_default();
    let _ = m.btn.set_attribute("title", &if m.muted.get() { "Music off".to_string() } else { format!("Now playing: {title}") });
    m.btn.set_inner_html(&format!(
        r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>{}</svg><span class="bars"><i></i><i></i><i></i></span>"#,
        if m.muted.get() { r#"<path d="M3 3l18 18"/>"# } else { "" }
    ));
}

fn fade_to(m: &Rc<M>, target: f64) {
    stop_every(m.fade.get());
    let from = m.audio.volume();
    let t0 = now_ms();
    let m2 = m.clone();
    m.fade.set(every_handle(30, move || {
        let t = (now_ms() - t0) / 1000.0;
        m2.audio.set_volume(music::fade_volume(from, target, t).clamp(0.0, 1.0));
        if t >= music::FADE_SECONDS {
            stop_every(m2.fade.get());
        }
    }));
}

fn wait_for_gesture(m: &Rc<M>) {
    if m.waiting.replace(true) {
        return;
    }
    for t in ["pointerdown", "keydown", "touchend"] {
        let m2 = m.clone();
        on_capture(&doc(), t, move |_| {
            if !m2.waiting.replace(false) {
                return;
            }
            if !m2.muted.get() {
                let _ = m2.audio.play();
                paint(&m2);
            }
        });
    }
}

fn play(m: &Rc<M>, index: usize, at: f64) {
    m.current.set(Some(index));
    m.audio.set_src(s(&m.tracks[index], "url"));
    if at > 0.0 {
        let a = m.audio.clone();
        once(&m.audio, "loadedmetadata", move |_| {
            let d = a.duration();
            a.set_current_time(at.min(if d.is_finite() { d - 1.0 } else { at }));
        });
    }
    m.audio.set_volume(if m.ducked.get() { music::DUCK_VOLUME } else { music::NORMAL_VOLUME });
    if !m.muted.get() {
        let m2 = m.clone();
        match m.audio.play() {
            Ok(p) => spawn(async move {
                if wasm_bindgen_futures::JsFuture::from(p).await.is_ok() {
                    paint(&m2);
                } else {
                    wait_for_gesture(&m2);
                }
            }),
            Err(_) => wait_for_gesture(m),
        }
    }
    paint(m);
}

/// "Now playing" card for the current track (once per track, never while
/// muted), with Skip and Mute.
fn announce(m: &Rc<M>) {
    let Some(i) = m.current.get() else { return };
    if m.muted.get() || m.announced.get() == Some(i) {
        return;
    }
    m.announced.set(Some(i));
    let title = s(&m.tracks[i], "title").to_string();
    let (skip, mute) = (m.clone(), m.clone());
    crate::notify::pop(crate::notify::Pop {
        art: crate::notify::track_art(&title),
        kicker: "Now playing".into(),
        title: if title.is_empty() { "Background music".into() } else { title },
        body: format!("Nyxframe background music · {} tracks", m.tracks.len()),
        actions: vec![
            ("Skip".into(), std::rc::Rc::new(move || next(&skip)) as std::rc::Rc<dyn Fn()>),
            ("Mute".into(), std::rc::Rc::new(move || set_muted(&mute, true))),
        ],
        key: Some("music".into()),
        ms: 6000,
        ..Default::default()
    });
}

fn set_muted(m: &Rc<M>, muted: bool) {
    m.muted.set(muted);
    store_set("nyx.player.music.muted", if muted { "true" } else { "false" });
    if muted {
        let _ = m.audio.pause();
    } else {
        let _ = m.audio.play();
    }
    paint(m);
}

fn next(m: &Rc<M>) {
    let i = m.queue.borrow_mut().next();
    if let Some(i) = i {
        play(m, i, 0.0);
    }
}

fn audible() -> bool {
    qall("video").iter().filter_map(|v| v.dyn_ref::<HtmlVideoElement>()).any(|v| !v.paused() && !v.muted() && v.volume() > 0.0)
}

pub async fn start() {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    let Ok(d) = get("/api/background-music").await else { return };
    let tracks = arr(&d["tracks"]);
    if tracks.is_empty() {
        return;
    }
    let Ok(audio) = HtmlAudioElement::new() else { return };
    audio.set_preload("auto");
    let btn = make("button", "nyx-music");
    let _ = btn.set_attribute("aria-label", "Background music");
    if let Some(b) = doc().body() {
        let _ = b.append_child(&btn);
    }
    let m = Rc::new(M {
        queue: RefCell::new(MusicQueue::new(tracks.len(), (now_ms() as u64) % 2_147_483_647)),
        tracks,
        audio,
        btn,
        muted: Cell::new(pref_muted()),
        ducked: Cell::new(false),
        current: Cell::new(None),
        fade: Cell::new(0),
        waiting: Cell::new(false),
        announced: Cell::new(None),
    });
    {
        let m2 = m.clone();
        on(&m.audio, "ended", move |_| next(&m2));
    }
    {
        let m2 = m.clone();
        on(&m.audio, "error", move |_| {
            let m3 = m2.clone();
            after(1500, move || next(&m3));
        });
    }
    for ev in ["play", "pause"] {
        let m2 = m.clone();
        on(&m.audio, ev, move |_| paint(&m2));
    }
    // A card when a new track actually starts playing (autoplay, after the
    // first click, or on track change).
    {
        let m2 = m.clone();
        on(&m.audio, "playing", move |_| announce(&m2));
    }
    {
        let m2 = m.clone();
        on(&m.btn, "click", move |e| {
            e.stop_propagation();
            let muted = !m2.muted.get();
            set_muted(&m2, muted);
        });
    }
    // Duck under any video that plays with sound.
    for ev in ["play", "pause", "ended", "volumechange"] {
        let m2 = m.clone();
        on_capture(&doc(), ev, move |e| {
            if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.tag_name() == "VIDEO") {
                let d = audible();
                if d != m2.ducked.get() {
                    m2.ducked.set(d);
                    fade_to(&m2, if d { music::DUCK_VOLUME } else { music::NORMAL_VOLUME });
                }
            }
        });
    }
    // Continue where the last page left off.
    let saved: Value = win().session_storage().ok().flatten().and_then(|s| s.get_item("nyx.music.now").ok().flatten()).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    let at = m.tracks.iter().position(|t| t["id"] == saved["id"] && !saved["id"].is_null());
    match at {
        Some(i) => {
            m.announced.set(Some(i));
            m.queue.borrow_mut().start_at(i);
            play(&m, i, saved["t"].as_f64().unwrap_or(0.0));
        }
        None => next(&m),
    }
    let m2 = m.clone();
    on(&win(), "pagehide", move |_| {
        if let Some(st) = win().session_storage().ok().flatten() {
            let id = m2.current.get().and_then(|i| m2.tracks.get(i)).map(|t| t["id"].clone()).unwrap_or(Value::Null);
            let _ = st.set_item("nyx.music.now", &json!({ "id": id, "t": m2.audio.current_time() }).to_string());
        }
    });
}
