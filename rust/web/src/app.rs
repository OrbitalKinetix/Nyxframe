//! App bits on any page: the service worker (push), the site announcement,
//! the notifications bell and unread dots, copy-image links, follow /
//! friends / block, and on the watch page: collect, report, delete comment
//! or post, the full-size image viewer and "show more" YouTube comments.
//! Plus the small pages: visual search and collections.

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::{HtmlImageElement, KeyboardEvent, MouseEvent, PointerEvent};

pub fn start() {
    crate::quickdrop::start();
    service_worker();
    announcement();
    bell();
    copy_image();
    social();
    collect();
    report_and_delete();
    lightbox();
    if let Some(b) = q("#yt-more") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if let Some(c) = q("#yt-comments") {
                class(&c, "expanded", true);
            }
            b2.remove();
        });
    }
    meaning();
    open_in_app();
    match page().as_str() {
        "visual" => visual_search(),
        "collections" => collections(),
        "collection" => collection(),
        #[cfg(feature = "members")]
        "messages" => crate::messages::start(),
        #[cfg(feature = "members")]
        "playlists" => crate::playlists::start(),
        #[cfg(feature = "members")]
        "downloader" => crate::downloader::start_page(),
        #[cfg(feature = "members")]
        "upload" => crate::upload::start(),
        #[cfg(feature = "members")]
        "upload_phone" => crate::phone::start(),
        #[cfg(feature = "members")]
        "studio" => crate::studio::start(),
        #[cfg(feature = "members")]
        "settings" => crate::settings::start(),
        #[cfg(feature = "members")]
        "admin" => crate::admin::start(),
        _ => {}
    }
}

/// "Open in app" (nyxframe:// links) only where the app exists: iPhone,
/// iPad (iPadOS reports a Mac with touch).
fn open_in_app() {
    let links = qall("a.open-app");
    if links.is_empty() {
        return;
    }
    let nav = win().navigator();
    let ua = nav.user_agent().unwrap_or_default();
    let ios = ua.contains("iPhone") || ua.contains("iPad") || ua.contains("iPod") || (ua.contains("Macintosh") && nav.max_touch_points() > 1);
    for a in links {
        set_hidden(&a, !ios);
    }
}

/// /search: "By what's in the picture" (local CLIP search), loaded after
/// the page so the words results show at once. Hidden when nothing matches.
fn meaning() {
    let Some(sec) = q("#meaning") else { return };
    let Some(phrase) = data(&sec, "q") else { return };
    spawn(async move {
        let url = format!("/api/search/meaning?limit=24&q={}", String::from(js_sys::encode_uri_component(&phrase)));
        let Ok(d) = get(&url).await else { return };
        // Skip posts the words results already show.
        let shown: Vec<String> = qall(".page > .grid a.card").iter().filter_map(|a| a.get_attribute("href")).collect();
        let cards: String = arr(&d["media"]).iter().filter(|m| !shown.contains(&format!("/media/{}", id(m, "id")))).take(18).map(card).collect();
        if cards.is_empty() {
            return;
        }
        if let Some(g) = q("#meaning-grid") {
            g.set_inner_html(&cards);
        }
        set_hidden(&sec, false);
    });
}

fn service_worker() {
    let nav = win().navigator();
    if js_sys::Reflect::has(&nav, &"serviceWorker".into()).unwrap_or(false) {
        let _ = nav.service_worker().register("/service-worker.js");
    }
}

fn announcement() {
    spawn(async {
        let Ok(a) = get("/api/site/announcement").await else { return };
        let msg = s(&a, "announcement_message").to_string();
        if !truthy(&a["announcement_active"]) || msg.is_empty() {
            return;
        }
        let key = format!("nyx.ann.{}.{}", msg.chars().count(), msg.chars().take(24).collect::<String>());
        if store_get(&key).is_some() {
            return;
        }
        let b = make("div", &format!("announce {}", esc(a["announcement_level"].as_str().unwrap_or("info"))));
        b.set_inner_html(&format!(r#"<span>{}</span><button aria-label="Dismiss">×</button>"#, esc(&msg)));
        if let Some(x) = qin(&b, "button") {
            let b2 = b.clone();
            on(&x, "click", move |_| {
                b2.remove();
                store_set(&key, "1");
            });
        }
        if let Some(body) = doc().body() {
            let _ = body.prepend_with_node_1(&b);
        }
    });
}

fn note_text(n: &Value) -> (String, String) {
    let kind = s(n, "kind");
    if kind == "playlist_import" || kind == "upload_ready" {
        let href = if id(n, "media_id") > 0 { format!("/media/{}", id(n, "media_id")) } else { "/upload/playlists".into() };
        return (n["preview"].as_str().filter(|p| !p.is_empty()).unwrap_or("Your playlist import has news.").to_string(), href);
    }
    let who = n["actor_display_name"].as_str().filter(|x| !x.is_empty()).or(n["actor_username"].as_str()).unwrap_or("Someone");
    let what = match kind {
        "like" => "liked your post",
        "comment" => "commented on your post",
        "reply" => "replied to your comment",
        "follow" => "started following you",
        "friend_request" => "sent you a friend request",
        "friend_accept" => "accepted your friend request",
        "message" => "sent you a message",
        "mention" => "mentioned you",
        "upload" => "posted something new",
        "saved_search" => "matched one of your saved searches",
        "reaction" => "reacted to your post",
        _ => "sent you an update",
    };
    let href = if id(n, "media_id") > 0 {
        format!("/media/{}", id(n, "media_id"))
    } else if kind == "message" {
        format!("/messages?user={}", id(n, "actor_id"))
    } else if kind.starts_with("friend") {
        "/friends".into()
    } else if !s(n, "actor_username").is_empty() {
        format!("/users/{}", s(n, "actor_username"))
    } else {
        "/notifications".into()
    };
    (format!("{who} {what}"), href)
}

thread_local! {
    /// Unread counts at the last poll (None until the first one this page).
    static LAST_UNREAD: Cell<Option<(i64, i64)>> = const { Cell::new(None) };
}

pub fn refresh_dots() {
    if !signed_in() {
        return;
    }
    spawn(async {
        let mut notes = None;
        let mut msgs = None;
        if let Ok(c) = get("/api/notifications/unread-count").await {
            let n = id(&c, "unread_count");
            notes = Some(n);
            if let Some(d) = q("#bell-dot") {
                set_hidden(&d, n == 0);
                text(&d, &if n > 9 { "9+".into() } else if n > 0 { n.to_string() } else { String::new() });
            }
        }
        if let Ok(t) = get("/api/messages/threads").await {
            let n: i64 = arr(&t["threads"]).iter().map(|x| id(x, "unread_count")).sum();
            msgs = Some(n);
            if let Some(d) = q("#msg-dot") {
                set_hidden(&d, n == 0);
                text(&d, &if n > 9 { "9+".into() } else if n > 0 { n.to_string() } else { String::new() });
            }
        }
        let (Some(n), Some(m)) = (notes, msgs) else { return };
        let before = LAST_UNREAD.with(|l| l.replace(Some((n, m))));
        if n > 0 {
            pop_new_notes().await;
        }
        if let Some((_, m0)) = before {
            if m > m0 && page() != "messages" {
                crate::notify::pop(crate::notify::Pop {
                    art: crate::notify::mark_art(),
                    kicker: "Messages".into(),
                    title: if m - m0 == 1 { "New message".into() } else { format!("{} new messages", m - m0) },
                    body: "Open Messages to read and reply.".into(),
                    href: Some("/messages".into()),
                    key: Some("messages".into()),
                    ..Default::default()
                });
            }
        }
    });
}

/// Pops a card for every notification newer than the last one seen in this
/// browser (the very first look only remembers where things stand).
async fn pop_new_notes() {
    let Ok(d) = get("/api/notifications?limit=5").await else { return };
    let list = arr(&d["notifications"]);
    let newest = list.iter().map(|n| id(n, "id")).max().unwrap_or(0);
    let seen: Option<i64> = store_get("nyx.note.last").and_then(|v| v.parse().ok());
    store_set("nyx.note.last", &newest.max(seen.unwrap_or(0)).to_string());
    let Some(seen) = seen else { return };
    let fresh: Vec<&Value> = list.iter().filter(|n| id(n, "id") > seen && n["read_at"].is_null()).collect();
    if fresh.is_empty() {
        return;
    }
    if let Some(b) = q(".menu.bell") {
        class(&b, "ring", true);
        let b2 = b.clone();
        after(1400, move || class(&b2, "ring", false));
    }
    for n in fresh.into_iter().take(3).rev() {
        let (t, href) = note_text(n);
        let who = n["actor_display_name"].as_str().filter(|x| !x.is_empty()).or(n["actor_username"].as_str()).unwrap_or("");
        let art = if id(n, "media_id") > 0 {
            format!(r#"<img src="/api/media/{}/thumb?w=160" alt="">"#, id(n, "media_id"))
        } else if id(n, "actor_id") > 0 {
            format!(r#"<div class="nx-art nx-art-face"><span>{}</span><i style="background-image:url('/api/users/{}/avatar')"></i></div>"#, esc(&initials(who)), id(n, "actor_id"))
        } else {
            crate::notify::mark_art()
        };
        crate::notify::pop(crate::notify::Pop {
            art,
            kicker: "Notification".into(),
            title: t,
            body: s(n, "preview").chars().take(90).collect(),
            href: Some(href),
            ..Default::default()
        });
    }
}

fn bell() {
    if signed_in() {
        refresh_dots();
        // While the live sync stream is open it refreshes the bell itself.
        every(30_000, || {
            if !document_hidden() && !crate::sync::live() {
                refresh_dots();
            }
        });
        on(&doc(), "visibilitychange", |_| {
            if !document_hidden() {
                refresh_dots();
            }
        });
    }
    if let Some(bell) = q(".menu.bell") {
        if let Some(btn) = qin(&bell, "button.iconbtn") {
            let b2 = bell.clone();
            on(&btn, "click", move |e| {
                e.stop_propagation();
                for m in qall(".menu.open") {
                    if m != b2 {
                        class(&m, "open", false);
                    }
                }
                let open = !has_class(&b2, "open");
                class(&b2, "open", open);
                if !open {
                    return;
                }
                guard(async {
                    let d = get("/api/notifications?limit=12").await?;
                    let list = arr(&d["notifications"]);
                    let html = if list.is_empty() {
                        r#"<p class="dim">You're all caught up.</p>"#.to_string()
                    } else {
                        list.iter()
                            .map(|n| {
                                let (t, href) = note_text(n);
                                let preview = s(n, "preview");
                                format!(
                                    r#"<a class="note{}" href="{href}" data-note="{}"><span class="avatar">{}</span><div><b>{}</b>{}<span class="dim">{}</span></div></a>"#,
                                    if n["read_at"].is_null() { " unread" } else { "" },
                                    id(n, "id"),
                                    esc(&initials(n["actor_display_name"].as_str().or(n["actor_username"].as_str()).unwrap_or(""))),
                                    esc(&t),
                                    if preview.is_empty() { String::new() } else { format!("<p>{}</p>", esc(&preview.chars().take(120).collect::<String>())) },
                                    ago(s(n, "created_at"))
                                )
                            })
                            .collect()
                    };
                    if let Some(l) = q("#bell-list") {
                        l.set_inner_html(&html);
                    }
                    Ok(())
                });
            });
        }
        if let Some(p) = q("#bell-panel") {
            on(&p, "click", |e| e.stop_propagation());
        }
    }
    on(&doc(), "click", |e| {
        let Some(n) = closest(&e, "[data-note]") else { return };
        if has_class(&n, "unread") {
            let id = data(&n, "note").unwrap_or_default();
            let init = web_sys::RequestInit::new();
            init.set_method("POST");
            init.set_credentials(web_sys::RequestCredentials::SameOrigin);
            let _ = js_sys::Reflect::set(&init, &"keepalive".into(), &wasm_bindgen::JsValue::TRUE);
            let _ = win().fetch_with_str_and_init(&format!("/api/notifications/{id}/read"), &init);
        }
    });
    for b in qall("[data-read-all]") {
        on(&b, "click", |_| {
            guard(async {
                post("/api/notifications/read-all", json!({})).await?;
                for n in qall(".note.unread") {
                    class(&n, "unread", false);
                }
                refresh_dots();
                Ok(())
            })
        });
    }
}

fn copy_image() {
    on(&doc(), "click", |e| {
        let Some(b) = closest(&e, "[data-copy-image]") else { return };
        let raw = data(&b, "copy-image").unwrap_or_default();
        let link = web_sys::Url::new_with_base(&raw, &origin()).map(|u| u.href()).unwrap_or(raw);
        copy(link, "Image link copied. Paste it anywhere that takes an image URL.".into());
    });
}

fn social() {
    on(&doc(), "click", |e| {
        if let Some(f) = closest(&e, "[data-follow]") {
            if !signed_in() {
                need_login();
                return;
            }
            let on_ = data(&f, "on").as_deref() != Some("true");
            guard(async move {
                let d = post(&format!("/api/users/{}/follow", data(&f, "follow").unwrap_or_default()), json!({ "following": on_ })).await?;
                let fol = d["following"].as_bool() == Some(true);
                let _ = f.set_attribute("data-on", if fol { "true" } else { "false" });
                text(&f, if fol { "Following" } else { "Follow" });
                class(&f, "primary", !fol);
                if let (Some(fc), Some(c)) = (q("[data-follower-count]"), d["follower_count"].as_i64()) {
                    text(&fc, &c.to_string());
                }
                Ok(())
            });
            return;
        }
        if let Some(fr) = closest(&e, "[data-friend-respond]") {
            guard(async move {
                let action = data(&fr, "action").unwrap_or_default();
                post(&format!("/api/friends/requests/{}", data(&fr, "friend-respond").unwrap_or_default()), json!({ "action": action })).await?;
                toast_kind(if action == "accept" { "You're now friends." } else { "Done." }, "good");
                reload_after(500);
                Ok(())
            });
            return;
        }
        if let Some(fq) = closest(&e, "[data-friend-request]") {
            guard(async move {
                let d = post(&format!("/api/users/{}/friend-request", data(&fq, "friend-request").unwrap_or_default()), json!({})).await?;
                text(&fq, if s(&d, "status") == "friends" { "Friends" } else { "Request sent" });
                set_disabled(&fq, true);
                Ok(())
            });
            return;
        }
        if let Some(bl) = closest(&e, "[data-block]") {
            let kind = data(&bl, "kind").unwrap_or_else(|| "block".into());
            let active = data(&bl, "active").as_deref() != Some("true");
            if active && kind == "block" && !confirm("Block this person? They won't be able to see your posts or message you.") {
                return;
            }
            guard(async move {
                post(&format!("/api/users/{}/block", data(&bl, "block").unwrap_or_default()), json!({ "kind": kind, "active": active })).await?;
                toast_kind(if !active { "Undone." } else if kind == "block" { "Blocked." } else if kind == "restrict" { "Restricted: their comments wait for you and their messages arrive quietly." } else { "Muted." }, "good");
                reload_after(500);
                Ok(())
            });
        }
    });
}

fn collect() {
    let Some(btn) = q("[data-collect]") else { return };
    let mid: i64 = data(&btn, "collect").and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(menu) = btn.parent_element() else { return };
    if let Some(p) = qin(&menu, ".panel") {
        on(&p, "click", |e| e.stop_propagation());
    }
    on(&btn, "click", move |e| {
        e.stop_propagation();
        if !signed_in() {
            need_login();
            return;
        }
        let open = !has_class(&menu, "open");
        class(&menu, "open", open);
        if !open {
            return;
        }
        let menu = menu.clone();
        guard(async move {
            let Some(bx) = qin(&menu, ".panel") else { return Ok(()) };
            let d = get("/api/collections?mine=true").await?;
            let own: Vec<Value> = arr(&d["collections"]).into_iter().filter(|c| !truthy(&c["is_smart"])).collect();
            let rows: String = own.iter().map(|c| format!(r#"<label class="check"><input type="checkbox" data-cid="{}"> {}</label>"#, id(c, "id"), esc(s(c, "name")))).collect();
            bx.set_inner_html(&format!(
                r#"{}<form class="inline" id="quick-coll"><input name="name" placeholder="New collection" maxlength="100" required><button class="btn sm">Add</button></form>"#,
                if rows.is_empty() { r#"<p class="dim">No collections yet.</p>"#.to_string() } else { rows }
            ));
            // Tick the ones that already hold this post.
            for c in &own {
                let cid = id(c, "id");
                if let Ok(det) = get(&format!("/api/collections/{cid}")).await {
                    if arr(&det["media"]).iter().any(|m| id(m, "id") == mid) {
                        if let Some(cb) = qin(&bx, &format!("[data-cid=\"{cid}\"]")) {
                            set_checked(&cb, true);
                        }
                    }
                }
            }
            for cb in qall_in(&bx, "input[data-cid]") {
                let cb2 = cb.clone();
                on(&cb, "change", move |_| {
                    let cb = cb2.clone();
                    guard(async move {
                        let on_ = checked(&cb);
                        post(&format!("/api/collections/{}/items", data(&cb, "cid").unwrap_or_default()), json!({ "media_id": mid, "saved": on_ })).await?;
                        toast_kind(if on_ { "Added to collection." } else { "Removed." }, "good");
                        Ok(())
                    });
                });
            }
            if let Some(f) = qin(&bx, "#quick-coll") {
                let (f2, menu) = (f.clone(), menu.clone());
                on(&f, "submit", move |e| {
                    e.prevent_default();
                    let name = fval(&f2, "name");
                    let menu = menu.clone();
                    guard(async move {
                        let c = post("/api/collections", json!({ "name": name, "is_public": true })).await?;
                        post(&format!("/api/collections/{}/items", id(&c["collection"], "id")), json!({ "media_id": mid, "saved": true })).await?;
                        toast_kind(&format!("Saved to {name}."), "good");
                        class(&menu, "open", false);
                        Ok(())
                    });
                });
            }
            Ok(())
        });
    });
}

fn report_and_delete() {
    if let Some(rb) = q("[data-report]") {
        let rb2 = rb.clone();
        on(&rb, "click", move |_| {
            if !signed_in() {
                need_login();
                return;
            }
            let Some(reason) = prompt("What's wrong with this post? (spam, harassment, illegal, mislabeled 18+, other)").filter(|r| !r.is_empty()) else { return };
            let id = data(&rb2, "report").unwrap_or_default();
            guard(async move {
                post(&format!("/api/media/{id}/report"), json!({ "reason": reason.chars().take(40).collect::<String>(), "details": reason })).await?;
                toast_kind("Thanks — an admin will take a look.", "good");
                Ok(())
            });
        });
    }
    for b in qall("[data-delete-comment]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if !confirm("Delete this comment?") {
                return;
            }
            let b = b2.clone();
            guard(async move {
                delete(&format!("/api/comments/{}", data(&b, "delete-comment").unwrap_or_default())).await?;
                if let Some(c) = b.closest(".comment").ok().flatten() {
                    c.remove();
                }
                Ok(())
            });
        });
    }
    for b in qall("[data-delete-post]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if !confirm("Delete this post? You can restore it from Studio.") {
                return;
            }
            let id = data(&b2, "delete-post").unwrap_or_default();
            guard(async move {
                delete(&format!("/api/media/{id}")).await?;
                go("/studio");
                Ok(())
            });
        });
    }
}

/// The full-size image viewer: click to zoom, drag to move, wheel zoom.
fn lightbox() {
    let Some(stage) = q("#stage-image").and_then(|e| e.dyn_into::<HtmlImageElement>().ok()) else { return };
    let st2 = stage.clone();
    on(&stage, "click", move |_| {
        let full = st2.get_attribute("data-full");
        if doc().body().and_then(|b| b.get_attribute("data-new-tab")).as_deref() == Some("1") {
            if let Some(f) = &full {
                let _ = win().open_with_url_and_target_and_features(f, "_blank", "noopener");
                return;
            }
        }
        let bx = make("div", "lightbox");
        bx.set_inner_html(r#"<img alt=""><button class="lb-close" aria-label="Close">×</button><span class="lb-hint">Click to zoom · drag to move · Esc to close</span>"#);
        let Some(img) = qin(&bx, "img").and_then(|i| i.dyn_into::<HtmlImageElement>().ok()) else { return };
        img.set_src(&full.clone().unwrap_or_else(|| st2.src()));
        {
            let (i2, small) = (img.clone(), st2.src());
            on(&img, "error", move |_| i2.set_src(&small));
        }
        let body = doc().body().unwrap();
        let _ = body.append_child(&bx);
        let _ = body.style().set_property("overflow", "hidden");
        struct Z {
            scale: Cell<f64>,
            x: Cell<f64>,
            y: Cell<f64>,
            drag: Cell<Option<(f64, f64)>>,
            moved: Cell<bool>,
            alive: Cell<bool>,
        }
        let z = Rc::new(Z { scale: Cell::new(1.0), x: Cell::new(0.0), y: Cell::new(0.0), drag: Cell::new(None), moved: Cell::new(false), alive: Cell::new(true) });
        let apply = {
            let (z, img, bx) = (z.clone(), img.clone(), bx.clone());
            Rc::new(move || {
                let _ = img.style().set_property("transform", &format!("translate({}px, {}px) scale({})", z.x.get(), z.y.get(), z.scale.get()));
                class(&bx, "zoomed", z.scale.get() > 1.0);
            })
        };
        let zoom_at = {
            let (z, img, apply) = (z.clone(), img.clone(), apply.clone());
            Rc::new(move |s: f64, cx: f64, cy: f64| {
                let r = img.get_bounding_client_rect();
                let (px, py) = ((cx - r.left()) / z.scale.get(), (cy - r.top()) / z.scale.get());
                let (base, base_t) = (img.offset_left() as f64, img.offset_top() as f64);
                z.scale.set(s.clamp(1.0, 6.0));
                if z.scale.get() == 1.0 {
                    z.x.set(0.0);
                    z.y.set(0.0);
                } else {
                    z.x.set(cx - base - px * z.scale.get());
                    z.y.set(cy - base_t - py * z.scale.get());
                }
                apply();
            })
        };
        let close = {
            let (bx, z) = (bx.clone(), z.clone());
            Rc::new(move || {
                bx.remove();
                z.alive.set(false);
                if let Some(b) = doc().body() {
                    let _ = b.style().set_property("overflow", "");
                }
            })
        };
        {
            let (close, z) = (close.clone(), z.clone());
            on(&doc(), "keydown", move |e| {
                if z.alive.get() && e.dyn_ref::<KeyboardEvent>().is_some_and(|k| k.key() == "Escape") {
                    close();
                }
            });
        }
        if let Some(x) = qin(&bx, ".lb-close") {
            let close = close.clone();
            on(&x, "click", move |e| {
                e.stop_propagation();
                close();
            });
        }
        {
            let (z, bx2) = (z.clone(), bx.clone());
            on(&bx, "pointerdown", move |e| {
                if closest(&e, ".lb-close").is_some() {
                    return;
                }
                let Some(p) = e.dyn_ref::<PointerEvent>() else { return };
                z.drag.set(Some((p.client_x() as f64 - z.x.get(), p.client_y() as f64 - z.y.get())));
                z.moved.set(false);
                let _ = bx2.set_pointer_capture(p.pointer_id());
            });
        }
        {
            let (z, apply) = (z.clone(), apply.clone());
            on(&bx, "pointermove", move |e| {
                let (Some((sx, sy)), Some(p)) = (z.drag.get(), e.dyn_ref::<PointerEvent>()) else { return };
                if z.scale.get() == 1.0 {
                    return;
                }
                z.x.set(p.client_x() as f64 - sx);
                z.y.set(p.client_y() as f64 - sy);
                z.moved.set(true);
                apply();
            });
        }
        {
            let (z, img, close, zoom_at) = (z.clone(), img.clone(), close.clone(), zoom_at.clone());
            on(&bx, "pointerup", move |e| {
                if closest(&e, ".lb-close").is_some() {
                    return;
                }
                let was_drag = z.moved.get();
                z.drag.set(None);
                if was_drag {
                    return;
                }
                let Some(m) = e.dyn_ref::<MouseEvent>() else { return };
                let (cx, cy) = (m.client_x() as f64, m.client_y() as f64);
                let r = img.get_bounding_client_rect();
                let on_image = cx >= r.left() && cx <= r.right() && cy >= r.top() && cy <= r.bottom();
                if !on_image && z.scale.get() == 1.0 {
                    close();
                    return;
                }
                zoom_at(if z.scale.get() > 1.0 { 1.0 } else { 2.5 }, cx, cy);
            });
        }
        {
            let (z, zoom_at) = (z.clone(), zoom_at.clone());
            let c = wasm_bindgen::closure::Closure::<dyn FnMut(web_sys::WheelEvent)>::new(move |e: web_sys::WheelEvent| {
                e.prevent_default();
                zoom_at(z.scale.get() * if e.delta_y() < 0.0 { 1.2 } else { 1.0 / 1.2 }, e.client_x() as f64, e.client_y() as f64);
            });
            let o = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&o, &"passive".into(), &wasm_bindgen::JsValue::FALSE);
            if let Some(add) = js_sys::Reflect::get(&bx, &"addEventListener".into()).ok().and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
                let _ = add.call3(&bx, &"wheel".into(), c.as_ref(), &o);
            }
            c.forget();
        }
    });
}

fn visual_search() {
    let (Some(form), Some(out)) = (q("#visual"), q("#visual-results")) else { return };
    let (Some(drop), Some(input), Some(err)) = (qin(&form, ".drop"), qin(&form, "input[type=file]").and_then(|i| i.dyn_into::<web_sys::HtmlInputElement>().ok()), qin(&form, ".err")) else { return };
    let run = {
        let (drop, err, out) = (drop.clone(), err.clone(), out.clone());
        Rc::new(move |file: Option<web_sys::File>| {
            let Some(file) = file else { return };
            let (drop, err, out) = (drop.clone(), err.clone(), out.clone());
            guard(async move {
                text(&err, "");
                if let Some(sp) = qin(&drop, "span") {
                    text(&sp, &format!("Searching with {}…", file.name()));
                }
                let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
                let _ = fd.append_with_blob("file", &file);
                match post_form("/api/search/visual", fd).await {
                    Ok(d) => {
                        let media = arr(&d["media"]);
                        out.set_inner_html(&format!(r#"<h2 class="sub">{} look-alikes</h2>{}"#, media.len(), grid(&media)));
                    }
                    Err(x) => text(&err, &x.msg),
                }
                if let Some(sp) = qin(&drop, "span") {
                    text(&sp, "Drop another image or click to choose");
                }
                Ok(())
            });
        })
    };
    {
        let i = input.clone();
        on(&drop, "click", move |_| i.click());
    }
    {
        let (i, run) = (input.clone(), run.clone());
        on(&input, "change", move |_| run(i.files().and_then(|f| f.get(0))));
    }
    {
        let d = drop.clone();
        on(&drop, "dragover", move |e| {
            e.prevent_default();
            class(&d, "over", true);
        });
    }
    {
        let d = drop.clone();
        on(&drop, "dragleave", move |_| class(&d, "over", false));
    }
    {
        let (d, run) = (drop.clone(), run.clone());
        on(&drop, "drop", move |e| {
            e.prevent_default();
            class(&d, "over", false);
            run(e.dyn_ref::<web_sys::DragEvent>().and_then(|x| x.data_transfer()).and_then(|t| t.files()).and_then(|f| f.get(0)));
        });
    }
    on(&doc(), "paste", move |e| {
        let f = e.dyn_ref::<web_sys::ClipboardEvent>().and_then(|c| c.clipboard_data()).and_then(|d| d.files()).and_then(|f| f.get(0));
        if f.is_some() {
            run(f);
        }
    });
}

fn collections() {
    let (Some(dlg), Some(form)) = (q("#collection-dialog"), q("#collection-form")) else { return };
    let smart = field(&form, "is_smart");
    let sync_smart = {
        let (form, smart) = (form.clone(), smart.clone());
        Rc::new(move || {
            if let Some(sf) = qin(&form, ".smart-fields") {
                set_hidden(&sf, !smart.as_ref().is_some_and(checked));
            }
        })
    };
    if let Some(sm) = &smart {
        let s2 = sync_smart.clone();
        on(sm, "change", move |_| s2());
    }
    let open_new = {
        let (form, dlg, sync_smart) = (form.clone(), dlg.clone(), sync_smart.clone());
        Rc::new(move |prefill: Value| {
            if let Some(f) = form.dyn_ref::<web_sys::HtmlFormElement>() {
                f.reset();
            }
            if let Some(o) = prefill.as_object() {
                for (k, v) in o {
                    if let Some(el) = field(&form, k) {
                        if el.get_attribute("type").as_deref() == Some("checkbox") {
                            set_checked(&el, truthy(v));
                        } else {
                            set_value(&el, &v.as_str().map(str::to_string).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() }));
                        }
                    }
                }
            }
            sync_smart();
            if let Some(e) = qin(&form, ".err") {
                text(&e, "");
            }
            dialog_open(&dlg);
        })
    };
    if let Some(nb) = q("#new-collection") {
        let o = open_new.clone();
        on(&nb, "click", move |_| o(json!({})));
    }
    for b in qall("[data-suggest]").into_iter().filter(|b| b.tag_name() != "INPUT") {
        let (b2, o) = (b.clone(), open_new.clone());
        on(&b, "click", move |_| {
            let sug: Value = data(&b2, "suggest").and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
            let f = &sug["filter_json"];
            o(json!({
                "name": sug["name"].as_str().or(sug["label"].as_str()).unwrap_or(""), "is_smart": true, "is_public": true,
                "q": f["q"].as_str().or(sug["q"].as_str()).unwrap_or(""), "sort": f["sort"].as_str().unwrap_or("new"),
                "media_kind": f["media_kind"].as_str().unwrap_or(""), "category_id": f["category_id"].clone(),
            }));
        });
    }
    let f2 = form.clone();
    on(&form, "submit", move |e| {
        if submitter_value(&e).as_deref() == Some("cancel") {
            return;
        }
        e.prevent_default();
        let f = f2.clone();
        let mut body = json!({ "name": fval(&f, "name"), "description": fval(&f, "description"), "is_public": fchecked(&f, "is_public"), "is_smart": fchecked(&f, "is_smart") });
        if fchecked(&f, "is_smart") {
            let cat = fval(&f, "category_id");
            body["filter_json"] = json!({ "q": fval(&f, "q"), "uploader": fval(&f, "uploader"), "media_kind": fval(&f, "media_kind"), "category_id": cat.parse::<i64>().ok(), "sort": Some(fval(&f, "sort")).filter(|x| !x.is_empty()).unwrap_or_else(|| "new".into()) });
        }
        spawn(async move {
            match post("/api/collections", body).await {
                Ok(d) => go(&format!("/collections/{}", id(&d["collection"], "id"))),
                Err(x) => {
                    if let Some(e) = qin(&f, ".err") {
                        text(&e, &x.msg);
                    }
                }
            }
        });
    });
}

fn collection() {
    let Some(cid) = q("[data-page=collection]").and_then(|p| data(&p, "id")) else { return };
    for b in qall("[data-uncollect]") {
        let (b2, cid) = (b.clone(), cid.clone());
        on(&b, "click", move |e| {
            e.prevent_default();
            let (b, cid) = (b2.clone(), cid.clone());
            guard(async move {
                let mid: i64 = data(&b, "uncollect").and_then(|v| v.parse().ok()).unwrap_or(0);
                post(&format!("/api/collections/{cid}/items"), json!({ "media_id": mid, "saved": false })).await?;
                if let Some(r) = b.closest(".removable").ok().flatten() {
                    r.remove();
                }
                Ok(())
            });
        });
    }
}
