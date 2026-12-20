//! The site shell (every page): no-devtools keys, the post-upload banner,
//! the top bar, menus and sign out, row arrows, background music, hover
//! previews, the hero trailer, timestamp links, like/bookmark, comments,
//! sign in / sign up, hover prefetch and the prefetched-view count.

use crate::dom::*;
use crate::util::*;
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlVideoElement, KeyboardEvent, MouseEvent};

pub fn start() {
    no_devtools();
    uploaded_banner();
    top_bar();
    menus();
    row_arrows();
    music();
    hover_previews();
    trailer();
    channel_search();
    hero_trailer();
    seek_links();
    like_bookmark();
    comments();
    api_actions();
    auth();
    crate::warm::start();
    crate::context::start();
    prefetch();
    count_view();
}

fn editable(t: &Element) -> bool {
    t.closest("input, textarea, [contenteditable=true]").ok().flatten().is_some()
}

/// No right-click (text fields keep theirs: paste on phones needs it), no
/// image dragging, no developer-tools shortcuts.
fn no_devtools() {
    on_capture(&doc(), "contextmenu", |e| {
        if !e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| editable(&t)) {
            e.prevent_default();
        }
    });
    on_capture(&doc(), "dragstart", |e| {
        if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| matches!(t.tag_name().as_str(), "IMG" | "VIDEO")) {
            e.prevent_default();
        }
    });
    on_capture(&doc(), "keydown", |e| {
        let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
        let key = k.key().to_lowercase();
        let code = k.code();
        let m = k.ctrl_key() || k.meta_key();
        let alt = k.shift_key() || k.alt_key();
        let block = key == "f12"
            || code == "F12"
            || (m && alt && ["i", "j", "c", "k", "e", "m", "z"].contains(&key.as_str()))
            || (m && alt && ["KeyI", "KeyJ", "KeyC", "KeyK", "KeyE", "KeyM", "KeyZ"].contains(&code.as_str()))
            || (m && (key == "u" || code == "KeyU" || key == "s" || code == "KeyS"))
            || (k.shift_key() && ["F5", "F7", "F9", "F12"].contains(&code.as_str()));
        if block {
            e.prevent_default();
            e.stop_propagation();
        }
    });
}

/// After an upload: a banner linking to the new post(s).
fn uploaded_banner() {
    let Some(upl) = query("uploaded").filter(|u| !u.is_empty() && u.chars().all(|c| c.is_ascii_digit() || c == ',')) else { return };
    let ids: Vec<&str> = upl.split(',').filter(|s| !s.is_empty()).collect();
    let bar = make("div", "announce success");
    let links: String = ids
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, id)| format!(r#"<a href="/media/{id}" style="text-decoration:underline;margin-left:6px">{}</a>"#, if ids.len() > 1 { format!("Post {}", i + 1) } else { "View post".into() }))
        .collect();
    bar.set_inner_html(&format!(r#"<span>{} {links}</span><button aria-label="Dismiss">×</button>"#, if ids.len() > 1 { format!("{} posts uploaded.", ids.len()) } else { "Upload complete.".into() }));
    if let Some(b) = qin(&bar, "button") {
        let bar2 = bar.clone();
        on(&b, "click", move |_| bar2.remove());
    }
    if let Some(body) = doc().body() {
        let _ = body.prepend_with_node_1(&bar);
    }
    replace_url(&path());
}

/// The top bar turns solid once you scroll past the hero.
fn top_bar() {
    let Some(top) = q(".top") else { return };
    let paint = move || {
        let y = win().scroll_y().unwrap_or(0.0);
        class(&top, "solid", y > 40.0 || q(".hero").is_none());
    };
    paint();
    on_passive(&win(), "scroll", move |_| paint());
}

/// Account menu (and every plain `.menu`), sign out.
fn menus() {
    for b in qall(".menu:not(.bell):not(.collect) > .avatar, .menu:not(.bell):not(.collect) > button") {
        let b2 = b.clone();
        on(&b, "click", move |e| {
            e.stop_propagation();
            if let Some(p) = b2.parent_element() {
                class(&p, "open", !has_class(&p, "open"));
            }
        });
    }
    on(&doc(), "click", |_| {
        for m in qall(".menu.open") {
            class(&m, "open", false);
        }
    });
    for b in qall("[data-logout]") {
        on(&b, "click", |_| {
            spawn(async {
                let _ = post("/api/auth/logout", json!({})).await;
                go("/");
            });
        });
    }
}

fn row_arrows() {
    for strip in qall(".strip") {
        let Some(track) = qin(&strip, ".track") else { continue };
        for a in qall_in(&strip, ".arrow") {
            let (t, left) = (track.clone(), has_class(&a, "l"));
            on(&a, "click", move |_| {
                let o = web_sys::ScrollToOptions::new();
                o.set_left((if left { -1.0 } else { 1.0 }) * t.client_width() as f64 * 0.85);
                o.set_behavior(web_sys::ScrollBehavior::Smooth);
                t.scroll_by_with_scroll_to_options(&o);
            });
        }
    }
}

/// Background music starts once the page is idle.
fn music() {
    let start = || spawn(crate::music::start());
    match js_sys::Reflect::get(&win(), &"requestIdleCallback".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
        Some(f) => {
            let c = wasm_bindgen::closure::Closure::once_into_js(start);
            let _ = f.call1(&win(), &c);
        }
        None => {
            after(600, start);
        }
    }
}

fn calm() -> bool {
    let reduce = win().match_media("(prefers-reduced-motion: reduce)").ok().flatten().is_some_and(|m| m.matches());
    let root_reduce = doc().document_element().and_then(|e| e.get_attribute("data-motion")).as_deref() == Some("reduce");
    let off = doc().body().and_then(|b| b.get_attribute("data-previews")).as_deref() == Some("0");
    reduce || root_reduce || off
}

/// The search box on a channel: the creator's own posts, as you type.
fn channel_search() {
    let Some(form) = doc().query_selector("form[data-channel-search]").ok().flatten() else { return };
    let Some(out) = qin(&form, ".ch-search-out") else { return };
    let Some(input) = qin(&form, "input") else { return };
    let name = data(&form, "channel-search").unwrap_or_default();
    let timer = Rc::new(Cell::new(0));
    let seq = Rc::new(Cell::new(0u32));
    on(&form, "submit", |e| e.prevent_default());
    let inp = input.clone();
    on(&input, "input", move |_| {
        cancel(timer.get());
        let (inp, out, name, seq) = (inp.clone(), out.clone(), name.clone(), seq.clone());
        timer.set(after(250, move || {
            let q = value(&inp).trim().to_string();
            if q.chars().count() < 2 {
                out.set_inner_html("");
                return;
            }
            let n = seq.get().wrapping_add(1);
            seq.set(n);
            spawn(async move {
                let Ok(v) = get(&format!("/api/users/{}/search?q={}", js_sys::encode_uri_component(&name), js_sys::encode_uri_component(&q))).await else { return };
                if seq.get() != n {
                    return;
                }
                let items: Vec<String> = v["media"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(12)
                    .map(|m| format!("<a href=\"/media/{}\">{}</a>", m["id"].as_i64().unwrap_or(0), crate::sync::esc(m["title"].as_str().unwrap_or("Untitled"))))
                    .collect();
                out.set_inner_html(&if items.is_empty() { "<p class=\"dim\">Nothing matches.</p>".to_string() } else { items.join("") });
            });
        }));
    });
}

/// A channel's trailer: plays muted on a loop (480p) while it's on screen,
/// unless motion is reduced, previews are off or data saver is on.
fn trailer() {
    let Some(card) = doc().query_selector(".ch-trailer [data-trailer]").ok().flatten() else { return };
    let save = js_sys::Reflect::get(&win().navigator(), &"connection".into()).ok().and_then(|c| js_sys::Reflect::get(&c, &"saveData".into()).ok()).is_some_and(|v| v.is_truthy());
    if calm() || save {
        return;
    }
    let Some(poster) = qin(&card, ".poster") else { return };
    let Ok(video) = make("video", "card-preview").dyn_into::<HtmlVideoElement>() else { return };
    video.set_muted(true);
    video.set_loop(true);
    let _ = video.set_attribute("playsinline", "");
    let url = data(&card, "trailer").unwrap_or_default();
    let started: Rc<Cell<bool>> = Rc::new(Cell::new(false));
    let cb = wasm_bindgen::closure::Closure::<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>::new(move |entries: js_sys::Array, _| {
        let Some(en) = entries.get(0).dyn_into::<web_sys::IntersectionObserverEntry>().ok() else { return };
        if !en.is_intersecting() {
            video.pause().ok();
            return;
        }
        if started.replace(true) {
            let _ = video.play();
            return;
        }
        let _ = poster.append_child(&video);
        let (video, card, url) = (video.clone(), card.clone(), url.clone());
        spawn(async move {
            let _keep = crate::stream::attach_background(&video, &url).await;
            if let Ok(p) = video.play() {
                if wasm_bindgen_futures::JsFuture::from(p).await.is_ok() {
                    class(&card, "previewing", true);
                }
            }
            // The stream lives as long as the page.
            std::mem::forget(_keep);
        });
    });
    if let Ok(io) = web_sys::IntersectionObserver::new(cb.as_ref().unchecked_ref()) {
        if let Some(c) = doc().query_selector(".ch-trailer").ok().flatten() {
            io.observe(&c);
        }
    }
    cb.forget();
}

/// Rest on a video card and it plays a silent preview (the player engine).
fn hover_previews() {
    let body = doc().body().unwrap();
    let off = body.get_attribute("data-previews").as_deref() == Some("0");
    let reduce = doc().document_element().and_then(|e| e.get_attribute("data-motion")).as_deref() == Some("reduce");
    let fine = win().match_media("(hover: hover) and (pointer: fine)").ok().flatten().is_some_and(|m| m.matches());
    if off || reduce || !fine {
        return;
    }
    struct Active {
        card: Element,
        video: HtmlVideoElement,
        stream: Option<Rc<crate::stream::Stream>>,
        token: u32,
    }
    let active: Rc<RefCell<Option<Active>>> = Rc::new(RefCell::new(None));
    let timer = Rc::new(Cell::new(0));
    let seq = Rc::new(Cell::new(0u32));
    let stop = {
        let (active, timer) = (active.clone(), timer.clone());
        Rc::new(move || {
            cancel(timer.get());
            if let Some(a) = active.borrow_mut().take() {
                if let Some(s) = a.stream {
                    s.stop();
                }
                a.video.remove();
                class(&a.card, "previewing", false);
            }
        })
    };
    {
        let (active, timer, stop, seq) = (active.clone(), timer.clone(), stop.clone(), seq.clone());
        on(&doc(), "pointerover", move |e| {
            let Some(card) = closest(&e, ".card[data-preview]") else { return };
            if active.borrow().as_ref().is_some_and(|a| a.card == card) {
                return;
            }
            stop();
            let (active, seq) = (active.clone(), seq.clone());
            timer.set(after(450, move || {
                let Some(poster) = qin(&card, ".poster") else { return };
                let Ok(video) = make("video", "card-preview").dyn_into::<HtmlVideoElement>() else { return };
                // "Start previews muted" off: try with sound once the visitor has interacted.
                let body = doc().body().unwrap();
                let active_user = js_sys::Reflect::get(&win().navigator(), &"userActivation".into()).ok().and_then(|u| js_sys::Reflect::get(&u, &"hasBeenActive".into()).ok()).is_some_and(|v| v.is_truthy());
                let with_sound = body.get_attribute("data-muted-previews").as_deref() == Some("0") && active_user;
                video.set_muted(!with_sound);
                video.set_loop(true);
                let _ = video.set_attribute("playsinline", "");
                let _ = poster.append_child(&video);
                let token = seq.get().wrapping_add(1);
                seq.set(token);
                *active.borrow_mut() = Some(Active { card: card.clone(), video: video.clone(), stream: None, token });
                let url = data(&card, "preview").unwrap_or_default();
                let active2 = active.clone();
                spawn(async move {
                    let st = crate::stream::attach_background(&video, &url).await;
                    let mine = active2.borrow().as_ref().is_some_and(|a| a.token == token);
                    if !mine {
                        if let Some(s) = st {
                            s.stop();
                        }
                        return;
                    }
                    if let Some(a) = active2.borrow_mut().as_mut() {
                        a.stream = st;
                    }
                    let played = match video.play() {
                        Ok(p) => wasm_bindgen_futures::JsFuture::from(p).await.is_ok(),
                        Err(_) => false,
                    };
                    let played = played || {
                        video.set_muted(true);
                        match video.play() {
                            Ok(p) => wasm_bindgen_futures::JsFuture::from(p).await.is_ok(),
                            Err(_) => false,
                        }
                    };
                    if played {
                        class(&card, "previewing", true);
                    }
                });
            }));
        });
    }
    on(&doc(), "pointerout", move |e| {
        let Some(card) = closest(&e, ".card[data-preview]") else { return };
        let related = e.dyn_ref::<MouseEvent>().and_then(|m| m.related_target()).and_then(|t| t.dyn_into::<web_sys::Node>().ok());
        if !card.contains(related.as_ref()) {
            cancel(timer.get());
            if active.borrow().as_ref().is_some_and(|a| a.card == card) {
                stop();
            }
        }
    });
}

/// The home page's hero trailer: a muted loop of the featured video.
fn hero_trailer() {
    let Some(hv) = q(".hero video[data-stream]").and_then(|v| v.dyn_into::<HtmlVideoElement>().ok()) else { return };
    if calm() {
        return;
    }
    after(900, move || {
        spawn(async move {
            let url = hv.get_attribute("data-stream").unwrap_or_default();
            let _ = crate::stream::attach_background(&hv, &url).await;
            let _ = hv.play();
        });
    });
}

/// Timestamps and chapters jump the player.
fn seek_links() {
    on(&doc(), "click", |e| {
        let Some(a) = closest(&e, "[data-seek]") else { return };
        let Some(t) = data(&a, "seek").and_then(|v| v.parse::<f64>().ok()) else { return };
        if !crate::ui::seek_current(t, true) {
            return;
        }
        e.prevent_default();
        if let Some(stage) = q(".theatre") {
            if stage.get_bounding_client_rect().top() < -100.0 {
                scroll_into_view_smooth(&stage);
            }
        }
    });
}

fn like_bookmark() {
    for b in qall("[data-toggle]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if !signed_in() {
                go(&format!("/login?next={}", enc(&path())));
                return;
            }
            let kind = data(&b2, "toggle").unwrap_or_default();
            let on_ = !has_class(&b2, "on");
            let key = if kind == "like" { "liked" } else { "bookmarked" };
            class(&b2, "on", on_);
            let (b3, id) = (b2.clone(), data(&b2, "id").unwrap_or_default());
            spawn(async move {
                match post(&format!("/api/media/{id}/{kind}"), json!({ key: on_ })).await {
                    Ok(d) => {
                        if kind == "like" {
                            if let (Some(n), Some(c)) = (qin(&b3, "[data-count]"), d["media"]["like_count"].as_i64()) {
                                text(&n, &c.to_string());
                            }
                        }
                    }
                    Err(e) => {
                        class(&b3, "on", !on_);
                        alert(&e.msg);
                    }
                }
            });
        });
    }
}

/// One handler for the small social actions the server draws as plain
/// markup (talk/): `[data-api="/api/..."]` buttons (optional data-method,
/// data-body JSON, data-prompt + data-key for a typed value, data-confirm,
/// data-done toast, data-reload) and `form[data-api-form]` forms (named
/// fields as JSON; a `lines:` prefix on a name sends its lines as a list).
fn api_actions() {
    on(&doc(), "click", |e| {
        let Some(b) = closest(&e, "[data-api]") else { return };
        e.prevent_default();
        if !signed_in() {
            need_login();
            return;
        }
        if let Some(c) = data(&b, "confirm") {
            if !confirm(&c) {
                return;
            }
        }
        let mut body: serde_json::Value = data(&b, "body").and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_else(|| json!({}));
        if let Some(p) = data(&b, "prompt") {
            let Some(v) = prompt(&p) else { return };
            body[data(&b, "key").unwrap_or_else(|| "note".into())] = json!(v);
        }
        let url = data(&b, "api").unwrap_or_default();
        send(b, url, body);
    });
    on(&doc(), "submit", |e| {
        let Some(f) = e.target().and_then(|t| t.dyn_into::<Element>().ok()).filter(|f| f.has_attribute("data-api-form")) else { return };
        e.prevent_default();
        let mut body = serde_json::Map::new();
        for el in qall_in(&f, "[name]") {
            let raw = el.get_attribute("name").unwrap_or_default();
            let ty = el.get_attribute("type").unwrap_or_default();
            let (name, lines) = match raw.strip_prefix("lines:") {
                Some(n) => (n.to_string(), true),
                None => (raw, false),
            };
            // Radios: only the picked one.
            if ty == "radio" && !checked(&el) {
                continue;
            }
            // name[] checkboxes: the checked values as a list.
            if let Some(list) = name.strip_suffix("[]") {
                let e = body.entry(list.to_string()).or_insert_with(|| json!([]));
                if checked(&el) {
                    if let Some(a) = e.as_array_mut() {
                        a.push(json!(value(&el)));
                    }
                }
                continue;
            }
            let v = if el.has_attribute("data-tz") {
                json!(-(js_sys::Date::new_0().get_timezone_offset() as i64))
            } else if ty == "checkbox" {
                json!(checked(&el))
            } else if lines {
                json!(value(&el).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect::<Vec<_>>())
            } else if ty == "number" || el.has_attribute("data-num") {
                json!(value(&el).parse::<i64>().unwrap_or(0))
            } else {
                json!(value(&el))
            };
            // "a.b" names build nested objects (poll.choices, poll.days).
            match name.split_once('.') {
                Some((a, k)) => {
                    let o = body.entry(a.to_string()).or_insert_with(|| json!({}));
                    o[k] = v;
                }
                None => {
                    body.insert(name, v);
                }
            }
        }
        let url = data(&f, "api-form").unwrap_or_default();
        send(f, url, serde_json::Value::Object(body));
    });
}

fn send(el: Element, url: String, body: serde_json::Value) {
    let method = data(&el, "method").unwrap_or_else(|| "POST".into());
    guard(async move {
        api(&method, &url, Body::Json(body)).await?;
        if let Some(d) = data(&el, "done") {
            toast_kind(&d, "good");
        }
        if el.has_attribute("data-reload") {
            reload();
        } else {
            el.class_list().toggle("on").ok();
        }
        Ok(())
    });
}

fn comments() {
    let Some(cf) = q("#comment-form") else { return };
    let cf2 = cf.clone();
    on(&cf, "submit", move |e| {
        e.prevent_default();
        let body = qin(&cf2, "textarea").map(|t| value(&t)).unwrap_or_default().trim().to_string();
        if body.is_empty() {
            return;
        }
        let id = data(&cf2, "id").unwrap_or_default();
        spawn(async move {
            match post(&format!("/api/media/{id}/comments"), json!({ "body": body })).await {
                Ok(_) => reload(),
                Err(e) => alert(&e.msg),
            }
        });
    });
}

/// Sign in (with the two-factor step) and sign up.
fn auth() {
    let Some(auth) = q("#auth") else { return };
    let Some(err) = qin(&auth, ".err") else { return };
    let next = query("next").filter(|n| n.starts_with('/')).unwrap_or_else(|| "/".into());
    for t in qall_in(&auth, ".tabs button") {
        let (auth2, t2, err2) = (auth.clone(), t.clone(), err.clone());
        on(&t, "click", move |_| {
            for x in qall_in(&auth2, ".tabs button") {
                class(&x, "on", x == t2);
            }
            let want = data(&t2, "form").unwrap_or_default();
            for f in qall_in(&auth2, "form") {
                set_hidden(&f, f.id() != want);
            }
            text(&err2, "");
        });
    }
    let pending: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    if let Some(form) = q("#login-form") {
        let (err, next, pending, f2) = (err.clone(), next.clone(), pending.clone(), form.clone());
        on(&form, "submit", move |e| {
            e.prevent_default();
            text(&err, "");
            let (err, next, pending, f) = (err.clone(), next.clone(), pending.clone(), f2.clone());
            spawn(async move {
                let pend = pending.borrow().clone();
                let r = match pend {
                    Some(tok) => post("/api/auth/2fa/verify", json!({ "pending_token": tok, "code": fval(&f, "code") })).await.map(|_| true),
                    None => match post("/api/auth/login", json!({ "username": fval(&f, "username"), "password": fval(&f, "password") })).await {
                        Ok(d) if d["needs_2fa"].as_bool() == Some(true) => {
                            *pending.borrow_mut() = d["pending_token"].as_str().map(str::to_string);
                            if let Some(cf) = q("#code-field") {
                                set_hidden(&cf, false);
                                if let Some(i) = qin(&cf, "input") {
                                    focus(&i);
                                }
                            }
                            text(&err, "Enter the code from your authenticator app.");
                            Ok(false)
                        }
                        Ok(_) => Ok(true),
                        Err(e) => Err(e),
                    },
                };
                match r {
                    // /app-auth: back to the app (or, mode=create, on to making a passkey).
                    Ok(true) if q("[data-app-auth]").is_some() => {
                        if f.get_attribute("data-then-app").as_deref() == Some("create") {
                            reload();
                        } else if let Err(e) = crate::passkey::hand_off().await {
                            text(&err, &e);
                        }
                    }
                    Ok(true) => go(&next),
                    Ok(false) => {}
                    Err(x) => text(&err, &x.msg),
                }
            });
        });
    }
    if let Some(form) = q("#register-form") {
        let (err, f2) = (err.clone(), form.clone());
        on(&form, "submit", move |e| {
            e.prevent_default();
            text(&err, "");
            let mut body = serde_json::Map::new();
            for el in qall_in(&f2, "input[name], select[name], textarea[name]") {
                let name = el.get_attribute("name").unwrap_or_default();
                let v = if el.get_attribute("type").as_deref() == Some("checkbox") { if checked(&el) { value(&el) } else { continue } } else { value(&el) };
                body.insert(name, json!(v));
            }
            let (err, next) = (err.clone(), next.clone());
            spawn(async move {
                match post("/api/auth/register", serde_json::Value::Object(body)).await {
                    Ok(_) => go(&next),
                    Err(x) => text(&err, &x.msg),
                }
            });
        });
    }
}

/// Firefox and Safari: fetch a page when the pointer rests on its link (or a
/// finger touches it) so the click comes from the HTTP cache (Chromium uses
/// the server's speculation rules instead).
fn prefetch() {
    let supports = js_sys::Reflect::get(&win(), &"HTMLScriptElement".into())
        .ok()
        .and_then(|c| call(&c, "supports", &["speculationrules".into()]))
        .is_some_and(|v| v.is_truthy());
    if supports {
        return;
    }
    const SKIP: &[&str] = &["api", "logout", "login", "upload", "settings", "admin", "studio", "messages", "notifications", "feed", "site"];
    let warmed: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let target = |e: &web_sys::Event| -> Option<String> {
        let a = closest(e, "a[href]")?.dyn_into::<web_sys::HtmlAnchorElement>().ok()?;
        let loc = win().location();
        if a.origin() != loc.origin().ok()? || a.has_attribute("download") || a.target() == "_blank" || a.closest("[data-no-prefetch]").ok().flatten().is_some() {
            return None;
        }
        let first = a.pathname().trim_start_matches('/').split(['/', '?']).next().unwrap_or("").to_string();
        if SKIP.contains(&first.as_str()) {
            return None;
        }
        let url = a.href().split('#').next().unwrap_or("").to_string();
        (url != loc.href().ok()?.split('#').next().unwrap_or("")).then_some(url)
    };
    let warm = {
        let warmed = warmed.clone();
        Rc::new(move |url: Option<String>| {
            let Some(url) = url else { return };
            let mut w = warmed.borrow_mut();
            if w.contains(&url) || w.len() >= 40 {
                return;
            }
            w.push(url.clone());
            let init = web_sys::RequestInit::new();
            init.set_credentials(web_sys::RequestCredentials::SameOrigin);
            if let Ok(h) = web_sys::Headers::new() {
                let _ = h.set("Purpose", "prefetch");
                init.set_headers(&h);
            }
            let _ = js_sys::Reflect::set(&init, &"priority".into(), &"low".into());
            let _ = win().fetch_with_str_and_init(&url, &init);
        })
    };
    let timer = Rc::new(Cell::new(0));
    {
        let (warm, timer) = (warm.clone(), timer.clone());
        on_passive(&doc(), "pointerover", move |e| {
            if e.dyn_ref::<web_sys::PointerEvent>().is_some_and(|p| p.pointer_type() == "touch") {
                return;
            }
            let url = target(&e);
            cancel(timer.get());
            if url.is_some() {
                let w = warm.clone();
                timer.set(after(100, move || w(url)));
            }
        });
    }
    let t2 = timer.clone();
    on_passive(&doc(), "pointerout", move |_| cancel(t2.get()));
    on_passive(&doc(), "touchstart", move |e| warm(target(&e)));
}

/// A prefetched watch page skipped counting its view; count it now.
fn count_view() {
    let Some(cv) = q("#count-view") else { return };
    let id = data(&cv, "id").unwrap_or_default();
    spawn(async move {
        let _ = post(&format!("/api/media/{id}/view"), json!({})).await;
    });
}
