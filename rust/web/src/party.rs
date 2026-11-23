//! Watch parties (watch page with `?party=CODE`): joins the room's event
//! stream, keeps the video on the room's frame with
//! `nyxframe_player::party` (speed nudges, seeks, play/pause), and runs
//! the chat, reactions and host controls.

use crate::dom::*;
use nyxframe_player::party::{self, ClockSync, Correction, State as Room};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, EventSource, HtmlInputElement, HtmlVideoElement, MessageEvent};

struct P {
    panel: Element,
    code: String,
    host_key: String,
    status: Element,
    video: RefCell<Option<HtmlVideoElement>>,
    clock: RefCell<ClockSync>,
    room: Cell<Option<Room>>,
    me: Cell<Option<i64>>,
    token: RefCell<String>,
    is_host: Cell<bool>,
    anyone: Cell<bool>,
    ended: Cell<bool>,
    /// Events our own corrections will cause (not the viewer's doing).
    /// (until when, in ms) — consumed by the first matching event.
    expect_play: Cell<f64>,
    expect_pause: Cell<f64>,
    expect_seek: Cell<f64>,
    join_btn: RefCell<Option<Element>>,
    /// The live stream (replaced on reconnect), whether the player hooks and
    /// timers are in place (once per page), and reconnect attempts so far.
    es: RefCell<Option<EventSource>>,
    wired: Cell<bool>,
    retries: Cell<u32>,
}

/// Marks an event our own correction is about to cause (for 2.5 s).
fn expect(c: &Cell<f64>) {
    c.set(now_ms() + 2500.0);
}

fn say(p: &P, t: &str) {
    text(&p.status, t);
}

pub fn start() {
    let Some(panel) = q("#party") else { return };
    let Some(code) = data(&panel, "code").and_then(|c| party::normalize_code(&c)) else { return };
    let Some(status) = qin(&panel, ".party-status") else { return };
    let p = Rc::new(P {
        host_key: store_get(&format!("nyx.party.{code}")).unwrap_or_default(),
        panel,
        code,
        status,
        video: RefCell::new(None),
        clock: RefCell::new(ClockSync::new()),
        room: Cell::new(None),
        me: Cell::new(None),
        token: RefCell::new(String::new()),
        is_host: Cell::new(false),
        anyone: Cell::new(false),
        ended: Cell::new(false),
        expect_play: Cell::new(0.0),
        expect_pause: Cell::new(0.0),
        expect_seek: Cell::new(0.0),
        join_btn: RefCell::new(None),
        es: RefCell::new(None),
        wired: Cell::new(false),
        retries: Cell::new(0),
    });
    wire_panel(&p);
    // Signed-in people use their name; the host is "Host"; other guests pick one.
    if data(&p.panel, "signed-in").is_none() && p.host_key.is_empty() && store_get("nyx.party.name").is_none() {
        // Guests pick a name first.
        p.status.set_inner_html(r#"<form class="party-name"><input maxlength="24" placeholder="Your name" aria-label="Your name" required><button class="btn sm primary">Join</button></form>"#);
        if let Some(form) = qin(&p.status, "form") {
            let p2 = p.clone();
            on(&form, "submit", move |e| {
                e.prevent_default();
                let name = qin(&p2.status, "input").and_then(|i| i.dyn_into::<HtmlInputElement>().ok()).map(|i| i.value()).unwrap_or_default();
                store_set("nyx.party.name", name.trim());
                wait_video(p2.clone());
            });
        }
    } else {
        wait_video(p);
    }
}

/// The player builds its <video> on load; join once it's there.
fn wait_video(p: Rc<P>) {
    say(&p, "Connecting…");
    match q("#nyx-player video").and_then(|v| v.dyn_into::<HtmlVideoElement>().ok()) {
        Some(v) => {
            *p.video.borrow_mut() = Some(v);
            connect(p);
        }
        None => {
            after(150, move || wait_video(p));
        }
    }
}

fn post(p: &Rc<P>, path: &str, body: Value, then: impl FnOnce(Result<Value, String>) + 'static) {
    let url = format!("/api/parties/{}{path}", p.code);
    spawn(async move { then(fetch_json("POST", &url, Some(body), false).await) });
}

fn set_room(p: &P, st: &Value) {
    if st.is_object() {
        p.room.set(Some(Room {
            playing: st["playing"].as_bool().unwrap_or(false),
            position: st["position"].as_f64().unwrap_or(0.0),
            rate: st["rate"].as_f64().unwrap_or(1.0),
            at_ms: st["at_ms"].as_f64().unwrap_or(0.0),
        }));
    }
}

fn msg(e: &web_sys::Event) -> Value {
    e.dyn_ref::<MessageEvent>().and_then(|m| m.data().as_string()).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn connect(p: Rc<P>) {
    let name = store_get("nyx.party.name").unwrap_or_default();
    let url = format!("/api/parties/{}/events?name={}&host_key={}", p.code, String::from(js_sys::encode_uri_component(&name)), String::from(js_sys::encode_uri_component(&p.host_key)));
    let Ok(es) = EventSource::new(&url) else {
        say(&p, "Couldn't connect.");
        return;
    };
    if let Some(old) = p.es.borrow_mut().replace(es.clone()) {
        old.close();
    }
    // A soft navigation away closes the stream (the page is gone).
    {
        let (p2, es2) = (p.clone(), es.clone());
        on_leave(move || {
            p2.ended.set(true);
            es2.close();
        });
    }
    let p2 = p.clone();
    on(&es, "hello", move |e| {
        let d = msg(&e);
        p2.retries.set(0);
        p2.me.set(d["member_id"].as_i64());
        *p2.token.borrow_mut() = d["member_token"].as_str().unwrap_or("").to_string();
        p2.is_host.set(d["host"].as_bool() == Some(true));
        p2.anyone.set(d["anyone_controls"].as_bool() == Some(true));
        set_room(&p2, &d["state"]);
        members(&p2, &d["members"]);
        if let Some(c) = qin(&p2.panel, ".party-chat") {
            c.set_inner_html("");
        }
        for m in d["chat"].as_array().into_iter().flatten() {
            chat(&p2, m);
        }
        if let Some(h) = qin(&p2.panel, ".party-host") {
            set_hidden(&h, !p2.is_host.get());
        }
        set_check(&p2, p2.anyone.get());
        say(&p2, &if p2.is_host.get() { "You're the host — everyone follows your player.".to_string() } else { format!("Watching with the room{}.", if p2.anyone.get() { " (anyone can control)" } else { "" }) });
        let p3 = p2.clone();
        spawn(async move {
            clock_sync(&p3).await;
            correct(&p3, true);
        });
    });
    let p2 = p.clone();
    on(&es, "state", move |e| {
        let d = msg(&e);
        set_room(&p2, &d);
        if d["by"].as_i64() != p2.me.get() {
            correct(&p2, true);
        }
    });
    let p2 = p.clone();
    on(&es, "members", move |e| members(&p2, &msg(&e)));
    let p2 = p.clone();
    on(&es, "chat", move |e| chat(&p2, &msg(&e)));
    on(&es, "react", move |e| float(msg(&e)["emoji"].as_str().unwrap_or("")));
    let p2 = p.clone();
    on(&es, "settings", move |e| {
        p2.anyone.set(msg(&e)["anyone_controls"].as_bool() == Some(true));
        set_check(&p2, p2.anyone.get());
        if !p2.is_host.get() {
            say(&p2, if p2.anyone.get() { "Anyone can control playback now." } else { "The host controls playback." });
        }
    });
    let p2 = p.clone();
    on(&es, "resync", move |_| {
        let p3 = p2.clone();
        spawn(async move {
            if let Ok(d) = fetch_json("GET", &format!("/api/parties/{}", p3.code), None, false).await {
                set_room(&p3, &d["state"]);
                correct(&p3, true);
            }
        });
    });
    let (p2, es2) = (p.clone(), es.clone());
    on(&es, "ended", move |_| {
        p2.ended.set(true);
        es2.close();
        say(&p2, "This watch party has ended.");
        class(&p2.panel, "over", true);
    });
    let (p2, es2) = (p.clone(), es.clone());
    on(&es, "error", move |_| {
        if p2.ended.get() {
            return;
        }
        say(&p2, "Reconnecting…");
        // The browser retries on its own after a dropped stream, but gives up
        // for good once a retry gets an error page (e.g. 502 while the server
        // restarts). Then start a new stream ourselves, backing off to 15 s.
        if es2.ready_state() == EventSource::CLOSED && p2.es.borrow().as_ref().is_some_and(|cur| cur == &es2) {
            let n = p2.retries.get();
            p2.retries.set(n + 1);
            let p3 = p2.clone();
            after((1000u32 << n.min(4)).min(15_000) as i32, move || {
                if !p3.ended.get() {
                    connect(p3);
                }
            });
        }
    });
    if p.wired.replace(true) {
        return;
    }
    hook_video(&p);
    let p2 = p.clone();
    every(600, move || correct(&p2, false));
    // The host keeps the room's clock fresh (buffering slows real playback).
    let p2 = p.clone();
    every(10_000, move || {
        let playing = p2.video.borrow().as_ref().is_some_and(|v| !v.paused());
        if p2.is_host.get() && !p2.ended.get() && playing {
            push(&p2);
        }
    });
    let p2 = p.clone();
    on(&p.panel, "click", move |e| {
        if closest(&e, "[data-party=leave]").is_some() {
            p2.ended.set(true);
            if let Some(es) = p2.es.borrow_mut().take() {
                es.close();
            }
        }
    });
}

async fn clock_sync(p: &Rc<P>) {
    for _ in 0..4 {
        let sent = now_ms();
        if let Ok(d) = fetch_json("GET", &format!("/api/parties/{}", p.code), None, false).await {
            if let Some(server) = d["server_now"].as_f64() {
                p.clock.borrow_mut().sample(sent, now_ms(), server);
            }
        }
    }
}

fn holding() -> bool {
    q("#nyx-player").is_some_and(|r| has_class(&r, "holding"))
}

fn correct(p: &Rc<P>, force: bool) {
    let (Some(me), Some(room)) = (p.me.get(), p.room.get()) else { return };
    let _ = me;
    if p.ended.get() || (p.is_host.get() && !force) {
        return; // the host is the clock
    }
    let Some(v) = p.video.borrow().clone() else { return };
    let d = v.duration();
    let now = p.clock.borrow().server_now(now_ms());
    match party::correct(v.current_time(), !v.paused(), &room, now, (d.is_finite() && d > 0.0).then_some(d)) {
        Correction::Seek { to } => {
            expect(&p.expect_seek);
            v.set_current_time(to);
        }
        Correction::Pause { at } => {
            expect(&p.expect_pause);
            let _ = v.pause();
            if (v.current_time() - at).abs() > 0.4 {
                expect(&p.expect_seek);
                v.set_current_time(at);
            }
        }
        Correction::Play => {
            expect(&p.expect_play);
            let Ok(promise) = v.play() else { return };
            let p2 = p.clone();
            spawn(async move {
                if JsFuture::from(promise).await.is_ok() {
                    if let Some(b) = p2.join_btn.borrow_mut().take() {
                        b.remove();
                    }
                    return;
                }
                p2.expect_play.set(0.0);
                // Autoplay blocked: one tap joins in.
                if p2.join_btn.borrow().is_some() {
                    return;
                }
                let b = make("button", "btn primary party-join");
                text(&b, "▶ Join the playback");
                let p3 = p2.clone();
                on(&b, "click", move |_| {
                    if let Some(v) = p3.video.borrow().as_ref() {
                        expect(&p3.expect_play);
                        let _ = v.play();
                    }
                    if let Some(b) = p3.join_btn.borrow_mut().take() {
                        b.remove();
                    }
                });
                let _ = p2.status.after_with_node_1(&b);
                *p2.join_btn.borrow_mut() = Some(b);
            });
        }
        Correction::Nudge { rate } | Correction::Hold { rate } => {
            if (v.playback_rate() - rate).abs() > 0.001 && !holding() {
                v.set_playback_rate(rate);
            }
        }
    }
}

fn push(p: &Rc<P>) {
    let Some(v) = p.video.borrow().clone() else { return };
    let rate = v.playback_rate();
    let mut body = json!({
        "playing": !v.paused(), "position": v.current_time(), "rate": if (rate - 1.0).abs() < 0.08 { 1.0 } else { rate },
        "member_id": p.me.get(), "member_token": *p.token.borrow(),
    });
    if p.is_host.get() {
        body["host_key"] = json!(p.host_key);
    }
    let p2 = p.clone();
    post(p, "/state", body, move |r| match r {
        Ok(d) => set_room(&p2, &d["state"]),
        Err(e) => toast(&e),
    });
}

fn hook_video(p: &Rc<P>) {
    let Some(v) = p.video.borrow().clone() else { return };
    for (ev, which) in [("play", 0), ("pause", 1), ("seeked", 2)] {
        let p2 = p.clone();
        on(&v, ev, move |_| {
            let flag = match which {
                0 => &p2.expect_play,
                1 => &p2.expect_pause,
                _ => &p2.expect_seek,
            };
            if flag.get() > now_ms() {
                flag.set(0.0);
                return;
            }
            if p2.me.get().is_none() || p2.ended.get() {
                return;
            }
            if p2.is_host.get() || p2.anyone.get() {
                push(&p2);
            } else {
                toast("The host controls playback");
                let p3 = p2.clone();
                after(50, move || correct(&p3, true));
            }
        });
    }
}

fn set_check(p: &P, on_: bool) {
    if let Some(c) = qin(&p.panel, "[data-party=anyone]").and_then(|c| c.dyn_into::<HtmlInputElement>().ok()) {
        c.set_checked(on_);
    }
}

fn members(p: &P, list: &Value) {
    let me = p.me.get();
    let html: String = list
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let host = m["host"].as_bool() == Some(true);
            format!(
                r#"<span class="party-who{}{}">{}{}</span>"#,
                if host { " host" } else { "" },
                if m["id"].as_i64() == me { " me" } else { "" },
                if host { "★ " } else { "" },
                esc(m["name"].as_str().unwrap_or(""))
            )
        })
        .collect();
    if let Some(bx) = qin(&p.panel, ".party-members") {
        bx.set_inner_html(&html);
    }
}

fn chat(p: &P, m: &Value) {
    let Some(bx) = qin(&p.panel, ".party-chat") else { return };
    let el = make("p", if m["member"].as_i64() == p.me.get() && p.me.get().is_some() { "mine" } else { "" });
    el.set_inner_html(&format!("<b>{}</b> {}", esc(m["name"].as_str().unwrap_or("")), esc(m["text"].as_str().unwrap_or(""))));
    let _ = bx.append_child(&el);
    while bx.child_element_count() > 80 {
        if let Some(f) = bx.first_element_child() {
            f.remove();
        }
    }
    bx.set_scroll_top(bx.scroll_height());
}

/// A reaction floating up the picture.
fn float(emoji: &str) {
    if emoji.is_empty() {
        return;
    }
    let Some(root) = q("#nyx-player") else { return };
    let el = make("span", "nyxp-float");
    text(&el, emoji);
    style(&el, "left", &format!("{}%", 8.0 + js_sys::Math::random() * 84.0));
    let _ = root.append_child(&el);
    after(2600, move || el.remove());
}

fn wire_panel(p: &Rc<P>) {
    if let Some(form) = qin(&p.panel, ".party-say") {
        let p2 = p.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let Some(input) = qin(&p2.panel, ".party-say input").and_then(|i| i.dyn_into::<HtmlInputElement>().ok()) else { return };
            let t = input.value().trim().to_string();
            if t.is_empty() || p2.me.get().is_none() {
                return;
            }
            input.set_value("");
            let p3 = p2.clone();
            post(&p2, "/chat", json!({ "member_id": p2.me.get(), "member_token": *p2.token.borrow(), "text": t }), move |r| {
                if let Err(e) = r {
                    say(&p3, &e);
                }
            });
        });
        if let Some(input) = qin(&form, "input") {
            on(&input, "keydown", |e| e.stop_propagation());
        }
    }
    let p2 = p.clone();
    on(&p.panel, "click", move |e| {
        if let Some(b) = closest(&e, "[data-react]") {
            if p2.me.get().is_some() {
                post(&p2, "/chat", json!({ "member_id": p2.me.get(), "member_token": *p2.token.borrow(), "reaction": data(&b, "react") }), |_| {});
            }
            return;
        }
        let Some(what) = closest(&e, "[data-party]").and_then(|b| data(&b, "party")) else { return };
        match what.as_str() {
            "copy" => copy(format!("{}/party/{}", origin(), p2.code), "Invite link copied — send it to anyone.".into()),
            "leave" => go(&format!("/media/{}", data(&p2.panel, "id").unwrap_or_default())),
            "end" if confirm("End the watch party for everyone?") => {
                let (code, key) = (p2.code.clone(), p2.host_key.clone());
                spawn(async move {
                    let _ = fetch_json("DELETE", &format!("/api/parties/{code}"), Some(json!({ "host_key": key })), false).await;
                });
            }
            _ => {}
        }
    });
    if let Some(c) = qin(&p.panel, "[data-party=anyone]") {
        let p2 = p.clone();
        on(&c, "change", move |e| {
            let on_ = e.target().and_then(|t| t.dyn_into::<HtmlInputElement>().ok()).is_some_and(|i| i.checked());
            let p3 = p2.clone();
            post(&p2, "/settings", json!({ "host_key": p2.host_key, "anyone_controls": on_ }), move |r| {
                if let Err(e) = r {
                    say(&p3, &e);
                }
            });
        });
    }
}
