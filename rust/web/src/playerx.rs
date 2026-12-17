//! More for the video player (2026-12-17):
//!
//! - Sleep timer: a moon button cycles Off → end of this video → 15 → 30 →
//!   60 minutes; the sound fades over the last 10 seconds, then it pauses.
//! - Zoom: pinch on phones, Ctrl + wheel on computers, drag to look around
//!   while zoomed; "Reset zoom" puts it back.
//! - Cast / AirPlay: the browser's Remote Playback (Chrome, Android, Safari's
//!   AirPlay picker). Streams played through Media Source can't be cast, so
//!   the button switches to the stored file first.
//! - Hold for 2× on phones: press and hold the picture; letting go goes
//!   back to the speed it was.
//! - Back a little after a break: resuming a video last watched over an hour
//!   ago starts 8 seconds earlier.
//! - The next video (Up next) is warmed in the last 25 seconds (`warm.rs`).

use crate::dom::*;
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlVideoElement};

const LAST_KEY: &str = "nyx.player.last-watched";

/// Where to resume after a break: 8 s earlier when this video was last
/// watched over an hour ago (or never recorded here).
pub fn after_break(id: i64, at: f64) -> f64 {
    let map: Value = store_get(LAST_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let last = map[id.to_string()].as_f64().unwrap_or(0.0);
    if at > 30.0 && (last == 0.0 || js_sys::Date::now() - last > 3600.0 * 1000.0) { (at - 8.0).max(0.0) } else { at }
}

fn note_watched(id: i64) {
    let mut map: serde_json::Map<String, Value> = store_get(LAST_KEY).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    map.insert(id.to_string(), Value::from(js_sys::Date::now()));
    if map.len() > 300 {
        let mut by_age: Vec<(String, f64)> = map.iter().map(|(k, v)| (k.clone(), v.as_f64().unwrap_or(0.0))).collect();
        by_age.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (k, _) in by_age.iter().take(map.len() - 300) {
            map.remove(k);
        }
    }
    store_set(LAST_KEY, &Value::Object(map).to_string());
}

/// The next video's master playlist, from its thumbnail link (same access token).
fn next_master(next: &Value) -> Option<String> {
    let href = next["href"].as_str()?;
    let id = href.strip_prefix("/media/")?.split(['?', '#']).next()?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let access = next["thumb"].as_str().and_then(|t| t.split_once('?')).and_then(|(_, q)| q.split('&').find(|p| p.starts_with("access="))).map(|a| format!("?{a}")).unwrap_or_default();
    Some(format!("/api/media/{id}/hls/master.m3u8{access}"))
}

fn bubble(root: &Element, msg: &str) {
    let b = qin(root, ".nyxp-xbubble").unwrap_or_else(|| {
        let b = make("div", "nyxp-xbubble");
        let _ = root.append_child(&b);
        b
    });
    text(&b, msg);
    set_hidden(&b, false);
    let b2 = b.clone();
    after(1600, move || set_hidden(&b2, true));
}

pub fn attach(root: &Element, v: &HtmlVideoElement, o: &Value) {
    let id = o["id"].as_i64().unwrap_or(0);
    {
        let v2 = v.clone();
        on(v, "pause", move |_| {
            if v2.current_time() > 5.0 {
                note_watched(id);
            }
        });
    }
    on(&win(), "pagehide", move |_| note_watched(id));
    // Warm the next video near the end.
    if let Some(m) = next_master(&o["next"]) {
        let (v2, done) = (v.clone(), Rc::new(Cell::new(false)));
        on(v, "timeupdate", move |_| {
            let d = v2.duration();
            if !done.get() && d.is_finite() && d > 40.0 && d - v2.current_time() < 25.0 {
                done.set(true);
                crate::warm::video(&m);
            }
        });
    }
    watching_now(id, v);
    sleep_timer(root, v);
    cast(root, v, o["direct"].as_str().map(str::to_string));
    zoom(root, v);
    hold_fast(root, v);
}

// ---- sleep timer ----------------------------------------------------------------------------------------

const MOON: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path fill="currentColor" d="M20.7 14.2A8.5 8.5 0 0 1 9.8 3.3a8.5 8.5 0 1 0 10.9 10.9z"/></svg>"#;
const CAST: &str = r#"<svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true"><path fill="none" stroke="currentColor" stroke-width="2" d="M3 18a3 3 0 0 1 3 3M3 14a7 7 0 0 1 7 7M3 10a11 11 0 0 1 11 11M3 6V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-3"/></svg>"#;

fn row_button(root: &Element, cls: &str, label: &str, svg: &str) -> Option<Element> {
    let row = qin(root, ".nyxp-row")?;
    let b = make("button", cls);
    let _ = b.set_attribute("type", "button");
    let _ = b.set_attribute("aria-label", label);
    let _ = b.set_attribute("title", label);
    b.set_inner_html(svg);
    let before = qin(root, "[data-a=pip]");
    let _ = row.insert_before(&b, before.as_ref().map(|e| e.unchecked_ref::<web_sys::Node>()));
    Some(b)
}

fn sleep_timer(root: &Element, v: &HtmlVideoElement) {
    let Some(b) = row_button(root, "nyxp-sleep", "Sleep timer", MOON) else { return };
    // 0 off, -1 end of video, else minutes.
    let mode = Rc::new(Cell::new(0i32));
    let deadline = Rc::new(Cell::new(0.0f64));
    let base_volume = Rc::new(Cell::new(1.0f64));
    {
        let (mode, deadline, root2, b2, v2, base) = (mode.clone(), deadline.clone(), root.clone(), b.clone(), v.clone(), base_volume.clone());
        on(&b, "click", move |e| {
            e.stop_propagation();
            let next = match mode.get() {
                0 => -1,
                -1 => 15,
                15 => 30,
                30 => 60,
                _ => 0,
            };
            mode.set(next);
            if next == 0 {
                v2.set_volume(base.get());
            }
            deadline.set(if next > 0 { js_sys::Date::now() + next as f64 * 60_000.0 } else { 0.0 });
            base.set(v2.volume());
            class(&b2, "on", next != 0);
            // Up next stays off while "end of this video" is set (ui.rs checks this).
            if next == -1 {
                let _ = root2.set_attribute("data-sleep-end", "1");
            } else {
                let _ = root2.remove_attribute("data-sleep-end");
            }
            bubble(&root2, &match next {
                0 => "Sleep timer off".to_string(),
                -1 => "Stops at the end of this video".to_string(),
                m => format!("Stops in {m} minutes"),
            });
        });
    }
    // Paused during the fade: the volume goes back to where it was.
    {
        let (v3, base, mode) = (v.clone(), base_volume.clone(), mode.clone());
        on(v, "pause", move |_| {
            if mode.get() != 0 && (v3.volume() - base.get()).abs() > 0.01 {
                v3.set_volume(base.get());
            }
        });
    }
    let v2 = v.clone();
    let (mode2, deadline2, root2) = (mode.clone(), deadline.clone(), root.clone());
    every(1000, move || {
        let m = mode2.get();
        if m == 0 || v2.paused() {
            return;
        }
        let left = if m == -1 {
            let d = v2.duration();
            if !d.is_finite() {
                return;
            }
            (d - v2.current_time()) / v2.playback_rate().max(0.1)
        } else {
            (deadline2.get() - js_sys::Date::now()) / 1000.0
        };
        if left <= 10.0 {
            v2.set_volume(base_volume.get() * (left / 10.0).clamp(0.0, 1.0));
        }
        if left <= 0.5 {
            let _ = v2.pause();
            v2.set_volume(base_volume.get());
            mode2.set(0);
            let _ = root2.remove_attribute("data-sleep-end");
            if let Some(b) = qin(&root2, ".nyxp-sleep") {
                class(&b, "on", false);
            }
            bubble(&root2, "Sleep timer: paused");
        }
    });
}

// ---- cast -----------------------------------------------------------------------------------------------

fn cast(root: &Element, v: &HtmlVideoElement, direct: Option<String>) {
    let remote = js_sys::Reflect::get(v, &"remote".into()).ok().filter(|r| !r.is_undefined() && !r.is_null());
    let airplay = js_sys::Reflect::has(v, &"webkitShowPlaybackTargetPicker".into()).unwrap_or(false);
    if remote.is_none() && !airplay {
        return;
    }
    let Some(b) = row_button(root, "nyxp-cast", "Cast", CAST) else { return };
    let (v2, root2) = (v.clone(), root.clone());
    on(&b, "click", move |e| {
        e.stop_propagation();
        // A Media Source stream can't leave the browser: play the file instead.
        if v2.src().starts_with("blob:") {
            let native_hls = !v2.can_play_type("application/vnd.apple.mpegurl").is_empty();
            match &direct {
                _ if direct.as_deref().is_some_and(|u| u.starts_with('/') || u.starts_with("https://")) || native_hls => {
                    // The player stops its stream and plays the file, or hands
                    // the stream to the browser's own HLS (ui.rs `nyxp:direct`).
                    if let Ok(ev) = web_sys::CustomEvent::new("nyxp:direct") {
                        let _ = root2.dispatch_event(&ev);
                    }
                    let _ = js_sys::Reflect::set(&v2, &"disableRemotePlayback".into(), &false.into());
                    bubble(&root2, if direct.is_some() { "Switched to the original file for casting. Press Cast again." } else { "Ready to cast. Press Cast again." });
                    return;
                }
                _ => {
                    bubble(&root2, "This video can't be cast from the browser.");
                    return;
                }
            }
        }
        if airplay {
            if let Ok(f) = js_sys::Reflect::get(&v2, &"webkitShowPlaybackTargetPicker".into()).and_then(|f| f.dyn_into::<js_sys::Function>()) {
                let _ = f.call0(&v2);
            }
            return;
        }
        if let Some(r) = js_sys::Reflect::get(&v2, &"remote".into()).ok() {
            if let Ok(prompt) = js_sys::Reflect::get(&r, &"prompt".into()).and_then(|f| f.dyn_into::<js_sys::Function>()) {
                if let Ok(p) = prompt.call0(&r) {
                    if let Ok(p) = p.dyn_into::<js_sys::Promise>() {
                        let root3 = root2.clone();
                        spawn(async move {
                            if wasm_bindgen_futures::JsFuture::from(p).await.is_err() {
                                bubble(&root3, "No cast devices found.");
                            }
                        });
                    }
                }
            }
        }
    });
}

// ---- zoom -----------------------------------------------------------------------------------------------

struct Zoom {
    scale: Cell<f64>,
    x: Cell<f64>,
    y: Cell<f64>,
    pinch: Cell<Option<(f64, f64)>>,
    drag: Cell<Option<(f64, f64)>>,
}

fn apply(v: &HtmlVideoElement, z: &Zoom, root: &Element) {
    let s = z.scale.get();
    if s <= 1.01 {
        z.scale.set(1.0);
        z.x.set(0.0);
        z.y.set(0.0);
        let _ = v.style().remove_property("transform");
    } else {
        // Keep the picture covering the frame while panning.
        let (w, h) = (v.client_width() as f64, v.client_height() as f64);
        let (mx, my) = (w * (s - 1.0) / 2.0 / s, h * (s - 1.0) / 2.0 / s);
        z.x.set(z.x.get().clamp(-mx, mx));
        z.y.set(z.y.get().clamp(-my, my));
        let _ = v.style().set_property("transform", &format!("scale({s:.3}) translate({:.1}px, {:.1}px)", z.x.get(), z.y.get()));
    }
    class(root, "zoomed", s > 1.01);
    if let Some(r) = qin(root, ".nyxp-unzoom") {
        set_hidden(&r, s <= 1.01);
    }
}

fn touch_dist(t: &web_sys::TouchEvent) -> Option<f64> {
    let l = t.touches();
    if l.length() != 2 {
        return None;
    }
    let (a, b) = (l.get(0)?, l.get(1)?);
    Some(((a.client_x() - b.client_x()) as f64).hypot((a.client_y() - b.client_y()) as f64))
}

fn zoom(root: &Element, v: &HtmlVideoElement) {
    let z = Rc::new(Zoom { scale: Cell::new(1.0), x: Cell::new(0.0), y: Cell::new(0.0), pinch: Cell::new(None), drag: Cell::new(None) });
    let reset = make("button", "nyxp-unzoom");
    let _ = reset.set_attribute("type", "button");
    text(&reset, "Reset zoom");
    set_hidden(&reset, true);
    let _ = root.append_child(&reset);
    {
        let (z, v2, root2) = (z.clone(), v.clone(), root.clone());
        on(&reset, "click", move |e| {
            e.stop_propagation();
            z.scale.set(1.0);
            apply(&v2, &z, &root2);
        });
    }
    {
        let (z, v2, root2) = (z.clone(), v.clone(), root.clone());
        on(v, "emptied", move |_| {
            z.scale.set(1.0);
            apply(&v2, &z, &root2);
        });
    }
    // Ctrl / Cmd + wheel (also what trackpad pinches send).
    {
        let (z, v2, root2) = (z.clone(), v.clone(), root.clone());
        on(root, "wheel", move |e| {
            let Some(w) = e.dyn_ref::<web_sys::WheelEvent>() else { return };
            if !(w.ctrl_key() || w.meta_key()) {
                return;
            }
            e.prevent_default();
            z.scale.set((z.scale.get() * (-w.delta_y() / 300.0).exp()).clamp(1.0, 5.0));
            apply(&v2, &z, &root2);
        });
    }
    // Two-finger pinch.
    {
        let z = z.clone();
        on(root, "touchstart", move |e| {
            if let Some(t) = e.dyn_ref::<web_sys::TouchEvent>() {
                if let Some(d) = touch_dist(t) {
                    z.pinch.set(Some((d, z.scale.get())));
                }
            }
        });
    }
    {
        let (z, v2, root2) = (z.clone(), v.clone(), root.clone());
        on(root, "touchmove", move |e| {
            let Some(t) = e.dyn_ref::<web_sys::TouchEvent>() else { return };
            if let (Some((d0, s0)), Some(d)) = (z.pinch.get(), touch_dist(t)) {
                e.prevent_default();
                z.scale.set((s0 * d / d0.max(1.0)).clamp(1.0, 5.0));
                apply(&v2, &z, &root2);
            }
        });
    }
    {
        let z = z.clone();
        on(root, "touchend", move |_| z.pinch.set(None));
    }
    // Drag to look around while zoomed (mouse / pen; one finger on touch).
    {
        let z = z.clone();
        on(v, "pointerdown", move |e| {
            if z.scale.get() > 1.01 {
                if let Some(p) = e.dyn_ref::<web_sys::PointerEvent>() {
                    z.drag.set(Some((p.client_x() as f64, p.client_y() as f64)));
                }
            }
        });
    }
    {
        let (z, v2, root2) = (z.clone(), v.clone(), root.clone());
        on(v, "pointermove", move |e| {
            let (Some((x0, y0)), Some(p)) = (z.drag.get(), e.dyn_ref::<web_sys::PointerEvent>()) else { return };
            if z.pinch.get().is_some() {
                return;
            }
            let (x, y) = (p.client_x() as f64, p.client_y() as f64);
            let s = z.scale.get();
            z.x.set(z.x.get() + (x - x0) / s);
            z.y.set(z.y.get() + (y - y0) / s);
            z.drag.set(Some((x, y)));
            apply(&v2, &z, &root2);
        });
    }
    for ev in ["pointerup", "pointercancel", "pointerleave"] {
        let z = z.clone();
        on(v, ev, move |_| z.drag.set(None));
    }
}

// ---- hold for 2x (touch) --------------------------------------------------------------------------------

fn hold_fast(root: &Element, v: &HtmlVideoElement) {
    let timer = Rc::new(Cell::new(0));
    let start: Rc<Cell<Option<(i32, i32)>>> = Rc::new(Cell::new(None));
    let prev: Rc<RefCell<Option<f64>>> = Rc::new(RefCell::new(None));
    {
        let (timer, start, prev, v2, root2) = (timer.clone(), start.clone(), prev.clone(), v.clone(), root.clone());
        on_passive(root, "touchstart", move |e| {
            let Some(t) = e.dyn_ref::<web_sys::TouchEvent>() else { return };
            // Only one finger, on the picture (not the controls), while playing.
            if t.touches().length() != 1 || closest(&e, ".nyxp-ui, .nyxp-menu, button").is_some() || v2.paused() {
                cancel(timer.get());
                return;
            }
            let Some(p) = t.touches().get(0) else { return };
            start.set(Some((p.client_x(), p.client_y())));
            let (prev, v3, root3) = (prev.clone(), v2.clone(), root2.clone());
            timer.set(after(500, move || {
                *prev.borrow_mut() = Some(v3.playback_rate());
                v3.set_playback_rate(2.0);
                class(&root3, "fast2x", true);
                bubble(&root3, "2× while held");
            }));
        });
    }
    {
        let (timer, start) = (timer.clone(), start.clone());
        on_passive(root, "touchmove", move |e| {
            let (Some((x0, y0)), Some(t)) = (start.get(), e.dyn_ref::<web_sys::TouchEvent>()) else { return };
            if let Some(p) = t.touches().get(0) {
                if (p.client_x() - x0).abs() > 12 || (p.client_y() - y0).abs() > 12 {
                    cancel(timer.get());
                }
            }
        });
    }
    for ev in ["touchend", "touchcancel"] {
        let (timer, prev, v2, root2, start) = (timer.clone(), prev.clone(), v.clone(), root.clone(), start.clone());
        on(root, ev, move |e| {
            cancel(timer.get());
            start.set(None);
            if let Some(r) = prev.borrow_mut().take() {
                v2.set_playback_rate(r);
                class(&root2, "fast2x", false);
                // The lift shouldn't also count as a tap (pause).
                e.prevent_default();
            }
        });
    }
}

// ---- watching now ---------------------------------------------------------------------------------------

/// "N watching now" next to the views while this video plays (a heartbeat
/// every 30 s; shown from 2 viewers up).
fn watching_now(id: i64, v: &HtmlVideoElement) {
    if id <= 0 {
        return;
    }
    let beat = {
        let v = v.clone();
        move || {
            let playing = !v.paused();
            crate::dom::spawn(async move {
                let Ok(r) = crate::util::post(&format!("/api/media/{id}/presence"), serde_json::json!({ "playing": playing })).await else { return };
                let n = r["watching"].as_i64().unwrap_or(0);
                let el = q("#watching-now").or_else(|| {
                    let anchor = q("section.theatre + .ctx-nav, section.theatre")?;
                    let el = make("p", "watching-now dim small");
                    let _ = el.set_attribute("id", "watching-now");
                    let _ = anchor.parent_element()?.insert_before(&el, anchor.next_sibling().as_ref());
                    Some(el)
                });
                if let Some(el) = el {
                    set_hidden(&el, n < 2);
                    text(&el, &format!("● {n} watching now"));
                }
            });
        }
    };
    let b1 = beat.clone();
    let started = Rc::new(Cell::new(false));
    on(v, "playing", move |_| {
        if !started.replace(true) {
            b1();
        }
    });
    let v2 = v.clone();
    every(30_000, move || {
        if !v2.paused() {
            beat();
        }
    });
}
