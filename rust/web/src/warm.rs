//! Instant starts: the opening of a video is fetched before it's played.
//!
//! - Resting the pointer on a video card (or pressing it on a phone) warms
//!   that video: its master playlist, the rendition the player will start
//!   with (the same `Engine` decision, from this browser's measured
//!   bandwidth) and that rendition's first segment.
//! - Near the end of a video, the next one (Up next) is warmed the same
//!   way, so autoplay starts without a wait.
//!
//! Everything goes through the HTTP cache (segments are `immutable`,
//! finished playlists cached a day), at low priority, at most 20 a page.

use crate::dom::*;
use crate::engine::{Engine, Plan};
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;

thread_local! {
    static WARMED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

async fn fetch_text(url: &str) -> Option<String> {
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let _ = js_sys::Reflect::set(&init, &"priority".into(), &"low".into());
    let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init(url, &init)).await.ok()?.dyn_into().ok()?;
    if !resp.ok() {
        return None;
    }
    JsFuture::from(resp.text().ok()?).await.ok()?.as_string()
}

async fn fetch_bytes(url: &str) -> Option<Vec<u8>> {
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let _ = js_sys::Reflect::set(&init, &"priority".into(), &"low".into());
    let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init(url, &init)).await.ok()?.dyn_into().ok()?;
    if !resp.ok() {
        return None;
    }
    let buf = JsFuture::from(resp.array_buffer().ok()?).await.ok()?;
    Some(js_sys::Uint8Array::new(&buf).to_vec())
}

fn fetch_quiet(url: &str) {
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let _ = js_sys::Reflect::set(&init, &"priority".into(), &"low".into());
    let _ = win().fetch_with_str_and_init(url, &init);
}

/// Warm one video from its master playlist link (once per page).
/// The browser says to save data, or the link is slow: warm nothing.
fn frugal() -> bool {
    let Some(c) = js_sys::Reflect::get(&win().navigator(), &"connection".into()).ok().filter(|c| !c.is_undefined() && !c.is_null()) else { return false };
    let save = js_sys::Reflect::get(&c, &"saveData".into()).ok().and_then(|v| v.as_bool()).unwrap_or(false);
    let kind = js_sys::Reflect::get(&c, &"effectiveType".into()).ok().and_then(|v| v.as_string()).unwrap_or_default();
    save || matches!(kind.as_str(), "slow-2g" | "2g" | "3g")
}

pub fn video(master: &str) {
    if master.is_empty() || !master.starts_with("/api/media/") || crate::watchx::data_saver() || frugal() {
        return;
    }
    let fresh = WARMED.with(|w| {
        let mut w = w.borrow_mut();
        if w.len() >= 20 || w.iter().any(|x| x == master) {
            return false;
        }
        w.push(master.to_string());
        true
    });
    if !fresh {
        return;
    }
    let master = master.to_string();
    spawn(async move {
        let Some(text) = fetch_text(&master).await else { return };
        let abs = win().location().origin().map(|o| format!("{o}{master}")).unwrap_or(master);
        let mut e = Engine::new(&abs, &text);
        if let Some(bw) = store_get("nyx.player.bandwidth").and_then(|v| v.parse::<f64>().ok()).filter(|b| *b > 0.0) {
            e.set_start_estimate(bw);
        }
        if let Plan::Playlist { variant, url } = e.plan(0.0, 0.0) {
            let Some(pl) = fetch_text(&url).await else { return };
            e.set_playlist(variant, &pl, Some(url));
        }
        // fMP4: the init segment, then the first segment.
        if let Plan::Init { variant, url } = e.plan(0.0, 0.0) {
            let Some(bytes) = fetch_bytes(&url).await else { return };
            if e.set_init(variant, bytes).is_err() {
                return;
            }
        }
        if let Plan::Segment { url, .. } = e.plan(0.0, 0.0) {
            fetch_quiet(&url);
        }
    });
}

/// The master playlist for a card's hover-preview link (the 480p rendition).
pub fn master_from_preview(preview: &str) -> Option<String> {
    let (path, qs) = preview.split_once('?').map(|(p, q)| (p, format!("?{q}"))).unwrap_or((preview, String::new()));
    let base = path.strip_suffix("480p/playlist.m3u8")?;
    Some(format!("{base}master.m3u8{qs}"))
}

/// Cards: warm on a 150 ms hover, or right away on touch.
pub fn start() {
    let timer = std::rc::Rc::new(std::cell::Cell::new(0));
    let pick = |e: &web_sys::Event| closest(e, ".card[data-preview]").and_then(|c| data(&c, "preview")).and_then(|p| master_from_preview(&p));
    {
        let timer = timer.clone();
        on_passive(&doc(), "pointerover", move |e| {
            if e.dyn_ref::<web_sys::PointerEvent>().is_some_and(|p| p.pointer_type() == "touch") {
                return;
            }
            cancel(timer.get());
            if let Some(m) = pick(&e) {
                timer.set(after(150, move || video(&m)));
            }
        });
    }
    let t2 = timer.clone();
    on_passive(&doc(), "pointerout", move |_| cancel(t2.get()));
    on_passive(&doc(), "touchstart", move |e| {
        if let Some(m) = pick(&e) {
            video(&m);
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn master_link() {
        assert_eq!(super::master_from_preview("/api/media/7/hls/480p/playlist.m3u8?access=ab").as_deref(), Some("/api/media/7/hls/master.m3u8?access=ab"));
        assert_eq!(super::master_from_preview("/x.mp4"), None);
    }
}
