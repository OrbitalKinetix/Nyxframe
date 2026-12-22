//! Page-level helpers shared by every module: the JSON API (with the same
//! error handling the site always had), toasts, "guard" (run an async
//! action, show its error), formatting (ago / compact / bytes), cards and
//! the page's boot data.

use crate::dom::*;
use serde_json::{Value, json};
use std::future::Future;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Element, FormData};

/// An API failure: the server's `detail`, the status and the whole reply.
#[derive(Debug, Clone)]
pub struct ApiErr {
    pub msg: String,
    pub status: u16,
    pub payload: Value,
}

impl From<ApiErr> for String {
    fn from(e: ApiErr) -> String {
        e.msg
    }
}

impl From<&str> for ApiErr {
    fn from(s: &str) -> ApiErr {
        ApiErr { msg: s.into(), status: 0, payload: Value::Null }
    }
}

impl From<String> for ApiErr {
    fn from(s: String) -> ApiErr {
        ApiErr { msg: s, status: 0, payload: Value::Null }
    }
}

pub enum Body {
    None,
    Json(Value),
    Form(FormData),
}

/// A same-origin request to the API; the reply's JSON, or the server's
/// `detail` as the error.
pub async fn api(method: &str, path: &str, body: Body) -> Result<Value, ApiErr> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    match body {
        Body::None => {}
        Body::Json(v) => {
            let h = web_sys::Headers::new().map_err(|_| ApiErr::from("headers"))?;
            let _ = h.set("Content-Type", "application/json");
            init.set_headers(&h);
            init.set_body(&JsValue::from_str(&v.to_string()));
        }
        Body::Form(f) => init.set_body(&f),
    }
    let resp = JsFuture::from(win().fetch_with_str_and_init(path, &init)).await.map_err(|_| ApiErr::from("The connection failed. Check your internet and try again."))?;
    let resp: web_sys::Response = resp.dyn_into().map_err(|_| ApiErr::from("Bad response"))?;
    let text = match resp.text() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|t| t.as_string()).unwrap_or_default(),
        Err(_) => String::new(),
    };
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if resp.ok() {
        Ok(v)
    } else {
        let status = resp.status();
        Err(ApiErr { msg: v["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("Request failed ({status})")), status, payload: v })
    }
}

pub async fn get(path: &str) -> Result<Value, ApiErr> {
    api("GET", path, Body::None).await
}

/// A GET's body as text (None on failure).
pub async fn get_text(path: &str) -> Option<String> {
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init(path, &init)).await.ok()?.dyn_into().ok()?;
    if !resp.ok() {
        return None;
    }
    JsFuture::from(resp.text().ok()?).await.ok()?.as_string()
}

/// The HTTP status of a GET (None when the request itself failed).
pub async fn status_of(path: &str) -> Option<u16> {
    let init = web_sys::RequestInit::new();
    init.set_credentials(web_sys::RequestCredentials::SameOrigin);
    let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init(path, &init)).await.ok()?.dyn_into().ok()?;
    Some(resp.status())
}

pub async fn post(path: &str, body: Value) -> Result<Value, ApiErr> {
    api("POST", path, Body::Json(body)).await
}

pub async fn patch(path: &str, body: Value) -> Result<Value, ApiErr> {
    api("PATCH", path, Body::Json(body)).await
}

pub async fn delete(path: &str) -> Result<Value, ApiErr> {
    api("DELETE", path, Body::None).await
}

pub async fn post_form(path: &str, form: FormData) -> Result<Value, ApiErr> {
    api("POST", path, Body::Form(form)).await
}

/// A toast at the bottom of the page; `kind` is "", "good" or "bad".
pub fn toast_kind(msg: &str, kind: &str) {
    let boxed = q(".toasts").unwrap_or_else(|| {
        let b = make("div", "toasts");
        if let Some(body) = doc().body() {
            let _ = body.append_child(&b);
        }
        b
    });
    let t = make("div", &format!("toast {kind}"));
    text(&t, msg);
    let _ = boxed.append_child(&t);
    let t2 = t.clone();
    after(3200, move || class(&t2, "out", true));
    after(3700, move || t.remove());
}

/// Runs an async action; a failure becomes a red toast.
pub fn guard(f: impl Future<Output = Result<(), ApiErr>> + 'static) {
    guard_dyn(Box::pin(f));
}

fn guard_dyn(f: std::pin::Pin<Box<dyn Future<Output = Result<(), ApiErr>>>>) {
    spawn(async move {
        if let Err(e) = f.await {
            if !e.msg.is_empty() {
                toast_kind(&e.msg, "bad");
            }
        }
    });
}

pub fn signed_in() -> bool {
    doc().body().is_some_and(|b| b.has_attribute("data-signed-in"))
}

pub fn me() -> i64 {
    doc().body().and_then(|b| b.get_attribute("data-user-id")).and_then(|v| v.parse().ok()).unwrap_or(0)
}

pub fn need_login() {
    let l = win().location();
    let here = format!("{}{}", l.pathname().unwrap_or_default(), l.search().unwrap_or_default());
    go(&format!("/login?next={}", enc(&here)));
}

pub fn enc(s: &str) -> String {
    String::from(js_sys::encode_uri_component(s))
}

pub fn prompt(msg: &str) -> Option<String> {
    win().prompt_with_message(msg).ok().flatten()
}

pub fn alert(msg: &str) {
    let _ = win().alert_with_message(msg);
}

pub fn reload() {
    let _ = win().location().reload();
}

pub fn reload_after(ms: i32) {
    after(ms, reload);
}

pub fn path() -> String {
    win().location().pathname().unwrap_or_default()
}

/// A query parameter of the current URL.
pub fn query(k: &str) -> Option<String> {
    let s = win().location().search().ok()?;
    web_sys::UrlSearchParams::new_with_str(&s).ok()?.get(k)
}

pub fn replace_url(url: &str) {
    if let Ok(h) = win().history() {
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some(url));
    }
}

/// The page's server-provided data (`<script id="boot" type="application/json">`).
pub fn boot() -> Value {
    q("#boot").and_then(|b| b.text_content()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}

/// The page kind (`data-page` on the page's wrapper).
pub fn page() -> String {
    q("[data-page]").and_then(|e| data(&e, "page")).unwrap_or_default()
}

/// "just now" / "5m ago" / "3h ago" / "2d ago" / a date.
pub fn ago(ts: &str) -> String {
    if ts.is_empty() {
        return String::new();
    }
    let t = ts.replacen(' ', "T", 1);
    let zoned = t.get(19..).is_some_and(|tail| tail.contains(['z', 'Z', '+']));
    let ms = js_sys::Date::parse(&if zoned { t } else { format!("{t}Z") });
    if !ms.is_finite() {
        return String::new();
    }
    let s = ((now_ms() - ms) / 1000.0).max(0.0);
    if s < 60.0 {
        "just now".into()
    } else if s < 3600.0 {
        format!("{}m ago", (s / 60.0).floor())
    } else if s < 86400.0 {
        format!("{}h ago", (s / 3600.0).floor())
    } else if s < 86400.0 * 30.0 {
        format!("{}d ago", (s / 86400.0).floor())
    } else {
        js_sys::Date::new(&JsValue::from_f64(ms)).to_locale_date_string("default", &JsValue::UNDEFINED).into()
    }
}

/// Minutes or hours until `ts` ("any minute", "in 12 min", "in 3 h").
pub fn until(ts: &str) -> String {
    if ts.is_empty() {
        return String::new();
    }
    let t = ts.replacen(' ', "T", 1);
    let zoned = t.get(19..).is_some_and(|tail| tail.contains(['z', 'Z', '+']));
    let ms = js_sys::Date::parse(&if zoned { t } else { format!("{t}Z") });
    let m = ((ms - now_ms()) / 60000.0).round();
    if m <= 1.0 {
        "any minute".into()
    } else if m < 60.0 {
        format!("in {m} min")
    } else {
        format!("in {} h", (m / 60.0).round())
    }
}

pub fn compact(n: f64) -> String {
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e4 {
        format!("{}K", (n / 1e3).floor())
    } else if n >= 1e3 {
        format!("{:.1}K", n / 1e3)
    } else {
        format!("{}", n.max(0.0) as i64)
    }
}

pub fn bytes(n: f64) -> String {
    let (gb, mb, tb) = (2f64.powi(30), 2f64.powi(20), 2f64.powi(40));
    if n >= tb {
        format!("{:.2} TB", n / tb)
    } else if n >= gb {
        format!("{:.1} GB", n / gb)
    } else if n >= mb {
        format!("{:.1} MB", n / mb)
    } else {
        format!("{} KB", (n / 1024.0).round())
    }
}

/// Upload sizes ("2.10 GB", "14.2 MB", "3 KB").
pub fn human(n: f64) -> String {
    let (gb, mb) = (2f64.powi(30), 2f64.powi(20));
    if n >= gb {
        format!("{:.2} GB", n / gb)
    } else if n >= mb {
        format!("{:.1} MB", n / mb)
    } else {
        format!("{} KB", (n / 1024.0).round().max(1.0))
    }
}

pub fn initials(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

pub fn n(v: &Value, k: &str) -> f64 {
    v[k].as_f64().or_else(|| v[k].as_str().and_then(|x| x.parse().ok())).unwrap_or(0.0)
}

pub fn id(v: &Value, k: &str) -> i64 {
    v[k].as_i64().or_else(|| v[k].as_str().and_then(|x| x.parse().ok())).unwrap_or(0)
}

pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

pub fn avatar(u: &Value, cls: &str) -> String {
    match u["avatar_url"].as_str().filter(|a| !a.is_empty()) {
        Some(a) => format!(r#"<img class="avatar {cls}" src="{}" alt="" loading="lazy">"#, esc(a)),
        None => format!(r#"<span class="avatar {cls}">{}</span>"#, esc(&initials(u["display_name"].as_str().or(u["username"].as_str()).unwrap_or("")))),
    }
}

/// A post card (same markup as the server's).
pub fn card(m: &Value) -> String {
    let img = m["thumb_url"].as_str().or(m["preview_url"].as_str()).unwrap_or("");
    let who = m["display_name"].as_str().or(m["username"].as_str()).unwrap_or("");
    let locked = truthy(&m["locked"]);
    format!(
        r#"<a class="card" href="/media/{}" data-id="{}"{}><div class="poster{}"{}>{}{}{}</div><div class="t">{}</div><div class="s">{}<span class="vc"> · {} views</span></div></a>"#,
        id(m, "id"),
        id(m, "id"),
        if s(m, "media_kind") == "video" && !locked { r#" data-video="1""# } else { "" },
        if locked { " locked" } else { "" },
        nyxframe_forms::safe_hex_color(s(m, "dominant_color")).map(|c| format!(r#" style="background:{c}""#)).unwrap_or_default(),
        if img.is_empty() {
            String::new()
        } else {
            let set = nyxframe_forms::thumb_srcset(img).map(|s| format!(r#" srcset="{}" sizes="{}""#, esc(&s), nyxframe_forms::THUMB_SIZES)).unwrap_or_default();
            format!(r#"<img src="{}"{set} alt="" loading="lazy" decoding="async">"#, esc(img))
        },
        if locked { r#"<div class="lock">18+</div>"# } else { "" },
        if s(m, "media_kind") == "video" { r#"<span class="badge play">▶</span>"# } else { "" },
        esc(m["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Untitled")),
        esc(who),
        compact(n(m, "views"))
    )
}

pub fn grid(items: &[Value]) -> String {
    if items.is_empty() {
        r#"<div class="empty">Nothing found.</div>"#.into()
    } else {
        format!(r#"<div class="grid">{}</div>"#, items.iter().map(card).collect::<String>())
    }
}

pub fn small_icon(name: &str) -> String {
    let d = match name {
        "check" => "M5 12l5 5L20 7",
        "x" => "M6 6l12 12M18 6 6 18",
        "plus" => "M12 5v14M5 12h14",
        "play" => "M7 4v16l13-8z",
        "heart" => "M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10Z",
        "download" => "M12 4v11m0 0-4-4m4 4 4-4M5 20h14",
        "chat" => "M4 5h16v11H9l-5 4z",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13",
        _ => return String::new(),
    };
    format!(r#"<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="{d}"/></svg>"#)
}

pub fn arr(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

/// Input / textarea / select value by element.
pub fn value(e: &Element) -> String {
    if let Some(i) = e.dyn_ref::<web_sys::HtmlInputElement>() {
        return i.value();
    }
    if let Some(t) = e.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        return t.value();
    }
    if let Some(s) = e.dyn_ref::<web_sys::HtmlSelectElement>() {
        return s.value();
    }
    String::new()
}

pub fn set_value(e: &Element, v: &str) {
    if let Some(i) = e.dyn_ref::<web_sys::HtmlInputElement>() {
        i.set_value(v);
    } else if let Some(t) = e.dyn_ref::<web_sys::HtmlTextAreaElement>() {
        t.set_value(v);
    } else if let Some(s) = e.dyn_ref::<web_sys::HtmlSelectElement>() {
        s.set_value(v);
    }
}

pub fn checked(e: &Element) -> bool {
    e.dyn_ref::<web_sys::HtmlInputElement>().is_some_and(|i| i.checked())
}

pub fn set_checked(e: &Element, on: bool) {
    if let Some(i) = e.dyn_ref::<web_sys::HtmlInputElement>() {
        i.set_checked(on);
    }
}

/// A named control of a form.
pub fn field(form: &Element, name: &str) -> Option<Element> {
    qin(form, &format!("[name=\"{name}\"]"))
}

pub fn fval(form: &Element, name: &str) -> String {
    field(form, name).map(|e| value(&e)).unwrap_or_default()
}

pub fn fchecked(form: &Element, name: &str) -> bool {
    field(form, name).is_some_and(|e| checked(&e))
}

pub fn form_data(form: &Element) -> Option<FormData> {
    FormData::new_with_form(form.dyn_ref::<web_sys::HtmlFormElement>()?).ok()
}

pub fn fd_get(f: &FormData, k: &str) -> String {
    f.get(k).as_string().unwrap_or_default()
}

pub fn focus(e: &Element) {
    if let Some(h) = e.dyn_ref::<web_sys::HtmlElement>() {
        let _ = h.focus();
    }
}

pub fn click(e: &Element) {
    if let Some(h) = e.dyn_ref::<web_sys::HtmlElement>() {
        h.click();
    }
}

pub fn set_disabled(e: &Element, on: bool) {
    if on {
        let _ = e.set_attribute("disabled", "");
    } else {
        let _ = e.remove_attribute("disabled");
    }
}

pub fn scroll_into_view_smooth(e: &Element) {
    let o = web_sys::ScrollIntoViewOptions::new();
    o.set_behavior(web_sys::ScrollBehavior::Smooth);
    o.set_block(web_sys::ScrollLogicalPosition::Start);
    e.scroll_into_view_with_scroll_into_view_options(&o);
}

pub fn scroll_nearest(e: &Element) {
    let o = web_sys::ScrollIntoViewOptions::new();
    o.set_block(web_sys::ScrollLogicalPosition::Nearest);
    e.scroll_into_view_with_scroll_into_view_options(&o);
}

pub fn dialog_open(e: &Element) {
    if let Some(d) = e.dyn_ref::<web_sys::HtmlDialogElement>() {
        let _ = d.show_modal();
    }
}

pub fn dialog_close(e: &Element) {
    if let Some(d) = e.dyn_ref::<web_sys::HtmlDialogElement>() {
        d.close();
    }
}

/// The submit button that sent a form ("cancel" buttons close dialogs).
pub fn submitter_value(e: &web_sys::Event) -> Option<String> {
    let s = js_sys::Reflect::get(e, &"submitter".into()).ok()?;
    js_sys::Reflect::get(&s, &"value".into()).ok()?.as_string()
}

/// Sleep for `ms` (async).
pub async fn sleep(ms: i32) {
    let p = js_sys::Promise::new(&mut |res, _| {
        let _ = win().set_timeout_with_callback_and_timeout_and_arguments_0(&res, ms);
    });
    let _ = JsFuture::from(p).await;
}

pub fn document_hidden() -> bool {
    doc().hidden()
}

/// Runs futures together; their results in order.
pub async fn join_all<T>(futs: Vec<std::pin::Pin<Box<dyn Future<Output = T>>>>) -> Vec<T> {
    let mut futs: Vec<Option<std::pin::Pin<Box<dyn Future<Output = T>>>>> = futs.into_iter().map(Some).collect();
    let mut out: Vec<Option<T>> = futs.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (i, f) in futs.iter_mut().enumerate() {
            if let Some(fut) = f.as_mut() {
                match fut.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => {
                        out[i] = Some(v);
                        *f = None;
                    }
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    out.into_iter().map(|v| v.expect("joined")).collect()
}

/// Positions that repeat an earlier name: categories first, then
/// subcategories offset by the number of categories.
pub fn repeated(categories: &[String], subcategories: &[String]) -> Vec<usize> {
    nyxframe_forms::clashes(categories, subcategories)
        .into_iter()
        .map(|c| match c.kind {
            nyxframe_forms::Kind::Category => c.second,
            nyxframe_forms::Kind::Subcategory => categories.len() + c.second,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formats() {
        assert_eq!(compact(950.0), "950");
        assert_eq!(compact(1500.0), "1.5K");
        assert_eq!(compact(25000.0), "25K");
        assert_eq!(compact(2_500_000.0), "2.5M");
        assert_eq!(bytes(3.0 * 1024.0 * 1024.0), "3.0 MB");
        assert_eq!(human(500.0), "1 KB");
        assert_eq!(initials("  @nyx"), "N");
        assert_eq!(initials(""), "?");
    }
}
