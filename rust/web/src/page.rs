//! Page wiring: the watch page's share menu and comment "Now" button, the
//! constellation map's interactions, and Studio's look-alike deletes.

use crate::dom::*;
use crate::addons::{CURRENT, open_clipper};
use serde_json::json;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{Element, HtmlTextAreaElement, HtmlVideoElement, MouseEvent};

fn video() -> Option<HtmlVideoElement> {
    q("#nyx-player video").and_then(|v| v.dyn_into().ok())
}

pub fn start() {
    share_menu();
    stamp_now();
    constellation();
    lookalikes();
}

fn share_menu() {
    if q("[data-share]").is_none() {
        return;
    }
    on(&doc(), "click", |e| {
        let Some(b) = closest(&e, "[data-share]") else { return };
        let id = data(&b, "id").unwrap_or_default();
        let base = format!("{}/media/{id}", origin());
        match data(&b, "share").as_deref() {
            Some("link") => copy(base, "Link copied".into()),
            Some("time") => match video() {
                Some(v) => {
                    let t = clock(v.current_time());
                    copy(format!("{base}?t={t}"), format!("Link at {t} copied"));
                }
                None => copy(base, "Link copied".into()),
            },
            Some("handoff") => {
                let t = video().map(|v| v.current_time()).unwrap_or(0.0);
                crate::sync::handoff_menu(id.parse().unwrap_or(0), t);
            }
            Some("clip") => {
                if let Some(st) = q(".theatre") {
                    st.scroll_into_view();
                }
                if let Some(s) = CURRENT.with(|c| c.borrow().clone()) {
                    open_clipper(&s);
                }
            }
            Some("embed") => {
                let (w, h) = if data(&b, "video").is_some() { (960, 540) } else { (800, 600) };
                copy(
                    format!(r#"<iframe src="{}/embed/{id}" width="{w}" height="{h}" frameborder="0" allow="autoplay; fullscreen; picture-in-picture" allowfullscreen></iframe>"#, origin()),
                    "Embed code copied".into(),
                );
            }
            Some("party") => {
                let position = video().map(|v| v.current_time()).unwrap_or(0.0);
                let mid: i64 = id.parse().unwrap_or(0);
                spawn(async move {
                    match fetch_json("POST", "/api/parties", Some(json!({ "media_id": mid, "position": position, "playing": false })), false).await {
                        Ok(d) => {
                            let code = d["code"].as_str().unwrap_or("");
                            store_set(&format!("nyx.party.{code}"), d["host_key"].as_str().unwrap_or(""));
                            go(d["watch_url"].as_str().unwrap_or("/"));
                        }
                        Err(e) => toast(&e),
                    }
                });
            }
            _ => {}
        }
    });
}

/// The comment box's "Now" button adds the player's current time.
fn stamp_now() {
    for b in qall("[data-stamp-now]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let (Some(ta), Some(v)) = (b2.closest("form").ok().flatten().and_then(|f| qin(&f, "textarea")).and_then(|t| t.dyn_into::<HtmlTextAreaElement>().ok()), video()) else { return };
            let value = ta.value();
            let at = ta.selection_start().ok().flatten().map(|a| a as usize).unwrap_or(value.chars().count());
            let byte = value.char_indices().nth(at).map(|(i, _)| i).unwrap_or(value.len());
            let (head, tail) = value.split_at(byte);
            let gap = if !head.is_empty() && !head.ends_with(char::is_whitespace) { " " } else { "" };
            ta.set_value(&format!("{head}{gap}{} {tail}", clock(v.current_time())));
            let _ = ta.focus();
        });
    }
}

fn constellation() {
    let Some(sky) = q("#const-svg") else { return };
    let Some(panel) = q("#const-panel") else { return };
    let stars = Rc::new(qall_in(&sky, ".const-star"));
    let lines = Rc::new(qall_in(&sky, ".const-links line"));
    let num = |e: &Element, k: &str| data(e, k).and_then(|v| v.parse::<usize>().ok());
    let neighbours = {
        let lines = lines.clone();
        Rc::new(move |i: usize| -> Vec<usize> {
            lines
                .iter()
                .filter_map(|l| match (num(l, "a"), num(l, "b")) {
                    (Some(a), Some(b)) if a == i => Some(b),
                    (Some(a), Some(b)) if b == i => Some(a),
                    _ => None,
                })
                .collect()
        })
    };
    let focus = {
        let (sky, stars, lines, neighbours) = (sky.clone(), stars.clone(), lines.clone(), neighbours.clone());
        Rc::new(move |i: Option<usize>| {
            let near = i.map(|i| neighbours(i)).unwrap_or_default();
            class(&sky, "focus", i.is_some());
            for (k, s) in stars.iter().enumerate() {
                class(s, "lit", Some(k) == i || near.contains(&k));
            }
            for l in lines.iter() {
                class(l, "lit", i.is_some() && (num(l, "a") == i || num(l, "b") == i));
            }
        })
    };
    let open = {
        let (panel, stars, neighbours, focus) = (panel.clone(), stars.clone(), neighbours.clone(), focus.clone());
        Rc::new(move |i: usize| {
            let Some(s) = stars.get(i) else { return };
            focus(Some(i));
            let tag = data(s, "tag").unwrap_or_default();
            set_hidden(&panel, false);
            if let Some(k) = qin(&panel, ".kicker") {
                text(&k, &format!("{} posts", data(s, "count").unwrap_or_default()));
            }
            if let Some(h) = qin(&panel, "h2") {
                text(&h, &format!("#{tag}"));
            }
            let near = neighbours(i);
            if let Some(l) = qin(&panel, ".const-links-label") {
                text(&l, if near.is_empty() { "A lone star" } else { "Often together with" });
            }
            if let Some(bx) = qin(&panel, ".const-near") {
                bx.set_inner_html(&near.iter().map(|k| format!(r#"<button type="button" class="chip" data-star="{k}">#{}</button>"#, esc(&stars.get(*k).and_then(|n| data(n, "tag")).unwrap_or_default()))).collect::<String>());
            }
            let enc = String::from(js_sys::encode_uri_component(&tag));
            if let Some(a) = qin(&panel, ".const-open") {
                let _ = a.set_attribute("href", &format!("/search?tags={enc}"));
            }
            if let Some(a) = qin(&panel, ".const-gallery") {
                let _ = a.set_attribute("href", &format!("/night-gallery?tag={enc}{}", data(&a, "gallery-extra").unwrap_or_default()));
            }
            let Some(bx) = qin(&panel, ".const-thumbs") else { return };
            bx.set_inner_html(r#"<p class="dim">Loading…</p>"#);
            let user = q(".constellation").and_then(|c| data(&c, "user")).map(|u| format!("&uploader={}", String::from(js_sys::encode_uri_component(&u)))).unwrap_or_default();
            spawn(async move {
                let html = match fetch_json("GET", &format!("/api/media?tags={enc}&limit=9{user}"), None, false).await {
                    Ok(d) => {
                        let h: String = d["media"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|m| m["locked"].as_bool() != Some(true))
                            .take(9)
                            .map(|m| format!(r#"<a href="/media/{}" title="{}"><img src="{}" alt="" loading="lazy"></a>"#, m["id"].as_i64().unwrap_or(0), esc(m["title"].as_str().unwrap_or("")), esc(m["thumb_url"].as_str().unwrap_or(""))))
                            .collect();
                        if h.is_empty() { r#"<p class="dim">Nothing to show.</p>"#.to_string() } else { h }
                    }
                    Err(_) => r#"<p class="dim">Couldn’t load posts.</p>"#.to_string(),
                };
                bx.set_inner_html(&html);
            });
        })
    };
    for (i, s) in stars.iter().enumerate() {
        let (f, p) = (focus.clone(), panel.clone());
        on(s, "pointerenter", move |_| {
            if is_hidden(&p) {
                f(Some(i));
            }
        });
        let (f, p) = (focus.clone(), panel.clone());
        on(s, "pointerleave", move |_| {
            if is_hidden(&p) {
                f(None);
            }
        });
        let o = open.clone();
        on(s, "click", move |e| {
            if let Some(m) = e.dyn_ref::<MouseEvent>() {
                if m.meta_key() || m.ctrl_key() || m.shift_key() {
                    return; // open the tag in a new tab as usual
                }
            }
            e.prevent_default();
            o(i);
        });
    }
    let (o, f, p) = (open.clone(), focus.clone(), panel.clone());
    on(&panel, "click", move |e| {
        if let Some(i) = closest(&e, "[data-star]").and_then(|n| data(&n, "star")).and_then(|v| v.parse().ok()) {
            o(i);
        }
        if closest(&e, ".const-close").is_some() {
            set_hidden(&p, true);
            f(None);
        }
    });
    if let Some(find) = q("#const-find").and_then(|f| f.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        if let Some(form) = find.closest("form").ok().flatten() {
            on(&form, "submit", |e| e.prevent_default());
        }
        let (st, sky2, f2) = (stars.clone(), sky.clone(), find.clone());
        on(&find, "input", move |_| {
            let q_ = f2.value().trim().to_lowercase();
            for s in st.iter() {
                class(s, "match", !q_.is_empty() && data(s, "tag").is_some_and(|t| t.contains(&q_)));
            }
            class(&sky2, "finding", !q_.is_empty());
        });
        let (st, o) = (stars.clone(), open.clone());
        on(&find, "keydown", move |e| {
            if e.dyn_ref::<web_sys::KeyboardEvent>().is_some_and(|k| k.key() == "Enter") {
                e.prevent_default();
                if let Some(i) = st.iter().position(|s| has_class(s, "match")) {
                    o(i);
                }
            }
        });
    }
}

/// Studio → Look-alikes: delete a copy in place.
fn lookalikes() {
    for b in qall("[data-delete-lookalike]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if !confirm("Delete this copy? You can restore it from Studio.") {
                return;
            }
            let id = data(&b2, "delete-lookalike").unwrap_or_default();
            let b3 = b2.clone();
            spawn(async move {
                match fetch_json("DELETE", &format!("/api/media/{id}"), None, false).await {
                    Ok(_) => {
                        let stack = b3.closest(".stack").ok().flatten();
                        if let Some(item) = b3.closest(".stack-item").ok().flatten() {
                            item.remove();
                        }
                        if let Some(s) = stack.filter(|s| s.child_element_count() < 2) {
                            s.remove();
                        }
                        toast("Deleted");
                    }
                    Err(e) => toast(&e),
                }
            });
        });
    }
}
