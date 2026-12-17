//! Upload (/upload). The rules (titles from file names, repeated
//! categories, the bulk queue) are `nyxframe_forms` — the same code the
//! server checks with; this moves values between the form and those calls,
//! makes thumbnails, and sends the files in parallel chunks with retries.

use crate::dom::*;
use crate::util::*;
use nyxframe_forms::{Batch, clean_text, placement_error, same_name, title_from_filename};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Blob, Element, File, HtmlInputElement, KeyboardEvent, XmlHttpRequest};

mod extras;

const TOGGLES: [&str; 7] = ["auto_ai", "is_adult", "comments_enabled", "downloads_enabled", "pinned", "check_site_duplicates", "keep_metadata"];
/// Per-file edits kept with its details: trim (seconds) and rotation.
const EDITS: [&str; 3] = ["trim_start", "trim_end", "rotate"];
const SLOT_LABELS: [(&str, &str); 3] = [("Series or group", "e.g. Final Fantasy"), ("Character or subject", "e.g. Cloud Strife"), ("Variant or context", "e.g. Advent Children")];
const ORD: [&str; 6] = ["Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh"];

struct Sending {
    xhrs: RefCell<Vec<XmlHttpRequest>>,
    cancelled: Cell<bool>,
}

pub(crate) struct U {
    pub(crate) form: Element,
    drop: Element,
    file_input: HtmlInputElement,
    err: Element,
    cats: Vec<Value>,
    maxc: usize,
    maxs: usize,
    chunk: f64,
    icon_up: String,
    files: RefCell<Vec<File>>,
    thumbs: RefCell<Vec<Option<Blob>>>,
    drafts: RefCell<Vec<Option<Value>>>,
    row_state: RefCell<Vec<String>>,
    uploaded: RefCell<Vec<Option<i64>>>,
    batch: RefCell<Option<Batch>>,
    sending: RefCell<Option<Rc<Sending>>>,
    tags: RefCell<Vec<String>>,
    extras: RefCell<Vec<String>>,
    preview_url: RefCell<Option<String>>,
    pick_for: RefCell<String>,
    pick_items: RefCell<Vec<Value>>,
    pick_timer: Cell<i32>,
}

fn is_video(f: &File) -> bool {
    let n = f.name().to_lowercase();
    f.type_().starts_with("video/") || [".mp4", ".mov", ".mkv", ".webm", ".m4v", ".avi"].iter().any(|e| n.ends_with(e))
}

fn cat_by_name<'a>(u: &'a U, name: &str) -> Option<&'a Value> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    u.cats.iter().find(|c| same_name(s(c, "name"), n))
}

fn subs_box() -> Option<Element> {
    q("#sub-slots")
}

fn extra_box() -> Option<Element> {
    q("#extra-cats")
}

fn slot_inputs() -> Vec<Element> {
    subs_box().map(|b| qall_in(&b, "input[data-slot]")).unwrap_or_default()
}

fn slot_values() -> Vec<String> {
    slot_inputs().iter().map(|i| value(i).trim().to_string()).collect()
}

fn cat_inputs(u: &U) -> Vec<Element> {
    let mut v: Vec<Element> = field(&u.form, "category").into_iter().collect();
    if let Some(b) = extra_box() {
        v.extend(qall_in(&b, "input[data-extra]"));
    }
    v
}

// ---- tags as chips --------------------------------------------------------------------------------
fn render_tags(u: &Rc<U>) {
    let (Some(bx), Some(entry)) = (q("#tag-input"), q("#tag-entry")) else { return };
    for c in qall_in(&bx, ".tchip") {
        c.remove();
    }
    let tags = u.tags.borrow().clone();
    for (i, t) in tags.iter().enumerate() {
        let c = make("span", "tchip");
        c.set_inner_html(&format!(r#"#{} <button type="button" aria-label="Remove">×</button>"#, esc(t)));
        if let Some(b) = qin(&c, "button") {
            let u2 = u.clone();
            on(&b, "click", move |_| {
                if i < u2.tags.borrow().len() {
                    u2.tags.borrow_mut().remove(i);
                }
                render_tags(&u2);
            });
        }
        let _ = bx.insert_before(&c, Some(&entry));
    }
    if let Some(f) = field(&u.form, "tags") {
        set_value(&f, &tags.join(", "));
    }
    if let Some(ct) = q("#clear-tags") {
        set_hidden(&ct, tags.is_empty());
    }
}

fn add_tags(u: &Rc<U>, list: impl IntoIterator<Item = String>) {
    {
        let mut tags = u.tags.borrow_mut();
        for raw in list {
            let t = raw.trim().trim_start_matches('#').to_string();
            if !t.is_empty() && !tags.iter().any(|x| x.to_lowercase() == t.to_lowercase()) && tags.len() < 30 {
                tags.push(t);
            }
        }
    }
    render_tags(u);
}

// ---- placement -------------------------------------------------------------------------------------
fn check_place(u: &U) -> String {
    let cs = cat_inputs(u);
    let subs = slot_inputs();
    let cat_vals: Vec<String> = cs.iter().map(value).collect();
    let sub_vals: Vec<String> = subs.iter().map(value).collect();
    if let Some(c) = q("#clear-place") {
        set_hidden(&c, !(cat_vals.iter().any(|v| !v.trim().is_empty()) || sub_vals.iter().any(|v| !v.trim().is_empty())));
    }
    let mut msg = placement_error(&cat_vals, &sub_vals).unwrap_or_default();
    if msg.is_empty() && cat_vals.first().is_some_and(|c| c.trim().is_empty()) && cat_vals.iter().skip(1).any(|v| !v.trim().is_empty()) {
        msg = "Pick the main category first.".into();
    }
    let rep = repeated(&cat_vals, &sub_vals);
    for (i, el) in cs.iter().enumerate() {
        class(el, "bad", rep.contains(&i));
    }
    for (i, el) in subs.iter().enumerate() {
        class(el, "bad", rep.contains(&(cs.len() + i)));
    }
    if let Some(bx) = q("#place-err") {
        text(&bx, &msg);
        set_hidden(&bx, msg.is_empty());
    }
    msg
}

fn render_slots(u: &Rc<U>, values: Option<Vec<String>>) {
    let mut vals = values.unwrap_or_else(slot_values);
    while vals.last().is_some_and(|v| v.is_empty()) {
        vals.pop();
    }
    let n = (vals.len() + 1).max(3).min(u.maxs);
    let names: Vec<String> = field(&u.form, "category").and_then(|c| cat_by_name(u, &value(&c)).cloned()).map(|c| arr(&c["subcategories"]).iter().map(|x| s(x, "name").to_string()).collect()).unwrap_or_default();
    let Some(bx) = subs_box() else { return };
    let mut html: String = (0..n)
        .map(|i| {
            let (label, ph) = SLOT_LABELS.get(i).map(|(l, p)| (l.to_string(), p.to_string())).unwrap_or_else(|| (format!("Subcategory {}", i + 1), String::new()));
            format!(r#"<div class="field"><label>{label}</label><input data-slot="{i}" data-suggest="sub-list" autocomplete="off" value="{}" placeholder="{ph}"></div>"#, esc(vals.get(i).map(String::as_str).unwrap_or("")))
        })
        .collect();
    html.push_str(&format!(r#"<datalist id="sub-list">{}</datalist>"#, names.iter().map(|n| format!(r#"<option value="{}">"#, esc(n))).collect::<String>()));
    bx.set_inner_html(&html);
    for inp in slot_inputs() {
        let me = inp.clone();
        crate::select::set_exclude(&inp, Rc::new(move || slot_inputs().iter().filter(|x| **x != me).map(|x| value(x).trim().to_string()).filter(|v| !v.is_empty()).collect()));
        let u2 = u.clone();
        on(&inp, "input", move |_| {
            check_place(&u2);
        });
        let u2 = u.clone();
        on(&inp, "change", move |_| {
            render_slots(&u2, None);
            check_place(&u2);
        });
    }
    check_place(u);
}

fn render_extras(u: &Rc<U>) {
    let Some(bx) = extra_box() else { return };
    let extras = u.extras.borrow().clone();
    bx.set_inner_html(
        &extras
            .iter()
            .enumerate()
            .map(|(i, v)| {
                format!(
                    r#"<div class="field extra-cat"><label>{} category</label><div class="with-x"><input data-extra="{i}" data-suggest="cat-list" autocomplete="off" value="{}" placeholder="Another category it fits"><button type="button" class="iconbtn sm" data-extra-x="{i}" aria-label="Remove this category">{}</button></div></div>"#,
                    ORD.get(i).copied().unwrap_or("Another"),
                    esc(v),
                    small_icon("x")
                )
            })
            .collect::<String>(),
    );
    for inp in qall_in(&bx, "input[data-extra]") {
        let (u2, me) = (u.clone(), inp.clone());
        crate::select::set_exclude(&inp, Rc::new(move || cat_inputs(&u2).iter().filter(|x| **x != me).map(|x| value(x).trim().to_string()).filter(|v| !v.is_empty()).collect()));
        let (u2, i2) = (u.clone(), inp.clone());
        on(&inp, "input", move |_| {
            if let Some(k) = data(&i2, "extra").and_then(|v| v.parse::<usize>().ok()) {
                if let Some(slot) = u2.extras.borrow_mut().get_mut(k) {
                    *slot = value(&i2);
                }
            }
            check_place(&u2);
        });
    }
    for b in qall_in(&bx, "[data-extra-x]") {
        let (u2, b2) = (u.clone(), b.clone());
        on(&b, "click", move |_| {
            if let Some(k) = data(&b2, "extra-x").and_then(|v| v.parse::<usize>().ok()) {
                if k < u2.extras.borrow().len() {
                    u2.extras.borrow_mut().remove(k);
                }
            }
            render_extras(&u2);
        });
    }
    if let Some(a) = q("#add-cat") {
        set_hidden(&a, extras.len() >= u.maxc - 1);
    }
    if let Some(h) = q("#extra-hint") {
        set_hidden(&h, extras.is_empty());
    }
    check_place(u);
}

fn set_placement(u: &Rc<U>, category: &str, extras: Vec<String>, subs: Vec<String>) {
    if let Some(c) = field(&u.form, "category") {
        set_value(&c, category);
    }
    *u.extras.borrow_mut() = extras.into_iter().take(u.maxc - 1).collect();
    render_extras(u);
    render_slots(u, Some(subs));
}

fn strings(v: &Value) -> Vec<String> {
    arr(v).iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()
}

// ---- one file's form ---------------------------------------------------------------------------------
fn snapshot(u: &U) -> Value {
    let f = &u.form;
    let mut d = json!({
        "title": fval(f, "title"), "description": fval(f, "description"), "source_url": fval(f, "source_url"),
        "tags": *u.tags.borrow(), "category": fval(f, "category"), "extras": *u.extras.borrow(), "subs": slot_values(),
        "visibility": fval(f, "visibility"), "publish_at": fval(f, "publish_at"), "expires_in_hours": fval(f, "expires_in_hours"),
    });
    for k in TOGGLES {
        d[k] = json!(fchecked(f, k));
    }
    for k in EDITS {
        d[k] = json!(fval(f, k));
    }
    d
}

fn restore(u: &Rc<U>, d: &Value) {
    let f = &u.form;
    let set = |k: &str, v: &str| {
        if let Some(e) = field(f, k) {
            set_value(&e, v);
        }
    };
    set("title", s(d, "title"));
    set("description", s(d, "description"));
    set("source_url", s(d, "source_url"));
    *u.tags.borrow_mut() = strings(&d["tags"]);
    render_tags(u);
    set("visibility", Some(s(d, "visibility")).filter(|v| !v.is_empty()).unwrap_or("public"));
    set("publish_at", s(d, "publish_at"));
    set("expires_in_hours", s(d, "expires_in_hours"));
    for k in TOGGLES {
        if let (Some(e), Some(v)) = (field(f, k), d.get(k)) {
            set_checked(&e, truthy(v));
        }
    }
    for k in EDITS {
        set(k, s(d, k));
    }
    set_placement(u, s(d, "category"), strings(&d["extras"]), strings(&d["subs"]));
}

fn fresh_for(u: &U, i: usize) -> Value {
    let title = u.files.borrow().get(i).map(|f| title_from_filename(&f.name())).unwrap_or_default();
    // From a chosen folder: the file's own folder becomes its first subcategory.
    let folder = u.files.borrow().get(i).map(relative_folder).unwrap_or_default();
    let subs: Vec<String> = if folder.is_empty() { Vec::new() } else { vec![folder] };
    json!({
        "keep_metadata": false, "trim_start": "", "trim_end": "", "rotate": "0",
        "visibility": "public", "publish_at": "", "expires_in_hours": "", "auto_ai": true, "is_adult": false, "comments_enabled": true,
        "downloads_enabled": true, "pinned": false, "check_site_duplicates": true,
        "title": title, "description": "", "source_url": "", "tags": [], "category": "", "extras": [], "subs": subs,
    })
}

/// The folder a file came from when a folder was chosen ("" otherwise).
fn relative_folder(f: &File) -> String {
    // From the folder picker (webkitRelativePath) or a dragged folder (nyxFolder).
    let rel = ["webkitRelativePath", "nyxFolder"].iter().filter_map(|k| js_sys::Reflect::get(f, &(*k).into()).ok().and_then(|v| v.as_string())).find(|r| !r.is_empty()).unwrap_or_default();
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() < 2 { String::new() } else { clean_text(parts[parts.len() - 2]) }
}

fn problem(d: &Value) -> Option<String> {
    let ai = truthy(&d["auto_ai"]);
    if !ai && clean_text(s(d, "title")).is_empty() {
        return Some("Add a title, or turn on AI metadata.".into());
    }
    if !ai && clean_text(s(d, "category")).is_empty() {
        return Some("Pick a category, or turn on AI metadata.".into());
    }
    let extras = strings(&d["extras"]);
    if clean_text(s(d, "category")).is_empty() && extras.iter().any(|x| !clean_text(x).is_empty()) {
        return Some("Pick the main category first.".into());
    }
    let mut cs = vec![s(d, "category").to_string()];
    cs.extend(extras);
    placement_error(&cs, &strings(&d["subs"]))
}

// ---- files on screen --------------------------------------------------------------------------------
fn show_thumb(u: &U, blob: Option<Blob>) {
    if let Some(b) = u.batch.borrow().as_ref() {
        if let Some(slot) = u.thumbs.borrow_mut().get_mut(b.current()) {
            *slot = blob.clone();
        }
    }
    if let Some(bx) = q("#thumb-box") {
        bx.set_inner_html(&match &blob {
            Some(b) => format!(r#"<img src="{}" alt="">"#, web_sys::Url::create_object_url_with_blob(b).unwrap_or_default()),
            None => r#"<span class="dim">Automatic</span>"#.into(),
        });
    }
    if let Some(c) = q("#thumb-clear") {
        set_hidden(&c, blob.is_none());
    }
}

fn show_media(u: &Rc<U>, f: &File) {
    if let Some(old) = u.preview_url.borrow_mut().take() {
        let _ = web_sys::Url::revoke_object_url(&old);
    }
    let url = web_sys::Url::create_object_url_with_blob(f).unwrap_or_default();
    *u.preview_url.borrow_mut() = Some(url.clone());
    let video = is_video(f);
    if let Some(e) = qin(&u.drop, ".drop-empty") {
        set_hidden(&e, true);
    }
    let Some(preview) = qin(&u.drop, ".drop-preview") else { return };
    set_hidden(&preview, false);
    preview.set_inner_html(&if video { format!(r#"<video src="{url}" controls muted playsinline preload="metadata"></video>"#) } else { format!(r#"<img src="{url}" alt="">"#) });
    if let Some(info) = q("#file-info") {
        set_hidden(&info, false);
        info.set_inner_html(&format!(
            r#"<b>{}</b><span class="dim"> · {}</span><span class="dim" id="dims"></span><button class="link" type="button" id="file-change">{}</button>"#,
            esc(&f.name()),
            human(f.size()),
            if u.files.borrow().len() > 1 { "Change files" } else { "Change" }
        ));
        if let Some(c) = q("#file-change") {
            let fi = u.file_input.clone();
            on(&c, "click", move |e| {
                e.prevent_default();
                fi.click();
            });
        }
    }
    if let Some(media) = qin(&preview, "video, img") {
        let m2 = media.clone();
        once(&media, if video { "loadedmetadata" } else { "load" }, move |_| {
            let dims = if let Some(v) = m2.dyn_ref::<web_sys::HtmlVideoElement>() {
                let d = v.duration();
                format!(" · {}×{} · {}:{:02}", v.video_width(), v.video_height(), (d / 60.0).floor() as i64, (d % 60.0).floor() as i64)
            } else if let Some(i) = m2.dyn_ref::<web_sys::HtmlImageElement>() {
                format!(" · {}×{}", i.natural_width(), i.natural_height())
            } else {
                String::new()
            };
            if let Some(d) = q("#dims") {
                text(&d, &dims);
            }
        });
    }
    if let Some(t) = q("#thumb-chooser") {
        set_hidden(&t, !video);
    }
    if let Some(a) = q("#ai-panel") {
        set_hidden(&a, false);
    }
    if let Some(r) = q("#ai-result") {
        r.set_inner_html("");
    }
}

fn update_buttons(u: &U) {
    let Some(btn) = q("#up-go") else { return };
    let n = u.files.borrow().len();
    let batch = u.batch.borrow();
    let Some(b) = batch.as_ref().filter(|_| n > 1) else {
        btn.set_inner_html(&format!("{} Upload", u.icon_up));
        if let Some(p) = q("#up-prev") {
            set_hidden(&p, true);
        }
        return;
    };
    let cur = b.current();
    let others_done = (0..n).all(|i| i == cur || b.is_filled(i));
    btn.set_inner_html(&if others_done { format!("{} Save and upload all {n}", u.icon_up) } else { "Save and go to the next file →".into() });
    if let Some(p) = q("#up-prev") {
        set_hidden(&p, cur == 0);
    }
}

fn render_queue(u: &Rc<U>) {
    let files = u.files.borrow().clone();
    let many = files.len() > 1;
    if let Some(qe) = q("#queue") {
        set_hidden(&qe, !many);
    }
    if let Some(st) = q("#up-steps") {
        set_hidden(&st, !many);
    }
    {
        let batch = u.batch.borrow();
        let Some(b) = batch.as_ref() else { return };
        let cur = b.current();
        if many {
            if let Some(c) = q("#queue-count") {
                text(&c, &format!("{} of {} ready", b.filled_count(), files.len()));
            }
            if let Some(st) = q("#up-steps") {
                st.set_inner_html(&format!(
                    "{}<b>File {} of {}</b>",
                    (0..files.len()).map(|i| format!(r#"<span class="{}"></span>"#, if i == cur { "on" } else if b.is_filled(i) { "done" } else { "" })).collect::<String>(),
                    cur + 1,
                    files.len()
                ));
            }
        }
        let rows = u.row_state.borrow();
        let sending = u.sending.borrow().is_some();
        if let Some(ql) = q("#queue-list") {
            ql.set_inner_html(
                &files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let st = rows.get(i).filter(|r| !r.is_empty()).cloned().unwrap_or_else(|| {
                            if b.is_filled(i) {
                                r#"<span class="ok">Ready</span>"#.into()
                            } else if i == cur {
                                "Filling in".into()
                            } else {
                                r#"<span class="dim">Needs details</span>"#.into()
                            }
                        });
                        format!(
                            r#"<li class="{}"><button type="button" class="q-pick" data-pick-file="{i}"><span class="n">{}</span><b>{}</b><span class="dim">{}</span><span class="grow"></span><span class="st">{st}</span></button>{}</li>"#,
                            if i == cur { "on" } else { "" },
                            i + 1,
                            esc(&f.name()),
                            human(f.size()),
                            if sending { String::new() } else { format!(r#"<button type="button" class="iconbtn sm" data-remove-file="{i}" aria-label="Remove {}">{}</button>"#, esc(&f.name()), small_icon("x")) }
                        )
                    })
                    .collect::<String>(),
            );
            for b in qall_in(&ql, "[data-pick-file]") {
                let (u2, b2) = (u.clone(), b.clone());
                on(&b, "click", move |_| {
                    if u2.sending.borrow().is_none() {
                        if let Some(i) = data(&b2, "pick-file").and_then(|v| v.parse().ok()) {
                            go_file(&u2, i);
                        }
                    }
                });
            }
            for b in qall_in(&ql, "[data-remove-file]") {
                let (u2, b2) = (u.clone(), b.clone());
                on(&b, "click", move |_| {
                    if let Some(i) = data(&b2, "remove-file").and_then(|v| v.parse().ok()) {
                        remove_file(&u2, i);
                    }
                });
            }
        }
    }
    update_buttons(u);
}

fn show(u: &Rc<U>, i: usize) {
    let saved = {
        let mut batch = u.batch.borrow_mut();
        let Some(b) = batch.as_mut() else { return };
        b.select(i);
        b.details(i).map(str::to_string)
    };
    let d = saved.and_then(|s| serde_json::from_str::<Value>(&s).ok()).or_else(|| u.drafts.borrow().get(i).cloned().flatten()).unwrap_or_else(|| fresh_for(u, i));
    restore(u, &d);
    if let Some(f) = u.files.borrow().get(i).cloned() {
        show_media(u, &f);
    }
    let thumb = u.thumbs.borrow().get(i).cloned().flatten();
    show_thumb(u, thumb);
    text(&u.err, "");
    render_queue(u);
}

/// Leaves the current file: keeps what's typed (as its details when
/// complete, else as a draft).
fn stash(u: &U) {
    let d = snapshot(u);
    let mut batch = u.batch.borrow_mut();
    let Some(b) = batch.as_mut() else { return };
    let i = b.current();
    if problem(&d).is_some() {
        b.clear(i);
        if let Some(slot) = u.drafts.borrow_mut().get_mut(i) {
            *slot = Some(d);
        }
    } else {
        b.save(i, d.to_string());
        if let Some(slot) = u.drafts.borrow_mut().get_mut(i) {
            *slot = None;
        }
    }
}

fn go_file(u: &Rc<U>, i: usize) {
    if u.batch.borrow().as_ref().is_some_and(|b| b.current() == i) {
        return;
    }
    stash(u);
    show(u, i);
    scroll_into_view_smooth(&u.form);
}

fn remove_file(u: &Rc<U>, i: usize) {
    if u.sending.borrow().is_some() || u.batch.borrow().is_none() {
        return;
    }
    let cur = u.batch.borrow().as_ref().map(|b| b.current()).unwrap_or(0);
    if i == cur {
        if let Some(b) = u.batch.borrow_mut().as_mut() {
            b.clear(i);
        }
    } else {
        stash(u);
    }
    if let Some(b) = u.batch.borrow_mut().as_mut() {
        b.remove(i);
    }
    u.files.borrow_mut().remove(i);
    u.thumbs.borrow_mut().remove(i);
    u.drafts.borrow_mut().remove(i);
    u.row_state.borrow_mut().remove(i);
    u.uploaded.borrow_mut().remove(i);
    if u.files.borrow().is_empty() {
        reload();
        return;
    }
    let cur = u.batch.borrow().as_ref().map(|b| b.current()).unwrap_or(0);
    show(u, cur);
}

fn set_files(u: &Rc<U>, list: Option<web_sys::FileList>) {
    let Some(list) = list else { return };
    set_file_vec(u, (0..list.length()).filter_map(|i| list.get(i)).collect());
}

pub(crate) fn set_file_vec(u: &Rc<U>, list: Vec<File>) {
    if u.sending.borrow().is_some() {
        return;
    }
    let exts = [".mp4", ".mov", ".mkv", ".webm", ".m4v", ".avi", ".jpg", ".jpeg", ".png", ".gif", ".webp", ".heic", ".avif"];
    let picked: Vec<File> = list
        .into_iter()
        .filter(|f| {
            let t = f.type_();
            let n = f.name().to_lowercase();
            t.starts_with("image/") || t.starts_with("video/") || exts.iter().any(|e| n.ends_with(e))
        })
        .collect();
    if picked.is_empty() {
        return;
    }
    if u.batch.borrow().as_ref().is_some_and(|b| b.filled_count() > 0) && !confirm("Replace the files you've already filled in?") {
        return;
    }
    let n = picked.len();
    *u.files.borrow_mut() = picked;
    *u.thumbs.borrow_mut() = vec![None; n];
    *u.drafts.borrow_mut() = vec![None; n];
    *u.row_state.borrow_mut() = vec![String::new(); n];
    *u.uploaded.borrow_mut() = vec![None; n];
    *u.batch.borrow_mut() = Some(Batch::new(n));
    show(u, 0);
}

// ---- thumbnails ------------------------------------------------------------------------------------
async fn canvas_jpeg(draw: impl FnOnce(&web_sys::CanvasRenderingContext2d, f64, f64), w: f64, h: f64) -> Result<Blob, ApiErr> {
    let scale = (1280.0 / w.max(h)).min(1.0);
    let c: web_sys::HtmlCanvasElement = make("canvas", "").dyn_into().map_err(|_| ApiErr::from("canvas"))?;
    let (cw, ch) = ((w * scale).round().max(1.0), (h * scale).round().max(1.0));
    c.set_width(cw as u32);
    c.set_height(ch as u32);
    let ctx: web_sys::CanvasRenderingContext2d = c.get_context("2d").ok().flatten().and_then(|x| x.dyn_into().ok()).ok_or_else(|| ApiErr::from("canvas"))?;
    draw(&ctx, cw, ch);
    let p = js_sys::Promise::new(&mut |res, rej| {
        let cb = Closure::once_into_js(move |b: JsValue| {
            if b.is_null() {
                let _ = rej.call1(&JsValue::NULL, &"Couldn't capture that frame.".into());
            } else {
                let _ = res.call1(&JsValue::NULL, &b);
            }
        });
        let _ = c.to_blob_with_type_and_encoder_options(cb.unchecked_ref(), "image/jpeg", &JsValue::from_f64(0.9));
    });
    JsFuture::from(p).await.map_err(|_| ApiErr::from("Couldn't capture that frame."))?.dyn_into::<Blob>().map_err(|_| ApiErr::from("blob"))
}

async fn source_thumb(u: Rc<U>, quiet: bool) -> Result<(), ApiErr> {
    let url = fval(&u.form, "source_url").trim().to_string();
    if url.is_empty() {
        return if quiet { Ok(()) } else { Err("Add a source link first.".into()) };
    }
    let Some(btn) = q("#thumb-source") else { return Ok(()) };
    set_disabled(&btn, true);
    class(&btn, "busy", true);
    let r: Result<(), ApiErr> = async {
        let init = web_sys::RequestInit::new();
        init.set_method("POST");
        init.set_credentials(web_sys::RequestCredentials::SameOrigin);
        let h = web_sys::Headers::new().map_err(|_| ApiErr::from("headers"))?;
        let _ = h.set("Content-Type", "application/json");
        init.set_headers(&h);
        init.set_body(&JsValue::from_str(&json!({ "url": url }).to_string()));
        let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init("/api/media/source-thumbnail", &init)).await.map_err(|_| ApiErr::from("The connection failed."))?.dyn_into().map_err(|_| ApiErr::from("response"))?;
        if !resp.ok() {
            let t = match resp.text() {
                Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()).unwrap_or_default(),
                Err(_) => String::new(),
            };
            let d: Value = serde_json::from_str(&t).unwrap_or_default();
            return Err(d["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("Couldn't get a thumbnail ({}).", resp.status())).into());
        }
        let blob: Blob = JsFuture::from(resp.blob().map_err(|_| ApiErr::from("blob"))?).await.map_err(|_| ApiErr::from("blob"))?.dyn_into().map_err(|_| ApiErr::from("blob"))?;
        if quiet && fval(&u.form, "source_url").trim() != url {
            return Ok(());
        }
        show_thumb(&u, Some(blob));
        toast_kind("Thumbnail taken from the source link.", "good");
        Ok(())
    }
    .await;
    set_disabled(&btn, false);
    class(&btn, "busy", false);
    if quiet { Ok(()) } else { r }
}

// ---- AI analyze -----------------------------------------------------------------------------------
async fn analyze(u: Rc<U>) -> Result<(), ApiErr> {
    let Some(i) = u.batch.borrow().as_ref().map(|b| b.current()) else { return Ok(()) };
    let Some(f) = u.files.borrow().get(i).cloned() else { return Ok(()) };
    let (Some(out), Some(btn)) = (q("#ai-result"), q("#analyze")) else { return Ok(()) };
    if f.size() > 90.0 * 1024.0 * 1024.0 {
        out.set_inner_html(r#"<p class="dim">Too large to analyze here. AI metadata still runs after upload.</p>"#);
        return Ok(());
    }
    set_disabled(&btn, true);
    out.set_inner_html(r#"<p class="dim">Looking at it…</p>"#);
    let form = &u.form;
    let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
    let _ = fd.append_with_blob("file", &f);
    let _ = fd.append_with_str("title", &fval(form, "title"));
    let _ = fd.append_with_str("description", &fval(form, "description"));
    let _ = fd.append_with_str("tags", &u.tags.borrow().join(", "));
    if !fval(form, "source_url").is_empty() {
        let _ = fd.append_with_str("source_url", &fval(form, "source_url"));
    }
    match post_form("/api/media/analyze", fd).await {
        Ok(d) => {
            let a = &d["analysis"];
            if let Some(t) = field(form, "title") {
                let cur = value(&t);
                if (cur.trim().is_empty() || cur == title_from_filename(&f.name())) && !s(a, "title").is_empty() {
                    set_value(&t, &clean_text(s(a, "title")));
                }
            }
            if let Some(c) = field(form, "category") {
                if value(&c).is_empty() && !s(a, "category_name").is_empty() {
                    set_value(&c, s(a, "category_name"));
                }
            }
            let cur = slot_values();
            let mut fresh: std::collections::VecDeque<String> = strings(&a["subcategory_names"]).into_iter().filter(|n| !cur.iter().any(|v| same_name(v, n))).collect();
            let mut vals: Vec<String> = cur.iter().map(|v| if v.is_empty() { fresh.pop_front().unwrap_or_default() } else { v.clone() }).collect();
            vals.extend(fresh);
            render_slots(&u, Some(vals));
            if u.tags.borrow().is_empty() {
                add_tags(&u, strings(&a["tags"]));
            }
            if truthy(&a["is_adult"]) {
                if let Some(e) = field(form, "is_adult") {
                    set_checked(&e, true);
                }
            }
            let row = |list: &[Value]| format!(r#"<div class="dup-row">{}</div>"#, list.iter().take(6).map(|m| format!(r#"<a href="/media/{}" target="_blank"><img src="{}" alt=""></a>"#, id(m, "id"), esc(s(m, "thumb_url")))).collect::<String>());
            let dups = arr(&d["possible_duplicates"]);
            let site = arr(&d["possible_site_duplicates"]);
            let mut what: Vec<String> = Vec::new();
            if !s(a, "title").is_empty() {
                what.push("title".into());
            }
            if !s(a, "category_name").is_empty() {
                what.push("category".into());
            }
            if !arr(&a["subcategory_names"]).is_empty() {
                what.push("subcategories".into());
            }
            if !arr(&a["tags"]).is_empty() {
                what.push(format!("{} tags", arr(&a["tags"]).len()));
            }
            let mut html = format!(r#"<p class="ok">{} Filled in {}.</p>"#, small_icon("check"), if what.is_empty() { "nothing new".into() } else { what.join(", ") });
            if !dups.is_empty() {
                html.push_str(&format!(r#"<div class="dup-warn"><b>Looks like {} post{} you already have:</b>{}</div>"#, dups.len(), if dups.len() == 1 { "" } else { "s" }, row(&dups)));
            }
            if !site.is_empty() {
                html.push_str(&format!(r#"<div class="dup-warn"><b>Already on Nyxframe ({} similar post{}):</b>{}</div>"#, site.len(), if site.len() == 1 { "" } else { "s" }, row(&site)));
            }
            out.set_inner_html(&html);
        }
        Err(x) => out.set_inner_html(&format!(r#"<p class="bad">{}</p>"#, esc(&x.msg))),
    }
    set_disabled(&btn, false);
    Ok(())
}

// ---- reuse tags / placement from one of my posts ---------------------------------------------------------
fn place_line(m: &Value) -> String {
    let mut cats: Vec<String> = vec![s(m, "category_name").to_string()];
    cats.extend(strings(&m["extra_category_names"]));
    let cats: Vec<String> = cats.into_iter().filter(|c| !c.is_empty()).map(|c| esc(&c)).collect();
    let subs = strings(&m["subcategory_names"]);
    format!("{}{}", cats.join(", "), if subs.is_empty() { String::new() } else { format!(" › {}", subs.iter().map(|x| esc(x)).collect::<Vec<_>>().join(" › ")) })
}

async fn load_picker(u: Rc<U>) -> Result<(), ApiErr> {
    let (Some(grid), Some(dlg)) = (q("#picker-grid"), q("#picker-dialog")) else { return Ok(()) };
    let qv = q("#picker-q").map(|e| value(&e)).unwrap_or_default();
    let place = *u.pick_for.borrow() == "place";
    let d = get(&format!("/api/me/media/picker?q={}&limit=36{}", enc(qv.trim()), if place { "&for=placement" } else { "" })).await?;
    let items: Vec<Value> = arr(&d["items"]).into_iter().filter(|m| if place { !s(m, "category_name").is_empty() } else { !arr(&m["tags"]).is_empty() }).collect();
    let html: String = items
        .iter()
        .map(|m| {
            let tags = strings(&m["tags"]);
            format!(
                r#"<button type="button" class="pick" data-pick="{}">{}<b>{}</b><span class="dim">{}</span></button>"#,
                id(m, "id"),
                if s(m, "thumb_url").is_empty() { r#"<span class="ph"></span>"#.to_string() } else { format!(r#"<img src="{}" alt="">"#, esc(s(m, "thumb_url"))) },
                esc(m["title"].as_str().filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| format!("Post #{}", id(m, "id"))).as_str()),
                if place { place_line(m) } else { format!("{}{}", tags.iter().take(6).map(|t| format!("#{}", esc(t))).collect::<Vec<_>>().join(" "), if tags.len() > 6 { " …" } else { "" }) }
            )
        })
        .collect();
    grid.set_inner_html(if html.is_empty() { if place { r#"<p class="dim">No posts found.</p>"# } else { r#"<p class="dim">No posts with tags found.</p>"# } } else { &html });
    *u.pick_items.borrow_mut() = items;
    for b in qall_in(&grid, "[data-pick]") {
        let (u2, b2, dlg2) = (u.clone(), b.clone(), dlg.clone());
        on(&b, "click", move |_| {
            let pid: i64 = data(&b2, "pick").and_then(|v| v.parse().ok()).unwrap_or(0);
            let Some(m) = u2.pick_items.borrow().iter().find(|x| id(x, "id") == pid).cloned() else { return };
            let title = m["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("that post").to_string();
            if *u2.pick_for.borrow() == "place" {
                set_placement(&u2, s(&m, "category_name"), strings(&m["extra_category_names"]), strings(&m["subcategory_names"]));
                toast_kind(&format!("Categories and subcategories copied from “{title}”."), "good");
            } else {
                let mode = q("input[name=picker-mode]:checked").map(|e| value(&e)).unwrap_or_else(|| "add".into());
                let before = u2.tags.borrow().len();
                if mode == "replace" {
                    u2.tags.borrow_mut().clear();
                }
                add_tags(&u2, strings(&m["tags"]));
                let after_n = u2.tags.borrow().len();
                toast_kind(
                    &if mode == "replace" {
                        format!("Tags replaced with {after_n} from “{title}”.")
                    } else {
                        let added = after_n.saturating_sub(before);
                        format!("Added {added} tag{}.", if added == 1 { "" } else { "s" })
                    },
                    "good",
                );
            }
            dialog_close(&dlg2);
        });
    }
    Ok(())
}

fn open_picker(u: &Rc<U>, kind: &str) {
    *u.pick_for.borrow_mut() = kind.to_string();
    if let Some(t) = q("#picker-title") {
        text(&t, if kind == "place" { "Reuse categories & subcategories" } else { "Reuse tags from a post" });
    }
    if let Some(m) = q("#picker-modes") {
        set_hidden(&m, kind == "place");
    }
    if let Some(i) = q("#picker-q") {
        set_value(&i, "");
    }
    if let Some(g) = q("#picker-grid") {
        g.set_inner_html(r#"<p class="dim">Loading…</p>"#);
    }
    if let Some(d) = q("#picker-dialog") {
        dialog_open(&d);
    }
    guard(load_picker(u.clone()));
}

// ---- sending ------------------------------------------------------------------------------------
/// One POST with upload progress; the error carries the status and reply.
async fn xhr(u: &U, url: &str, body: &[u8], headers: &[(&str, String)], on_progress: Rc<dyn Fn(f64)>) -> Result<Value, ApiErr> {
    let x = XmlHttpRequest::new().map_err(|_| ApiErr::from("xhr"))?;
    x.open_with_async("POST", url, true).map_err(|_| ApiErr::from("xhr"))?;
    x.set_with_credentials(true);
    for (k, v) in headers {
        let _ = x.set_request_header(k, v);
    }
    if let Ok(up) = x.upload() {
        let cb = Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(move |e: web_sys::ProgressEvent| on_progress(e.loaded()));
        up.set_onprogress(Some(cb.as_ref().unchecked_ref()));
        cb.forget();
    }
    let x2 = x.clone();
    let p = js_sys::Promise::new(&mut |res, rej| {
        let (r1, x3) = (res.clone(), x2.clone());
        let load = Closure::once_into_js(move || {
            let _ = r1.call1(&JsValue::NULL, &JsValue::from_f64(x3.status().unwrap_or(0) as f64));
        });
        x2.set_onload(Some(load.unchecked_ref()));
        let r2 = rej.clone();
        let err = Closure::once_into_js(move || {
            let _ = r2.call1(&JsValue::NULL, &"network".into());
        });
        x2.set_onerror(Some(err.unchecked_ref()));
        let r3 = rej.clone();
        let abort = Closure::once_into_js(move || {
            let _ = r3.call1(&JsValue::NULL, &"cancelled".into());
        });
        x2.set_onabort(Some(abort.unchecked_ref()));
    });
    x.send_with_opt_u8_array(Some(body)).map_err(|_| ApiErr::from("Network error"))?;
    if let Some(s) = u.sending.borrow().as_ref() {
        s.xhrs.borrow_mut().push(x.clone());
    }
    match JsFuture::from(p).await {
        Ok(st) => {
            let status = st.as_f64().unwrap_or(0.0) as u16;
            let d: Value = x.response_text().ok().flatten().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            if (200..300).contains(&status) {
                Ok(d)
            } else {
                Err(ApiErr { msg: d["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("Upload failed ({status})")), status, payload: d })
            }
        }
        Err(e) if e.as_string().as_deref() == Some("cancelled") => Err(ApiErr { msg: "Cancelled".into(), status: 0, payload: json!({ "cancelled": true }) }),
        Err(_) => Err("Network error".into()),
    }
}

fn is_cancel(e: &ApiErr) -> bool {
    e.payload["cancelled"] == json!(true)
}

/// Retries network failures, 5xx, 408 and 429 (up to 4 more times).
async fn retry<T, F, Fut>(mut f: F) -> Result<T, ApiErr>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T, ApiErr>>,
{
    let mut i = 0;
    loop {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                if is_cancel(&e) || i >= 4 || (e.status > 0 && e.status < 500 && e.status != 429 && e.status != 408) {
                    return Err(e);
                }
                sleep(800 * (i + 1)).await;
                i += 1;
            }
        }
    }
}

/// One file's saved details as the upload fields.
fn fields_of(u: &U, d: &Value) -> Value {
    let cat = cat_by_name(u, s(d, "category"));
    let clean_list = |k: &str| -> Vec<String> { strings(&d[k]).iter().map(|x| clean_text(x)).filter(|x| !x.is_empty()).collect() };
    let mut out = json!({
        "title": clean_text(s(d, "title")), "description": s(d, "description").trim(),
        "category_id": cat.map(|c| id(c, "id").to_string()).unwrap_or_default(),
        "category_name": if cat.is_some() { String::new() } else { clean_text(s(d, "category")) },
        "subcategory_names_json": serde_json::to_string(&clean_list("subs")).unwrap_or_default(),
        "extra_category_names_json": serde_json::to_string(&clean_list("extras")).unwrap_or_default(),
        "tags": strings(&d["tags"]).join(", "), "visibility": s(d, "visibility"),
    });
    for k in TOGGLES {
        out[k] = json!(if truthy(&d[k]) { "true" } else { "false" });
    }
    if !s(d, "source_url").trim().is_empty() {
        out["source_url"] = json!(s(d, "source_url").trim());
    }
    if !s(d, "publish_at").is_empty() {
        let iso: String = js_sys::Date::new(&JsValue::from_str(s(d, "publish_at"))).to_iso_string().into();
        out["publish_at"] = json!(iso);
    }
    if !s(d, "expires_in_hours").is_empty() {
        out["expires_in_hours"] = json!(s(d, "expires_in_hours"));
    }
    for k in ["trim_start", "trim_end"] {
        if let Some(sec) = parse_time(s(d, k)) {
            out[k] = json!(sec.to_string());
        }
    }
    if !matches!(s(d, "rotate"), "" | "0") {
        out["rotate"] = json!(s(d, "rotate"));
    }
    out
}

/// "75", "1:15" or "0:01:15.5" as seconds.
pub(crate) fn parse_time(t: &str) -> Option<f64> {
    nyxframe_forms::parse_clock(t)
}

fn clock(sec: f64) -> String {
    let s = sec.max(0.0);
    format!("{}:{:04.1}", (s / 60.0).floor() as i64, s % 60.0)
}

/// The bytes of part of a blob.
pub(crate) async fn read_bytes(b: &Blob, start: f64, end: f64) -> Result<Vec<u8>, ApiErr> {
    let piece = b.slice_with_f64_and_f64(start, end).map_err(|_| ApiErr::from("Couldn't read the file."))?;
    let buf = JsFuture::from(piece.array_buffer()).await.map_err(|_| ApiErr::from("Couldn't read the file."))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}

pub(crate) fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// SHA-256 of a whole blob, read 8 MB at a time.
async fn sha256_blob(b: &Blob) -> Result<String, ApiErr> {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let (size, step) = (b.size(), 8.0 * 1024.0 * 1024.0);
    let mut at = 0.0;
    while at < size {
        let end = (at + step).min(size);
        h.update(read_bytes(b, at, end).await?);
        at = end;
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Network speed hint (Mbit/s) from the browser, when it gives one.
fn downlink() -> Option<f64> {
    let c = js_sys::Reflect::get(&win().navigator(), &"connection".into()).ok().filter(|c| !c.is_undefined())?;
    js_sys::Reflect::get(&c, &"downlink".into()).ok()?.as_f64().filter(|d| *d > 0.0)
}

/// Chunk size and how many go at once, from the connection: big pieces
/// and more of them on fast links, small ones on slow or phone links.
fn pace(max_chunk: f64) -> (f64, usize) {
    const MB: f64 = 1024.0 * 1024.0;
    let (size, workers) = match downlink() {
        Some(d) if d >= 50.0 => (16.0 * MB, 6),
        Some(d) if d >= 10.0 => (8.0 * MB, 4),
        Some(d) if d < 2.0 => (2.0 * MB, 2),
        _ => (4.0 * MB, 3),
    };
    (size.min(max_chunk.max(MB)), workers)
}

const RESUME_KEY: &str = "nyx-upload-sessions";

fn file_key(f: &File) -> String {
    format!("{}|{}|{}", f.name(), f.size(), f.last_modified())
}

fn resume_map() -> serde_json::Map<String, Value> {
    store_get(RESUME_KEY).and_then(|t| serde_json::from_str::<Value>(&t).ok()).and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

fn resume_save(key: &str, v: Option<Value>) {
    let mut m = resume_map();
    let now = js_sys::Date::now();
    // Sessions last 12 hours on the server.
    m.retain(|_, x| now - x["at"].as_f64().unwrap_or(0.0) < 12.0 * 3600.0 * 1000.0);
    // Never more than 50 remembered sessions (oldest go first).
    while m.len() >= 50 {
        let Some(oldest) = m.iter().min_by(|a, b| a.1["at"].as_f64().unwrap_or(0.0).total_cmp(&b.1["at"].as_f64().unwrap_or(0.0))).map(|(k, _)| k.clone()) else { break };
        m.remove(&oldest);
    }
    match v {
        Some(v) => {
            m.insert(key.to_string(), v);
        }
        None => {
            m.remove(key);
        }
    }
    store_set(RESUME_KEY, &Value::Object(m).to_string());
}

/// A session this browser started for the same file (before a reload or a
/// lost connection): its id, chunk size, and the chunks already there.
async fn resumable(key: &str, size_total: f64) -> Option<(String, f64, std::collections::HashSet<usize>)> {
    let saved = resume_map().get(key).cloned()?;
    let (sid, size) = (s(&saved, "sid").to_string(), saved["chunk"].as_f64().filter(|c| *c > 0.0)?);
    let st = get(&format!("/api/media/upload/session/{}", enc(&sid))).await.ok()?;
    if st["total_size"].as_f64() != Some(size_total) {
        return None;
    }
    let ranges: Vec<(f64, f64)> = arr(&st["ranges"]).iter().filter_map(|r| Some((r[0].as_f64()?, r[1].as_f64()?))).collect();
    let total = ((size_total / size).ceil() as usize).max(1);
    let have = (0..total)
        .filter(|i| {
            let (a, b) = (*i as f64 * size, ((*i + 1) as f64 * size).min(size_total));
            ranges.iter().any(|(o, l)| *o <= a && o + l >= b)
        })
        .collect();
    Some((sid, size, have))
}

/// Before sending a byte: is this exact file already posted? Your own copy
/// asks first; one by someone else is just mentioned.
async fn precheck(body: &Blob, name: &str) -> Result<(), ApiErr> {
    if body.size() > 256.0 * 1024.0 * 1024.0 {
        return Ok(());
    }
    if let Some(t) = q("#up-status") {
        text(&t, &format!("Checking {name}…"));
    }
    let sha = sha256_blob(body).await?;
    let Ok(r) = post("/api/media/upload/precheck", json!({ "sha256": sha })).await else { return Ok(()) };
    if let Some(m) = arr(&r["own"]).first() {
        let t = m["title"].as_str().unwrap_or("one of your posts");
        if !confirm(&format!("You already posted this exact file (\u{201c}{t}\u{201d}). Upload it again anyway?")) {
            return Err(ApiErr { msg: format!("Skipped: already posted as \u{201c}{t}\u{201d}."), status: 409, payload: json!({ "skipped": true, "media_id": m["id"] }) });
        }
    } else if !arr(&r["site"]).is_empty() {
        toast_kind(&format!("{name}: the same file is already on Nyxframe."), "");
    }
    Ok(())
}

async fn send_file(u: Rc<U>, file: File, extra: Value, on_bytes: Rc<dyn Fn(f64)>) -> Result<Value, ApiErr> {
    // Pictures leave the device without their GPS position / camera
    // details (unless "Keep camera info" is on): the same stripping the
    // server does, done here so they never travel.
    let mut body: Blob = file.clone().into();
    let mime = file.type_();
    if mime.starts_with("image/") && extra["keep_metadata"].as_str() != Some("true") && file.size() <= 64.0 * 1024.0 * 1024.0 {
        let raw = read_bytes(&body, 0.0, file.size()).await?;
        if let Some(clean) = nyxframe_forms::metastrip::strip(&raw, &mime) {
            let parts = js_sys::Array::of1(&js_sys::Uint8Array::from(clean.as_slice()));
            let bag = web_sys::BlobPropertyBag::new();
            bag.set_type(&mime);
            if let Ok(b) = Blob::new_with_u8_array_sequence_and_options(&parts, &bag) {
                body = b;
            }
        }
    }
    precheck(&body, &file.name()).await?;
    let size_total = body.size();
    let key = file_key(&file);
    let resumed = resumable(&key, size_total).await;
    let (session, size, have) = match resumed {
        Some((sid, size, have)) => {
            if !have.is_empty() {
                toast_kind(&format!("Picking {} up where it left off.", file.name()), "good");
            }
            (sid, size, have)
        }
        None => {
            let init = retry(|| post("/api/media/upload/init", json!({ "total_size": size_total, "filename": file.name() }))).await?;
            let (size, _) = pace(init["max_chunk_size"].as_f64().unwrap_or(u.chunk));
            let sid = s(&init, "session_id").to_string();
            resume_save(&key, Some(json!({ "sid": sid, "chunk": size, "at": js_sys::Date::now() })));
            (sid, size, Default::default())
        }
    };
    let workers_max = pace(size).1;
    let total = ((size_total / size).ceil() as usize).max(1);
    let have = Rc::new(have);
    let done = Rc::new(Cell::new(have.iter().map(|i| ((*i + 1) as f64 * size).min(size_total) - *i as f64 * size).sum::<f64>()));
    let in_flight: Rc<RefCell<Vec<(usize, f64)>>> = Rc::new(RefCell::new(Vec::new()));
    let report = {
        let (done, in_flight, on_bytes) = (done.clone(), in_flight.clone(), on_bytes.clone());
        Rc::new(move || on_bytes(done.get() + in_flight.borrow().iter().map(|(_, b)| b).sum::<f64>()))
    };
    report();
    let send_from = |from: usize| {
        let next = Rc::new(Cell::new(from));
        let fail: Rc<RefCell<Option<ApiErr>>> = Rc::new(RefCell::new(None));
        let workers = workers_max.min(total.saturating_sub(from)).max(1);
        let futs: Vec<Pin<Box<dyn Future<Output = ()>>>> = (0..workers)
            .map(|_| {
                let (u, body, session, next, fail, done, in_flight, report, have) = (u.clone(), body.clone(), session.clone(), next.clone(), fail.clone(), done.clone(), in_flight.clone(), report.clone(), have.clone());
                Box::pin(async move {
                    while fail.borrow().is_none() && next.get() < total {
                        let i = next.get();
                        next.set(i + 1);
                        if have.contains(&i) && from == 0 {
                            continue;
                        }
                        let start = i as f64 * size;
                        let end = ((i + 1) as f64 * size).min(size_total);
                        let piece = match read_bytes(&body, start, end).await {
                            Ok(p) => p,
                            Err(e) => {
                                *fail.borrow_mut() = Some(e);
                                break;
                            }
                        };
                        // Its checksum: a piece damaged on the way is refused and sent again.
                        let headers = [("X-Chunk-Sha256", sha256_hex(&piece))];
                        let url = format!("/api/media/upload/chunk?session_id={}&index={i}&offset={}", enc(&session), start as i64);
                        let piece = Rc::new(piece);
                        let r = retry(|| {
                            in_flight.borrow_mut().retain(|(k, _)| *k != i);
                            in_flight.borrow_mut().push((i, 0.0));
                            let (inf, rep) = (in_flight.clone(), report.clone());
                            let progress: Rc<dyn Fn(f64)> = Rc::new(move |n| {
                                if let Some(slot) = inf.borrow_mut().iter_mut().find(|(k, _)| *k == i) {
                                    slot.1 = n;
                                }
                                rep();
                            });
                            let (u, url, piece, headers) = (u.clone(), url.clone(), piece.clone(), headers.clone());
                            async move {
                                match xhr(&u, &url, &piece, &headers, progress).await {
                                    // A damaged piece: send it again (as a retryable error).
                                    Err(e) if e.payload["checksum"] == json!(false) => Err(ApiErr { status: 503, ..e }),
                                    r => r,
                                }
                            }
                        })
                        .await;                        in_flight.borrow_mut().retain(|(k, _)| *k != i);
                        match r {
                            Ok(_) => {
                                done.set(done.get() + (end - start));
                                report();
                            }
                            Err(e) => {
                                if fail.borrow().is_none() {
                                    *fail.borrow_mut() = Some(e);
                                }
                            }
                        }
                    }
                }) as Pin<Box<dyn Future<Output = ()>>>
            })
            .collect();
        async move {
            join_all(futs).await;
            match fail.borrow_mut().take() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
    };
    send_from(0).await?;
    let mut payload = extra.clone();
    payload["session_id"] = json!(session);
    payload["total_size"] = json!(size_total);
    let job = match post("/api/media/upload/finish", payload.clone()).await {
        Ok(j) => j,
        Err(e) => {
            let Some(missing) = e.payload["missing_from"].as_f64() else { return Err(e) };
            done.set(missing);
            send_from((missing / size).floor() as usize).await?;
            post("/api/media/upload/finish", payload).await?
        }
    };
    resume_save(&key, None);
    if job.get("media").is_some_and(|m| !m.is_null()) {
        return Ok(job);
    }
    let job_id = s(&job, "job_id").to_string();
    loop {
        sleep(1200).await;
        if u.sending.borrow().as_ref().is_some_and(|s| s.cancelled.get()) {
            return Err(ApiErr { msg: "Cancelled".into(), status: 0, payload: json!({ "cancelled": true }) });
        }
        let st = get(&format!("/api/media/upload/job/{}", enc(&job_id))).await?;
        if s(&st, "status") == "done" {
            return Ok(st);
        }
        if s(&st, "status") == "error" && !truthy(&st["retrying"]) {
            return Err(st["detail"].as_str().unwrap_or("Processing failed.").to_string().into());
        }
        if let Some(t) = q("#up-status") {
            text(&t, &format!("Processing… {}", s(&st, "stage")));
        }
    }
}

async fn upload_all(u: Rc<U>) {
    *u.sending.borrow_mut() = Some(Rc::new(Sending { xhrs: RefCell::new(Vec::new()), cancelled: Cell::new(false) }));
    class(&u.form, "sending", true);
    for (sel, hidden) in [("#up-prev", true), ("#up-cancel", false), ("#up-progress", false)] {
        if let Some(e) = q(sel) {
            set_hidden(&e, hidden);
        }
    }
    if let Some(g) = q("#up-go") {
        set_disabled(&g, true);
    }
    let order: Vec<usize> = u.batch.borrow().as_ref().map(|b| b.order()).unwrap_or_default().into_iter().filter(|i| u.uploaded.borrow().get(*i).is_some_and(|x| x.is_none())).collect();
    let files = u.files.borrow().clone();
    let total_bytes: f64 = order.iter().map(|i| files[*i].size()).sum();
    let finished = Rc::new(Cell::new(0.0));
    let t0 = now_ms();
    let progress: Rc<dyn Fn(f64)> = {
        let finished = finished.clone();
        Rc::new(move |sent: f64| {
            let all = finished.get() + sent;
            let secs = (now_ms() - t0) / 1000.0;
            let bps = all / secs.max(0.1);
            if let Some(bar) = q("#up-progress div") {
                style(&bar, "width", &format!("{}%", (all / total_bytes.max(1.0) * 100.0).min(99.0)));
            }
            if let Some(st) = q("#up-status") {
                text(&st, &format!("Uploading {} of {} · {}/s · {}s left", human(all), human(total_bytes), human(bps), ((total_bytes - all) / bps.max(1.0)).ceil().max(0.0)));
            }
        })
    };
    let mut failed: Vec<String> = Vec::new();
    render_queue(&u);
    let result: Result<(), ApiErr> = async {
        for &i in &order {
            let f = files[i].clone();
            u.row_state.borrow_mut()[i] = "Uploading…".into();
            render_queue(&u);
            let details = u.batch.borrow().as_ref().and_then(|b| b.details(i).map(str::to_string)).unwrap_or_default();
            let mut extra = fields_of(&u, &serde_json::from_str(&details).unwrap_or_default());
            let r: Result<Value, ApiErr> = async {
                let thumb = u.thumbs.borrow().get(i).cloned().flatten();
                if let Some(t) = thumb {
                    let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
                    let _ = fd.append_with_blob_and_filename("file", &t, "thumb.jpg");
                    extra["thumbnail_token"] = json!(s(&post_form("/api/media/upload/thumbnail", fd).await?, "thumbnail_token"));
                }
                send_file(u.clone(), f.clone(), extra, progress.clone()).await
            }
            .await;
            match r {
                Ok(r) => {
                    let mid = id(&r["media"], "id");
                    u.uploaded.borrow_mut()[i] = Some(mid);
                    u.row_state.borrow_mut()[i] = format!(r#"<a class="ok" href="/media/{mid}" target="_blank">Done</a>"#);
                    let dups = arr(&r["possible_duplicates"]).len() + arr(&r["possible_site_duplicates"]).len();
                    if dups > 0 {
                        toast_kind(&format!("{}: {dups} similar post{} already exist.", f.name(), if dups == 1 { "" } else { "s" }), "");
                    }
                }
                Err(x) => {
                    if is_cancel(&x) || order.len() == 1 {
                        return Err(x);
                    }
                    u.row_state.borrow_mut()[i] = format!(r#"<span class="bad">{}</span>"#, esc(&x.msg));
                    failed.push(f.name());
                }
            }
            render_queue(&u);
            finished.set(finished.get() + f.size());
        }
        Ok(())
    }
    .await;
    match result {
        Ok(()) => {
            if let Some(bar) = q("#up-progress div") {
                style(&bar, "width", "100%");
            }
            let ids: Vec<String> = u.uploaded.borrow().iter().flatten().map(|x| x.to_string()).collect();
            if !failed.is_empty() {
                if let Some(st) = q("#up-status") {
                    text(&st, &format!("{} uploaded, {} failed.", ids.len(), failed.len()));
                }
                text(&u.err, &format!("Couldn't upload: {}. Fix it and press the button again; the others are done.", failed.join(", ")));
            } else {
                if let Some(st) = q("#up-status") {
                    text(&st, if ids.len() > 1 { "Posts uploaded." } else { "Uploaded." });
                }
                // Done: drop the "upload in progress" guard so the browser
                // doesn't ask "Leave site?", then home with links to the post(s).
                *u.sending.borrow_mut() = None;
                *u.batch.borrow_mut() = None;
                go(&format!("/?uploaded={}", ids.join(",")));
                return;
            }
        }
        Err(x) => {
            text(&u.err, if is_cancel(&x) { "Upload cancelled." } else { &x.msg });
            for &i in &order {
                if u.row_state.borrow()[i] == "Uploading…" {
                    u.row_state.borrow_mut()[i] = String::new();
                }
            }
        }
    }
    class(&u.form, "sending", false);
    if let Some(g) = q("#up-go") {
        set_disabled(&g, false);
    }
    if let Some(c) = q("#up-cancel") {
        set_hidden(&c, true);
    }
    *u.sending.borrow_mut() = None;
    if u.batch.borrow().is_some() {
        render_queue(&u);
    }
}

pub fn start() {
    let b = boot();
    let (Some(form), Some(drop), Some(fi), Some(err)) = (q("#upload"), q("#drop"), q("#file").and_then(|f| f.dyn_into::<HtmlInputElement>().ok()), q(".up-submit .err")) else { return };
    let u = Rc::new(U {
        icon_up: q("#up-go svg").map(|s| s.outer_html()).unwrap_or_default(),
        form,
        drop,
        file_input: fi,
        err,
        cats: arr(&b["categories"]),
        maxc: b["max_categories"].as_u64().unwrap_or(7) as usize,
        maxs: b["max_subcategories"].as_u64().unwrap_or(10) as usize,
        chunk: b["chunk"].as_f64().unwrap_or(4_194_304.0),
        files: RefCell::new(Vec::new()),
        thumbs: RefCell::new(Vec::new()),
        drafts: RefCell::new(Vec::new()),
        row_state: RefCell::new(Vec::new()),
        uploaded: RefCell::new(Vec::new()),
        batch: RefCell::new(None),
        sending: RefCell::new(None),
        tags: RefCell::new(Vec::new()),
        extras: RefCell::new(Vec::new()),
        preview_url: RefCell::new(None),
        pick_for: RefCell::new("tags".into()),
        pick_items: RefCell::new(Vec::new()),
        pick_timer: Cell::new(0),
    });
    // Tags as chips.
    if let (Some(bx), Some(entry)) = (q("#tag-input"), q("#tag-entry")) {
        {
            let (u2, e2) = (u.clone(), entry.clone());
            on(&entry, "keydown", move |e| {
                let Some(k) = e.dyn_ref::<KeyboardEvent>() else { return };
                if k.key() == "Enter" || k.key() == "," {
                    e.prevent_default();
                    add_tags(&u2, value(&e2).split(',').map(str::to_string).collect::<Vec<_>>());
                    set_value(&e2, "");
                } else if k.key() == "Backspace" && value(&e2).is_empty() && !u2.tags.borrow().is_empty() {
                    u2.tags.borrow_mut().pop();
                    render_tags(&u2);
                }
            });
        }
        {
            let (u2, e2) = (u.clone(), entry.clone());
            on(&entry, "blur", move |_| {
                if !value(&e2).trim().is_empty() {
                    add_tags(&u2, value(&e2).split(',').map(str::to_string).collect::<Vec<_>>());
                    set_value(&e2, "");
                }
            });
        }
        let e2 = entry.clone();
        on(&bx, "click", move |_| focus(&e2));
    }
    if let Some(ct) = q("#clear-tags") {
        let u2 = u.clone();
        on(&ct, "click", move |_| {
            u2.tags.borrow_mut().clear();
            render_tags(&u2);
        });
    }
    // Placement.
    if let Some(a) = q("#add-cat") {
        let u2 = u.clone();
        on(&a, "click", move |_| {
            if u2.extras.borrow().len() >= u2.maxc - 1 {
                return;
            }
            u2.extras.borrow_mut().push(String::new());
            render_extras(&u2);
            if let Some(last) = extra_box().and_then(|b| qall_in(&b, "input[data-extra]").pop()) {
                focus(&last);
            }
        });
    }
    if let Some(c) = field(&u.form, "category") {
        let (u2, me) = (u.clone(), c.clone());
        crate::select::set_exclude(&c, Rc::new(move || cat_inputs(&u2).iter().filter(|x| **x != me).map(|x| value(x).trim().to_string()).filter(|v| !v.is_empty()).collect()));
        let u2 = u.clone();
        on(&c, "input", move |_| {
            check_place(&u2);
        });
        let u2 = u.clone();
        on(&c, "change", move |_| render_slots(&u2, None));
    }
    if let Some(c) = q("#clear-place") {
        let u2 = u.clone();
        on(&c, "click", move |_| set_placement(&u2, "", Vec::new(), Vec::new()));
    }
    // Picking files.
    {
        let (u2, fi) = (u.clone(), u.file_input.clone());
        on(&u.file_input, "change", move |_| {
            set_files(&u2, fi.files());
            fi.set_value("");
        });
    }
    {
        let d2 = u.drop.clone();
        on(&u.drop, "dragover", move |e| {
            e.prevent_default();
            class(&d2, "over", true);
        });
    }
    {
        let d2 = u.drop.clone();
        on(&u.drop, "dragleave", move |_| class(&d2, "over", false));
    }
    {
        let (u2, d2) = (u.clone(), u.drop.clone());
        on(&u.drop, "drop", move |e| {
            e.prevent_default();
            class(&d2, "over", false);
            let dt = e.dyn_ref::<web_sys::DragEvent>().and_then(|x| x.data_transfer());
            if dt.as_ref().is_some_and(|t| extras::dropped(&u2, t)) {
                return;
            }
            set_files(&u2, dt.and_then(|t| t.files()));
        });
    }
    on(&u.drop, "click", |e| {
        if closest(&e, "video").is_some() {
            e.prevent_default();
        }
    });
    if let Some(p) = q("#up-prev") {
        let u2 = u.clone();
        on(&p, "click", move |_| {
            if u2.sending.borrow().is_none() {
                let cur = u2.batch.borrow().as_ref().map(|b| b.current());
                if let Some(cur) = cur {
                    go_file(&u2, cur.saturating_sub(1));
                }
            }
        });
    }
    // Thumbnails.
    if let Some(c) = q("#thumb-capture") {
        let u2 = u.clone();
        on(&c, "click", move |_| {
            let u3 = u2.clone();
            guard(async move {
                let v = qin(&u3.drop, ".drop-preview video").and_then(|v| v.dyn_into::<web_sys::HtmlVideoElement>().ok()).filter(|v| v.video_width() > 0).ok_or_else(|| ApiErr::from("Let the preview load first."))?;
                let (w, h) = (v.video_width() as f64, v.video_height() as f64);
                let blob = canvas_jpeg(|ctx, cw, ch| { let _ = ctx.draw_image_with_html_video_element_and_dw_and_dh(&v, 0.0, 0.0, cw, ch); }, w, h).await?;
                show_thumb(&u3, Some(blob));
                Ok(())
            });
        });
    }
    if let Some(tf) = q("#thumb-file").and_then(|f| f.dyn_into::<HtmlInputElement>().ok()) {
        let (u2, tf2) = (u.clone(), tf.clone());
        on(&tf, "change", move |_| {
            let Some(f) = tf2.files().and_then(|l| l.get(0)) else { return };
            let (u3, tf3) = (u2.clone(), tf2.clone());
            guard(async move {
                let p = win().create_image_bitmap_with_blob(&f).map_err(|_| ApiErr::from("Couldn't read that image."))?;
                let bmp: web_sys::ImageBitmap = JsFuture::from(p).await.map_err(|_| ApiErr::from("Couldn't read that image."))?.dyn_into().map_err(|_| ApiErr::from("image"))?;
                let (w, h) = (bmp.width() as f64, bmp.height() as f64);
                let blob = canvas_jpeg(|ctx, cw, ch| { let _ = ctx.draw_image_with_image_bitmap_and_dw_and_dh(&bmp, 0.0, 0.0, cw, ch); }, w, h).await?;
                show_thumb(&u3, Some(blob));
                tf3.set_value("");
                Ok(())
            });
        });
    }
    if let Some(c) = q("#thumb-clear") {
        let u2 = u.clone();
        on(&c, "click", move |_| show_thumb(&u2, None));
    }
    if let Some(c) = q("#thumb-source") {
        let u2 = u.clone();
        on(&c, "click", move |_| guard(source_thumb(u2.clone(), false)));
    }
    if let Some(src) = field(&u.form, "source_url") {
        let u2 = u.clone();
        on(&src, "change", move |_| {
            let auto = q("#thumb-chooser").is_some_and(|t| !is_hidden(&t));
            let has = u2.batch.borrow().as_ref().map(|b| b.current()).and_then(|i| u2.thumbs.borrow().get(i).cloned().flatten()).is_some();
            if u2.batch.borrow().is_some() && auto && !has {
                guard(source_thumb(u2.clone(), true));
            }
        });
    }
    if let Some(a) = q("#analyze") {
        let u2 = u.clone();
        on(&a, "click", move |_| guard(analyze(u2.clone())));
    }
    // Reuse from one of my posts.
    if let Some(b) = q("#reuse-tags") {
        let u2 = u.clone();
        on(&b, "click", move |_| open_picker(&u2, "tags"));
    }
    if let Some(b) = q("#reuse-place") {
        let u2 = u.clone();
        on(&b, "click", move |_| open_picker(&u2, "place"));
    }
    if let Some(b) = q("#picker-close") {
        on(&b, "click", |_| {
            if let Some(d) = q("#picker-dialog") {
                dialog_close(&d);
            }
        });
    }
    if let Some(i) = q("#picker-q") {
        let u2 = u.clone();
        on(&i, "input", move |_| {
            cancel(u2.pick_timer.get());
            let u3 = u2.clone();
            u2.pick_timer.set(after(250, move || {
                spawn(async move {
                    let _ = load_picker(u3).await;
                });
            }));
        });
    }
    // Submit: next file, or send them all.
    {
        let u2 = u.clone();
        on(&u.form.clone(), "submit", move |e| {
            e.prevent_default();
            text(&u2.err, "");
            if u2.sending.borrow().is_some() {
                return;
            }
            if u2.files.borrow().is_empty() || u2.batch.borrow().is_none() {
                text(&u2.err, "Choose a file first.");
                return;
            }
            let d = snapshot(&u2);
            if let Some(msg) = problem(&d) {
                text(&u2.err, &msg);
                check_place(&u2);
                return;
            }
            let (cur, next) = {
                let mut batch = u2.batch.borrow_mut();
                let b = batch.as_mut().unwrap();
                let cur = b.current();
                (cur, b.advance(d.to_string()))
            };
            if let Some(slot) = u2.drafts.borrow_mut().get_mut(cur) {
                *slot = None;
            }
            if let Some(next) = next {
                show(&u2, next);
                scroll_into_view_smooth(&u2.form);
                toast_kind(&format!("Saved. Now file {} of {}.", next + 1, u2.files.borrow().len()), "good");
                return;
            }
            spawn(upload_all(u2.clone()));
        });
    }
    if let Some(c) = q("#up-cancel") {
        let u2 = u.clone();
        on(&c, "click", move |_| {
            if let Some(s) = u2.sending.borrow().as_ref() {
                s.cancelled.set(true);
                for x in s.xhrs.borrow().iter() {
                    let _ = x.abort();
                }
            }
        });
    }
    {
        let u2 = u.clone();
        on(&win(), "beforeunload", move |e| {
            let busy = u2.sending.borrow().is_some() || (u2.files.borrow().len() > 1 && u2.batch.borrow().as_ref().is_some_and(|b| b.filled_count() > 0));
            if busy {
                e.prevent_default();
                let _ = js_sys::Reflect::set(&e, &"returnValue".into(), &"".into());
            }
        });
    }
    render_slots(&u, Some(Vec::new()));
    render_extras(&u);
    extras::start(&u);
}
