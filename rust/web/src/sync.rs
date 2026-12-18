//! Account syncing on the website (both modules, kept small):
//!
//! - the live change stream (`/api/me/sync/events`): one per tab, kept across
//!   soft navigations. It refreshes the bell the moment something arrives
//!   (the 30 s poll stands down while it's live), hands other modules a
//!   `nyx-sync` window event with the kind that changed, pops "Continue
//!   watching" when another device hands a video over, and leaves the page
//!   when this device is signed out;
//! - "Continue on another device…" in the share menu (handoff);
//! - the account switcher in the user menu;
//! - "Sign in with your phone" on the login page (QR code, approved in the
//!   app or on a signed-in phone).

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, EventSource, MessageEvent};

thread_local! {
    static LIVE: Cell<bool> = const { Cell::new(false) };
    static ES: RefCell<Option<EventSource>> = const { RefCell::new(None) };
    static BACKOFF: Cell<i32> = const { Cell::new(2_000) };
}

/// The stream is open (the bell doesn't need to poll).
pub fn live() -> bool {
    LIVE.with(Cell::get)
}

/// Once per tab (boot), not per soft navigation.
pub fn start() {
    if signed_in() {
        connect();
    }
}

/// Per page: buttons this page has.
pub fn wire() {
    accounts_button();
    phone_login();
}

fn connect() {
    if ES.with(|e| e.borrow().is_some()) {
        return;
    }
    let Ok(es) = EventSource::new("/api/me/sync/events") else { return };
    let opened = Closure::<dyn FnMut(web_sys::Event)>::new(|_| {
        LIVE.with(|l| l.set(true));
        BACKOFF.with(|b| b.set(2_000));
    });
    let _ = es.add_event_listener_with_callback("hello", opened.as_ref().unchecked_ref());
    opened.forget();
    let change = Closure::<dyn FnMut(MessageEvent)>::new(|e: MessageEvent| {
        let d: Value = e.data().as_string().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        on_change(&d);
    });
    let _ = es.add_event_listener_with_callback("change", change.as_ref().unchecked_ref());
    change.forget();
    let resync = Closure::<dyn FnMut(web_sys::Event)>::new(|_| {
        crate::app::refresh_dots();
        tell("all");
    });
    let _ = es.add_event_listener_with_callback("resync", resync.as_ref().unchecked_ref());
    resync.forget();
    let es2 = es.clone();
    let err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_| {
        LIVE.with(|l| l.set(false));
        // The browser retries by itself unless the server refused (closed):
        // then try again later, backing off to 5 minutes.
        if es2.ready_state() == EventSource::CLOSED {
            ES.with(|e| *e.borrow_mut() = None);
            let wait = BACKOFF.with(|b| {
                let w = b.get();
                b.set((w * 2).min(300_000));
                w
            });
            after_keep(wait, connect);
        }
    });
    es.set_onerror(Some(err.as_ref().unchecked_ref()));
    err.forget();
    ES.with(|e| *e.borrow_mut() = Some(es));
}

/// Tells the page's modules what changed (`window` event `nyx-sync`, detail = kind).
fn tell(kind: &str) {
    let init = web_sys::CustomEventInit::new();
    init.set_detail(&JsValue::from_str(kind));
    if let Ok(ev) = web_sys::CustomEvent::new_with_event_init_dict("nyx-sync", &init) {
        let _ = win().dispatch_event(&ev);
    }
}

fn on_change(d: &Value) {
    let kind = s(d, "kind").to_string();
    match kind.as_str() {
        "notify" | "messages" => crate::app::refresh_dots(),
        "handoff" => handoff_arrived(d),
        "signed_out" => {
            if let Some(es) = ES.with(|e| e.borrow_mut().take()) {
                es.close();
            }
            toast_kind("This device was signed out.", "bad");
            reload_after(1500);
            return;
        }
        _ => {}
    }
    tell(&kind);
}

fn handoff_arrived(d: &Value) {
    let media = id(d, "media_id");
    if media <= 0 {
        return;
    }
    let t = n(d, "t").max(0.0) as i64;
    let href = format!("/media/{media}{}", if t > 0 { format!("?t={t}") } else { String::new() });
    let from = s(d, "from").to_string();
    let go = href.clone();
    crate::notify::pop(crate::notify::Pop {
        art: format!("<img src=\"/api/media/{media}/thumb\" alt=\"\">"),
        kicker: "Continue watching".into(),
        title: if from.is_empty() { "From your other device".into() } else { format!("From {from}") },
        body: if t > 0 { format!("Pick up at {}", clock(t)) } else { "Start it here".into() },
        href: Some(href),
        actions: vec![("Play here".into(), Rc::new(move || {
            let _ = win().location().set_href(&go);
        }))],
        ms: 20_000,
        key: Some("handoff".into()),
    });
}

fn clock(t: i64) -> String {
    if t >= 3600 { format!("{}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60) } else { format!("{}:{:02}", t / 60, t % 60) }
}

// ---- a small sheet (dialog) ----------------------------------------------------------------------

fn sheet(title: &str, html: &str) -> Element {
    for old in qall(".nx-sheet") {
        old.remove();
    }
    let wrap = doc().create_element("div").expect("div");
    wrap.set_class_name("nx-sheet");
    wrap.set_inner_html(&format!(
        "<div class=\"nx-sheet-box\" role=\"dialog\" aria-modal=\"true\" aria-label=\"{t}\"><div class=\"nx-sheet-head\"><b>{t}</b><button class=\"iconbtn\" data-sheet-close aria-label=\"Close\">✕</button></div><div class=\"nx-sheet-body\">{html}</div></div>",
        t = esc(title)
    ));
    let w2 = wrap.clone();
    on(&wrap, "click", move |e| {
        let backdrop = e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t == w2);
        if backdrop || closest(&e, "[data-sheet-close]").is_some() {
            w2.remove();
        }
    });
    if let Some(b) = doc().body() {
        let _ = b.append_child(&wrap);
    }
    wrap
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

// ---- handoff (share menu) -------------------------------------------------------------------------

/// "Continue on another device…": lists your other devices, sends the video there.
pub fn handoff_menu(media: i64, t: f64) {
    if !signed_in() {
        need_login();
        return;
    }
    let box_ = sheet("Continue on…", "<p class=\"dim\">Finding your devices…</p>");
    spawn(async move {
        let Ok(d) = get("/api/me/sessions").await else { return };
        let others: Vec<Value> = arr(&d["sessions"]).into_iter().filter(|x| !truthy(&x["current"])).collect();
        let Some(body) = qin(&box_, ".nx-sheet-body") else { return };
        if others.is_empty() {
            body.set_inner_html("<p class=\"dim\">You're not signed in anywhere else. Sign in on your phone or Apple TV and it shows up here.</p>");
            return;
        }
        let mut html = String::from("<div class=\"nx-list\">");
        for x in &others {
            let dot = if truthy(&x["online"]) { "<span class=\"nx-dot on\"></span>" } else { "<span class=\"nx-dot\"></span>" };
            html.push_str(&format!(
                "<button class=\"nx-row\" data-handoff-to=\"{}\">{dot}<span>{}</span><small>{}</small></button>",
                esc(s(x, "id")),
                esc(s(x, "device")),
                if truthy(&x["online"]) { "Open now".to_string() } else { format!("Last seen {}", ago(s(x, "last_seen_at"))) }
            ));
        }
        html.push_str("</div>");
        body.set_inner_html(&html);
        let b2 = box_.clone();
        on(&body, "click", move |e| {
            let Some(row) = closest(&e, "[data-handoff-to]") else { return };
            let device = data(&row, "handoff-to").unwrap_or_default();
            let b3 = b2.clone();
            guard(async move {
                let r = post("/api/me/handoff", json!({ "media_id": media, "t": t, "device": device })).await?;
                toast_kind(if truthy(&r["live"]) { "Sent. It's ready on the other device." } else { "Sent. It opens there the next time Nyxframe is open (within 2 minutes)." }, "good");
                b3.remove();
                Ok(())
            });
        });
    });
}

// ---- account switcher -------------------------------------------------------------------------------

fn accounts_button() {
    for b in qall("[data-accounts]") {
        on(&b, "click", |e| {
            e.prevent_default();
            open_accounts();
        });
    }
}

fn open_accounts() {
    let box_ = sheet("Switch account", "<p class=\"dim\">Loading…</p>");
    spawn(async move {
        let Ok(d) = get("/api/auth/accounts").await else { return };
        let Some(body) = qin(&box_, ".nx-sheet-body") else { return };
        let list = arr(&d["accounts"]);
        let mut html = String::from("<div class=\"nx-list\">");
        for a in &list {
            let name = if s(a, "display_name").is_empty() { s(a, "username") } else { s(a, "display_name") };
            html.push_str(&format!(
                "<div class=\"nx-row{}\">{}<span>{}<small>@{}</small></span>{}</div>",
                if truthy(&a["current"]) { " on" } else { "" },
                avatar(a, "sm"),
                esc(name),
                esc(s(a, "username")),
                if truthy(&a["current"]) {
                    "<small>Using now</small>".to_string()
                } else {
                    format!("<button class=\"btn sm primary\" data-acct-switch=\"{0}\">Switch</button><button class=\"iconbtn\" data-acct-forget=\"{0}\" aria-label=\"Remove\">✕</button>", id(a, "id"))
                }
            ));
        }
        html.push_str("</div>");
        if (list.len() as i64) < id(&d, "max") {
            html.push_str("<button class=\"btn\" data-acct-add style=\"width:100%;justify-content:center;margin-top:10px\">Add another account</button>");
        }
        html.push_str("<p class=\"dim\" style=\"margin-top:10px\">Accounts stay signed in on this browser only. Signing one out anywhere removes it here too.</p>");
        body.set_inner_html(&html);
        on(&body, "click", |e| {
            if let Some(b) = closest(&e, "[data-acct-switch]") {
                let to: i64 = data(&b, "acct-switch").and_then(|v| v.parse().ok()).unwrap_or(0);
                guard(async move {
                    post("/api/auth/accounts/switch", json!({ "user_id": to })).await?;
                    let _ = win().location().set_href("/");
                    Ok(())
                });
            } else if let Some(b) = closest(&e, "[data-acct-forget]") {
                let to: i64 = data(&b, "acct-forget").and_then(|v| v.parse().ok()).unwrap_or(0);
                guard(async move {
                    post("/api/auth/accounts/forget", json!({ "user_id": to })).await?;
                    open_accounts();
                    Ok(())
                });
            } else if closest(&e, "[data-acct-add]").is_some() {
                guard(async move {
                    post("/api/auth/accounts/add", json!({})).await?;
                    let _ = win().location().set_href("/login?next=/");
                    Ok(())
                });
            }
        });
    });
}

// ---- sign in with your phone -------------------------------------------------------------------------

fn phone_login() {
    let (Some(btn), Some(box_)) = (q("[data-phone-login]"), q("[data-phone-login-box]")) else { return };
    let busy = Rc::new(Cell::new(false));
    on(&btn, "click", move |_| {
        if busy.replace(true) {
            return;
        }
        let (box_, busy) = (box_.clone(), busy.clone());
        guard(async move {
            let d = post("/api/auth/device/start", json!({ "device": "Web browser", "web": true })).await.inspect_err(|_| busy.set(false))?;
            set_hidden(&box_, false);
            box_.set_inner_html(&format!(
                "<div class=\"qr\">{}</div><p>Scan with your phone's camera, or open <b>{}</b> and enter <b class=\"code\">{}</b>.</p><p class=\"dim\" data-phone-state>Waiting for your phone…</p>",
                s(&d, "qr_svg"),
                esc(s(&d, "verify_url")),
                esc(s(&d, "user_code"))
            ));
            let code = s(&d, "device_code").to_string();
            let every_ms = (n(&d, "interval").max(3.0) * 1000.0) as i32;
            let tries = Rc::new(Cell::new(0));
            let handle = Rc::new(Cell::new(0));
            let h2 = handle.clone();
            let id_ = every_handle(every_ms, move || {
                tries.set(tries.get() + 1);
                if tries.get() > 200 {
                    stop_every(h2.get());
                    return;
                }
                let (code, h3, busy) = (code.clone(), h2.clone(), busy.clone());
                spawn(async move {
                    let Ok(r) = post("/api/auth/device/poll", json!({ "device_code": code, "web": true })).await else { return };
                    match s(&r, "status") {
                        "approved" => {
                            stop_every(h3.get());
                            let next = query("next").filter(|n| n.starts_with('/') && !n.starts_with("//")).unwrap_or_else(|| "/".into());
                            let _ = win().location().set_href(&next);
                        }
                        "expired" => {
                            stop_every(h3.get());
                            busy.set(false);
                            if let Some(st) = q("[data-phone-state]") {
                                text(&st, "That code expired. Press the button again for a new one.");
                            }
                        }
                        _ => {}
                    }
                });
            });
            handle.set(id_);
            Ok(())
        });
    });
}
