//! Browsing (2026-12-07): watch progress on every card (one batch request
//! per page; finished cards dimmed), scrub previews on video cards (the
//! sprite sheet the player already has), the card menu (play next, add to
//! queue, not interested, mute the creator, mark watched), instant search
//! suggestions, keyboard browsing (J / K / Enter / Q / H), and the pages
//! the watching features bring: profiles, premieres, channels, series,
//! notes, hidden & muted, pinned saved searches.

use crate::dom::*;
use crate::util::{ApiErr, delete, get, guard, patch, post, signed_in};
use nyxframe_player::{policy, vtt};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlInputElement, KeyboardEvent, PointerEvent};

pub fn start() {
    cards();
    card_menu();
    scrub();
    suggest();
    keys();
    profiles_page();
    premiere();
    channel();
    small_buttons();
}

fn card_id(c: &Element) -> Option<i64> {
    data(c, "id").and_then(|i| i.parse().ok())
}

// ---- progress bars --------------------------------------------------------------------------------
fn cards() {
    if !signed_in() {
        return;
    }
    let mut ids: Vec<i64> = Vec::new();
    for c in qall(".card[data-video]") {
        if let Some(i) = card_id(&c) {
            if !ids.contains(&i) && ids.len() < 200 {
                ids.push(i);
            }
        }
    }
    if ids.is_empty() {
        return;
    }
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    spawn(async move {
        let Ok(v) = get(&format!("/api/me/progress?ids={list}")).await else { return };
        let Some(map) = v.as_object() else { return };
        for c in qall(".card[data-video]") {
            let Some(f) = card_id(&c).and_then(|i| map.get(&i.to_string())).and_then(Value::as_f64) else { continue };
            let Some(poster) = qin(&c, ".poster") else { continue };
            let bar = qin(&poster, ".bar").unwrap_or_else(|| {
                let b = make("div", "bar");
                let _ = poster.append_child(&b);
                b
            });
            style(&bar, "width", &format!("{:.0}%", (f * 100.0).clamp(2.0, 100.0)));
            class(&c, "watched", f >= 1.0);
        }
    });
}

// ---- card menu ------------------------------------------------------------------------------------
fn card_menu() {
    if !signed_in() {
        return;
    }
    for c in qall(".card[data-id]") {
        if qin(&c, ".card-more").is_some() {
            continue;
        }
        if let Some(p) = qin(&c, ".poster") {
            let _ = p.insert_adjacent_html("beforeend", r#"<button type="button" class="card-more" aria-label="More" title="More">⋮</button>"#);
        }
    }
    on(&doc(), "click", |e| {
        if let Some(b) = closest(&e, ".card-more") {
            e.prevent_default();
            e.stop_propagation();
            if let Some(c) = b.closest(".card").ok().flatten() {
                open_menu(&c, &b);
            }
            return;
        }
        if closest(&e, ".card-pop").is_none() {
            if let Some(m) = q(".card-pop") {
                m.remove();
            }
        }
    });
}

fn open_menu(card: &Element, anchor: &Element) {
    if let Some(m) = q(".card-pop") {
        m.remove();
    }
    let Some(id) = card_id(card) else { return };
    let creator = data(card, "creator");
    let video = card.has_attribute("data-video");
    let m = make("div", "card-pop");
    m.set_inner_html(&format!(
        r#"{}<button data-act="hide">Not interested</button>{}{}"#,
        if video { r#"<button data-act="next">Play next</button><button data-act="queue">Add to queue</button>"# } else { "" },
        if creator.is_some() { r#"<button data-act="mute">Don't recommend this creator</button>"# } else { "" },
        if video { r#"<button data-act="watched">Mark as watched</button>"# } else { "" },
    ));
    let r = anchor.get_bounding_client_rect();
    style(&m, "top", &format!("{}px", r.bottom() + win().scroll_y().unwrap_or(0.0) + 4.0));
    style(&m, "left", &format!("{}px", (r.right() - 220.0).max(8.0) + win().scroll_x().unwrap_or(0.0)));
    if let Some(b) = doc().body() {
        let _ = b.append_child(&m);
    }
    let card = card.clone();
    let m2 = m.clone();
    on(&m, "click", move |e| {
        e.stop_propagation();
        let Some(act) = closest(&e, "[data-act]").and_then(|b| data(&b, "act")) else { return };
        m2.remove();
        let (card, creator) = (card.clone(), creator.clone());
        guard(async move {
            match act.as_str() {
                "next" | "queue" => {
                    post("/api/me/queue", json!({ "media_id": id, "next": act == "next" })).await?;
                    toast(if act == "next" { "Plays next" } else { "Added to your queue" });
                }
                "hide" => {
                    post(&format!("/api/media/{id}/hide"), json!({})).await?;
                    hidden_with_undo(&card, "Hidden. You'll see less like this.", move || {
                        spawn(async move {
                            let _ = post(&format!("/api/media/{id}/hide"), json!({ "undo": true })).await;
                        })
                    });
                }
                "mute" => {
                    let cid: i64 = creator.and_then(|c| c.parse().ok()).unwrap_or(0);
                    post("/api/me/muted-creators", json!({ "creator_id": cid })).await?;
                    for c in qall(&format!(".card[data-creator=\"{cid}\"]")) {
                        set_hidden(&c, true);
                    }
                    toast("You won't see this creator in your feeds. Undo in Settings → Hidden & muted.");
                }
                "watched" => {
                    post(&format!("/api/media/{id}/watched"), json!({})).await?;
                    class(&card, "watched", true);
                    toast("Marked as watched");
                }
                _ => {}
            }
            Ok(())
        });
    });
}

fn hidden_with_undo(card: &Element, msg: &str, undo: impl Fn() + 'static) {
    set_hidden(card, true);
    let note = make("div", "card-undo");
    note.set_inner_html(&format!(r#"<span>{}</span><button type="button">Undo</button>"#, esc(msg)));
    let _ = card.insert_adjacent_element("afterend", &note);
    let (c2, n2) = (card.clone(), note.clone());
    if let Some(b) = qin(&note, "button") {
        on(&b, "click", move |e| {
            e.prevent_default();
            undo();
            set_hidden(&c2, false);
            n2.remove();
        });
    }
    after(8000, move || note.remove());
}

// ---- scrub previews -------------------------------------------------------------------------------
thread_local! {
    static SPRITES: RefCell<HashMap<i64, Option<Rc<(Vec<vtt::Thumb>, String, f64, f64, f64)>>>> = RefCell::new(HashMap::new());
}

fn scrub() {
    let fine = win().match_media("(hover: hover) and (pointer: fine)").ok().flatten().is_some_and(|m| m.matches());
    if !fine || q(".card[data-video]").is_none() {
        return;
    }
    let hide_timer = Rc::new(Cell::new(0));
    on(&doc(), "pointermove", move |e| {
        let Some(card) = closest(&e, ".card[data-video]") else { return };
        let (Some(id), Some(poster)) = (card_id(&card), qin(&card, ".poster")) else { return };
        let Some(pe) = e.dyn_ref::<PointerEvent>() else { return };
        let r = poster.get_bounding_client_rect();
        let frac = ((pe.client_x() as f64 - r.left()) / r.width().max(1.0)).clamp(0.0, 0.999);
        let cached = SPRITES.with(|m| m.borrow().get(&id).cloned());
        match cached {
            None => {
                SPRITES.with(|m| m.borrow_mut().insert(id, None));
                let qs = data(&card, "preview").and_then(|p| p.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default();
                spawn(async move {
                    let url = format!("/api/media/{id}/sprite.vtt{qs}");
                    let Some(t) = crate::util::get_text(&url).await else { return };
                    let thumbs = vtt::parse_sprites(&t);
                    let Some(last) = thumbs.last() else { return };
                    let total = last.end;
                    let sheet_w = thumbs.iter().map(|t| t.x + t.w).max().unwrap_or(1) as f64;
                    let sheet_h = thumbs.iter().map(|t| t.y + t.h).max().unwrap_or(1) as f64;
                    let base = web_sys::Url::new_with_base(&url, &win().location().href().unwrap_or_default()).map(|u| u.href()).unwrap_or(url);
                    let sheet = nyxframe_player::m3u8::resolve(&base, &thumbs[0].url);
                    SPRITES.with(|m| m.borrow_mut().insert(id, Some(Rc::new((thumbs, sheet, total, sheet_w, sheet_h)))));
                });
            }
            Some(None) => {}
            Some(Some(sp)) => {
                let (thumbs, sheet, total, sw, sh) = &*sp;
                let Some(t) = vtt::thumb_at(thumbs, frac * total) else { return };
                let layer = qin(&poster, ".scrub").unwrap_or_else(|| {
                    let l = make("div", "scrub");
                    l.set_inner_html("<i></i>");
                    let _ = poster.append_child(&l);
                    l
                });
                let scale = r.width() / t.w.max(1) as f64;
                style(&layer, "background-image", &format!("url('{}')", sheet.replace('\'', "%27")));
                style(&layer, "background-size", &format!("{}px {}px", sw * scale, sh * scale));
                style(&layer, "background-position", &format!("-{}px -{}px", t.x as f64 * scale, t.y as f64 * scale));
                if let Some(i) = qin(&layer, "i") {
                    style(&i, "width", &format!("{:.1}%", frac * 100.0));
                }
                class(&layer, "on", true);
                cancel(hide_timer.get());
                let l2 = layer.clone();
                hide_timer.set(after(700, move || class(&l2, "on", false)));
            }
        }
    });
}

// ---- instant search -------------------------------------------------------------------------------
fn suggest() {
    for input in qall("form.search input[name=q]") {
        if input.has_attribute("data-suggest-on") {
            continue;
        }
        let _ = input.set_attribute("data-suggest-on", "");
        let Ok(inp) = input.clone().dyn_into::<HtmlInputElement>() else { continue };
        let Some(form) = inp.closest("form").ok().flatten() else { continue };
        class(&form, "has-suggest", true);
        let box_ = make("div", "suggest");
        set_hidden(&box_, true);
        let _ = form.append_child(&box_);
        let timer = Rc::new(Cell::new(0));
        let seq = Rc::new(Cell::new(0u32));
        {
            let (inp2, box2) = (inp.clone(), box_.clone());
            on(&inp, "input", move |_| {
                cancel(timer.get());
                let (inp3, box3, seq) = (inp2.clone(), box2.clone(), seq.clone());
                timer.set(after(120, move || {
                    let q_ = inp3.value().trim().to_string();
                    if q_.chars().count() < 2 {
                        set_hidden(&box3, true);
                        return;
                    }
                    let n = seq.get().wrapping_add(1);
                    seq.set(n);
                    spawn(async move {
                        let Ok(v) = get(&format!("/api/search/suggest?q={}", crate::util::enc(&q_))).await else { return };
                        if seq.get() != n {
                            return;
                        }
                        render_suggest(&box3, &v);
                    });
                }));
            });
        }
        {
            let box2 = box_.clone();
            on(&inp, "keydown", move |e| {
                let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
                let items = qall_in(&box2, "a");
                if items.is_empty() || is_hidden(&box2) {
                    return;
                }
                let cur = items.iter().position(|a| has_class(a, "on"));
                let next = match k.key().as_str() {
                    "ArrowDown" => Some(cur.map_or(0, |c| (c + 1) % items.len())),
                    "ArrowUp" => Some(cur.map_or(items.len() - 1, |c| (c + items.len() - 1) % items.len())),
                    "Enter" => {
                        if let Some(c) = cur {
                            e.prevent_default();
                            if let Some(h) = items[c].get_attribute("href") {
                                set_hidden(&box2, true);
                                go(&h);
                            }
                        }
                        None
                    }
                    "Escape" => {
                        set_hidden(&box2, true);
                        None
                    }
                    _ => None,
                };
                if let Some(n) = next {
                    e.prevent_default();
                    for (i, a) in items.iter().enumerate() {
                        class(a, "on", i == n);
                    }
                }
            });
        }
        {
            let box2 = box_.clone();
            on(&inp, "blur", move |_| {
                let b = box2.clone();
                after(180, move || set_hidden(&b, true));
            });
        }
    }
}

fn render_suggest(box_: &Element, v: &Value) {
    let mut h = String::new();
    for t in v["titles"].as_array().into_iter().flatten() {
        h.push_str(&format!(
            r#"<a class="sg-title" href="/media/{}"><img src="{}" alt="" loading="lazy"><span>{}</span></a>"#,
            t["id"].as_i64().unwrap_or(0),
            esc(t["thumb_url"].as_str().unwrap_or("")),
            esc(t["title"].as_str().unwrap_or(""))
        ));
    }
    let tags: Vec<&Value> = v["tags"].as_array().into_iter().flatten().collect();
    if !tags.is_empty() {
        h.push_str(r#"<div class="sg-tags">"#);
        for t in tags {
            let tag = t["tag"].as_str().unwrap_or("");
            h.push_str(&format!(r#"<a class="chip" href="/search?tags={}">#{} <small>{}</small></a>"#, crate::util::enc(tag), esc(tag), t["count"].as_i64().unwrap_or(0)));
        }
        h.push_str("</div>");
    }
    for p in v["people"].as_array().into_iter().flatten() {
        let u = p["username"].as_str().unwrap_or("");
        h.push_str(&format!(r#"<a class="sg-person" href="/users/{}">@{}<span class="dim">{}</span></a>"#, crate::util::enc(u), esc(u), esc(p["display_name"].as_str().unwrap_or(""))));
    }
    box_.set_inner_html(&h);
    set_hidden(box_, h.is_empty());
}

// ---- keyboard browsing ----------------------------------------------------------------------------
fn keys() {
    if q("#nyx-player").is_some() || q(".card").is_none() {
        return;
    }
    on(&doc(), "keydown", |e| {
        let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
        if k.meta_key() || k.ctrl_key() || k.alt_key() {
            return;
        }
        if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.closest("input, textarea, select, [contenteditable]").ok().flatten().is_some()) {
            return;
        }
        let cards: Vec<Element> = qall(".card").into_iter().filter(|c| !is_hidden(c)).collect();
        if cards.is_empty() {
            return;
        }
        let focused = doc().active_element().and_then(|a| a.closest(".card").ok().flatten());
        let cur = focused.as_ref().and_then(|f| cards.iter().position(|c| c == f));
        let key = k.key().to_lowercase();
        let move_to = |i: usize| {
            if let Some(h) = cards[i].dyn_ref::<web_sys::HtmlElement>() {
                let _ = h.focus();
                crate::util::scroll_nearest(&cards[i]);
            }
        };
        match key.as_str() {
            "j" => {
                e.prevent_default();
                move_to(cur.map_or(0, |c| (c + 1).min(cards.len() - 1)));
            }
            "k" => {
                e.prevent_default();
                move_to(cur.map_or(0, |c| c.saturating_sub(1)));
            }
            "q" if signed_in() => {
                if let Some(id) = cur.and_then(|c| card_id(&cards[c])) {
                    e.prevent_default();
                    guard(async move {
                        post("/api/me/queue", json!({ "media_id": id })).await?;
                        toast("Added to your queue");
                        Ok(())
                    });
                }
            }
            "h" if signed_in() => {
                if let Some(c) = cur {
                    let card = cards[c].clone();
                    if let Some(id) = card_id(&card) {
                        e.prevent_default();
                        if c + 1 < cards.len() {
                            move_to(c + 1);
                        }
                        guard(async move {
                            post(&format!("/api/media/{id}/hide"), json!({})).await?;
                            hidden_with_undo(&card, "Hidden.", move || {
                                spawn(async move {
                                    let _ = post(&format!("/api/media/{id}/hide"), json!({ "undo": true })).await;
                                })
                            });
                            Ok(())
                        });
                    }
                }
            }
            _ => {}
        }
    });
}

// ---- profiles -------------------------------------------------------------------------------------
fn profiles_page() {
    let Some(page) = q("#profiles") else { return };
    let next = data(&page, "next").unwrap_or_else(|| "/".into());
    spawn(async move { render_profiles(next).await });
}

async fn render_profiles(next: String) {
    let Some(grid) = q("#profiles .profile-grid") else { return };
    let Ok(v) = get("/api/me/profiles").await else { return };
    let can_manage = v["can_manage"].as_bool().unwrap_or(true);
    let mut h = String::new();
    for p in v["profiles"].as_array().into_iter().flatten() {
        let id = p["id"].as_i64().unwrap_or(0);
        let name = p["name"].as_str().unwrap_or("");
        let rating = p["rating"].as_str().unwrap_or(if p["kids"].as_bool() == Some(true) { "kids" } else { "adult" });
        let avatar = p["avatar"].as_str().filter(|a| !a.is_empty()).map(esc).unwrap_or_else(|| esc(&crate::util::initials(name)));
        let sel = |v: &str| if v == rating { " selected" } else { "" };
        h.push_str(&format!(
            r#"<div class="profile-tile{}" data-pid="{id}" data-pin="{}"><button class="profile-pick" style="--pc:{}"><span>{}</span></button><b>{}</b>{}{}</div>"#,
            if p["current"].as_bool() == Some(true) { " current" } else { "" },
            p["has_pin"].as_bool() == Some(true),
            esc(p["color"].as_str().unwrap_or("#7c5cff")),
            avatar,
            esc(name),
            match rating { "kids" => r#"<small class="dim">Kids</small>"#, "teen" => r#"<small class="dim">Teen</small>"#, _ => "" },
            if can_manage && id > 0 {
                format!(
                    r#"<div class="profile-acts"><button class="link" data-prename>Rename</button><button class="link" data-pavatar>Emoji</button><select data-prating aria-label="Rating"><option value="kids"{}>Kids</option><option value="teen"{}>Teen</option><option value="adult"{}>18+</option></select><button class="link" data-premove>Remove</button></div>"#,
                    sel("kids"),
                    sel("teen"),
                    sel("adult")
                )
            } else {
                String::new()
            },
        ));
    }
    grid.set_inner_html(&h);
    // Handlers once: the grid is redrawn after every change.
    if grid.get_attribute("data-wired").is_some() {
        if let Some(add) = q("#profile-add") {
            set_hidden(&add, !can_manage || v["profiles"].as_array().is_some_and(|a| a.len() >= 6));
        }
        return;
    }
    let _ = grid.set_attribute("data-wired", "");
    {
        let next = next.clone();
        on(&grid, "change", move |e| {
            let Some(sel) = closest(&e, "[data-prating]") else { return };
            let Some(tile) = closest(&e, ".profile-tile") else { return };
            let pid: i64 = data(&tile, "pid").and_then(|p| p.parse().ok()).unwrap_or(0);
            let rating = crate::util::value(&sel);
            let next = next.clone();
            guard(async move {
                patch(&format!("/api/me/profiles/{pid}"), json!({ "rating": rating })).await?;
                render_profiles(next).await;
                Ok(())
            });
        });
    }
    if let Some(add) = q("#profile-add") {
        set_hidden(&add, !can_manage || v["profiles"].as_array().is_some_and(|a| a.len() >= 6));
        on(&add, "click", |_| {
            let Some(name) = crate::util::prompt("Profile name").filter(|n| !n.trim().is_empty()) else { return };
            let rating = crate::util::prompt("Rating: kids, teen or adult (18+)").map(|r| r.trim().to_lowercase()).filter(|r| ["kids", "teen", "adult"].contains(&r.as_str())).unwrap_or_else(|| "adult".into());
            guard(async move {
                post("/api/me/profiles", json!({ "name": name.trim(), "kids": rating != "adult", "rating": rating })).await?;
                render_profiles(crate::util::query("next").unwrap_or_else(|| "/".into())).await;
                Ok(())
            });
        });
    }
    on(&grid, "click", move |e| {
        let Some(tile) = closest(&e, ".profile-tile") else { return };
        let pid: i64 = data(&tile, "pid").and_then(|p| p.parse().ok()).unwrap_or(0);
        let next = next.clone();
        if closest(&e, "[data-prename]").is_some() {
            let Some(name) = crate::util::prompt("New name").filter(|n| !n.trim().is_empty()) else { return };
            guard(async move {
                patch(&format!("/api/me/profiles/{pid}"), json!({ "name": name.trim() })).await?;
                render_profiles(next).await;
                Ok(())
            });
            return;
        }
        if closest(&e, "[data-prating]").is_some() {
            return;
        }
        if closest(&e, "[data-pavatar]").is_some() {
            let Some(a) = crate::util::prompt("One emoji for this profile (leave empty for the initial)") else { return };
            guard(async move {
                patch(&format!("/api/me/profiles/{pid}"), json!({ "avatar": a.trim() })).await?;
                render_profiles(next).await;
                Ok(())
            });
            return;
        }
        if closest(&e, "[data-premove]").is_some() {
            if !confirm("Remove this profile with its history, queue and notes?") {
                return;
            }
            guard(async move {
                delete(&format!("/api/me/profiles/{pid}")).await?;
                render_profiles(next).await;
                Ok(())
            });
            return;
        }
        if closest(&e, ".profile-pick").is_none() {
            return;
        }
        let has_pin = data(&tile, "pin").as_deref() == Some("true");
        spawn(async move {
            let pin = if has_pin { crate::util::prompt("PIN") } else { None };
            match post(&format!("/api/me/profiles/{pid}/switch"), json!({ "pin": pin })).await {
                Ok(_) => {
                    let _ = win().location().assign(&next);
                }
                Err(ApiErr { status: 409, .. }) => {
                    if let Some(pin) = crate::util::prompt("This profile has a PIN") {
                        match post(&format!("/api/me/profiles/{pid}/switch"), json!({ "pin": pin })).await {
                            Ok(_) => {
                                let _ = win().location().assign(&next);
                            }
                            Err(e) => toast(&e.msg),
                        }
                    }
                }
                Err(e) => toast(&e.msg),
            }
        });
    });
}

// ---- premieres ------------------------------------------------------------------------------------
fn countdown(secs: f64) -> String {
    if secs <= 0.0 {
        return "Starting…".into();
    }
    let s = secs as i64;
    let (d, h, m, sec) = (s / 86400, (s % 86400) / 3600, (s % 3600) / 60, s % 60);
    if d > 0 { format!("{d}d {h}h {m}m") } else if h > 0 { format!("{h}:{m:02}:{sec:02}") } else { format!("{m}:{sec:02}") }
}

fn premiere() {
    // Times in the viewer's own zone.
    for t in qall("[data-local-time]") {
        if let Some(at) = t.get_attribute("datetime").and_then(|a| a.parse::<f64>().ok()) {
            let d = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(at * 1000.0));
            let s: String = d.to_locale_string("default", &wasm_bindgen::JsValue::UNDEFINED).into();
            text(&t, &s);
        }
    }
    let cards: Vec<(Element, f64)> = qall("[data-premiere-at]").into_iter().filter_map(|c| Some((c.clone(), data(&c, "premiere-at")?.parse::<f64>().ok()?))).collect();
    let page = q("#premiere");
    if cards.is_empty() && page.is_none() {
        return;
    }
    // The page's own clock: seconds left when it was rendered, counted from load.
    let loaded = now_ms();
    let until = page.as_ref().and_then(|p| data(p, "until")).and_then(|u| u.parse::<f64>().ok());
    let tick = move || {
        let now = js_sys::Date::now() / 1000.0;
        for (c, at) in &cards {
            if let Some(cd) = qin(c, "[data-cd]") {
                text(&cd, &if at - now > 0.0 { format!("in {}", countdown(at - now)) } else { "Live now".into() });
            }
        }
        if let (Some(u), Some(cd)) = (until, q("#premiere [data-cd]")) {
            let left = u - (now_ms() - loaded) / 1000.0;
            text(&cd, &countdown(left));
            if left <= 0.0 {
                after(1500, || {
                    let _ = win().location().reload();
                });
            }
        }
    };
    tick();
    every(1000, tick);
    for b in qall("[data-premiere-remind]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                let id = data(&b, "premiere-remind").unwrap_or_default();
                let undo = has_class(&b, "on");
                post(&format!("/api/media/{id}/premiere/remind"), json!({ "undo": undo })).await?;
                class(&b, "on", !undo);
                if let Some(s) = qin(&b, "span") {
                    text(&s, if undo { "Remind me" } else { "Reminder set" });
                }
                if !undo {
                    toast("We'll notify you when it starts.");
                }
                Ok(())
            });
        });
    }
}

// ---- channels -------------------------------------------------------------------------------------
fn channel() {
    let Some(page) = q("#channel") else { return };
    let Some(state) = data(&page, "state").and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return };
    let slug = data(&page, "slug").unwrap_or_default();
    // Server clock vs ours, so tuning in lands on the same moment for everyone.
    let skew = state["server_now"].as_f64().map(|s| js_sys::Date::now() / 1000.0 - s).unwrap_or(0.0);
    tune(&state, skew, &slug);
}

fn tune(state: &Value, skew: f64, slug: &str) {
    let Some(holder) = q("#channel-player") else { return };
    let cur = &state["current"];
    let id = cur["id"].as_i64().unwrap_or(0);
    let behind = (js_sys::Date::now() / 1000.0 - skew - state["server_now"].as_f64().unwrap_or(0.0)).max(0.0);
    let start = cur["offset"].as_f64().unwrap_or(0.0) + behind;
    let cfg = json!({ "id": id, "qs": "", "start": start, "title": cur["title"], "signedIn": false, "next": null, "channel": true, "poster": cur["thumb_url"] });
    crate::ui::teardown();
    crate::watchx::reset();
    holder.remove_attribute("class").ok();
    holder.set_id("nyx-player");
    let _ = holder.set_attribute("data-config", &cfg.to_string());
    crate::ui::start();
    if let Some(now) = q(".channel-now a") {
        text(&now, cur["title"].as_str().unwrap_or(""));
        let _ = now.set_attribute("href", &format!("/media/{id}"));
    }
    if let Some(list) = q(".channel-next") {
        list.set_inner_html(
            &state["next"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| format!(r#"<li><a href="/media/{}">{}</a> <span class="dim">in {}</span></li>"#, n["id"].as_i64().unwrap_or(0), esc(n["title"].as_str().unwrap_or("")), policy::format_time(n["starts_in"].as_f64().unwrap_or(0.0))))
                .collect::<String>(),
        );
    }
    let Some(p) = crate::ui::current() else { return };
    let (slug, done) = (slug.to_string(), Rc::new(Cell::new(false)));
    // Hold autoplay rules: try with sound, else muted (the visitor unmutes).
    let v = p.v.clone();
    once(&p.v, "loadedmetadata", move |_| {
        if v.play().is_err() {
            v.set_muted(true);
            let _ = v.play();
        }
    });
    on(&p.v, "ended", move |_| {
        if done.replace(true) {
            return;
        }
        let slug = slug.clone();
        spawn(async move {
            if let Ok(st) = get(&format!("/api/channels/{slug}")).await {
                let skew = st["server_now"].as_f64().map(|s| js_sys::Date::now() / 1000.0 - s).unwrap_or(0.0);
                if let Some(h) = q("#nyx-player") {
                    h.set_id("channel-player");
                }
                tune(&st, skew, &slug);
            }
        });
    });
}

// ---- small page buttons ---------------------------------------------------------------------------
fn small_buttons() {
    for b in qall("[data-binge]") {
        crate::util::set_checked(&b, crate::watchx::binge());
        on(&b, "change", |e| {
            if let Some(t) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) {
                store_set("nyx.wx.binge", if crate::util::checked(&t) { "1" } else { "0" });
            }
        });
    }
    if let Some(t) = q("#series-title[contenteditable]") {
        let t2 = t.clone();
        on(&t, "blur", move |_| {
            let t = t2.clone();
            guard(async move {
                let sid = data(&t, "series").unwrap_or_default();
                let title = t.text_content().unwrap_or_default().trim().to_string();
                if !title.is_empty() {
                    patch(&format!("/api/series/{sid}"), json!({ "title": title })).await?;
                    toast("Renamed");
                }
                Ok(())
            });
        });
    }
    for b in qall("[data-queue-all]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let ids: Vec<i64> = data(&b2, "queue-all").unwrap_or_default().split(',').filter_map(|i| i.parse().ok()).collect();
            if !signed_in() {
                crate::util::need_login();
                return;
            }
            guard(async move {
                for id in &ids {
                    post("/api/me/queue", json!({ "media_id": id })).await?;
                }
                toast(&format!("{} episodes queued", ids.len()));
                Ok(())
            });
        });
    }
    if let Some(b) = q("[data-queue-clear]") {
        on(&b, "click", |_| {
            guard(async {
                post("/api/me/queue/clear", json!({})).await?;
                if let Some(r) = q("#queue-row") {
                    r.remove();
                }
                Ok(())
            });
        });
    }
    let simple: [(&str, fn(&Element) -> (String, Value), &str); 3] = [
        ("[data-unmute-tag]", |b| ("/api/me/muted-tags".into(), json!({ "tag": data(b, "unmute-tag"), "undo": true })), ".chip"),
        ("[data-unmute-creator]", |b| ("/api/me/muted-creators".into(), json!({ "creator_id": data(b, "unmute-creator").and_then(|c| c.parse::<i64>().ok()), "undo": true })), ".chip"),
        ("[data-unhide]", |b| (format!("/api/media/{}/hide", data(b, "unhide").unwrap_or_default()), json!({ "undo": true })), "li"),
    ];
    for (sel_, body, row) in simple {
        for b in qall(sel_) {
            let b2 = b.clone();
            on(&b, "click", move |e| {
                e.prevent_default();
                let b = b2.clone();
                guard(async move {
                    let (url, j) = body(&b);
                    post(&url, j).await?;
                    if let Some(r) = b.closest(row).ok().flatten() {
                        r.remove();
                    }
                    Ok(())
                });
            });
        }
    }
    for b in qall("[data-note-delete]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                delete(&format!("/api/notes/{}", data(&b, "note-delete").unwrap_or_default())).await?;
                if let Some(r) = b.closest("li").ok().flatten() {
                    r.remove();
                }
                Ok(())
            });
        });
    }
    for b in qall("[data-saved-pin]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                let pinned = data(&b, "pinned").as_deref() != Some("true");
                patch(&format!("/api/saved-searches/{}/pin", data(&b, "saved-pin").unwrap_or_default()), json!({ "pinned": pinned })).await?;
                let _ = b.set_attribute("data-pinned", if pinned { "true" } else { "false" });
                text(&b, if pinned { "Unpin from Home" } else { "Pin to Home" });
                Ok(())
            });
        });
    }
    // Watch page: mute a tag from its chip.
    if signed_in() && q("#nyx-player").is_some() {
        for a in qall(".watch .tags a") {
            if a.next_element_sibling().is_some_and(|n| n.has_attribute("data-mute-tag")) {
                continue;
            }
            let tag = a.text_content().unwrap_or_default().trim_start_matches('#').to_string();
            let b = make("button", "tag-mute");
            let _ = b.set_attribute("data-mute-tag", &tag);
            let _ = b.set_attribute("title", &format!("Mute #{tag}"));
            let _ = b.set_attribute("aria-label", &format!("Mute #{tag}"));
            text(&b, "×");
            let _ = a.insert_adjacent_element("afterend", &b);
            let b2 = b.clone();
            on(&b, "click", move |_| {
                let b = b2.clone();
                guard(async move {
                    let tag = data(&b, "mute-tag").unwrap_or_default();
                    post("/api/me/muted-tags", json!({ "tag": tag })).await?;
                    toast(&format!("#{tag} muted. Undo in Settings → Hidden & muted."));
                    b.remove();
                    Ok(())
                });
            });
        }
    }
}
