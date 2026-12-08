//! Studio (/studio): filtering the content table, bulk actions, restore,
//! and the edit drawer (placement checked by `nyxframe_forms`, thumbnails,
//! edit history, delete).

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{Element, HtmlSelectElement};

struct S {
    by_id: Vec<Value>,
    dlg: Element,
    form: Element,
    editing: RefCell<Option<Value>>,
}

fn selected() -> Vec<i64> {
    qall("[data-select]:checked")
        .iter()
        .filter(|c| !c.closest(".tr").ok().flatten().is_some_and(|r| is_hidden(&r)))
        .filter_map(|c| data(c, "select").and_then(|v| v.parse().ok()))
        .collect()
}

fn sync_bar() {
    let n = selected().len();
    if let Some(bar) = q("#bulkbar") {
        set_hidden(&bar, n == 0);
    }
    if let Some(c) = q("#bulk-count") {
        text(&c, &format!("{n} selected"));
    }
}

async fn bulk_report(d: Value) {
    let bad = arr(&d["results"]).iter().filter(|r| !truthy(&r["ok"])).count();
    toast_kind(&if bad > 0 { format!("{bad} couldn't be changed.") } else { "Done.".into() }, if bad > 0 { "bad" } else { "good" });
    reload_after(600);
}

fn extra_selects(form: &Element) -> Vec<Element> {
    qall_in(form, "select[data-extra-cat]")
}

fn sel_name(e: &Element) -> String {
    let Some(sel) = e.dyn_ref::<HtmlSelectElement>() else { return String::new() };
    if sel.value().is_empty() {
        return String::new();
    }
    sel.options().get_with_index(sel.selected_index().max(0) as u32).and_then(|o| o.text_content()).unwrap_or_default()
}

fn check_edit_place(form: &Element) -> String {
    let mut names: Vec<String> = field(form, "category_id").map(|c| sel_name(&c)).into_iter().collect();
    names.extend(extra_selects(form).iter().map(sel_name));
    let msg = nyxframe_forms::placement_error(&names, &[]).unwrap_or_default();
    if let Some(bx) = q("#edit-place-err") {
        text(&bx, &msg);
        set_hidden(&bx, msg.is_empty());
    }
    msg
}

/// "2026-11-12 06:58:34" (UTC) -> "2026-11-12T00:58" (local, for datetime-local).
fn to_local(v: &str) -> String {
    if v.is_empty() {
        return String::new();
    }
    let t = v.replacen(' ', "T", 1);
    let zoned = t.get(19..).is_some_and(|tail| tail.contains(['z', 'Z', '+']));
    let d = js_sys::Date::new(&JsValue::from_str(&if zoned { t } else { format!("{t}Z") }));
    if !d.get_time().is_finite() {
        return String::new();
    }
    format!("{}-{:02}-{:02}T{:02}:{:02}", d.get_full_year(), d.get_month() + 1, d.get_date(), d.get_hours(), d.get_minutes())
}

fn tag_list(t: &Value) -> Vec<String> {
    match t {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => serde_json::from_str::<Vec<String>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn open_editor(st: &Rc<S>, m: Value) {
    let f = &st.form;
    let set = |k: &str, v: &str| {
        if let Some(e) = field(f, k) {
            set_value(&e, v);
        }
    };
    set("title", s(&m, "title"));
    set("description", s(&m, "description"));
    set("tags", &tag_list(&m["tags"]).join(", "));
    set("category_id", &if id(&m, "category_id") > 0 { id(&m, "category_id").to_string() } else { String::new() });
    let extra: Vec<i64> = arr(&m["extra_category_ids"]).iter().filter_map(|x| x.as_i64()).collect();
    for (i, sel) in extra_selects(f).iter().enumerate() {
        set_value(sel, &extra.get(i).map(|x| x.to_string()).unwrap_or_default());
    }
    check_edit_place(f);
    set("visibility", Some(s(&m, "visibility")).filter(|v| !v.is_empty()).unwrap_or("public"));
    set("publish_at", &to_local(s(&m, "publish_at")));
    set("source_url", s(&m, "source_url"));
    let tick = |k: &str, on_: bool| {
        if let Some(e) = field(f, k) {
            set_checked(&e, on_);
        }
    };
    tick("comments_enabled", m["comments_enabled"] != json!(false));
    tick("downloads_enabled", truthy(&m["downloads_enabled"]));
    tick("pinned", truthy(&m["pinned"]));
    tick("is_adult", truthy(&m["is_adult"]));
    // Premiere + chapters (watch features): asked for when the editor opens.
    tick("premiere", false);
    set("chapters", "");
    let video = s(&m, "media_kind") == "video";
    for e in qall_in(f, ".video-only") {
        set_hidden(&e, !video);
    }
    for e in qall_in(f, ".image-only") {
        set_hidden(&e, video);
    }
    if let Some(n) = q("#edit-replace-note") {
        let (w, h) = (m["image_width"].as_i64().unwrap_or(0), m["image_height"].as_i64().unwrap_or(0));
        text(&n, &if w > 0 && h > 0 { format!("Now {w}×{h}") } else { String::new() });
    }
    if video {
        let (mid, f2) = (id(&m, "id"), f.clone());
        spawn(async move {
            if let Ok(p) = crate::util::get(&format!("/api/media/{mid}/premiere")).await {
                if let Some(e) = field(&f2, "premiere") {
                    set_checked(&e, p["id"].as_i64().is_some());
                }
            }
            if let Ok(c) = crate::util::get(&format!("/api/media/{mid}/chapters")).await {
                if c["source"].as_str() == Some("edited") {
                    let lines: Vec<String> = c["chapters"].as_array().into_iter().flatten().map(|x| format!("{} {}", nyxframe_player::policy::format_time(x["start"].as_f64().unwrap_or(0.0)), x["title"].as_str().unwrap_or(""))).collect();
                    if let Some(e) = field(&f2, "chapters") {
                        set_value(&e, &lines.join("\n"));
                        let _ = e.set_attribute("data-was", &lines.join("\n"));
                    }
                }
            }
        });
    }
    if let Some(t) = q("#edit-thumb") {
        let _ = t.set_attribute("src", s(&m, "thumb_url"));
    }
    if let Some(e) = qin(f, ".err") {
        text(&e, "");
    }
    if let Some(h) = q("#edit-history") {
        h.set_inner_html(r#"<p class="dim">Loading…</p>"#);
    }
    if let Some(d) = qin(f, "details.history") {
        let _ = d.remove_attribute("open");
    }
    *st.editing.borrow_mut() = Some(m);
    dialog_open(&st.dlg);
}

pub fn start() {
    let b = boot();
    let (Some(filter), Some(status), Some(kind)) = (q("#studio-filter"), q("#studio-status"), q("#studio-kind")) else { return };
    let rows = qall(".tr[data-row]");
    let apply = {
        let (filter, status, kind, rows) = (filter.clone(), status.clone(), kind.clone(), rows.clone());
        Rc::new(move || {
            let qv = value(&filter).trim().to_lowercase();
            let (stv, kv) = (value(&status), value(&kind));
            for r in &rows {
                let hide = (!qv.is_empty() && !data(r, "text").unwrap_or_default().contains(&qv)) || (!stv.is_empty() && data(r, "vis").as_deref() != Some(stv.as_str())) || (!kv.is_empty() && data(r, "kind").as_deref() != Some(kv.as_str()));
                set_hidden(r, hide);
            }
        })
    };
    for el in [&filter, &status, &kind] {
        let a = apply.clone();
        on(el, "input", move |_| a());
        let a = apply.clone();
        on(el, "change", move |_| a());
    }
    on(&doc(), "change", |e| {
        if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| t.matches("[data-select]").unwrap_or(false)) {
            sync_bar();
        }
    });
    if let Some(all) = q("#select-all") {
        let (rows, a2) = (rows.clone(), all.clone());
        on(&all, "change", move |_| {
            let on_ = checked(&a2);
            for r in &rows {
                if !is_hidden(r) {
                    if let Some(c) = qin(r, "[data-select]") {
                        set_checked(&c, on_);
                    }
                }
            }
            sync_bar();
        });
    }
    if let Some(c) = q("#bulk-clear") {
        on(&c, "click", |_| {
            for c in qall("[data-select]") {
                set_checked(&c, false);
            }
            if let Some(a) = q("#select-all") {
                set_checked(&a, false);
            }
            sync_bar();
        });
    }
    if let Some(v) = q("#bulk-vis") {
        let v2 = v.clone();
        on(&v, "change", move |_| {
            let vis = value(&v2);
            if vis.is_empty() {
                return;
            }
            guard(async move {
                bulk_report(post("/api/media/bulk", json!({ "ids": selected(), "patch": { "visibility": vis } })).await?).await;
                Ok(())
            });
        });
    }
    if let Some(t) = q("#bulk-tag") {
        on(&t, "click", |_| {
            let Some(tag) = prompt("Tag to add to the selected posts:").filter(|t| !t.is_empty()) else { return };
            guard(async move {
                bulk_report(post("/api/media/bulk", json!({ "ids": selected(), "patch": { "add_tag": tag } })).await?).await;
                Ok(())
            });
        });
    }
    if let Some(d) = q("#bulk-delete") {
        on(&d, "click", |_| {
            let ids = selected();
            if !confirm(&format!("Delete {} posts? You can restore them later.", ids.len())) {
                return;
            }
            guard(async move {
                bulk_report(post("/api/media/bulk-delete", json!({ "ids": ids })).await?).await;
                Ok(())
            });
        });
    }
    if let Some(d) = q("#bulk-download") {
        on(&d, "click", |_| {
            guard(async {
                let init = web_sys::RequestInit::new();
                init.set_method("POST");
                init.set_credentials(web_sys::RequestCredentials::SameOrigin);
                let h = web_sys::Headers::new().map_err(|_| ApiErr::from("headers"))?;
                let _ = h.set("Content-Type", "application/json");
                init.set_headers(&h);
                init.set_body(&JsValue::from_str(&json!({ "media_ids": selected() }).to_string()));
                let r: web_sys::Response = wasm_bindgen_futures::JsFuture::from(win().fetch_with_str_and_init("/api/media/download-batch", &init)).await.map_err(|_| ApiErr::from("Download failed."))?.dyn_into().map_err(|_| ApiErr::from("Download failed."))?;
                if !r.ok() {
                    return Err("Download failed.".into());
                }
                let blob: web_sys::Blob = wasm_bindgen_futures::JsFuture::from(r.blob().map_err(|_| ApiErr::from("blob"))?).await.map_err(|_| ApiErr::from("blob"))?.dyn_into().map_err(|_| ApiErr::from("blob"))?;
                let url = web_sys::Url::create_object_url_with_blob(&blob).unwrap_or_default();
                let a = make("a", "");
                let _ = a.set_attribute("href", &url);
                let _ = a.set_attribute("download", "nyxframe-posts.zip");
                click(&a);
                after(10_000, move || {
                    let _ = web_sys::Url::revoke_object_url(&url);
                });
                Ok(())
            });
        });
    }
    for r in qall("[data-restore]") {
        let r2 = r.clone();
        on(&r, "click", move |_| {
            let id = data(&r2, "restore").unwrap_or_default();
            guard(async move {
                post(&format!("/api/media/{id}/restore"), json!({})).await?;
                toast_kind("Restored.", "good");
                reload_after(500);
                Ok(())
            });
        });
    }
    let (Some(dlg), Some(form)) = (q("#edit-dialog"), q("#edit-form")) else { return };
    // Extra-category selects get the main select's options once.
    if let Some(main) = field(&form, "category_id") {
        let opts: String = qall_in(&main, "option").iter().map(|o| format!(r#"<option value="{}">{}</option>"#, esc(&o.get_attribute("value").unwrap_or_default()), esc(&o.text_content().unwrap_or_default()))).collect();
        for sel in extra_selects(&form) {
            let _ = sel.insert_adjacent_html("beforeend", &opts);
        }
    }
    let st = Rc::new(S { by_id: arr(&b["media"]), dlg, form: form.clone(), editing: RefCell::new(None) });
    for e in qall("[data-edit]") {
        let (st2, e2) = (st.clone(), e.clone());
        on(&e, "click", move |_| {
            let want: i64 = data(&e2, "edit").and_then(|v| v.parse().ok()).unwrap_or(0);
            if let Some(m) = st2.by_id.iter().find(|m| id(m, "id") == want).cloned() {
                open_editor(&st2, m);
            }
        });
    }
    // "Edit" on a post page links to /studio?edit=<id>.
    if let Some(want) = query("edit").and_then(|v| v.parse::<i64>().ok()).filter(|v| *v > 0) {
        replace_url(&path());
        match st.by_id.iter().find(|m| id(m, "id") == want).cloned() {
            Some(m) => open_editor(&st, m),
            None => {
                let st2 = st.clone();
                spawn(async move {
                    match get(&format!("/api/media/{want}")).await {
                        Ok(d) => {
                            let mut x = if d["media"].is_object() { d["media"].clone() } else { d };
                            if x["pinned"].is_null() {
                                x["pinned"] = json!(!x["pinned_at"].is_null());
                            }
                            open_editor(&st2, x);
                        }
                        Err(_) => toast_kind("Couldn't open that post for editing.", "bad"),
                    }
                });
            }
        }
    }
    if let Some(det) = qin(&form, "details.history") {
        let (st2, d2) = (st.clone(), det.clone());
        on(&det, "toggle", move |_| {
            if !d2.has_attribute("open") {
                return;
            }
            let Some(m) = st2.editing.borrow().clone() else { return };
            guard(async move {
                let d = get(&format!("/api/media/{}/history", id(&m, "id"))).await?;
                let html: String = arr(&d["history"])
                    .iter()
                    .map(|h| {
                        let ch: Value = match &h["changes"] {
                            Value::String(t) => serde_json::from_str(t).unwrap_or_default(),
                            other => other.clone(),
                        };
                        let keys: Vec<String> = ch.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                        format!(
                            r#"<div class="li"><b>{}</b><span class="dim"> · {}</span><p class="dim">{}</p></div>"#,
                            esc(h["display_name"].as_str().filter(|x| !x.is_empty()).or(h["username"].as_str()).unwrap_or("Someone")),
                            ago(s(h, "created_at")),
                            esc(&if keys.is_empty() { "edited".into() } else { keys.join(", ") })
                        )
                    })
                    .collect();
                if let Some(bx) = q("#edit-history") {
                    bx.set_inner_html(if html.is_empty() { r#"<p class="dim">No edits yet.</p>"# } else { &html });
                }
                Ok(())
            });
        });
    }
    if let Some(tf) = q("#edit-thumb-file").and_then(|f| f.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        let (st2, tf2) = (st.clone(), tf.clone());
        on(&tf, "change", move |_| {
            let (Some(file), Some(m)) = (tf2.files().and_then(|l| l.get(0)), st2.editing.borrow().clone()) else { return };
            guard(async move {
                let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
                let _ = fd.append_with_blob("file", &file);
                let d = post_form(&format!("/api/media/{}/thumbnail", id(&m, "id")), fd).await?;
                if let (Some(t), Some(u)) = (q("#edit-thumb"), d["media"]["thumb_url"].as_str()) {
                    let _ = t.set_attribute("src", u);
                }
                toast_kind("Thumbnail updated.", "good");
                Ok(())
            });
        });
    }
    // Replace the picture itself (an upscaled copy): same post, new file.
    if let Some(rf) = q("#edit-replace-file").and_then(|f| f.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        let (st2, rf2) = (st.clone(), rf.clone());
        on(&rf, "change", move |_| {
            let (Some(file), Some(m)) = (rf2.files().and_then(|l| l.get(0)), st2.editing.borrow().clone()) else { return };
            let (st3, rf3) = (st2.clone(), rf2.clone());
            guard(async move {
                if let Some(n) = q("#edit-replace-note") {
                    text(&n, "Uploading…");
                }
                let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
                let _ = fd.append_with_blob_and_filename("file", &file, &file.name());
                let r = post_form(&format!("/api/media/{}/replace", id(&m, "id")), fd).await;
                rf3.set_value("");
                let d = match r {
                    Ok(d) => d,
                    Err(e) => {
                        if let Some(n) = q("#edit-replace-note") {
                            text(&n, "");
                        }
                        return Err(e);
                    }
                };
                let fresh = &d["media"];
                if let (Some(t), Some(u)) = (q("#edit-thumb"), fresh["thumb_url"].as_str()) {
                    let _ = t.set_attribute("src", u);
                }
                let (w, h) = (fresh["image_width"].as_i64().unwrap_or(0), fresh["image_height"].as_i64().unwrap_or(0));
                if let Some(n) = q("#edit-replace-note") {
                    text(&n, &if w > 0 && h > 0 { format!("Now {w}×{h}") } else { String::new() });
                }
                if let Some(cur) = st3.editing.borrow_mut().as_mut() {
                    for k in ["thumb_url", "preview_url", "file_url", "image_width", "image_height", "file_size"] {
                        if !fresh[k].is_null() {
                            cur[k] = fresh[k].clone();
                        }
                    }
                }
                toast_kind(&if w > 0 && h > 0 { format!("Image replaced ({w}×{h}).") } else { "Image replaced.".into() }, "good");
                Ok(())
            });
        });
    }
    if let Some(b) = q("#edit-thumb-source") {
        let (st2, b2) = (st.clone(), b.clone());
        on(&b, "click", move |_| {
            let Some(m) = st2.editing.borrow().clone() else { return };
            let url = fval(&st2.form, "source_url").trim().to_string();
            let b3 = b2.clone();
            guard(async move {
                if url.is_empty() {
                    return Err("Add a source link first.".into());
                }
                if url != s(&m, "source_url") {
                    return Err("Save the new source link first.".into());
                }
                set_disabled(&b3, true);
                let r = post(&format!("/api/media/{}/thumbnail/source", id(&m, "id")), json!({})).await;
                set_disabled(&b3, false);
                let d = r?;
                if let (Some(t), Some(u)) = (q("#edit-thumb"), d["media"]["thumb_url"].as_str()) {
                    let _ = t.set_attribute("src", u);
                }
                toast_kind("Thumbnail taken from the source link.", "good");
                Ok(())
            });
        });
    }
    if let Some(b) = q("#edit-delete") {
        let st2 = st.clone();
        on(&b, "click", move |_| {
            let Some(m) = st2.editing.borrow().clone() else { return };
            if !confirm("Delete this post? You can restore it later.") {
                return;
            }
            let dlg = st2.dlg.clone();
            guard(async move {
                delete(&format!("/api/media/{}", id(&m, "id"))).await?;
                dialog_close(&dlg);
                reload();
                Ok(())
            });
        });
    }
    let mut place_fields: Vec<Element> = field(&form, "category_id").into_iter().collect();
    place_fields.extend(extra_selects(&form));
    for el in place_fields {
        let f2 = form.clone();
        on(&el, "change", move |_| {
            check_edit_place(&f2);
        });
    }
    let st2 = st.clone();
    on(&form, "submit", move |e| {
        if submitter_value(&e).as_deref() == Some("cancel") {
            return;
        }
        e.prevent_default();
        let f = st2.form.clone();
        if !check_edit_place(&f).is_empty() {
            return;
        }
        let Some(m) = st2.editing.borrow().clone() else { return };
        let publish = fval(&f, "publish_at");
        let body = json!({
            "title": fval(&f, "title"), "description": fval(&f, "description"),
            "tags": fval(&f, "tags").split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect::<Vec<_>>(),
            "category_id": fval(&f, "category_id").parse::<i64>().ok(),
            "visibility": fval(&f, "visibility"),
            "source_url": Some(fval(&f, "source_url")).filter(|x| !x.is_empty()),
            "publish_at": if publish.is_empty() { None } else { Some(String::from(js_sys::Date::new(&JsValue::from_str(&publish)).to_iso_string())) },
            "comments_enabled": fchecked(&f, "comments_enabled"), "downloads_enabled": fchecked(&f, "downloads_enabled"),
            "pinned": fchecked(&f, "pinned"), "is_adult": fchecked(&f, "is_adult"),
            "extra_category_ids": extra_selects(&f).iter().filter_map(|s| value(s).parse::<i64>().ok()).collect::<Vec<_>>(),
        });
        let dlg = st2.dlg.clone();
        let premiere = fchecked(&f, "premiere");
        let at = (!publish.is_empty()).then(|| js_sys::Date::new(&JsValue::from_str(&publish)).get_time() / 1000.0);
        let chapters_text = field(&f, "chapters").map(|e| value(&e)).unwrap_or_default();
        let chapters_was = field(&f, "chapters").and_then(|e| e.get_attribute("data-was")).unwrap_or_default();
        spawn(async move {
            let mid = id(&m, "id");
            let saved = patch(&format!("/api/media/{mid}"), body).await;
            let saved = match saved {
                Ok(v) if s(&m, "media_kind") == "video" => {
                    let extra: Result<(), crate::util::ApiErr> = async {
                        match (premiere, at) {
                            (true, Some(at)) if at > js_sys::Date::now() / 1000.0 + 60.0 => {
                                crate::util::post(&format!("/api/media/{mid}/premiere"), json!({ "at": at })).await?;
                            }
                            // Already started: left as it is.
                            (true, Some(_)) => {}
                            (true, None) => return Err(crate::util::ApiErr { msg: "Pick a publish time for the premiere.".into(), status: 400, payload: Value::Null }),
                            _ => {
                                let _ = crate::util::post(&format!("/api/media/{mid}/premiere"), json!({ "off": true })).await;
                            }
                        }
                        if chapters_text.trim() != chapters_was.trim() {
                            let list: Vec<Value> = nyxframe_player::chapters::parse(&chapters_text).into_iter().map(|c| json!({ "start": c.start, "title": c.title })).collect();
                            crate::util::api("PUT", &format!("/api/media/{mid}/chapters"), crate::util::Body::Json(json!({ "chapters": list }))).await?;
                        }
                        Ok(())
                    }
                    .await;
                    extra.map(|_| v)
                }
                other => other,
            };
            match saved {
                Ok(_) => {
                    dialog_close(&dlg);
                    toast_kind("Saved.", "good");
                    reload_after(400);
                }
                Err(x) => {
                    if let Some(e) = qin(&f, ".err") {
                        text(&e, &x.msg);
                    }
                }
            }
        });
    });
}
