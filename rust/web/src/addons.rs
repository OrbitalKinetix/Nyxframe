//! The player's Nocturne add-ons: replay heatmap (records this session and
//! draws the site-wide map), comment moments on the seek bar, the scene
//! strip, clip links (looping a range), the clip maker and the comment
//! shower (comments drifting across the video in full screen). `ui.rs`
//! attaches them and hands over the playback extras.

use crate::dom::*;
use nyxframe_player::{clip, endcards, heat, policy, shower};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlElement, HtmlInputElement, HtmlVideoElement};

const ICON_SCISSORS: &str = "M6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM8.1 7.5 20 18M8.1 16.5 20 6";
const ICON_CLOSE: &str = "M6 6l12 12M18 6 6 18";

fn icon(d: &str) -> String {
    format!(r#"<svg viewBox="0 0 24 24" aria-hidden="true"><path d="{d}"/></svg>"#)
}

struct Moment {
    start: f64,
    count: usize,
    text: String,
    author: String,
}

struct Scene {
    start: f64,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Default)]
struct Inner {
    tracker: heat::Tracker,
    heat_sent_once: bool,
    heat: Option<Vec<f32>>,
    moments: Vec<Moment>,
    scenes: Vec<Scene>,
    sheet: String,
    heat_painted: bool,
    moments_painted: bool,
    scenes_painted: bool,
    scene_index: Option<usize>,
    /// Looping range (a clip link, or the clip maker's preview).
    clip: Option<(f64, f64)>,
    last_t: f64,
    /// End cards imported from the YouTube source, and which are up.
    cards: Vec<endcards::EndCard>,
    cards_up: Vec<usize>,
    cards_closed: bool,
    /// Built from the page's comments the first time full screen is on.
    shower: Option<shower::Shower>,
}

pub(crate) struct State {
    root: HtmlElement,
    video: HtmlVideoElement,
    id: i64,
    qs: String,
    downloads: bool,
    inner: RefCell<Inner>,
}

thread_local! {
    /// The page's player (the share menu's "Make a clip" opens its clip maker).
    pub(crate) static CURRENT: RefCell<Option<Rc<State>>> = const { RefCell::new(None) };
}

/// Soft navigation: the player add-ons belong to the old page.
pub(crate) fn reset() {
    CURRENT.with(|c| c.borrow_mut().take());
}

/// The comment shower is on unless switched off in the player's menu.
fn shower_on() -> bool {
    store_get("nyx.player.shower").as_deref() != Some("false")
}

/// The page's comments (yours and the ones from YouTube), as shown below the video.
fn page_comments() -> Vec<(String, String)> {
    qall(".comment:not(.held) > .grow")
        .iter()
        .filter_map(|g| {
            let body = qin(g, ":scope > p")?.text_content()?;
            let who = qin(g, ":scope > b").and_then(|b| b.text_content()).unwrap_or_default();
            Some((body, who))
        })
        .collect()
}

/// Starts the comments due now flying across the full-screen player.
fn shower_tick(s: &Rc<State>, i: &mut Inner, t: f64, playing: bool) {
    let root: &Element = s.root.as_ref();
    // Calm mode and reduced motion: nothing drifts.
    let still = doc().document_element().is_some_and(|h| h.has_attribute("data-calm") || h.get_attribute("data-motion").as_deref() == Some("reduce"))
        || win().match_media("(prefers-reduced-motion: reduce)").ok().flatten().is_some_and(|m| m.matches());
    if !has_class(root, "full") || !shower_on() || still {
        return;
    }
    let sh = i.shower.get_or_insert_with(|| shower::Shower::new(page_comments()));
    if sh.is_empty() {
        return;
    }
    let Some(layer) = qin(root, ".nyxp-shower") else { return };
    for f in sh.tick(t, playing) {
        let el = make("span", "");
        let _ = el.set_attribute("style", &format!("--lane:{};--fly:{}s", f.lane, shower::FLIGHT_SECONDS));
        el.set_inner_html("<b></b><i></i>");
        if let (Some(b), Some(t)) = (qin(&el, "b"), qin(&el, "i")) {
            text(&b, &f.author);
            text(&t, &f.text);
        }
        let _ = layer.append_child(&el);
        after((shower::FLIGHT_SECONDS * 1000.0) as i32 + 300, move || el.remove());
    }
}

fn pops_on() -> bool {
    store_get("nyx.player.pops").as_deref() == Some("true")
}

/// Adds the Nocturne parts to the page's player (built by `ui.rs`).
pub fn attach(root: &HtmlElement, video: &HtmlVideoElement, cfg: &Value) -> Rc<State> {
    let clip = cfg["clip"].as_array().filter(|a| a.len() == 2).and_then(|a| Some((a[0].as_f64()?, a[1].as_f64()?)));
    let s = Rc::new(State {
        root: root.clone(),
        video: video.clone(),
        id: cfg["id"].as_i64().unwrap_or(0),
        qs: cfg["qs"].as_str().unwrap_or("").to_string(),
        downloads: cfg["downloads"].as_bool().unwrap_or(false),
        inner: RefCell::new(Inner { clip, ..Default::default() }),
    });
    let root_el: &Element = s.root.as_ref();
    if let Some(bar) = qin(root_el, ".nyxp-bar") {
        let _ = bar.insert_adjacent_html("afterbegin", r#"<svg class="nyxp-heat" viewBox="0 0 1000 40" preserveAspectRatio="none" aria-hidden="true" hidden><path/></svg>"#);
        let _ = bar.insert_adjacent_html("beforeend", r#"<div class="nyxp-moments"></div>"#);
        if let Some(span) = qin(&bar, ".nyxp-hover > span") {
            let _ = span.insert_adjacent_html("beforebegin", r#"<b class="nyxp-mtext"></b>"#);
        }
        let st = s.clone();
        on(&bar, "pointermove", move |e| hover(&st, &e));
    }
    let _ = root_el.insert_adjacent_html("beforeend", r#"<div class="nyxp-shower" aria-hidden="true"></div><div class="nyxp-pops" aria-live="polite"></div><div class="nyxp-clipper" hidden></div>"#);
    let _ = root_el.insert_adjacent_html("beforeend", r#"<div class="nyxp-endcards" hidden></div>"#);
    let st = s.clone();
    on(&s.video, "timeupdate", move |_| tick(&st));
    for ev in ["ended", "seeked", "play"] {
        let st = s.clone();
        on(&s.video, ev, move |_| end_cards(&st));
    }
    let st = s.clone();
    on(&win(), "resize", move |_| {
        st.inner.borrow_mut().cards_up.clear();
        end_cards(&st);
    });
    for ev in ["durationchange", "loadedmetadata"] {
        let st = s.clone();
        on(&s.video, ev, move |_| paint(&st));
    }
    if cfg["embed"].as_bool() == Some(true) {
        // Embeds count a view on their first play (the page itself doesn't).
        let id = s.id;
        let done = Rc::new(std::cell::Cell::new(false));
        on(&s.video, "play", move |_| {
            if !done.replace(true) {
                spawn(async move {
                    let _ = fetch_json("POST", &format!("/api/media/{id}/view"), None, false).await;
                });
            }
        });
    }
    let st = s.clone();
    on(&win(), "pagehide", move |_| send_heat(&st));
    let st = s.clone();
    every(90_000, move || send_heat(&st));
    if let Some((a, b)) = clip {
        let st = s.clone();
        let note = make("div", "nyxp-pop keep");
        note.set_inner_html(&format!("Playing the clip {}–{} <button type=\"button\">Watch it all</button>", policy::format_time(a), policy::format_time(b)));
        if let Some(btn) = qin(&note, "button") {
            let n2 = note.clone();
            on(&btn, "click", move |e| {
                e.stop_propagation();
                st.inner.borrow_mut().clip = None;
                paint_clip(&st);
                n2.remove();
            });
        }
        if let Some(p) = qin(root_el, ".nyxp-pops") {
            let _ = p.append_child(&note);
        }
        let n3 = note.clone();
        after(9000, move || n3.remove());
    }
    CURRENT.with(|c| *c.borrow_mut() = Some(s.clone()));
    s
}

/// The playback extras (`heat`, `moments`, `scenes`, `sprite`).
pub fn extras(s: &Rc<State>, x: &Value) {
    {
        let mut i = s.inner.borrow_mut();
        i.heat = x["heat"]["values"].as_array().map(|a| a.iter().map(|v| v.as_f64().unwrap_or(0.0) as f32).collect());
        i.moments = x["moments"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|m| Moment {
                start: m["start"].as_f64().unwrap_or(0.0),
                count: m["count"].as_u64().unwrap_or(1) as usize,
                text: m["samples"][0]["text"].as_str().unwrap_or("").to_string(),
                author: m["samples"][0]["author"].as_str().unwrap_or("").to_string(),
            })
            .collect();
        i.sheet = x["sprite"]["sheet_url"].as_str().unwrap_or("").to_string();
        i.cards = endcards::from_api(&x["end_cards"]);
        i.scenes = x["scenes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Scene { start: c["start"].as_f64().unwrap_or(0.0), x: c["x"].as_f64().unwrap_or(0.0), y: c["y"].as_f64().unwrap_or(0.0), w: c["w"].as_f64().unwrap_or(0.0), h: c["h"].as_f64().unwrap_or(0.0) })
            .collect();
    }
    paint(s);
}

/// Entries for the player's settings menu.
pub fn menu_html(s: &State) -> String {
    let moments = !s.inner.borrow().moments.is_empty();
    let mut h = String::from(r#"<div class="nyxp-mhead">Share</div><button data-t="noct-clip"><span>Make a clip…</span></button>"#);
    h.push_str(&format!(r#"<button data-t="noct-shower" class="nyxp-tog {}"><span>Comment shower in full screen</span><i></i></button>"#, if shower_on() { "on" } else { "" }));
    if moments {
        h.push_str(&format!(r#"<button data-t="noct-pops" class="nyxp-tog {}"><span>Show comment moments</span><i></i></button>"#, if pops_on() { "on" } else { "" }));
    }
    h
}

/// A menu entry was picked; true if it was one of ours.
pub fn menu_action(s: &Rc<State>, name: &str) -> bool {
    match name {
        "noct-shower" => {
            let on = !shower_on();
            store_set("nyx.player.shower", if on { "true" } else { "false" });
            if !on {
                if let Some(l) = qin(s.root.as_ref(), ".nyxp-shower") {
                    l.set_inner_html("");
                }
            }
            pop(s, if on { "Comment shower on (full screen)" } else { "Comment shower off" }, "");
            true
        }
        "noct-pops" => {
            let on = !pops_on();
            store_set("nyx.player.pops", if on { "true" } else { "false" });
            pop(s, if on { "Comment moments on" } else { "Comment moments off" }, "");
            true
        }
        "noct-clip" => {
            if let Some(m) = qin(s.root.as_ref(), ".nyxp-menu") {
                set_hidden(&m, true);
            }
            class(s.root.as_ref(), "menu-open", false);
            open_clipper(s);
            true
        }
        _ => false,
    }
}

/// Whether a clip range is being looped (it owns the A-B strip then).
pub fn has_clip(s: Option<&Rc<State>>) -> bool {
    s.is_some_and(|s| s.inner.borrow().clip.is_some())
}

fn duration(s: &State) -> Option<f64> {
    let d = s.video.duration();
    (d.is_finite() && d > 0.0).then_some(d)
}

fn hover(s: &State, e: &web_sys::Event) {
    let Some(me) = e.dyn_ref::<web_sys::MouseEvent>() else { return };
    let (Some(d), Some(bar)) = (duration(s), qin(s.root.as_ref(), ".nyxp-bar")) else { return };
    let Some(out) = qin(&bar, ".nyxp-mtext") else { return };
    let r = bar.get_bounding_client_rect();
    let t = ((me.client_x() as f64 - r.left()) / r.width().max(1.0)).clamp(0.0, 1.0) * d;
    let i = s.inner.borrow();
    let near = (d * 0.008).max(1.5);
    let best = i.moments.iter().filter(|m| (m.start - t).abs() <= near).min_by(|a, b| (a.start - t).abs().total_cmp(&(b.start - t).abs()));
    match best {
        Some(m) => text(&out, &format!("💬 {}{}", m.text, if m.count > 1 { format!(" (+{})", m.count - 1) } else { String::new() })),
        None => text(&out, ""),
    }
}

/// Draws whatever needs the video's length: heatmap, moment dots, scene
/// strip, clip range.
fn paint(s: &Rc<State>) {
    let Some(d) = duration(s) else { return };
    let root: &Element = s.root.as_ref();
    let mut i = s.inner.borrow_mut();
    if let (Some(values), false) = (i.heat.as_ref(), i.heat_painted) {
        if let Some(svg) = qin(root, ".nyxp-heat") {
            if let Some(path) = qin(&svg, "path") {
                let _ = path.set_attribute("d", &heat::svg_path(values, 1000.0, 40.0));
            }
            let _ = svg.remove_attribute("hidden");
            if let Some(pk) = heat::peak(values) {
                let _ = svg.set_attribute("data-peak", &policy::format_time((pk as f64 + 0.5) / values.len() as f64 * d));
            }
            class(root, "has-heat", true);
        }
        i.heat_painted = true;
    }
    if !i.moments.is_empty() && !i.moments_painted {
        i.moments_painted = true;
        if let Some(bx) = qin(root, ".nyxp-moments") {
            bx.set_inner_html("");
            for m in i.moments.iter().filter(|m| m.start < d) {
                let dot = make("i", if m.count >= 3 { "hot" } else { "" });
                style(&dot, "left", &format!("{}%", m.start / d * 100.0));
                let (v, at) = (s.video.clone(), m.start);
                on(&dot, "pointerdown", move |e| {
                    e.stop_propagation();
                    v.set_current_time(at);
                    let _ = v.play();
                });
                let _ = bx.append_child(&dot);
            }
        }
    }
    if i.scenes.len() >= 3 && !i.scenes_painted && !i.sheet.is_empty() {
        if let Some(strip) = q("#scene-strip") {
            i.scenes_painted = true;
            let html: String = i
                .scenes
                .iter()
                .enumerate()
                .map(|(k, sc)| {
                    format!(
                        r#"<button type="button" data-seek="{}" data-scene="{k}" title="Scene {} · {}"><i style="width:{}px;height:{}px;background-image:url('{}');background-position:-{}px -{}px"></i><span>{}</span></button>"#,
                        sc.start,
                        k + 1,
                        policy::format_time(sc.start),
                        sc.w,
                        sc.h,
                        esc(&i.sheet),
                        sc.x,
                        sc.y,
                        policy::format_time(sc.start)
                    )
                })
                .collect();
            if let Some(row) = qin(&strip, ".scenes-row") {
                row.set_inner_html(&html);
            }
            set_hidden(&strip, false);
        }
    }
    drop(i);
    paint_clip(s);
}

fn paint_clip(s: &State) {
    let Some(el) = qin(s.root.as_ref(), ".nyxp-ab") else { return };
    match (s.inner.borrow().clip, duration(s)) {
        (Some((a, b)), Some(d)) => {
            set_hidden(&el, false);
            style(&el, "left", &format!("{}%", a / d * 100.0));
            style(&el, "width", &format!("{}%", (b - a).max(0.0) / d * 100.0));
        }
        _ => set_hidden(&el, true),
    }
}

/// Shows the end cards due now, placed over the picture itself (not the
/// letterbox bars) as YouTube lays them out.
fn end_cards(s: &Rc<State>) {
    let root: &Element = s.root.as_ref();
    let Some(layer) = qin(root, ".nyxp-endcards") else { return };
    let v = &s.video;
    let (up, changed) = {
        let mut i = s.inner.borrow_mut();
        if i.cards.is_empty() {
            return;
        }
        let up = if i.cards_closed { vec![] } else { endcards::visible(&i.cards, v.current_time(), v.duration(), v.ended()) };
        let changed = up != i.cards_up;
        i.cards_up.clone_from(&up);
        (up, changed)
    };
    if !changed {
        return;
    }
    if up.is_empty() {
        set_hidden(&layer, true);
        layer.set_inner_html("");
        return;
    }
    // The picture's box inside the player (object-fit: contain).
    let (cw, ch) = (s.root.client_width() as f64, s.root.client_height() as f64);
    let (vw, vh) = (v.video_width() as f64, v.video_height() as f64);
    let (w, h) = if vw > 0.0 && vh > 0.0 && cw > 0.0 && ch > 0.0 { if cw / ch > vw / vh { (ch * vw / vh, ch) } else { (cw, cw * vh / vw) } } else { (cw, ch) };
    let _ = layer.set_attribute("style", &format!("left:{}px;top:{}px;width:{w}px;height:{h}px", (cw - w) / 2.0, (ch - h) / 2.0));
    let i = s.inner.borrow();
    let cards: String = up
        .iter()
        .filter_map(|k| i.cards.get(*k))
        .map(|c| {
            let (href, ext) = match c.post_id {
                Some(p) => (format!("/media/{p}"), ""),
                None => (c.url.clone(), r#" target="_blank" rel="noopener""#),
            };
            let img = if c.image.is_empty() { String::new() } else { format!(r#"<img src="{}" alt="" loading="lazy" referrerpolicy="no-referrer">"#, esc(&c.image)) };
            let badge = match (c.kind.as_str(), c.post_id.is_some()) {
                (_, true) => "On Nyxframe",
                ("video", _) => "YouTube",
                ("playlist", _) => "Playlist",
                ("channel", _) | ("subscribe", _) => "Channel",
                _ => "Link",
            };
            format!(
                r#"<a class="nyxp-ec {}" href="{}"{ext} style="left:{:.3}%;top:{:.3}%;width:{:.3}%;aspect-ratio:{:.4}">{img}<span class="nyxp-ec-txt"><b>{}</b>{}<em>{badge}</em></span></a>"#,
                esc(&c.kind),
                esc(&href),
                c.left * 100.0,
                c.top * 100.0,
                c.width * 100.0,
                c.aspect,
                esc(&c.title),
                if c.subtitle.is_empty() { String::new() } else { format!("<small>{}</small>", esc(&c.subtitle)) },
            )
        })
        .collect();
    drop(i);
    layer.set_inner_html(&format!(r#"{cards}<button type="button" class="nyxp-ec-close" aria-label="Hide end cards">✕</button>"#));
    set_hidden(&layer, false);
    if let Some(b) = qin(&layer, ".nyxp-ec-close") {
        let st = s.clone();
        on(&b, "click", move |e| {
            e.stop_propagation();
            st.inner.borrow_mut().cards_closed = true;
            end_cards(&st);
        });
    }
    for a in qall_in(&layer, ".nyxp-ec") {
        // Don't let the player's click-to-pause see these.
        on(&a, "click", |e| e.stop_propagation());
    }
}

fn tick(s: &Rc<State>) {
    end_cards(s);
    let v = &s.video;
    let t = v.current_time();
    let d = v.duration();
    let playing = !v.paused() && !v.seeking();
    let mut i = s.inner.borrow_mut();
    i.tracker.tick(t, d, playing);
    let dt = t - i.last_t;
    i.last_t = t;
    if let Some((a, b)) = i.clip {
        if let Some(back) = policy::ab_jump(t, a, b) {
            v.set_current_time(back);
        }
    }
    shower_tick(s, &mut i, t, playing);
    let mut pops = Vec::new();
    if playing && dt > 0.0 && dt < 1.5 && pops_on() {
        for m in &i.moments {
            if m.start > t - dt && m.start <= t && !m.text.is_empty() {
                pops.push((format!("💬 {}", m.text), m.author.clone()));
            }
        }
    }
    if i.scenes_painted {
        let mut k = 0;
        while k + 1 < i.scenes.len() && i.scenes[k + 1].start <= t {
            k += 1;
        }
        if i.scene_index != Some(k) {
            i.scene_index = Some(k);
            for b in qall("#scene-strip [data-scene]") {
                class(&b, "on", data(&b, "scene").and_then(|x| x.parse::<usize>().ok()) == Some(k));
            }
        }
    }
    drop(i);
    for (t, by) in pops {
        pop(s, &t, &by);
    }
}

fn send_heat(s: &Rc<State>) {
    let (bins, first) = {
        let mut i = s.inner.borrow_mut();
        if s.id == 0 || !i.tracker.worth_sending() {
            return;
        }
        (i.tracker.take(), !i.heat_sent_once)
    };
    let (id, st) = (s.id, s.clone());
    spawn(async move {
        if let Ok(r) = fetch_json("POST", &format!("/api/media/{id}/heat"), Some(json!({ "bins": bins, "first": first })), true).await {
            if r["saved"].as_bool() == Some(true) {
                st.inner.borrow_mut().heat_sent_once = true;
            }
        }
    });
}

/// A short bubble over the picture.
pub(crate) fn pop(s: &State, msg: &str, by: &str) {
    let Some(bx) = qin(s.root.as_ref(), ".nyxp-pops") else { return };
    let el = make("div", "nyxp-pop");
    text(&el, msg);
    if !by.is_empty() {
        let b = make("small", "");
        text(&b, by);
        let _ = el.append_child(&b);
    }
    let _ = bx.append_child(&el);
    while bx.child_element_count() > 4 {
        if let Some(f) = bx.first_element_child() {
            f.remove();
        }
    }
    after(4200, move || el.remove());
}

/// The clip maker: pick a start and an end, preview it looping, copy a
/// link or download it as an MP4.
pub(crate) fn open_clipper(s: &Rc<State>) {
    let root: &Element = s.root.as_ref();
    let Some(bx) = qin(root, ".nyxp-clipper") else { return };
    let Some(d) = duration(s) else {
        pop(s, "Wait for the video to load", "");
        return;
    };
    let start = s.inner.borrow().clip.or_else(|| clip::from_position(s.video.current_time(), Some(d)).map(|r| (r.start, r.end))).unwrap_or((0.0, d.min(15.0)));
    let range = Rc::new(std::cell::Cell::new(start));
    // A fresh panel each time (its listeners go with it).
    let panel = make("div", "nyxp-cl");
    panel.set_inner_html(&format!(
        r#"
      <div class="nyxp-cl-head">{}<b>Make a clip</b><button class="nyxp-cl-x" aria-label="Close">{}</button></div>
      <div class="nyxp-cl-row"><label>Start <input data-cl="a" inputmode="numeric" autocomplete="off"></label><button data-cl="now-a">Now</button></div>
      <div class="nyxp-cl-row"><label>End <input data-cl="b" inputmode="numeric" autocomplete="off"></label><button data-cl="now-b">Now</button></div>
      <p class="nyxp-cl-len"></p>
      <div class="nyxp-cl-acts"><button data-cl="preview">Preview</button><button data-cl="copy" class="pri">Copy link</button>{}</div>"#,
        icon(ICON_SCISSORS),
        icon(ICON_CLOSE),
        if s.downloads { r#"<a data-cl="dl" download>Download MP4</a>"# } else { "" }
    ));
    bx.set_inner_html("");
    let _ = bx.append_child(&panel);
    let input = |k: &str| qin(&panel, &format!("[data-cl={k}]")).and_then(|e| e.dyn_into::<HtmlInputElement>().ok());
    let (Some(a_in), Some(b_in), Some(len)) = (input("a"), input("b"), qin(&bx, ".nyxp-cl-len")) else { return };
    let (id, qs) = (s.id, s.qs.clone());
    let show = {
        let (a_in, b_in, len, bx, range) = (a_in.clone(), b_in.clone(), len.clone(), panel.clone(), range.clone());
        Rc::new(move || {
            let (a, b) = range.get();
            a_in.set_value(&clock(a));
            b_in.set_value(&clock(b.ceil()));
            class(&len, "bad", false);
            text(&len, &format!("{} seconds · at most {}", (b - a).round(), clip::MAX_CLIP_SECONDS));
            if let Some(dl) = qin(&bx, "[data-cl=dl]") {
                let extra = if qs.len() > 1 { format!("&{}", &qs[1..]) } else { String::new() };
                let _ = dl.set_attribute("href", &format!("/api/media/{id}/clip.mp4?{}{extra}", clip::query(&clip::Range { start: a, end: b }).replacen("t=", "start=", 1)));
            }
        })
    };
    let read = {
        let (a_in, b_in, len, range, show) = (a_in.clone(), b_in.clone(), len.clone(), range.clone(), show.clone());
        Rc::new(move || -> bool {
            match (clip::parse_time(&a_in.value()), clip::parse_time(&b_in.value())) {
                (Some(a), Some(b)) => match clip::fit(a, b, Some(d)) {
                    Some(r) => {
                        range.set((r.start, r.end));
                        show();
                        true
                    }
                    None => {
                        class(&len, "bad", true);
                        text(&len, "The end must come after the start.");
                        false
                    }
                },
                _ => {
                    class(&len, "bad", true);
                    text(&len, "Use times like 1:05.");
                    false
                }
            }
        })
    };
    for inp in [&a_in, &b_in] {
        let r = read.clone();
        on(inp, "change", move |_| {
            r();
        });
        on(inp, "keydown", |e| e.stop_propagation());
    }
    show();
    let st = s.clone();
    let bx2 = bx.clone();
    on(&panel, "click", move |e| {
        e.stop_propagation();
        if closest(&e, ".nyxp-cl-x").is_some() {
            set_hidden(&bx2, true);
            return;
        }
        let Some(k) = closest(&e, "[data-cl]").and_then(|k| data(&k, "cl")) else { return };
        let now = st.video.current_time();
        let (a, b) = range.get();
        match k.as_str() {
            "now-a" => {
                if let Some(r) = clip::fit(now, b.max(now + 1.0), Some(d)) {
                    range.set((r.start, r.end));
                    show();
                }
            }
            "now-b" => {
                if let Some(r) = clip::fit(a, now, Some(d)) {
                    range.set((r.start, r.end));
                    show();
                }
            }
            "preview" if read() => {
                let (a, b) = range.get();
                st.inner.borrow_mut().clip = Some((a, b));
                paint_clip(&st);
                st.video.set_current_time(a);
                let _ = st.video.play();
            }
            "copy" if read() => {
                let (a, b) = range.get();
                copy(format!("{}/media/{}?{}", origin(), st.id, clip::query(&clip::Range { start: a, end: b })), "Clip link copied".into());
            }
            _ => {}
        }
    });
    // Clicks inside the panel must not reach the player (play/pause, hold-for-2x).
    for ev in ["pointerdown", "dblclick", "touchend"] {
        on(&panel, ev, |e| e.stop_propagation());
    }
    set_hidden(&bx, false);
}
