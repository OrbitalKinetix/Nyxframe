//! Night Gallery (`/night-gallery`): the deck (order, diptychs, motions)
//! comes from the server; this crossfades the slides, runs the clock, the
//! controls and the keyboard, and keeps the screen awake.

use crate::dom::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, KeyboardEvent, TouchEvent};

const SPEEDS: [i32; 5] = [6, 12, 20, 40, 90];
const MOONS: [&str; 8] = ["🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"];
const SYNODIC: f64 = 29.530588853;

struct G {
    stage: Element,
    deck: RefCell<Value>,
    at: Cell<usize>,
    count: Cell<usize>,
    speed: Cell<i32>,
    playing: Cell<bool>,
    timer: Cell<i32>,
    started: Cell<f64>,
    remaining: Cell<f64>,
    title: RefCell<String>,
    lock: RefCell<Option<JsValue>>,
}

fn body() -> Element {
    doc().body().expect("body").into()
}

pub fn start() {
    let b = body();
    if !has_class(&b, "nightgallery") {
        return;
    }
    let Some(stage) = q(".ng-stage") else { return };
    let speed = store_get("nyx.ng.speed").and_then(|s| s.parse().ok()).filter(|s| SPEEDS.contains(s)).unwrap_or(12);
    class(&b, "ng-noclock", store_get("nyx.ng.clock").as_deref() == Some("false"));
    class(&b, "ng-noinfo", store_get("nyx.ng.info").as_deref() == Some("false"));
    let g = Rc::new(G {
        stage,
        deck: RefCell::new(Value::Null),
        at: Cell::new(0),
        count: Cell::new(0),
        speed: Cell::new(speed),
        playing: Cell::new(true),
        timer: Cell::new(0),
        started: Cell::new(0.0),
        remaining: Cell::new(0.0),
        title: RefCell::new(String::new()),
        lock: RefCell::new(None),
    });
    if let Some(sb) = q("[data-ng=speed]") {
        text(&sb, &format!("{speed}s"));
    }
    tick_clock();
    every(15_000, tick_clock);
    controls(&g);
    beat_sync(&g);
    wake(&g);
    let g2 = g.clone();
    on(&doc(), "visibilitychange", move |_| {
        if doc().visibility_state() == web_sys::VisibilityState::Visible && g2.playing.get() {
            wake(&g2);
        }
    });
    let g2 = g.clone();
    spawn(async move { load(g2).await });
}

async fn load(g: Rc<G>) {
    let b = body();
    let query = data(&b, "query").filter(|q| !q.is_empty()).map(|q| format!("{q}&")).unwrap_or_default();
    let w = win();
    let landscape = w.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(1.0) >= w.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0);
    match fetch_json("GET", &format!("/api/night-gallery?{query}landscape={}", if landscape { 1 } else { 0 }), None, false).await {
        Ok(d) if d["slides"].as_array().is_some_and(|s| !s.is_empty()) => {
            g.count.set(d["slides"].as_array().map_or(0, |s| s.len()));
            *g.title.borrow_mut() = d["title"].as_str().unwrap_or("").to_string();
            *g.deck.borrow_mut() = d;
            show(&g, 0);
        }
        other => {
            if let Some(e) = q(".ng-empty") {
                set_hidden(&e, false);
                if let (Err(msg), Some(p)) = (other, qin(&e, "p")) {
                    text(&p, &msg);
                }
            }
        }
    }
}

fn show(g: &Rc<G>, k: isize) {
    let n = g.count.get();
    if n == 0 {
        return;
    }
    let at = k.rem_euclid(n as isize) as usize;
    g.at.set(at);
    let deck = g.deck.borrow();
    let slide = &deck["slides"][at];
    let items: Vec<&Value> = slide["items"].as_array().into_iter().flatten().filter_map(|i| deck["items"].get(i.as_u64()? as usize)).collect();
    let Some(first) = items.first() else { return };
    let el = make("div", &format!("ng-slide {}{}", slide["motion"].as_str().unwrap_or("zoom-in"), if items.len() > 1 { " pair" } else { "" }));
    style(&el, "--ng-bg", first["color"].as_str().unwrap_or("#000"));
    style(&el, "--ng-dur", &format!("{}s", g.speed.get() + 2));
    let src = |m: &Value| esc(m["src"].as_str().unwrap_or(""));
    el.set_inner_html(&format!(
        r#"<div class="ng-back" style="background-image:url('{}')"></div><div class="ng-frame">{}</div>"#,
        src(first),
        items.iter().map(|m| format!(r#"<img src="{}" alt="">"#, src(m))).collect::<String>()
    ));
    // Caption.
    if let Some(kick) = q(".ng-kicker") {
        text(&kick, &format!("{} · {} / {}", g.title.borrow(), at + 1, n));
    }
    if let Some(t) = q(".ng-title") {
        t.set_inner_html(
            &items
                .iter()
                .map(|m| format!(r#"<a href="/media/{}" target="_blank" rel="noopener">{}</a>"#, m["id"].as_i64().unwrap_or(0), esc(m["title"].as_str().unwrap_or("Untitled"))))
                .collect::<Vec<_>>()
                .join("<i> · </i>"),
        );
    }
    if let Some(w) = q(".ng-who") {
        let mut who: Vec<String> = Vec::new();
        for m in &items {
            let n = m["who"].as_str().or(m["username"].as_str()).unwrap_or("").to_string();
            if !n.is_empty() && !who.contains(&n) {
                who.push(n);
            }
        }
        text(&w, &who.iter().map(|w| format!("by {w}")).collect::<Vec<_>>().join(", "));
    }
    // Preload the next slide.
    let next = &deck["slides"][(at + 1) % n];
    for i in next["items"].as_array().into_iter().flatten() {
        if let (Some(m), Ok(img)) = (deck["items"].get(i.as_u64().unwrap_or(0) as usize), web_sys::HtmlImageElement::new()) {
            img.set_src(m["src"].as_str().unwrap_or(""));
        }
    }
    drop(deck);
    // Fade in once its pictures are decoded.
    let imgs = qall_in(&el, "img");
    let left = Rc::new(Cell::new(imgs.len()));
    let go = {
        let (g, el) = (g.clone(), el.clone());
        Rc::new(move || {
            let _ = g.stage.append_child(&el);
            let e2 = el.clone();
            after(30, move || class(&e2, "on", true));
            let old: Vec<Element> = qall_in(&g.stage, ".ng-slide").into_iter().filter(|c| c != &el).collect();
            after(1800, move || old.iter().for_each(|o| o.remove()));
            arm(&g, g.speed.get() as f64 * 1000.0);
        })
    };
    for im in imgs {
        let img: web_sys::HtmlImageElement = im.clone().unchecked_into();
        let done = {
            let (left, go) = (left.clone(), go.clone());
            move || {
                left.set(left.get().saturating_sub(1));
                if left.get() == 0 {
                    go();
                }
            }
        };
        if img.complete() {
            done();
        } else {
            let d2 = Rc::new(RefCell::new(Some(done)));
            for ev in ["load", "error"] {
                let d3 = d2.clone();
                on(&img, ev, move |_| {
                    if let Some(f) = d3.borrow_mut().take() {
                        f();
                    }
                });
            }
        }
    }
}

fn progress(width: f64, ms: f64) {
    if let Some(bar) = q(".ng-progress i") {
        style(&bar, "transition", "none");
        style(&bar, "width", &format!("{width}%"));
        if ms > 0.0 {
            after(30, move || {
                style(&bar, "transition", &format!("width {ms}ms linear"));
                style(&bar, "width", "100%");
            });
        }
    }
}

/// Night Gallery steps on the beat: in the last quarter of a slide's time,
/// a beat from the background music (music.rs `nyx-beat`) moves on early.
fn beat_sync(g: &Rc<G>) {
    let g2 = g.clone();
    on(&doc(), "nyx-beat", move |_| {
        if !g2.playing.get() {
            return;
        }
        let full = g2.speed.get() as f64 * 1000.0;
        let left = g2.remaining.get() - (now_ms() - g2.started.get());
        if left > 0.0 && left < full * 0.25 {
            cancel(g2.timer.get());
            show(&g2, g2.at.get() as isize + 1);
        }
    });
}

fn arm(g: &Rc<G>, ms: f64) {
    cancel(g.timer.get());
    g.remaining.set(ms);
    g.started.set(now_ms());
    let full = g.speed.get() as f64 * 1000.0;
    if !g.playing.get() {
        progress(100.0 - ms / full * 100.0, 0.0);
        return;
    }
    progress(100.0 - ms / full * 100.0, ms);
    let g2 = g.clone();
    g.timer.set(after(ms as i32, move || show(&g2, g2.at.get() as isize + 1)));
}

fn set_playing(g: &Rc<G>, on_: bool) {
    g.playing.set(on_);
    if let Some(b) = q("[data-ng=play]") {
        text(&b, if on_ { "❚❚" } else { "▶" });
        let _ = b.set_attribute("aria-label", if on_ { "Pause" } else { "Play" });
    }
    class(&body(), "ng-paused", !on_);
    if on_ {
        arm(g, g.remaining.get().max(800.0));
        wake(g);
    } else {
        cancel(g.timer.get());
        let left = (g.remaining.get() - (now_ms() - g.started.get())).max(0.0);
        g.remaining.set(left);
        progress(100.0 - left / (g.speed.get() as f64 * 1000.0) * 100.0, 0.0);
    }
}

/// Screen Wake Lock (no web-sys binding without unstable flags: by name).
fn wake(g: &Rc<G>) {
    if g.lock.borrow().is_some() {
        return;
    }
    let nav = win().navigator();
    let Ok(wl) = js_sys::Reflect::get(&nav, &"wakeLock".into()) else { return };
    if !wl.is_object() {
        return;
    }
    let Some(p) = call(&wl, "request", &["screen".into()]).and_then(|p| p.dyn_into::<js_sys::Promise>().ok()) else { return };
    let g2 = g.clone();
    spawn(async move {
        if let Ok(lock) = wasm_bindgen_futures::JsFuture::from(p).await {
            let g3 = g2.clone();
            if let Ok(t) = lock.clone().dyn_into::<web_sys::EventTarget>() {
                on(&t, "release", move |_| {
                    *g3.lock.borrow_mut() = None;
                });
            }
            *g2.lock.borrow_mut() = Some(lock);
        }
    });
}

fn tick_clock() {
    let now = js_sys::Date::new_0();
    let locales = js_sys::Array::new();
    if let Some(t) = q(".ng-time") {
        let s = call(&now, "toLocaleTimeString", &[locales.clone().into(), obj(&[("hour", "numeric"), ("minute", "2-digit")])]).and_then(|v| v.as_string()).unwrap_or_default();
        text(&t, &s);
    }
    if let Some(d) = q(".ng-date") {
        let s = call(&now, "toLocaleDateString", &[locales.into(), obj(&[("weekday", "long"), ("month", "long"), ("day", "numeric")])]).and_then(|v| v.as_string()).unwrap_or_default();
        text(&d, &s);
    }
    if let Some(m) = q(".ng-moon") {
        text(&m, moon(now.get_time()));
    }
}

/// Moon phase emoji for a time (ms since the epoch), from a known new moon.
pub fn moon(ms: f64) -> &'static str {
    let new_moon = 947_182_440_000.0; // 2000-01-06 18:14 UTC
    let days = (ms - new_moon) / 86_400_000.0;
    let phase = days.rem_euclid(SYNODIC);
    MOONS[((phase / SYNODIC) * 8.0).round() as usize % 8]
}

fn fullscreen() {
    let d = doc();
    if d.fullscreen_element().is_some() {
        d.exit_fullscreen();
    } else if let Some(e) = d.document_element() {
        let _ = e.request_fullscreen();
    }
}

fn toggle_pref(cls: &str, key: &str) {
    let b = body();
    let off = !has_class(&b, cls);
    class(&b, cls, off);
    store_set(key, if off { "false" } else { "true" });
}

fn act(g: &Rc<G>, what: &str) {
    match what {
        "prev" => show(g, g.at.get() as isize - 1),
        "next" => show(g, g.at.get() as isize + 1),
        "play" => set_playing(g, !g.playing.get()),
        "speed" => {
            let i = SPEEDS.iter().position(|s| *s == g.speed.get()).unwrap_or(1);
            let s = SPEEDS[(i + 1) % SPEEDS.len()];
            g.speed.set(s);
            store_set("nyx.ng.speed", &s.to_string());
            if let Some(b) = q("[data-ng=speed]") {
                text(&b, &format!("{s}s"));
            }
            arm(g, s as f64 * 1000.0);
        }
        "clock" => toggle_pref("ng-noclock", "nyx.ng.clock"),
        "info" => toggle_pref("ng-noinfo", "nyx.ng.info"),
        "full" => fullscreen(),
        _ => {}
    }
}

fn controls(g: &Rc<G>) {
    let g2 = g.clone();
    on(&doc(), "click", move |e| {
        if let Some(what) = closest(&e, "[data-ng]").and_then(|b| data(&b, "ng")) {
            act(&g2, &what);
        }
    });
    let g2 = g.clone();
    on(&doc(), "keydown", move |e| {
        let Some(k) = e.dyn_ref::<KeyboardEvent>().map(|k| k.key()) else { return };
        match k.as_str() {
            " " | "k" => {
                e.prevent_default();
                act(&g2, "play");
            }
            "ArrowRight" => act(&g2, "next"),
            "ArrowLeft" => act(&g2, "prev"),
            "f" => act(&g2, "full"),
            "c" => act(&g2, "clock"),
            "i" => act(&g2, "info"),
            "Escape" if doc().fullscreen_element().is_none() => go(&data(&body(), "back").unwrap_or_else(|| "/".into())),
            _ => {}
        }
    });
    // Controls and cursor hide when the pointer rests.
    let idle = Rc::new(Cell::new(0));
    let poke = {
        let idle = idle.clone();
        move |_: web_sys::Event| {
            let b = body();
            class(&b, "ng-idle", false);
            cancel(idle.get());
            idle.set(after(2800, move || class(&b, "ng-idle", true)));
        }
    };
    for ev in ["pointermove", "pointerdown", "keydown"] {
        on(&doc(), ev, poke.clone());
    }
    poke(web_sys::Event::new("init").expect("event"));
    // Swipe on touch screens.
    let sx = Rc::new(Cell::new(f64::NAN));
    let s2 = sx.clone();
    on(&g.stage, "touchstart", move |e| {
        if let Some(t) = e.dyn_ref::<TouchEvent>().and_then(|t| t.touches().get(0)) {
            s2.set(t.client_x() as f64);
        }
    });
    let g2 = g.clone();
    on(&g.stage, "touchend", move |e| {
        let Some(t) = e.dyn_ref::<TouchEvent>().and_then(|t| t.changed_touches().get(0)) else { return };
        let dx = t.client_x() as f64 - sx.get();
        sx.set(f64::NAN);
        if dx.abs() > 50.0 {
            act(&g2, if dx < 0.0 { "next" } else { "prev" });
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn moon_phases() {
        assert_eq!(super::moon(947_182_440_000.0), "🌑");
        // ~14.77 days later: full.
        assert_eq!(super::moon(947_182_440_000.0 + 14.77 * 86_400_000.0), "🌕");
    }
}
