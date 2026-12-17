//! Browsing in context (2026-12-17):
//!
//! - Play all / Shuffle on any page with a grid of videos (category,
//!   collection, search, channel): its videos become a run that the watch
//!   page plays through (Up next follows the run).
//! - Previous / next post on the watch page within the grid you came from
//!   (or the run): buttons under the player, Shift+P / Shift+N, swipes on
//!   picture posts. The next page is fetched ahead.
//! - "You're caught up": on Home, posts since your last visit get a New
//!   badge, and a marker shows where the ones you've already seen begin.
//!
//! The run / grid order lives in sessionStorage (this tab only).

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

const KEY: &str = "nyx.context";

fn session_get() -> Option<Value> {
    let s = win().session_storage().ok().flatten()?;
    // Anything unexpected in there (an old shape, edited by hand) is dropped.
    s.get_item(KEY).ok().flatten().filter(|t| t.len() < 64 * 1024).and_then(|t| serde_json::from_str::<Value>(&t).ok()).filter(|v| v["ids"].is_array())
}

fn session_set(v: &Value) {
    if let Some(s) = win().session_storage().ok().flatten() {
        let _ = s.set_item(KEY, &v.to_string());
    }
}

fn grid_ids(videos_only: bool) -> Vec<i64> {
    let sel = if videos_only { ".grid .card[data-video][data-id]" } else { ".grid .card[data-id], .track .card[data-id]" };
    let mut seen = std::collections::HashSet::new();
    qall(sel).iter().filter_map(|c| data(c, "id")?.parse().ok()).filter(|i| *i > 0 && seen.insert(*i)).take(500).collect()
}

/// The page's title for "Playing all from …".
fn page_label() -> String {
    q("main h1").and_then(|h| h.text_content()).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "this page".into())
}

/// The post after (or before) `id` in the current run / grid.
pub fn neighbour(id: i64, step: i64) -> Option<i64> {
    let c = session_get()?;
    let ids: Vec<i64> = c["ids"].as_array()?.iter().filter_map(Value::as_i64).collect();
    let i = ids.iter().position(|x| *x == id)? as i64 + step;
    (i >= 0).then(|| ids.get(i as usize).copied()).flatten()
}

/// For the player's Up next: the run's next video, when a run is playing.
pub fn run_next(id: i64) -> Option<String> {
    let c = session_get()?;
    if c["run"] != json!(true) {
        return None;
    }
    neighbour(id, 1).map(|n| format!("/media/{n}"))
}

fn shuffle(v: &mut [i64]) {
    for i in (1..v.len()).rev() {
        let j = (js_sys::Math::random() * (i + 1) as f64).floor() as usize;
        v.swap(i, j);
    }
}

pub fn start() {
    if q("section.theatre").is_some() {
        watch_page();
    }
    if page() == "home" || path() == "/" {
        caught_up();
    }
    play_all_buttons();
    // Opening a post from a grid remembers the grid's order (for prev / next).
    on_capture(&doc(), "click", |e| {
        let Some(card) = closest(&e, ".grid .card[data-id], .track .card[data-id]") else { return };
        let ids = grid_ids(false);
        if ids.len() > 1 && card.get_attribute("data-id").is_some() {
            session_set(&json!({ "ids": ids, "label": page_label(), "run": false }));
        }
    });
}

fn play_all_buttons() {
    let Some(chips) = q("main .chips") else { return };
    if grid_ids(true).len() < 2 || q("[data-play-all]").is_some() {
        return;
    }
    for (label, shuffled) in [("▶ Play all", false), ("⤨ Shuffle", true)] {
        let b = make("button", "chip");
        let _ = b.set_attribute("type", "button");
        let _ = b.set_attribute("data-play-all", if shuffled { "shuffle" } else { "all" });
        text(&b, label);
        let _ = chips.prepend_with_node_1(&b);
        on(&b, "click", move |_| {
            let mut ids = grid_ids(true);
            if shuffled {
                shuffle(&mut ids);
            }
            let Some(first) = ids.first().copied() else { return };
            session_set(&json!({ "ids": ids, "label": page_label(), "run": true }));
            go(&format!("/media/{first}"));
        });
    }
}

fn watch_page() {
    let Some(id) = path().strip_prefix("/media/").and_then(|p| p.split(['/', '?']).next()).and_then(|p| p.parse::<i64>().ok()) else { return };
    let (prev, next) = (neighbour(id, -1), neighbour(id, 1));
    if prev.is_none() && next.is_none() {
        return;
    }
    let label = session_get().and_then(|c| c["label"].as_str().map(str::to_string)).unwrap_or_default();
    let run = session_get().is_some_and(|c| c["run"] == json!(true));
    let bar = make("nav", "ctx-nav");
    let _ = bar.set_attribute("aria-label", "Previous and next post");
    bar.set_inner_html(&format!(
        r#"{}<span class="dim small">{} {}</span>{}"#,
        prev.map(|p| format!(r#"<a class="btn sm" href="/media/{p}" rel="prev">‹ Previous</a>"#)).unwrap_or_else(|| "<span></span>".into()),
        if run { "Playing all from" } else { "From" },
        esc(&label),
        next.map(|n| format!(r#"<a class="btn sm" href="/media/{n}" rel="next">Next ›</a>"#)).unwrap_or_else(|| "<span></span>".into()),
    ));
    let anchor = q("section.theatre");
    match anchor.and_then(|a| a.parent_element().map(|p| (a, p))) {
        Some((a, p)) => {
            let _ = p.insert_before(&bar, a.next_sibling().as_ref());
        }
        None => {
            if let Some(m) = q("main") {
                let _ = m.prepend_with_node_1(&bar);
            }
        }
    }
    // Fetch the next page ahead (the watch page skips counting a prefetched view).
    if let Some(n) = next {
        let init = web_sys::RequestInit::new();
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        if let Ok(h) = web_sys::Headers::new() {
            let _ = h.set("Purpose", "prefetch");
            init.set_headers(&h);
        }
        let _ = js_sys::Reflect::set(&init, &"priority".into(), &"low".into());
        let _ = win().fetch_with_str_and_init(&format!("/media/{n}"), &init);
    }
    on(&doc(), "keydown", move |e| {
        let Some(k) = e.dyn_ref::<web_sys::KeyboardEvent>() else { return };
        if !k.shift_key() || k.ctrl_key() || k.meta_key() || doc().active_element().is_some_and(|a| matches!(a.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT") || a.has_attribute("contenteditable")) {
            return;
        }
        let to = match k.key().as_str() {
            "N" | "n" => next,
            "P" | "p" => prev,
            _ => None,
        };
        if let Some(t) = to {
            e.prevent_default();
            go(&format!("/media/{t}"));
        }
    });
    // Swipes on picture posts (videos use horizontal swipes themselves).
    if let Some(img) = q("#stage-image") {
        let start = std::rc::Rc::new(std::cell::Cell::new(None::<(i32, i32)>));
        {
            let start = start.clone();
            on_passive(&img, "touchstart", move |e| {
                if let Some(t) = e.dyn_ref::<web_sys::TouchEvent>().and_then(|t| (t.touches().length() == 1).then(|| t.touches().get(0)).flatten()) {
                    start.set(Some((t.client_x(), t.client_y())));
                }
            });
        }
        on_passive(&img, "touchend", move |e| {
            let (Some((x0, y0)), Some(t)) = (start.take(), e.dyn_ref::<web_sys::TouchEvent>().and_then(|t| t.changed_touches().get(0))) else { return };
            let (dx, dy) = (t.client_x() - x0, t.client_y() - y0);
            if dx.abs() > 70 && dx.abs() > dy.abs() * 2 {
                if let Some(to) = if dx < 0 { next } else { prev } {
                    go(&format!("/media/{to}"));
                }
            }
        });
    }
}

/// Home: New badges on posts since the last visit, and a marker before the first one already seen.
fn caught_up() {
    const VISIT: &str = "nyx.home.visit";
    let last: f64 = store_get(VISIT).and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let now = js_sys::Date::now();
    // A "visit" = more than 30 minutes since the page was last opened.
    let seen_at = store_get("nyx.home.opened").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
    if now - seen_at > 30.0 * 60.0 * 1000.0 {
        store_set(VISIT, &seen_at.to_string());
    }
    store_set("nyx.home.opened", &now.to_string());
    let last = if now - seen_at > 30.0 * 60.0 * 1000.0 { seen_at } else { last };
    if last <= 0.0 {
        return;
    }
    for track in qall(".track, .grid") {
        let cards = qall_in(&track, ".card[data-t]");
        let times: Vec<f64> = cards.iter().map(|c| js_sys::Date::parse(&data(c, "t").unwrap_or_default().replace(' ', "T"))).collect();
        let mut marked = false;
        for (c, t) in cards.iter().zip(&times) {
            if t.is_nan() {
                continue;
            }
            if *t > last {
                class(c, "is-new", true);
            } else if !marked && times.iter().any(|x| *x > last) {
                let m = make("div", "caught-up");
                let _ = m.set_attribute("role", "note");
                text(&m, "You're caught up");
                let _ = track.insert_before(&m, Some(c));
                marked = true;
            }
        }
    }
}
