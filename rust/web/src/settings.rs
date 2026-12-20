//! Settings (/settings): the plain forms (profile, preferences, age,
//! password, two-factor, Discord, API keys), the Appearance / Channel look
//! editors (live preview straight from `nyxframe_forms::look` — the code
//! the server renders pages with — and autosave), photo, blocks, saved
//! searches, web push on this device, and the section highlight.

use crate::dom::*;
use crate::util::*;
use serde_json::{Map, Value, json};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, FormData};

const SITE_ATTRS: [&str; 27] = [
    "data-theme", "data-density", "data-layout", "data-gap", "data-ratio", "data-hover", "data-info", "data-border", "data-font", "data-motion", "data-blur-video", "data-tint",
    "data-material", "data-text", "data-lines", "data-read", "data-focus", "data-ambient", "data-vision", "data-radius", "data-tlines", "data-pskin", "data-pbar", "data-logo", "data-calm", "data-studio", "data-wall",
];
const CH_ATTRS: [&str; 14] = ["data-playout", "data-banner", "data-card", "data-stats", "data-focus", "data-align", "data-avatar", "data-media", "data-surface", "data-social", "data-featured", "data-name", "data-header", "data-backdrop"];

fn done(form: &Element, msg: &str) {
    if let Some(e) = qin(form, ".err") {
        text(&e, "");
    }
    toast_kind(msg, "good");
}

fn fail(form: &Element, x: &ApiErr) {
    match qin(form, ".err") {
        Some(e) => text(&e, &x.msg),
        None => toast_kind(&x.msg, "bad"),
    }
}

async fn handle(kind: &str, f: FormData, form: Element) -> Result<(), ApiErr> {
    let g = |k: &str| fd_get(&f, k);
    let has = |k: &str| !f.get(k).is_null() && !f.get(k).is_undefined();
    match kind {
        "profile" => {
            patch(
                "/api/me/profile",
                json!({
                    "display_name": g("display_name"), "profile_headline": g("profile_headline"), "bio": g("bio"), "profile_quote": g("profile_quote"),
                    "website_url": g("website_url"), "location_label": g("location_label"), "profile_color": g("profile_color"),
                    "featured_tags": g("featured_tags").split(',').map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect::<Vec<_>>(),
                    "public_profile": has("public_profile"), "show_liked_count": has("show_liked_count"), "show_collections": has("show_collections"),
                    "show_recent_uploads": has("show_recent_uploads"), "show_friends": has("show_friends"),
                }),
            )
            .await?;
            done(&form, "Saved.");
        }
        "prefs" => {
            let mut body = Map::new();
            for el in qall_in(&form, "input") {
                let name = el.get_attribute("name").unwrap_or_default();
                if name.is_empty() {
                    continue;
                }
                let v = if el.get_attribute("type").as_deref() == Some("checkbox") { json!(checked(&el)) } else { json!(value(&el)) };
                body.insert(name, v);
            }
            patch("/api/me/settings", Value::Object(body)).await?;
            done(&form, "Saved.");
        }
        "age" => {
            post("/api/me/age-verification", json!({ "birthdate": g("birthdate"), "confirm_over_18": has("confirm_over_18") })).await?;
            done(&form, "Verified.");
            reload_after(600);
        }
        "password" => {
            post("/api/me/password", json!({ "old_password": g("old_password"), "new_password": g("new_password") })).await?;
            if let Some(fe) = form.dyn_ref::<web_sys::HtmlFormElement>() {
                fe.reset();
            }
            done(&form, "Password changed.");
        }
        "totp-confirm" => {
            let d = post("/api/me/2fa/confirm", json!({ "code": g("code") })).await?;
            if let Some(pre) = q("#totp-codes") {
                set_hidden(&pre, false);
                let codes: Vec<String> = arr(&d["recovery_codes"]).iter().filter_map(|c| c.as_str().map(str::to_string)).collect();
                text(&pre, &format!("Two-factor is on. Save these recovery codes somewhere safe — each works once:\n\n{}", codes.join("\n")));
            }
            if let Some(e) = q("#totp-enroll") {
                set_hidden(&e, true);
            }
            done(&form, "Two-factor is on.");
        }
        "totp-disable" => {
            post("/api/me/2fa/disable", json!({ "password": g("password") })).await?;
            done(&form, "Two-factor is off.");
            reload_after(600);
        }
        "discord-confirm" => {
            post("/api/me/discord/verify/confirm", json!({ "code": g("code") })).await?;
            done(&form, "Discord verified.");
            reload_after(600);
        }
        "api-key" => {
            let label = Some(g("label")).filter(|l| !l.is_empty()).unwrap_or_else(|| "API key".into());
            let d = post("/api/me/api-keys", json!({ "label": label })).await?;
            if let Some(pre) = q("#new-key") {
                set_hidden(&pre, false);
                text(&pre, &format!("New key (shown once — copy it now):\n{}", s(&d, "key")));
            }
            if let Some(fe) = form.dyn_ref::<web_sys::HtmlFormElement>() {
                fe.reset();
            }
            done(&form, "Key created.");
        }
        _ => {}
    }
    Ok(())
}

/// A form's fields as typed JSON (radio = chosen value, checkbox = bool,
/// colour = "" when cleared, range/number = number).
fn fields_of(form: &Element) -> Map<String, Value> {
    let mut body = Map::new();
    for el in qall_in(form, "input[name], select[name], textarea[name]") {
        let name = el.get_attribute("name").unwrap_or_default();
        match el.get_attribute("type").as_deref() {
            Some("radio") => {
                if checked(&el) {
                    body.insert(name, json!(value(&el)));
                }
            }
            Some("checkbox") => {
                body.insert(name, json!(checked(&el)));
            }
            Some("color") => {
                body.insert(name, json!(if el.has_attribute("data-empty") { String::new() } else { value(&el) }));
            }
            Some("range") | Some("number") => {
                body.insert(name, json!(value(&el).parse::<f64>().unwrap_or(0.0)));
            }
            // The viewer's own clock (minutes east of UTC), for the day/night theme.
            _ if el.has_attribute("data-tz") => {
                body.insert(name, json!(-(js_sys::Date::new_0().get_timezone_offset() as i64)));
            }
            _ => {
                body.insert(name, json!(value(&el)));
            }
        }
    }
    body
}

fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.replace('\n', " "),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Applies a look's attributes to `el`; returns its CSS variables.
fn apply_look(el: &Element, look: &nyxframe_forms::look::Look, attrs: &[&str]) -> String {
    for a in attrs {
        let _ = el.remove_attribute(a);
    }
    for (k, v) in &look.attrs {
        let _ = el.set_attribute(k, v);
    }
    look.declarations()
}

fn style_tag(id_: &str) -> Element {
    doc().get_element_by_id(id_).unwrap_or_else(|| {
        let t = make("style", "");
        t.set_id(id_);
        if let Some(h) = doc().head() {
            let _ = h.append_child(&t);
        }
        t
    })
}

fn preview(form: &Element) {
    let b = fields_of(form);
    for o in qall_in(form, "output[data-for]") {
        if let Some(el) = data(&o, "for").and_then(|k| field(form, &k)) {
            let v: f64 = value(&el).parse().unwrap_or(0.0);
            let shown = ((v * 100.0).round() / 100.0).to_string();
            text(&o, &format!("{shown}{}", data(&o, "unit").unwrap_or_default()));
        }
    }
    for x in qall_in(form, "[data-clear-color]") {
        let el = data(&x, "clear-color").and_then(|k| field(form, &k));
        let lab = x.parent_element().and_then(|p| qin(&p, ".color-val"));
        if let (Some(el), Some(lab)) = (el, lab) {
            text(&lab, &if el.has_attribute("data-empty") { x.get_attribute("title").unwrap_or_default() } else { value(&el) });
        }
    }
    let accent = field(form, "accent_color").map(|e| value(&e));
    for sw in qall_in(form, "[data-swatch]") {
        class(&sw, "on", accent.is_some() && data(&sw, "swatch") == accent);
    }
    let map: HashMap<String, String> = b.iter().map(|(k, v)| (k.clone(), as_text(v))).collect();
    let get = move |k: &str| map.get(k).cloned();
    match data(form, "look").as_deref() {
        Some("site") => {
            let look = nyxframe_forms::look::site(&get);
            if let Some(root) = doc().document_element() {
                let vars = apply_look(&root, &look, &SITE_ATTRS);
                text(&style_tag("look"), &if vars.is_empty() { String::new() } else { format!(":root{{{vars}}}") });
            }
            text(&style_tag("own-css"), &as_text(&b.get("custom_css").cloned().unwrap_or_default()).replace("</", "<\\/"));
            if let (Some(meta), Some(root)) = (q("meta[name=\"theme-color\"]"), doc().document_element()) {
                let bg = win().get_computed_style(&root).ok().flatten().and_then(|st| st.get_property_value("--bg").ok()).unwrap_or_default();
                if !bg.trim().is_empty() {
                    let _ = meta.set_attribute("content", bg.trim());
                }
            }
        }
        Some("channel") => {
            if let Some(mini) = qin(form, ".ch-mini") {
                let look = nyxframe_forms::look::channel(&get);
                let vars = apply_look(&mini, &look, &CH_ATTRS);
                let _ = mini.set_attribute("style", &vars);
            }
        }
        _ => {}
    }
}

fn save(form: &Element, timers: &Rc<Cell<i32>>) {
    cancel(timers.get());
    let st = qin(form, ".look-state");
    if let Some(s) = &st {
        text(s, "Saving…");
    }
    let f = form.clone();
    timers.set(after(450, move || {
        spawn(async move {
            let er = qin(&f, ".err");
            match patch("/api/me/settings", Value::Object(fields_of(&f))).await {
                Ok(_) => {
                    if let Some(e) = &er {
                        text(e, "");
                    }
                    if let Some(s) = st {
                        text(&s, "Saved");
                        after(1800, move || {
                            if s.text_content().as_deref() == Some("Saved") {
                                text(&s, "");
                            }
                        });
                    }
                }
                Err(x) => {
                    if let Some(s) = &st {
                        text(s, "");
                    }
                    if let Some(e) = &er {
                        text(e, &x.msg);
                    }
                }
            }
        });
    }));
}

fn set_field(form: &Element, k: &str, v: &Value) {
    for el in qall_in(form, &format!("[name=\"{k}\"]")) {
        match el.get_attribute("type").as_deref() {
            Some("radio") => set_checked(&el, value(&el) == as_text(v)),
            Some("checkbox") => set_checked(&el, truthy(v)),
            Some("color") => {
                let t = as_text(v);
                if t.is_empty() {
                    let _ = el.set_attribute("data-empty", "1");
                } else {
                    set_value(&el, &t);
                    let _ = el.remove_attribute("data-empty");
                }
            }
            _ => set_value(&el, &as_text(v)),
        }
    }
}

fn typed(el: &Element) -> bool {
    matches!(el.get_attribute("type").as_deref(), Some("url") | Some("text")) || el.tag_name() == "TEXTAREA"
}

fn b64url(s: &str) -> js_sys::Uint8Array {
    let pad = "=".repeat((4 - s.len() % 4) % 4);
    let std = format!("{s}{pad}").replace('-', "+").replace('_', "/");
    let raw = win().atob(&std).unwrap_or_default();
    let bytes: Vec<u8> = raw.chars().map(|c| c as u32 as u8).collect();
    js_sys::Uint8Array::from(&bytes[..])
}

async fn js(p: Option<JsValue>) -> Option<JsValue> {
    let p = p?.dyn_into::<js_sys::Promise>().ok()?;
    JsFuture::from(p).await.ok()
}

async fn sw_registration() -> Option<JsValue> {
    let sw = js_sys::Reflect::get(&win().navigator(), &"serviceWorker".into()).ok()?;
    js(js_sys::Reflect::get(&sw, &"ready".into()).ok()).await
}

async fn push_subscription(reg: &JsValue) -> Option<JsValue> {
    let pm = js_sys::Reflect::get(reg, &"pushManager".into()).ok()?;
    js(call(&pm, "getSubscription", &[])).await.filter(|s| !s.is_null())
}

fn push_ok() -> bool {
    let w = win();
    js_sys::Reflect::has(&w.navigator(), &"serviceWorker".into()).unwrap_or(false) && js_sys::Reflect::has(&w, &"PushManager".into()).unwrap_or(false) && js_sys::Reflect::has(&w, &"Notification".into()).unwrap_or(false)
}

async fn push_state(pt: &Element, ps: &Element) {
    if !push_ok() {
        set_disabled(pt, true);
        text(ps, "This browser doesn't support push.");
        return;
    }
    let Some(reg) = sw_registration().await else { return };
    let sub = push_subscription(&reg).await;
    if let Some(last) = pt.last_child() {
        last.set_text_content(Some(if sub.is_some() { "Turn off push on this device" } else { "Enable push on this device" }));
    }
    text(ps, if sub.is_some() { "On for this device." } else { "" });
}

pub fn start() {
    crate::devices::start();
    crate::channel::start();
    // Autosaving look editors.
    for form in qall("form[data-autosave]") {
        let timers = Rc::new(Cell::new(0));
        on(&form, "submit", |e| e.prevent_default());
        {
            let (f, t) = (form.clone(), timers.clone());
            on(&form, "input", move |e| {
                let Some(target) = e.target().and_then(|t| t.dyn_into::<Element>().ok()) else { return };
                if target.get_attribute("type").as_deref() == Some("color") {
                    let _ = target.remove_attribute("data-empty");
                }
                preview(&f);
                if !typed(&target) {
                    save(&f, &t);
                }
            });
        }
        {
            let (f, t) = (form.clone(), timers.clone());
            on(&form, "change", move |e| {
                if e.target().and_then(|t| t.dyn_into::<Element>().ok()).is_some_and(|t| typed(&t)) {
                    save(&f, &t);
                }
            });
        }
        {
            let (f, t) = (form.clone(), timers.clone());
            on(&form, "click", move |e| {
                if let Some(sw) = closest(&e, "[data-swatch]") {
                    set_field(&f, "accent_color", &json!(data(&sw, "swatch").unwrap_or_default()));
                    preview(&f);
                    save(&f, &t);
                    return;
                }
                if let Some(cl) = closest(&e, "[data-clear-color]") {
                    set_field(&f, &data(&cl, "clear-color").unwrap_or_default(), &json!(""));
                    preview(&f);
                    save(&f, &t);
                    return;
                }
                if let Some(pr) = closest(&e, "[data-preset]") {
                    let patch_: Value = data(&pr, "preset").and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default();
                    for (k, v) in patch_.as_object().into_iter().flatten() {
                        set_field(&f, k, v);
                    }
                    for x in qall_in(&f, "[data-preset]") {
                        class(&x, "on", x == pr);
                    }
                    preview(&f);
                    save(&f, &t);
                    return;
                }
                if closest(&e, "[data-look-reset]").is_some() {
                    let d = boot()["defaults"].clone();
                    for k in fields_of(&f).keys() {
                        if let Some(v) = d.get(k) {
                            set_field(&f, k, v);
                        }
                    }
                    preview(&f);
                    save(&f, &t);
                }
            });
        }
        if data(&form, "look").as_deref() == Some("channel") {
            preview(&form);
        }
    }
    // Plain forms.
    for form in qall("form[data-form]:not([data-autosave])") {
        let f2 = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let Some(kind) = data(&f2, "form") else { return };
            let Some(fd) = form_data(&f2) else { return };
            let b = qin(&f2, "button:not([type=button])");
            if let Some(b) = &b {
                set_disabled(b, true);
            }
            let f3 = f2.clone();
            spawn(async move {
                if let Err(x) = handle(&kind, fd, f3.clone()).await {
                    fail(&f3, &x);
                }
                if let Some(b) = b {
                    set_disabled(&b, false);
                }
            });
        });
    }
    if let Some(av) = q("#avatar-file").and_then(|a| a.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        let av2 = av.clone();
        on(&av, "change", move |_| {
            let Some(file) = av2.files().and_then(|l| l.get(0)) else { return };
            guard(async move {
                let fd = FormData::new().map_err(|_| ApiErr::from("form"))?;
                let _ = fd.append_with_blob("file", &file);
                let d = post_form("/api/me/avatar", fd).await?;
                for el in qall(".avatar-row .avatar, .top .avatar") {
                    if el.tag_name() == "IMG" {
                        let _ = el.set_attribute("src", &format!("{}?t={}", s(&d["user"], "avatar_url"), now_ms() as i64));
                    }
                }
                toast_kind("Photo updated.", "good");
                reload_after(600);
                Ok(())
            });
        });
    }
    if let Some(ts) = q("#totp-start") {
        let ts2 = ts.clone();
        on(&ts, "click", move |_| {
            let ts3 = ts2.clone();
            guard(async move {
                let d = post("/api/me/2fa/enroll", json!({})).await?;
                if let Some(e) = q("#totp-enroll") {
                    set_hidden(&e, false);
                }
                if let Some(e) = q("#totp-secret") {
                    set_value(&e, s(&d, "secret"));
                }
                if let Some(e) = q("#totp-uri") {
                    let _ = e.set_attribute("href", s(&d, "uri"));
                }
                set_hidden(&ts3, true);
                Ok(())
            });
        });
    }
    for b in qall("[data-discord-start]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let method = data(&b2, "discord-start").unwrap_or_default();
            guard(async move {
                let did = q("#discord-id").map(|e| value(&e).trim().to_string());
                post("/api/me/discord/verify/start", json!({ "method": method, "discord_user_id": did })).await?;
                if let Some(f) = q("form[data-form=discord-confirm]") {
                    set_hidden(&f, false);
                }
                toast_kind("Code sent — it's valid for 10 minutes.", "good");
                Ok(())
            });
        });
    }
    if let Some(du) = q("#discord-unlink") {
        on(&du, "click", |_| {
            guard(async {
                post("/api/me/discord/unlink", json!({})).await?;
                reload();
                Ok(())
            })
        });
    }
    for b in qall("[data-unblock]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                post(&format!("/api/users/{}/block", data(&b, "unblock").unwrap_or_default()), json!({ "kind": data(&b, "kind"), "active": false })).await?;
                if let Some(p) = b.closest(".person").ok().flatten() {
                    p.remove();
                }
                Ok(())
            });
        });
    }
    for b in qall("[data-saved-mute]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                let muted = data(&b, "muted").as_deref() != Some("true");
                patch(&format!("/api/saved-searches/{}/mute", data(&b, "saved-mute").unwrap_or_default()), json!({ "muted": muted })).await?;
                let _ = b.set_attribute("data-muted", if muted { "true" } else { "false" });
                text(&b, if muted { "Unmute" } else { "Mute" });
                Ok(())
            });
        });
    }
    for b in qall("[data-saved-delete]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let b = b2.clone();
            guard(async move {
                delete(&format!("/api/saved-searches/{}", data(&b, "saved-delete").unwrap_or_default())).await?;
                if let Some(l) = b.closest(".li").ok().flatten() {
                    l.remove();
                }
                Ok(())
            });
        });
    }
    for b in qall("[data-revoke-key]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            if !confirm("Revoke this key? Scripts using it stop working.") {
                return;
            }
            let b = b2.clone();
            guard(async move {
                delete(&format!("/api/me/api-keys/{}", data(&b, "revoke-key").unwrap_or_default())).await?;
                if let Some(l) = b.closest(".li").ok().flatten() {
                    l.remove();
                }
                Ok(())
            });
        });
    }
    // Web push on this device.
    if let (Some(pt), Some(ps)) = (q("#push-toggle"), q("#push-state")) {
        {
            let (pt, ps) = (pt.clone(), ps.clone());
            spawn(async move { push_state(&pt, &ps).await });
        }
        let (pt2, ps2) = (pt.clone(), ps.clone());
        on(&pt, "click", move |_| {
            let (pt, ps) = (pt2.clone(), ps2.clone());
            guard(async move {
                let reg = sw_registration().await.ok_or_else(|| ApiErr::from("This browser doesn't support push."))?;
                match push_subscription(&reg).await {
                    Some(sub) => {
                        let endpoint = js_sys::Reflect::get(&sub, &"endpoint".into()).ok().and_then(|e| e.as_string()).unwrap_or_default();
                        post("/api/push/unsubscribe", json!({ "endpoint": endpoint })).await?;
                        let _ = js(call(&sub, "unsubscribe", &[])).await;
                    }
                    None => {
                        let n = js_sys::Reflect::get(&win(), &"Notification".into()).map_err(|_| ApiErr::from("push"))?;
                        let perm = js(call(&n, "requestPermission", &[])).await.and_then(|p| p.as_string()).unwrap_or_default();
                        if perm != "granted" {
                            return Err("Notifications are blocked for this site.".into());
                        }
                        let k = get("/api/push/vapid-public-key").await?;
                        let key = s(&k, "key").to_string();
                        if key.is_empty() {
                            return Err("Push isn't set up on this server.".into());
                        }
                        let pm = js_sys::Reflect::get(&reg, &"pushManager".into()).map_err(|_| ApiErr::from("push"))?;
                        let opts = js_sys::Object::new();
                        let _ = js_sys::Reflect::set(&opts, &"userVisibleOnly".into(), &JsValue::TRUE);
                        let _ = js_sys::Reflect::set(&opts, &"applicationServerKey".into(), &b64url(&key));
                        let sub = js(call(&pm, "subscribe", &[opts.into()])).await.ok_or_else(|| ApiErr::from("Couldn't turn on push."))?;
                        let json_v = call(&sub, "toJSON", &[]).and_then(|j| js_sys::JSON::stringify(&j).ok()).and_then(|s| s.as_string()).unwrap_or_default();
                        post("/api/push/subscribe", serde_json::from_str(&json_v).unwrap_or_default()).await?;
                    }
                }
                push_state(&pt, &ps).await;
                Ok(())
            });
        });
    }
    // Highlight the section in view.
    let links = qall(".set-nav a");
    if !links.is_empty() {
        let cb = Closure::<dyn FnMut(js_sys::Array, web_sys::IntersectionObserver)>::new(move |entries: js_sys::Array, _| {
            for en in entries.iter() {
                let Ok(en) = en.dyn_into::<web_sys::IntersectionObserverEntry>() else { continue };
                if en.is_intersecting() {
                    let want = format!("#{}", en.target().id());
                    for l in &links {
                        class(l, "on", l.get_attribute("href").as_deref() == Some(want.as_str()));
                    }
                }
            }
        });
        let init = web_sys::IntersectionObserverInit::new();
        init.set_root_margin("-40% 0px -55% 0px");
        if let Ok(io) = web_sys::IntersectionObserver::new_with_options(cb.as_ref().unchecked_ref(), &init) {
            for c in qall(".set-card") {
                io.observe(&c);
            }
        }
        cb.forget();
    }
}
