//! Soft navigation: following a link on the site fetches the next page and
//! swaps it in without reloading, so the background music (and anything
//! else that should last, like pop-up cards) keeps going from page to page.
//!
//! A swap: fetch the HTML, parse it, let the current page clean up (its
//! `pagehide` work, then `dom::leave_page` removes its window/document
//! listeners and timers), copy the new `<html>` / `<body>` attributes, the
//! look styles and the title, replace the body (keeping the persistent
//! nodes), push the history entry and wire the new page (`crate::rewire`).
//! Anything unusual falls back to a normal page load: other origins, files,
//! the API, Night Gallery / embeds / parties, a page that needs the other
//! browser module (public vs signed-in app pages), errors.

use crate::dom::*;
use std::cell::RefCell;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, HtmlAnchorElement};

thread_local! {
    /// The URL (path + query) the page on screen was rendered for.
    static SHOWN: RefCell<String> = const { RefCell::new(String::new()) };
    static BUSY: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Body children that survive swaps.
const PERSIST: &[&str] = &["nyx-music", "nx-pops", "toasts", "nx-panel", "nx-navbar"];
/// Paths that always load normally.
const FULL: &[&str] = &["/api/", "/feed", "/site/", "/embed/", "/night-gallery", "/party/", "/logout", "/oembed", "/sitemap", "/manifest", "/service-worker", "/altstore"];

fn here() -> String {
    let l = win().location();
    format!("{}{}", l.pathname().unwrap_or_default(), l.search().unwrap_or_default())
}

/// Pages that load the full browser module (same list as the server's
/// `assets::needs_members`).
fn members(path: &str) -> bool {
    ["/upload", "/studio", "/settings", "/admin", "/messages"].iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

fn path_of(url: &str) -> String {
    web_sys::Url::new(url).map(|u| u.pathname()).unwrap_or_default()
}

/// Whether a link click can be a soft navigation.
fn soft_target(e: &web_sys::Event) -> Option<String> {
    let me = e.dyn_ref::<web_sys::MouseEvent>()?;
    if e.default_prevented() || me.button() != 0 || me.ctrl_key() || me.meta_key() || me.shift_key() || me.alt_key() {
        return None;
    }
    let a = closest(e, "a[href]")?.dyn_into::<HtmlAnchorElement>().ok()?;
    let loc = win().location();
    if a.origin() != loc.origin().ok()? || a.has_attribute("download") || !a.target().is_empty() || a.closest("[data-no-prefetch], [data-full-nav]").ok().flatten().is_some() {
        return None;
    }
    let path = a.pathname();
    if FULL.iter().any(|f| path.starts_with(f)) || path.ends_with(".xml") || path.ends_with(".json") {
        return None;
    }
    // Same page, only the #hash changes: the browser scrolls by itself.
    let url = a.href();
    if url.split('#').next() == loc.href().ok()?.split('#').next() && url.contains('#') {
        return None;
    }
    // The other browser module is needed: a normal load swaps it.
    if members(&path) != members(&loc.pathname().unwrap_or_default()) {
        return None;
    }
    Some(url)
}

pub fn start() {
    keep(|| {
        SHOWN.with(|s| *s.borrow_mut() = here());
        on(&doc(), "click", |e| {
            let Some(url) = soft_target(&e) else { return };
            e.prevent_default();
            spawn(go_to(url, true));
        });
        on(&win(), "popstate", |_| {
            let now = here();
            if SHOWN.with(|s| *s.borrow() == now) {
                return; // a #hash change on the same page
            }
            let href = win().location().href().unwrap_or_default();
            if members(&path_of(&href)) != members(&path_of(&format!("{}{}", win().location().origin().unwrap_or_default(), SHOWN.with(|s| s.borrow().clone())))) {
                let _ = win().location().reload();
                return;
            }
            spawn(go_to(href, false));
        });
    });
}

fn progress(on_: bool) {
    let bar = q(".nx-navbar").unwrap_or_else(|| {
        let b = make("div", "nx-navbar");
        if let Some(body) = doc().body() {
            let _ = body.append_child(&b);
        }
        b
    });
    class(&bar, "on", on_);
}

fn hard(url: &str) {
    let _ = win().location().assign(url);
}

thread_local! {
    /// Where each page was scrolled to when it was left: Back lands there again.
    static SCROLLS: RefCell<std::collections::HashMap<String, f64>> = RefCell::new(std::collections::HashMap::new());
}

/// Loads `url` into the page. `push`: add a history entry (link clicks).
pub async fn go_to(url: String, push: bool) {
    SCROLLS.with(|m| {
        let mut m = m.borrow_mut();
        if m.len() > 60 {
            m.clear();
        }
        m.insert(SHOWN.with(|s| s.borrow().clone()), win().scroll_y().unwrap_or(0.0));
    });
    let n = BUSY.with(|b| {
        b.set(b.get() + 1);
        b.get()
    });
    progress(true);
    let done = |n: u32| {
        if BUSY.with(|b| b.get()) == n {
            progress(false);
        }
    };
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    if let Ok(h) = web_sys::Headers::new() {
        let _ = h.set("Accept", "text/html");
        init.set_headers(&h);
    }
    let resp: Option<web_sys::Response> = match JsFuture::from(win().fetch_with_str_and_init(&url, &init)).await {
        Ok(r) => r.dyn_into().ok(),
        Err(_) => None,
    };
    // A newer click won: drop this one.
    if BUSY.with(|b| b.get()) != n {
        return;
    }
    let Some(resp) = resp else {
        done(n);
        return hard(&url);
    };
    let final_url = resp.url();
    let html_type = resp.headers().get("content-type").ok().flatten().is_some_and(|c| c.contains("text/html"));
    // 404 pages render fine too; anything that isn't HTML loads normally.
    if !html_type || (resp.status() >= 500) || final_url.is_empty() || path_of(&final_url).starts_with("/api/") || members(&path_of(&final_url)) != members(&win().location().pathname().unwrap_or_default()) {
        done(n);
        return hard(if final_url.is_empty() { &url } else { &final_url });
    }
    let text = match resp.text() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()),
        Err(_) => None,
    };
    if BUSY.with(|b| b.get()) != n {
        return;
    }
    let Some(text) = text else {
        done(n);
        return hard(&url);
    };
    let Ok(parser) = web_sys::DomParser::new() else {
        done(n);
        return hard(&url);
    };
    let Ok(next) = parser.parse_from_string(&text, web_sys::SupportedType::TextHtml) else {
        done(n);
        return hard(&url);
    };
    let Some(new_body) = next.body() else {
        done(n);
        return hard(&url);
    };
    let cls = new_body.class_name();
    if cls.split_whitespace().any(|c| c == "embed" || c == "nightgallery") {
        done(n);
        return hard(&final_url);
    }
    // Same browser module on both pages, or a normal load.
    let module = |d: &web_sys::Document| d.query_selector("script[type=module]").ok().flatten().and_then(|s| s.text_content()).map(|t| t.contains("nyxframe_web_public"));
    if module(&next) != module(&doc()) {
        done(n);
        return hard(&final_url);
    }
    swap(&next, &new_body, &final_url, push);
    done(n);
}

fn swap(next: &web_sys::Document, new_body: &web_sys::HtmlElement, url: &str, push: bool) {
    // The old page's own unload work (players save progress), then undo its wiring.
    if let Ok(ev) = web_sys::Event::new("pagehide") {
        let _ = win().dispatch_event(&ev);
    }
    leave_page();
    crate::reset_page_state();

    let d = doc();
    d.set_title(&next.title());
    // <html> attributes (theme, look) and <body> attributes (signed in...).
    if let (Some(old), Some(new)) = (d.document_element(), next.document_element()) {
        copy_attrs(&old, &new);
    }
    if let Some(old) = d.body() {
        copy_attrs(&old, new_body);
        // Keep the persistent nodes, replace everything else.
        let kids = old.children();
        let mut drop = Vec::new();
        for i in 0..kids.length() {
            if let Some(k) = kids.item(i) {
                if !PERSIST.iter().any(|p| k.class_list().contains(p)) {
                    drop.push(k);
                }
            }
        }
        for k in drop {
            k.remove();
        }
        let first_kept = old.first_element_child();
        let incoming = new_body.children();
        let mut nodes = Vec::new();
        for i in 0..incoming.length() {
            if let Some(k) = incoming.item(i) {
                nodes.push(k);
            }
        }
        for k in nodes {
            let adopted = d.adopt_node(&k).ok().and_then(|n| n.dyn_into::<Element>().ok()).unwrap_or(k);
            let _ = match &first_kept {
                Some(f) => old.insert_before(&adopted, Some(f)),
                None => old.append_child(&adopted),
            };
        }
    }
    // Per-page head styles: the look and personal CSS.
    for id in ["look", "own-css"] {
        let fresh = next.get_element_by_id(id);
        match (d.get_element_by_id(id), fresh) {
            (Some(o), Some(f)) => o.set_text_content(f.text_content().as_deref()),
            (Some(o), None) => o.remove(),
            (None, Some(f)) => {
                if let (Some(head), Ok(node)) = (d.head(), d.adopt_node(&f)) {
                    let _ = head.append_child(&node);
                }
            }
            (None, None) => {}
        }
    }
    if let Ok(h) = win().history() {
        let shown = web_sys::Url::new(url).map(|u| format!("{}{}{}", u.pathname(), u.search(), u.hash())).unwrap_or_else(|_| url.to_string());
        if push {
            let _ = h.push_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&shown));
        } else {
            let _ = h.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&shown));
        }
    }
    SHOWN.with(|s| *s.borrow_mut() = here());
    // Scroll: Back / Forward to where that page was left, else to the
    // #hash target, else the top.
    let hash = win().location().hash().unwrap_or_default();
    let back_to = if push { None } else { SCROLLS.with(|m| m.borrow().get(&here()).copied()) };
    match (back_to, hash.strip_prefix('#').filter(|h| !h.is_empty()).and_then(|h| d.get_element_by_id(h))) {
        (Some(y), _) => win().scroll_to_with_x_and_y(0.0, y),
        (None, Some(t)) => t.scroll_into_view(),
        (None, None) => win().scroll_to_with_x_and_y(0.0, 0.0),
    }
    crate::rewire();
    if let Some(y) = back_to {
        // Images above may still be sizing: once more after they settle.
        after(120, move || win().scroll_to_with_x_and_y(0.0, y));
    }
}

fn copy_attrs(old: &Element, new: &Element) {
    let names = old.get_attribute_names();
    for i in 0..names.length() {
        if let Some(n) = names.get(i).as_string() {
            if !new.has_attribute(&n) && n != "data-nyx-boot" {
                let _ = old.remove_attribute(&n);
            }
        }
    }
    let names = new.get_attribute_names();
    for i in 0..names.length() {
        if let Some(n) = names.get(i).as_string() {
            if let Some(v) = new.get_attribute(&n) {
                let _ = old.set_attribute(&n, &v);
            }
        }
    }
}
