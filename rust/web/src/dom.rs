//! Small helpers over web-sys: finding elements, events, timers, fetch,
//! local storage, the clipboard and toasts.

use serde_json::{Value, json};
use std::future::Future;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Document, Element, Event, EventTarget, HtmlElement, Window};

pub fn win() -> Window {
    web_sys::window().expect("window")
}

pub fn doc() -> Document {
    win().document().expect("document")
}

pub fn q(sel: &str) -> Option<Element> {
    doc().query_selector(sel).ok().flatten()
}

pub fn qin(root: &Element, sel: &str) -> Option<Element> {
    root.query_selector(sel).ok().flatten()
}

fn list(nl: web_sys::NodeList) -> Vec<Element> {
    (0..nl.length()).filter_map(|i| nl.item(i)?.dyn_into::<Element>().ok()).collect()
}

pub fn qall(sel: &str) -> Vec<Element> {
    doc().query_selector_all(sel).map(list).unwrap_or_default()
}

pub fn qall_in(root: &Element, sel: &str) -> Vec<Element> {
    root.query_selector_all(sel).map(list).unwrap_or_default()
}

/// Adds a listener for the page's lifetime.
pub fn on(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnMut(Event) + 'static) {
    on_dyn(t.as_ref(), ev, Box::new(f), false);
}

// The helpers box first and register through one non-generic function, so
// the module doesn't carry a copy of the registration code per listener.
fn on_dyn(t: &EventTarget, ev: &str, f: Box<dyn FnMut(Event)>, capture: bool) {
    let c = Closure::wrap(f);
    let _ = t.add_event_listener_with_callback_and_bool(ev, c.as_ref().unchecked_ref(), capture);
    track_listener(t, ev, c.as_ref(), capture);
    c.forget();
}

fn listen_opts(t: &EventTarget, ev: &str, f: Box<dyn FnMut(Event)>, opts: &js_sys::Object) {
    let c = Closure::wrap(f);
    let add = js_sys::Reflect::get(t, &"addEventListener".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok());
    if let Some(add) = add {
        let _ = add.call3(t, &ev.into(), c.as_ref(), opts);
    }
    track_listener(t, ev, c.as_ref(), false);
    c.forget();
}

// ---- page lifetime (soft navigation, nav.rs) ----------------------------------------------
// The site swaps pages without reloading (so background music never stops).
// Everything a page wires up on objects that outlive it (window, document,
// <html>, <body>) and every timer is recorded here and undone by
// `leave_page`; listeners on the page's own elements go with the elements.
// Things meant to last across pages (music, navigation, pop-up cards) use
// the `*_keep` helpers or run inside `keep`.

struct Tracked {
    target: EventTarget,
    ev: String,
    f: js_sys::Function,
    capture: bool,
}

thread_local! {
    static KEEP: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static PAGE_LISTENERS: std::cell::RefCell<Vec<Tracked>> = const { std::cell::RefCell::new(Vec::new()) };
    static PAGE_INTERVALS: std::cell::RefCell<Vec<i32>> = const { std::cell::RefCell::new(Vec::new()) };
    static PAGE_TIMEOUTS: std::cell::RefCell<std::collections::HashSet<i32>> = std::cell::RefCell::new(std::collections::HashSet::new());
    static LEAVE_HOOKS: std::cell::RefCell<Vec<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn keeping() -> bool {
    KEEP.with(|k| k.get() > 0)
}

/// Runs `f` with everything it registers kept across soft navigations.
pub fn keep<R>(f: impl FnOnce() -> R) -> R {
    KEEP.with(|k| k.set(k.get() + 1));
    let r = f();
    KEEP.with(|k| k.set(k.get() - 1));
    r
}

fn page_global(t: &EventTarget) -> bool {
    let v: &JsValue = t.as_ref();
    let d = doc();
    *v == JsValue::from(win()) || *v == JsValue::from(d.clone()) || d.document_element().is_some_and(|e| *v == JsValue::from(e)) || d.body().is_some_and(|b| *v == JsValue::from(b))
}

fn track_listener(t: &EventTarget, ev: &str, f: &JsValue, capture: bool) {
    if keeping() || !page_global(t) {
        return;
    }
    if let Some(f) = f.dyn_ref::<js_sys::Function>() {
        PAGE_LISTENERS.with(|l| l.borrow_mut().push(Tracked { target: t.clone(), ev: ev.to_string(), f: f.clone(), capture }));
    }
}

/// Runs `f` when the page is left by a soft navigation (close streams...).
pub fn on_leave(f: impl FnOnce() + 'static) {
    if !keeping() {
        LEAVE_HOOKS.with(|h| h.borrow_mut().push(Box::new(f)));
    }
}

/// Undoes the current page's wiring before the next page is swapped in.
pub fn leave_page() {
    let hooks: Vec<Box<dyn FnOnce()>> = LEAVE_HOOKS.with(|h| std::mem::take(&mut *h.borrow_mut()));
    for f in hooks {
        f();
    }
    for t in PAGE_LISTENERS.with(|l| std::mem::take(&mut *l.borrow_mut())) {
        let _ = t.target.remove_event_listener_with_callback_and_bool(&t.ev, &t.f, t.capture);
    }
    for h in PAGE_INTERVALS.with(|l| std::mem::take(&mut *l.borrow_mut())) {
        win().clear_interval_with_handle(h);
    }
    for h in PAGE_TIMEOUTS.with(|l| std::mem::take(&mut *l.borrow_mut())) {
        win().clear_timeout_with_handle(h);
    }
}

/// `on` that lasts across soft navigations.
#[allow(dead_code)]
pub fn on_keep(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnMut(Event) + 'static) {
    keep(|| on(t, ev, f));
}

/// `on_capture` that lasts across soft navigations.
pub fn on_capture_keep(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnMut(Event) + 'static) {
    keep(|| on_capture(t, ev, f));
}

/// `every_handle` that lasts across soft navigations.
pub fn every_keep(ms: i32, f: impl FnMut() + 'static) -> i32 {
    keep(|| every_handle(ms, f))
}

/// `after` that lasts across soft navigations.
pub fn after_keep(ms: i32, f: impl FnOnce() + 'static) -> i32 {
    keep(|| after(ms, f))
}

/// A capture-phase listener for the page's lifetime.
pub fn on_capture(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnMut(Event) + 'static) {
    on_dyn(t.as_ref(), ev, Box::new(f), true);
}

/// A passive listener (scroll/touch) for the page's lifetime.
pub fn on_passive(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnMut(Event) + 'static) {
    let o = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&o, &"passive".into(), &JsValue::TRUE);
    listen_opts(t.as_ref(), ev, Box::new(f), &o);
}

/// A listener that runs once.
pub fn once(t: &impl AsRef<EventTarget>, ev: &str, f: impl FnOnce(Event) + 'static) {
    let o = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&o, &"once".into(), &JsValue::TRUE);
    let mut f = Some(f);
    listen_opts(t.as_ref(), ev, Box::new(move |e| {
        if let Some(f) = f.take() {
            f(e);
        }
    }), &o);
}

/// Runs `f` every `ms` milliseconds for the page's lifetime.
pub fn every(ms: i32, f: impl FnMut() + 'static) {
    every_handle(ms, f);
}

/// Runs `f` every `ms` ms; returns the handle for [`stop_every`].
pub fn every_handle(ms: i32, f: impl FnMut() + 'static) -> i32 {
    every_dyn(ms, Box::new(f))
}

fn every_dyn(ms: i32, f: Box<dyn FnMut()>) -> i32 {
    let c = Closure::wrap(f);
    let h = win().set_interval_with_callback_and_timeout_and_arguments_0(c.as_ref().unchecked_ref(), ms).unwrap_or(0);
    c.forget();
    if !keeping() {
        PAGE_INTERVALS.with(|l| l.borrow_mut().push(h));
    }
    h
}

pub fn stop_every(handle: i32) {
    win().clear_interval_with_handle(handle);
}

/// Runs `f` once after `ms`; returns the handle for [`cancel`].
pub fn after(ms: i32, f: impl FnOnce() + 'static) -> i32 {
    after_dyn(ms, Box::new(f))
}

fn after_dyn(ms: i32, f: Box<dyn FnOnce()>) -> i32 {
    if keeping() {
        let c = Closure::once_into_js(f);
        return win().set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), ms).unwrap_or(0);
    }
    // Page timeouts are forgotten once they fire (so the set stays small).
    let slot = std::rc::Rc::new(std::cell::Cell::new(0));
    let s2 = slot.clone();
    let c = Closure::once_into_js(Box::new(move || {
        PAGE_TIMEOUTS.with(|l| l.borrow_mut().remove(&s2.get()));
        f();
    }) as Box<dyn FnOnce()>);
    let h = win().set_timeout_with_callback_and_timeout_and_arguments_0(c.unchecked_ref(), ms).unwrap_or(0);
    slot.set(h);
    PAGE_TIMEOUTS.with(|l| l.borrow_mut().insert(h));
    h
}

pub fn cancel(handle: i32) {
    win().clear_timeout_with_handle(handle);
}

pub fn spawn(f: impl Future<Output = ()> + 'static) {
    spawn_dyn(Box::pin(f));
}

fn spawn_dyn(f: std::pin::Pin<Box<dyn Future<Output = ()>>>) {
    wasm_bindgen_futures::spawn_local(f);
}

pub fn data(e: &Element, k: &str) -> Option<String> {
    e.get_attribute(&format!("data-{k}"))
}

/// The element an event happened on (or inside), matching `sel`.
pub fn closest(e: &Event, sel: &str) -> Option<Element> {
    e.target()?.dyn_into::<Element>().ok()?.closest(sel).ok().flatten()
}

pub fn set_hidden(e: &Element, hidden: bool) {
    if let Some(h) = e.dyn_ref::<HtmlElement>() {
        h.set_hidden(hidden);
    }
}

pub fn is_hidden(e: &Element) -> bool {
    e.dyn_ref::<HtmlElement>().is_some_and(|h| h.hidden())
}

pub fn style(e: &Element, prop: &str, val: &str) {
    if let Some(h) = e.dyn_ref::<HtmlElement>() {
        let _ = h.style().set_property(prop, val);
    }
}

pub fn text(e: &Element, t: &str) {
    e.set_text_content(Some(t));
}

pub fn class(e: &Element, name: &str, on: bool) {
    let _ = e.class_list().toggle_with_force(name, on);
}

pub fn has_class(e: &Element, name: &str) -> bool {
    e.class_list().contains(name)
}

pub fn make(tag: &str, cls: &str) -> Element {
    let e = doc().create_element(tag).expect("element");
    if !cls.is_empty() {
        e.set_class_name(cls);
    }
    e
}

pub fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

pub fn now_ms() -> f64 {
    js_sys::Date::now()
}

pub fn origin() -> String {
    win().location().origin().unwrap_or_default()
}

pub fn go(href: &str) {
    let _ = win().location().set_href(href);
}

pub fn store_get(k: &str) -> Option<String> {
    win().local_storage().ok().flatten()?.get_item(k).ok().flatten()
}

pub fn store_set(k: &str, v: &str) {
    if let Some(s) = win().local_storage().ok().flatten() {
        let _ = s.set_item(k, v);
    }
}

pub fn confirm(msg: &str) -> bool {
    win().confirm_with_message(msg).unwrap_or(false)
}

/// JSON request with the session cookie; Err carries the server's message.
pub async fn fetch_json(method: &str, url: &str, body: Option<Value>, keepalive: bool) -> Result<Value, String> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    if let Some(b) = body {
        let h = web_sys::Headers::new().map_err(|_| "headers")?;
        let _ = h.set("Content-Type", "application/json");
        init.set_headers(&h);
        init.set_body(&JsValue::from_str(&b.to_string()));
    }
    if keepalive {
        // Not in web-sys's RequestInit yet: set by name.
        let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &JsValue::TRUE);
    }
    let resp = JsFuture::from(win().fetch_with_str_and_init(url, &init)).await.map_err(|_| "The connection failed.".to_string())?;
    let resp: web_sys::Response = resp.dyn_into().map_err(|_| "Bad response")?;
    let text = match resp.text() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()).unwrap_or_default(),
        Err(_) => String::new(),
    };
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
    if resp.ok() { Ok(v) } else { Err(v["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("Request failed ({})", resp.status()))) }
}

/// A toast at the bottom of the page (the site's `.toasts` box).
pub fn toast(msg: &str) {
    let d = doc();
    let boxed = q(".toasts").unwrap_or_else(|| {
        let b = make("div", "toasts");
        if let Some(body) = d.body() {
            let _ = body.append_child(&b);
        }
        b
    });
    let t = make("div", "toast");
    text(&t, msg);
    let _ = boxed.append_child(&t);
    let t2 = t.clone();
    after(3200, move || class(&t2, "out", true));
    after(3700, move || t.remove());
}

/// Copies text; falls back to a prompt where the clipboard is blocked.
pub fn copy(text_: String, done: String) {
    let nav = win().navigator();
    let cb = js_sys::Reflect::get(&nav, &"clipboard".into()).ok().filter(|c| c.is_object());
    let write = cb.and_then(|c| {
        let f = js_sys::Reflect::get(&c, &"writeText".into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
        f.call1(&c, &JsValue::from_str(&text_)).ok()?.dyn_into::<js_sys::Promise>().ok()
    });
    match write {
        Some(p) => spawn(async move {
            if JsFuture::from(p).await.is_ok() {
                toast(&done);
            } else {
                let _ = win().prompt_with_message_and_default("Copy this:", &text_);
            }
        }),
        None => {
            let _ = win().prompt_with_message_and_default("Copy this:", &text_);
        }
    }
}

/// Calls a JS method by name (for APIs web-sys keeps behind unstable flags:
/// wake lock, locale formatting).
pub fn call(obj: &JsValue, method: &str, args: &[JsValue]) -> Option<JsValue> {
    let f = js_sys::Reflect::get(obj, &method.into()).ok()?.dyn_into::<js_sys::Function>().ok()?;
    let a = js_sys::Array::new();
    for x in args {
        a.push(x);
    }
    f.apply(obj, &a).ok()
}

/// A plain JS object from string pairs.
pub fn obj(pairs: &[(&str, &str)]) -> JsValue {
    let o = js_sys::Object::new();
    for (k, v) in pairs {
        let _ = js_sys::Reflect::set(&o, &(*k).into(), &(*v).into());
    }
    o.into()
}

/// "1:05" / "1:02:03".
pub fn clock(seconds: f64) -> String {
    nyxframe_player::clip::link_time(seconds)
}
