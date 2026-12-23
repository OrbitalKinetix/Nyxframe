//! The website (cinema layout), rendered by the server with maud. Pages call
//! the same query functions and handlers as the JSON API; the Rust browser
//! module (rust/web, WebAssembly) adds the interactive parts on top.

pub mod admin;
pub mod assets;
pub mod feeds;
pub mod info;
pub mod settings;
pub mod social;
pub mod studio;

use crate::app::{is_site_owner, uid};
use crate::db::{J, Sql};
use crate::http::{R, Reply, Req};
use crate::media::{self, FROM_JOINS, decode_media_row, fetch_by_id, fetch_feed, finish_rows, select_cols_own};
use crate::routes::browse::{MediaFilter, query_media};
use crate::util::{cut, json_list, tobool};
use maud::{DOCTYPE, Markup, html};
use serde_json::{Value, json};

/// Calls a JSON API handler in-process as the same viewer and returns its
/// JSON body (Null on error), so pages render exactly what the API returns.
pub async fn api<F, Fut>(req: &Req, f: F, params: &[(&str, String)], query: &[(&str, String)]) -> Value
where
    F: FnOnce(Req) -> Fut,
    Fut: std::future::Future<Output = R<Reply>>,
{
    let sub = Req {
        app: req.app.clone(),
        method: axum::http::Method::GET,
        path: req.path.clone(),
        query: query.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        params: params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        headers: req.headers.clone(),
        cookies: req.cookies.clone(),
        raw_body: Default::default(),
        json: json!({}),
        form: Default::default(),
        files: vec![],
        client_ip: req.client_ip.clone(),
    };
    match f(sub).await {
        Ok(Reply { payload: crate::http::Payload::Json(v), status, .. }) if status < 400 => v,
        _ => Value::Null,
    }
}

/// Signed-out page cache: public pages are the same for every anonymous
/// visitor, so the rendered HTML is reused. Fresh for `ttl`; after that
/// (or after any write) it is served stale, at once, for up to 10 minutes
/// while ONE background render replaces it, so signed-out visitors almost
/// never wait on a cold render (/ took ~90 ms cold, <1 ms cached). Anyone
/// with a session (or an API key) always gets a fresh, personal page.
struct CachedPage {
    at: std::time::Instant,
    html: String,
    refreshing: bool,
    dirty: bool,
}

static PAGE_CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, CachedPage>>> = std::sync::LazyLock::new(Default::default);
const STALE_MAX: std::time::Duration = std::time::Duration::from_secs(600);

/// After a write anywhere on the site: every cached page re-renders on its
/// next visit (the visitor still gets the cached copy right away).
pub fn mark_pages_stale() {
    for p in PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner()).values_mut() {
        p.dirty = true;
    }
}

/// A signed-out GET for `path` made by the server itself (background
/// refreshes, startup warm-up). Keeps the visitor's non-identifying headers
/// (Host, Accept-Language...) so absolute URLs render the same.
pub(crate) fn anon_request(app: crate::app::AppRef, path: &str, query: std::collections::HashMap<String, String>, params: std::collections::HashMap<String, String>, headers: &axum::http::HeaderMap) -> Req {
    let mut headers = headers.clone();
    for h in ["cookie", "authorization", "sec-purpose", "purpose", "x-moz", "if-none-match"] {
        headers.remove(h);
    }
    Req {
        app,
        method: axum::http::Method::GET,
        path: path.to_string(),
        query,
        params,
        headers,
        cookies: Default::default(),
        raw_body: Default::default(),
        json: json!({}),
        form: Default::default(),
        files: vec![],
        client_ip: "127.0.0.1".into(),
    }
}

fn store_page(key: String, html: String, ttl: std::time::Duration) {
    let mut c = PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 500 {
        c.retain(|_, p| p.at.elapsed() < ttl);
    }
    c.insert(key, CachedPage { at: std::time::Instant::now(), html, refreshing: false, dirty: false });
}

pub async fn anon_cached<F, Fut>(req: Req, ttl_secs: u64, f: F) -> R<Reply>
where
    F: Fn(Req) -> Fut + Copy + Send + 'static,
    Fut: std::future::Future<Output = R<Reply>> + Send + 'static,
{
    let signed = req.cookies.get(crate::app::SESSION_COOKIE).is_some_and(|c| !c.is_empty()) || req.header("authorization").is_some();
    if signed || req.method != axum::http::Method::GET {
        return f(req).await;
    }
    let mut q: Vec<String> = req.query.iter().map(|(k, v)| format!("{k}={v}")).collect();
    q.sort();
    let key = format!("{}?{}", req.path, q.join("&"));
    let ttl = std::time::Duration::from_secs(ttl_secs);
    let hit = {
        let mut c = PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        match c.get_mut(&key) {
            Some(p) if !p.dirty && p.at.elapsed() < ttl => Some((p.html.clone(), "hit", false)),
            Some(p) if p.at.elapsed() < STALE_MAX => {
                let start = !p.refreshing;
                p.refreshing = true;
                Some((p.html.clone(), "stale", start))
            }
            _ => None,
        }
    };
    if let Some((html, how, refresh)) = hit {
        if refresh {
            let sub = anon_request(req.app.clone(), &req.path, req.query.clone(), req.params.clone(), &req.headers);
            let key = key.clone();
            tokio::spawn(async move {
                match f(sub).await {
                    Ok(Reply { status: 200, payload: crate::http::Payload::Html(h), .. }) => store_page(key, h, ttl),
                    // Gone (deleted post, renamed user...): next visitor renders it.
                    _ => {
                        PAGE_CACHE.lock().unwrap_or_else(|e| e.into_inner()).remove(&key);
                    }
                }
            });
        }
        return Ok(Reply::html(html).header("Cache-Control", page_cache_control(&req)).header("X-Nyx-Cache", how));
    }
    let r = f(req).await?;
    if r.status == 200 {
        if let crate::http::Payload::Html(h) = &r.payload {
            store_page(key, h.clone(), ttl);
        }
    }
    Ok(r.header("X-Nyx-Cache", "miss"))
}

/// Renders the busiest signed-out pages once at startup, so the first
/// visitors after a deploy don't pay for cold renders.
pub async fn warm_public(app: crate::app::AppRef) {
    let h = axum::http::HeaderMap::new();
    let none = std::collections::HashMap::new;
    let _ = home_c(anon_request(app.clone(), "/", none(), none(), &h)).await;
    let _ = browse_c(anon_request(app.clone(), "/browse", none(), none(), &h)).await;
    let _ = trending_c(anon_request(app.clone(), "/trending", none(), none(), &h)).await;
}

pub async fn home_c(req: Req) -> R<Reply> {
    anon_cached(req, 20, home).await
}
pub async fn browse_c(req: Req) -> R<Reply> {
    anon_cached(req, 20, browse).await
}
pub async fn trending_c(req: Req) -> R<Reply> {
    anon_cached(req, 30, trending).await
}
pub async fn category_c(req: Req) -> R<Reply> {
    anon_cached(req, 20, category).await
}
pub async fn profile_c(req: Req) -> R<Reply> {
    anon_cached(req, 20, profile).await
}
pub async fn search_c(req: Req) -> R<Reply> {
    anon_cached(req, 20, search).await
}

/// Page data for the browser module, embedded as JSON (escaped so it can't close the tag).
pub fn boot(v: &Value) -> Markup {
    let raw = v.to_string().replace("</", "<\\/");
    html! { script #boot type="application/json" { (maud::PreEscaped(raw)) } }
}

// ---- small formatting helpers ------------------------------------------------------------------
pub(crate) fn s(v: &Value, k: &str) -> String {
    v.s(k).unwrap_or_default()
}

pub(crate) fn compact(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

pub(crate) fn ago(ts: &str) -> String {
    let t = chrono::NaiveDateTime::parse_from_str(&cut(ts, 19), "%Y-%m-%dT%H:%M:%S").or_else(|_| chrono::NaiveDateTime::parse_from_str(&cut(ts, 19), "%Y-%m-%d %H:%M:%S"));
    let Ok(t) = t else { return String::new() };
    let secs = (chrono::Utc::now().naive_utc() - t).num_seconds().max(0);
    match secs {
        s if s < 3600 => format!("{}m ago", (s / 60).max(1)),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s if s < 86400 * 30 => format!("{}d ago", s / 86400),
        s if s < 86400 * 365 => format!("{}mo ago", s / (86400 * 30)),
        s => format!("{}y ago", s / (86400 * 365)),
    }
}

pub(crate) fn title_of(m: &Value) -> String {
    m.s("title").filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled".into())
}

pub(crate) fn initials(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())
}

pub(crate) fn big(url: &str, w: &str) -> String {
    url.replacen("w=640", &format!("w={w}"), 1)
}

pub(crate) fn icon(name: &str) -> Markup {
    let d = match name {
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14Zm9 16-4.35-4.35",
        "play" => "M7 4v16l13-8z",
        "heart" => "M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10Z",
        "bookmark" => "M6 4h12v16l-6-4-6 4z",
        "download" => "M12 4v11m0 0-4-4m4 4 4-4M5 20h14",
        "upload" => "M12 20V9m0 0-4 4m4-4 4 4M5 4h14",
        "link" => "M10 14a4 4 0 0 0 5.66 0l3-3a4 4 0 0 0-5.66-5.66l-1 1M14 10a4 4 0 0 0-5.66 0l-3 3a4 4 0 0 0 5.66 5.66l1-1",
        "home" => "M4 11 12 4l8 7v9h-5v-6H9v6H4z",
        "grid" => "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
        "library" => "M5 4v16M10 4v16M15 5l4 15",
        "info" => "M12 8h.01M11 12h1v5h1M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z",
        "bell" => "M6 16V11a6 6 0 1 1 12 0v5l2 2H4zM10 20a2 2 0 0 0 4 0",
        "chat" => "M4 5h16v11H9l-5 4z",
        "users" => "M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM2 21a7 7 0 0 1 14 0M16 3.5a4 4 0 0 1 0 7.5M18 14a6 6 0 0 1 4 7",
        "folder" => "M3 6h6l2 2h10v11H3z",
        "gear" => "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM19 12l2-1-1-3-2 .2-1.3-1.3L17 5l-3-1-1 2h-2L10 4 7 5l.3 2L6 8.3 4 8l-1 3 2 1v1.5L3 15l1 3 2-.2L7.3 19 7 21l3 1 1-2h2l1 2 3-1-.3-2 1.3-1.3 2 .3 1-3-2-1z",
        "film" => "M4 4h16v16H4zM8 4v16M16 4v16M4 9h4M4 15h4M16 9h4M16 15h4",
        "shield" => "M12 3 5 6v6c0 4 3 7.5 7 9 4-1.5 7-5 7-9V6z",
        "key" => "M14 10a4 4 0 1 0-3.5 4M10.5 14 4 20.5M7 17.5l2 2M9 15.5l2 2",
        "plus" => "M12 5v14M5 12h14",
        "trash" => "M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13",
        "x" => "M6 6l12 12M18 6 6 18",
        "check" => "M5 12l5 5L20 7",
        "edit" => "M4 20h4L19 9l-4-4L4 16zM14 6l4 4",
        "eye" => "M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12ZM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6Z",
        "send" => "M4 12 20 4l-6 16-3-7z",
        "spark" => "M12 3v4M12 17v4M3 12h4M17 12h4M6 6l2.5 2.5M15.5 15.5 18 18M6 18l2.5-2.5M15.5 8.5 18 6",
        "camera" => "M4 8h3l2-3h6l2 3h3v11H4zM12 17a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z",
        "chart" => "M4 20V10M10 20V4M16 20v-7M22 20H2",
        "sparkle" => "M12 3l1.8 5.2L19 10l-5.2 1.8L12 17l-1.8-5.2L5 10l5.2-1.8zM19 16l.7 2 2 .7-2 .7-.7 2-.7-2-2-.7 2-.7z",
        "moon" => "M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5Z",
        "share" => "M4 12v7h16v-7M12 3v12M12 3 8 7M12 3l4 4",
        "scissors" => "M6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM8.1 7.5 20 18M8.1 16.5 20 6",
        "code" => "M8 8l-4 4 4 4M16 8l4 4-4 4M14 5l-4 14",
        "party" => "M4 20 9 7l8 8zM14 4c1 1 1 2.5 0 3.5M18 8c1-1 2.5-1 3.5 0M17 3l.5 1.5M20 5.5l1.5.5",
        "clock" => "M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18ZM12 7v5l3 2",
        "devices" => "M3 5h13v9H3zM7 18h5M9.5 14v4M18 8h3v11h-3z",
        "handoff" => "M4 6h10v8H4zM14 10h6M17 7l3 3-3 3M8 18h2",
        _ => "",
    };
    html! { svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" { path d=(d) {} } }
}

// ---- layout ------------------------------------------------------------------------------------
pub(crate) struct Head {
    pub title: String,
    pub description: Option<String>,
    pub image: Option<String>,
}

impl Head {
    pub fn t(title: &str) -> Self {
        Head { title: title.into(), description: None, image: None }
    }
}

const SPECULATION_RULES: &str = r#"{"prefetch":[{"where":{"and":[{"href_matches":"/*"},{"not":{"href_matches":["/api/*","/logout*","/login*","/upload*","/settings*","/admin*","/studio*","/messages*","/notifications*","/feed*","/site/*"]}},{"not":{"selector_matches":"[data-no-prefetch], [download], [target=_blank]"}}]},"eagerness":"moderate"}]}"#;

pub(crate) fn layout(req: &Req, user: Option<&Value>, active: &str, head: Head, body: Markup) -> Reply {
    layout_with(req, user, active, head, None, body)
}

/// `layout` with extra `<head>` tags (oEmbed discovery, og:video).
pub(crate) fn layout_with(req: &Req, user: Option<&Value>, active: &str, head: Head, extra_head: Option<Markup>, body: Markup) -> Reply {
    let nav = [("/", "Home"), ("/browse", "Browse"), ("/channels", "Channels"), ("/trending", "Trending"), ("/library", "My Library"), ("/other-projects", "Apps")];
    // The viewer's look (nyxframe_forms::look — the same code the
    // Appearance editor previews with) rendered straight into the page, so
    // there is no flash and no script involved.
    let prefs = user.map(|u| &u["user_settings"]);
    let look = prefs.map(|p| nyxframe_forms::look::site(&crate::user_settings::lookup(p))).unwrap_or_default();
    let la = |name: &str| look.attrs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.clone());
    // Day and night: light 07:00-19:00 and dark otherwise, in the viewer's own time.
    let theme = match prefs.and_then(|p| p["theme_schedule"].as_str()) {
        Some("night") => {
            let tz = prefs.and_then(|p| p["tz_offset_min"].as_i64()).unwrap_or(0);
            let hour = (crate::util::now() + tz * 60).rem_euclid(86_400) / 3600;
            Some(if (7..19).contains(&hour) { "light".to_string() } else { "dark".to_string() })
        }
        _ => la("data-theme"),
    };
    let pref_off = |k: &str| prefs.is_some_and(|p| p[k].as_bool() == Some(false));
    // Personal CSS: only ever added to the owner's own pages.
    let own_css = prefs.and_then(|p| p["custom_css"].as_str()).map(str::trim).filter(|c| !c.is_empty()).map(|c| c.replace("</", "<\\/"));
    let page = html! {
        (DOCTYPE)
        html lang="en" data-theme=[theme.clone()] data-density=[la("data-density")] data-layout=[la("data-layout")] data-gap=[la("data-gap")] data-ratio=[la("data-ratio")]
            data-hover=[la("data-hover")] data-info=[la("data-info")] data-border=[la("data-border")] data-font=[la("data-font")] data-motion=[la("data-motion")]
            data-blur-video=[la("data-blur-video")] data-tint=[la("data-tint")]
            data-material=[la("data-material")] data-text=[la("data-text")] data-lines=[la("data-lines")] data-read=[la("data-read")] data-focus=[la("data-focus")]
            data-ambient=[la("data-ambient")] data-vision=[la("data-vision")] data-radius=[la("data-radius")] data-tlines=[la("data-tlines")] data-pskin=[la("data-pskin")]
            data-pbar=[la("data-pbar")] data-logo=[la("data-logo")] data-calm=[la("data-calm")] data-studio=[la("data-studio")] data-wall=[la("data-wall")] {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                @match theme.as_deref() {
                    Some("light") => { meta name="theme-color" content="#f6f7fb"; }
                    Some("system") => { meta name="theme-color" media="(prefers-color-scheme: light)" content="#f6f7fb"; meta name="theme-color" media="(prefers-color-scheme: dark)" content="#07080c"; }
                    _ => { meta name="theme-color" content="#07080c"; }
                }
                title { (head.title) " · Nyxframe" }
                @if let Some(d) = &head.description { meta name="description" content=(d); meta property="og:description" content=(d); }
                meta property="og:title" content=(head.title);
                meta property="og:site_name" content="Nyxframe";
                meta property="og:type" content="website";
                meta property="og:url" content=(format!("{}{}", req.origin(), req.path));
                @if let Some(i) = &head.image { meta property="og:image" content=(i); meta name="twitter:card" content="summary_large_image"; }
                @if let Some(x) = &extra_head { (x) }
                link rel="icon" href=(assets::url("favicon.svg")) type="image/svg+xml";
                link rel="alternate icon" href=(assets::url("favicon.ico")) sizes="16x16 32x32 48x48";
                link rel="manifest" href="/manifest.webmanifest";
                link rel="apple-touch-icon" href=(assets::url("apple-touch-icon.png"));
                link rel="preload" as="font" type="font/woff2" crossorigin href=(assets::url("inter.woff2"));
                link rel="stylesheet" href=(assets::url("site.css"));
                // Instant navigation: Chromium fetches a page when the pointer
                // rests on its link (the browser module does the same for other browsers).
                script type="speculationrules" { (maud::PreEscaped(SPECULATION_RULES)) }
                @if !look.vars.is_empty() { style #look { (maud::PreEscaped(format!(":root{{{}}}", look.declarations()))) } }
                @if let Some(c) = &own_css { style #own-css { (maud::PreEscaped(c)) } }
            }
            body data-signed-in=[user.map(|_| "1")] data-user-id=[user.and_then(|u| u.i("id"))] data-previews=[(pref_off("autoplay_previews") || prefs.is_some_and(|p| p["calm_mode"].as_bool() == Some(true))).then_some("0")] data-muted-previews=[pref_off("muted_previews").then_some("0")] data-new-tab=[prefs.filter(|p| p["open_original_in_new_tab"].as_bool() == Some(true)).map(|_| "1")] {
                header.top {
                    a.brand href="/" { "NYX" b { "FRAME" } }
                    nav.nav {
                        @for (href, label) in nav {
                            a.on[active == href] href=(href) { (label) }
                        }
                    }
                    span.spacer {}
                    form.search action="/search" {
                        (icon("search"))
                        input name="q" placeholder="Search titles, tags, people" value=(req.q("q").unwrap_or_default()) autocomplete="off";
                        kbd.kbd-hint title="Quick jump" { "Ctrl K" }
                    }
                    @match user {
                        Some(u) => {
                            a.btn href="/upload" { (icon("upload")) "Upload" }
                            a.iconbtn href="/messages" aria-label="Messages" title="Messages" { (icon("chat")) span.dot #msg-dot hidden {} }
                            div.menu.bell {
                                button.iconbtn aria-label="Notifications" title="Notifications" { (icon("bell")) span.dot #bell-dot hidden {} }
                                div.panel #bell-panel { div.panel-head { b { "Notifications" } button.link data-read-all { "Mark all read" } } div #bell-list { p.dim { "Loading…" } } a.panel-foot href="/notifications" { "See all" } }
                            }
                            div.menu {
                                @if let Some(av) = u.s("avatar_url") { img.avatar src=(av) alt="" tabindex="0"; }
                                @else { button.avatar { (initials(&s(u, "username"))) } }
                                div {
                                    div.menu-id { b { (u.s("display_name").unwrap_or_else(|| s(u, "username"))) } span { "@" (s(u, "username")) } }
                                    a href=(format!("/users/{}", s(u, "username"))) { (icon("eye")) "Your channel" }
                                    a href="/studio" { (icon("film")) "Studio" }
                                    a href="/collections" { (icon("folder")) "Collections" }
                                    a href="/other-projects" { (icon("download")) "Apps" }
                                    @if crate::downloader::allowed(u) { a href="/downloader" { (icon("download")) "Downloader" } }
                                    a href="/friends" { (icon("users")) "Friends" }
                                    a href="/messages" { (icon("chat")) "Messages" }
                                    a href="/settings" { (icon("gear")) "Settings" }
                                    a href="/profiles" data-no-prefetch { (icon("users")) "Switch profile" }
                                    button data-accounts { (icon("users")) "Switch account" }
                                    @if is_site_owner(u) { a href="/admin" { (icon("shield")) "Admin" } }
                                    hr;
                                    button data-logout { "Sign out" }
                                }
                            }
                        }
                        None => { a.btn.primary href=(format!("/login?next={}", urlencoding::encode(&req.path))) { "Sign in" } }
                    }
                }
                (body)
                nav.tabbar {
                    a.on[active == "/"] href="/" { (icon("home")) "Home" }
                    a.on[active == "/browse"] href="/browse" { (icon("grid")) "Browse" }
                    a.on[active == "search"] href="/search" { (icon("search")) "Search" }
                    a.on[active == "/library"] href="/library" { (icon("library")) "Library" }
                    @if user.is_some() { a.on[active == "/studio"] href="/studio" { (icon("film")) "Studio" } }
                    @else { a href="/login" { (icon("eye")) "Sign in" } }
                }
                footer {
                    span { "Nyxframe" }
                    a href="/users" { "People" }
                    a href="/status" { "Status" }
                    a href="/other-projects" { "Apps" }
                    a href="/api-docs" { "API" }
                    a href="/constellation" { "Constellations" }
                    a href="/night-gallery" data-no-prefetch { "Night Gallery" }
                    a href="/feed.xml" { "RSS" }
                }
                (assets::web_boot_for(assets::needs_members(&req.path)))
            }
        }
    };
    // A prefetched page may be reused for 10 s: Chromium keeps speculation
    // prefetches in its own cache, but Firefox/Safari (the module's hover
    // prefetch) only get the click from the HTTP cache.
    // The same preloads as a Link header: Cloudflare turns it into a 103
    // Early Hint, so the browser starts on the CSS, the browser module and
    // the page's picture while the page itself is still being made.
    let mut links = assets::early_links(assets::needs_members(&req.path));
    let origin = req.origin();
    if let Some(i) = head.image.as_deref().map(|i| i.strip_prefix(origin.trim_end_matches('/')).unwrap_or(i)).filter(|i| i.starts_with('/') && !i.ends_with("/card.png") && !i.contains(['<', '>', ',', ';', ' '])) {
        links.push_str(&format!(", <{i}>; rel=preload; as=image"));
    }
    Reply::html(page.into_string()).header("Cache-Control", page_cache_control(req)).header("Link", links)
}

fn page_cache_control(req: &Req) -> &'static str {
    if is_prefetch(req) { "private, max-age=10" } else { "private, no-cache" }
}

/// A speculative load: Chromium's speculation rules and `<link
/// rel=prefetch>` send `Sec-Purpose: prefetch`; older Firefox sends
/// `X-Moz: prefetch`.
pub(crate) fn is_prefetch(req: &Req) -> bool {
    req.header("sec-purpose").is_some_and(|v| v.contains("prefetch")) || req.header("x-moz").is_some_and(|v| v.contains("prefetch")) || req.header("purpose").is_some_and(|v| v.contains("prefetch"))
}

pub(crate) async fn signed_in(req: &Req) -> Option<Value> {
    let id = req.viewer().await?;
    req.app.get_user(id).await.map(|u| req.with_user_urls(u))
}

// ---- cards / rows ------------------------------------------------------------------------------
pub(crate) fn card(m: &Value, tall: bool, progress: Option<f64>) -> Markup {
    let id = m.i("id").unwrap_or(0);
    let locked = tobool(m.get("locked"));
    let video = m.s("media_kind").as_deref() == Some("video");
    let img = if tall { m.s("preview_url").or(m.s("thumb_url")) } else { m.s("thumb_url").or(m.s("preview_url")) };
    let who = m.s("display_name").or(m.s("username")).unwrap_or_default();
    // Hover previews stream the 480p rendition (same access token as the file).
    let preview = (video && !locked).then(|| format!("/api/media/{id}/hls/480p/playlist.m3u8{}", m.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default()));
    html! {
        // data-id / data-video: the page module paints watch progress (one
        // batch request per page), the scrub preview and the card menu.
        a.card href=(format!("/media/{id}")) data-preview=[preview] data-id=(id) data-creator=[m.i("user_id")] data-video=[(video && !locked).then_some("1")] data-t=[m.s("created_at")] {
            div.poster.locked[locked] style=[m.s("dominant_color").as_deref().and_then(nyxframe_forms::safe_hex_color).map(|c| format!("background:{c}"))] {
                @if let Some(src) = &img { img src=(src) srcset=[(!tall).then(|| nyxframe_forms::thumb_srcset(src)).flatten()] sizes=[(!tall).then_some(nyxframe_forms::THUMB_SIZES)] alt="" loading="lazy" decoding="async"; }
                @if locked { div.lock { "18+" } }
                @if video { span.badge.play { "▶" } }
                @if let Some(p) = progress { div.bar style=(format!("width:{:.0}%", (p * 100.0).clamp(2.0, 100.0))) {} }
            }
            div.t { (title_of(m)) }
            div.s { (who) span.vc { " · " (compact(m.i("views").unwrap_or(0))) " views" } }
        }
    }
}

pub(crate) fn row(title: &str, more: Option<&str>, items: &[Value], tall: bool) -> Markup {
    if items.is_empty() {
        return html! {};
    }
    html! {
        section.row {
            div.row-head { h2 { (title) } @if let Some(m) = more { a href=(m) { "See all →" } } }
            div.strip {
                button.arrow.l aria-label="Scroll left" { "‹" }
                div.track.tall[tall] { @for m in items { (card(m, tall, m.f("watch_progress"))) } }
                button.arrow.r aria-label="Scroll right" { "›" }
            }
        }
    }
}

pub(crate) fn grid(items: &[Value]) -> Markup {
    if items.is_empty() {
        return html! { div.empty { "Nothing here yet." } };
    }
    html! { div.grid { @for m in items { (card(m, false, None)) } } }
}

pub(crate) const RECENT: &str = "m.pinned_at DESC NULLS LAST, m.created_at DESC";
pub(crate) const HOT: &str = "(m.views + (SELECT COUNT(DISTINCT lk.user_id) FROM media_likes lk WHERE lk.media_id = m.id) * 3 + (SELECT COUNT(*) FROM media_comments cmc WHERE cmc.media_id = m.id) * 2) DESC, m.created_at DESC";

pub(crate) async fn continue_rows(req: &Req, uid_: i64) -> Vec<Value> {
    let adult = req.app.viewer_adult_allowed(Some(uid_)).await;
    let profile = crate::watch::profiles::active(&req.app, Some(uid_)).await;
    let prog = req
        .app
        .db
        .all(
            "SELECT wp.media_id, wp.position_seconds, wp.duration_seconds FROM media_watch_progress wp JOIN media_items m ON m.id = wp.media_id AND m.deleted_at IS NULL \
             WHERE wp.user_id=$1 AND wp.profile_id=$2 AND (m.is_adult=false OR $3) ORDER BY wp.updated_at DESC LIMIT 12",
            &[uid_.into(), profile.id.into(), adult.into()],
        )
        .await;
    // One query per post, run together rather than one after another.
    let items = futures_util::future::join_all(prog.iter().map(|p| fetch_by_id(req, p.i("media_id").unwrap_or(0), Some(uid_)))).await;
    let mut out = vec![];
    for (p, it) in prog.into_iter().zip(items) {
        if let Some(mut it) = it {
            decode_media_row(req, &mut it, adult);
            if let (Some(pos), Some(d)) = (p.f("position_seconds"), p.f("duration_seconds").filter(|d| *d > 0.0)) {
                it["watch_progress"] = json!(pos / d);
            }
            out.push(it);
        }
    }
    out
}

/// The viewer's saved searches pinned to Home, each as a row (one query each, run together).
pub(crate) async fn pinned_rows(req: &Req, v: i64) -> Vec<(String, String, Vec<Value>)> {
    let pins = crate::routes::notify::pinned_searches(&req.app, v).await;
    if pins.is_empty() {
        return Vec::new();
    }
    let adult = req.app.viewer_adult_allowed(Some(v)).await;
    let rows = futures_util::future::join_all(pins.iter().map(|(_, _, f)| {
        let mf = MediaFilter::from_json(f);
        async move { query_media(req, Some(v), adult, &mf, 18, 0).await.map(|(r, _)| r).unwrap_or_default() }
    }))
    .await;
    pins.into_iter().zip(rows).map(|((n, l, _), r)| (n, l, r)).collect()
}

// ---- home ----------------------------------------------------------------------------------------
pub async fn home(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    // Start page: opening the site (typed, bookmarked or the app icon) lands
    // where the viewer chose; links inside the site and /?home still show Home.
    if let Some(u) = &user {
        let to = match u["user_settings"]["start_page"].as_str() {
            Some("following") => Some("/following"),
            Some("library") => Some("/library"),
            Some("browse") => Some("/browse"),
            _ => None,
        };
        let fresh = req.header("sec-fetch-site") == Some("none") && !req.query.contains_key("home");
        if let (Some(to), true) = (to, fresh) {
            return Ok(Reply::redirect(to).header("cache-control", "no-store"));
        }
    }
    let viewer = user.as_ref().map(uid);
    // Every row is an independent query: run them together.
    let cats_sql = format!(
        "SELECT c.id, c.name, COUNT(m.id) AS n FROM categories c JOIN {} cl ON cl.category_id=c.id \
         JOIN media_items m ON m.id=cl.media_id AND m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false GROUP BY c.id HAVING COUNT(m.id) >= 4 ORDER BY n DESC LIMIT 6",
        crate::media::CATEGORY_LINKS
    );
    let cats_q = req.app.db.cached(&cats_sql, std::time::Duration::from_secs(60));
    let personal = async {
        match viewer {
            Some(v) => {
                let (fy, cont, pinned) = tokio::join!(
                    fetch_feed(&req, viewer, move |q| Some(format!("m.user_id IN (SELECT followed_id FROM user_follows WHERE follower_id={})", q.bind(v))), RECENT, 18, 0),
                    continue_rows(&req, v),
                    pinned_rows(&req, v)
                );
                (cont, fy.unwrap_or_default(), pinned)
            }
            None => (vec![], vec![], vec![]),
        }
    };
    let premieres_q = crate::watch::premieres::upcoming(&req.app, 12);
    let reencodes_q = crate::media::fetch_reencodes(&req, viewer);
    let ((week, fresh, videos, all_time, cats, (cont, for_you, pinned)), premieres, reencodes) = tokio::join!(async { tokio::join!(
        fetch_feed(&req, viewer, |q| Some(format!("m.created_at > now() - ({} || ' days')::interval", q.bind("14"))), HOT, 18, 0),
        fetch_feed(&req, viewer, |_| None, RECENT, 20, 0),
        fetch_feed(&req, viewer, |_| Some("m.media_kind='video'".into()), RECENT, 18, 0),
        fetch_feed(&req, viewer, |_| None, "m.views DESC, m.created_at DESC", 18, 0),
        cats_q,
        personal
    ) }, premieres_q, reencodes_q);
    let reencodes = reencodes.unwrap_or_default();
    let (week, fresh, videos, all_time) = (week.unwrap_or_default(), fresh.unwrap_or_default(), videos.unwrap_or_default(), all_time.unwrap_or_default());
    let hero = week.iter().chain(fresh.iter()).find(|m| m.s("media_kind").as_deref() == Some("video") && !tobool(m.get("locked"))).or_else(|| week.first()).or_else(|| fresh.first()).cloned();
    let cat_rows: Vec<(String, i64, Vec<Value>)> = futures_util::future::join_all(cats.iter().map(|c| {
        let cid = c.i("id").unwrap_or(0);
        let name = s(c, "name");
        let req = &req;
        async move { (name, cid, fetch_feed(req, viewer, move |q| Some(crate::media::in_category(&q.bind(cid))), RECENT, 18, 0).await.unwrap_or_default()) }
    }))
    .await;
    let body = html! {
        @if let Some(h) = &hero {
            @let id = h.i("id").unwrap_or(0);
            @let video = h.s("media_kind").as_deref() == Some("video");
            @let bg = h.s("thumb_url").map(|t| big(&t, "1440")).unwrap_or_default();
            section.hero {
                @if video {
                    video.bg muted loop playsinline poster=(bg) data-stream=(format!("/api/media/{id}/hls/480p/playlist.m3u8{}", h.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default())) data-autoplay="1" {}
                } @else {
                    div.bg style=(format!("background-image:url('{bg}')")) {}
                }
                div.info {
                    div.kicker { "Featured this week" }
                    h1 { (title_of(h)) }
                    div.meta {
                        span { (h.s("display_name").or(h.s("username")).unwrap_or_default()) }
                        span.vc { (compact(h.i("views").unwrap_or(0))) " views" }
                        @if let Some(c) = h.s("category_name") { span { (c) } }
                    }
                    @if let Some(d) = h.s("description").filter(|d| !d.is_empty()) { p { (d) } }
                    div.actions {
                        a.btn.primary href=(format!("/media/{id}")) { (icon("play")) @if video { "Watch now" } @else { "View" } }
                        a.btn.ghost href=(format!("/media/{id}")) { (icon("info")) "More info" }
                    }
                }
            }
        }
        main.rows style=[hero.is_none().then_some("margin-top:90px")] {
            (row("Continue watching", Some("/library"), &cont, false))
            @for (name, link, items) in &pinned { (row(name, Some(link), items, false)) }
            // Videos being re-encoded leave their usual rows for this one
            // (empty, so not shown, when nothing is), and go back after.
            (row("Current Re-Encodes", None, &reencodes, false))
            (crate::watch::pages::premieres_row(&premieres))
            (row("Trending now", Some("/trending"), &week, false))
            (crate::community::panel(false))
            (row("From people you follow", Some("/following"), &for_you, false))
            (row("New arrivals", Some("/browse?sort=new"), &fresh, false))
            (row("Videos", Some("/browse?kind=video"), &videos, false))
            @for (name, cid, items) in &cat_rows { (row(name, Some(&format!("/category/{cid}")), items, false)) }
            (row("Most viewed", Some("/browse?sort=views"), &all_time, true))
        }
    };
    Ok(layout(&req, user.as_ref(), "/", Head { title: "Home".into(), description: Some("Watch and share videos and art on Nyxframe.".into()), image: hero.and_then(|h| h.s("thumb_url")) }, body))
}

// ---- watch ---------------------------------------------------------------------------------------
/// Something asking for a picture (an `<img>`, a CSS `url()`, an image
/// field on another site) rather than a page: its Accept names images and
/// not HTML.
fn wants_image(req: &Req) -> bool {
    let a = req.header("accept").unwrap_or("").to_ascii_lowercase();
    a.contains("image/") && !a.contains("text/html")
}

/// The post as an image: a redirect to its full-size picture (an image's
/// large preview, a video's poster). The link carries the post's access
/// key, so only someone who may see the post gets one. Serves
/// `/media/:id/image` and `/media/:id` when an image is asked for, so a
/// page link works anywhere an image link does.
pub async fn media_image(req: Req) -> R<Reply> {
    let Some(id) = req.p("media_id").parse::<i64>().ok() else { return Err(Reply::err(404, "Media not found.")) };
    let viewer = signed_in(&req).await.as_ref().map(uid);
    let item = fetch_by_id(&req, id, viewer).await;
    media::ensure_visible(&req, item.as_ref(), viewer).await?;
    let mut item = item.unwrap();
    let adult = req.app.viewer_adult_allowed(viewer).await;
    decode_media_row(&req, &mut item, adult);
    if item["locked"].as_bool() == Some(true) {
        return Err(Reply::err(403, "This post is 18+: sign in to Nyxframe with a verified age, or use its \"Copy image link\" link."));
    }
    let to = image_link(&item).ok_or_else(|| Reply::err(404, "This post has no image."))?;
    Ok(Reply::redirect(&to).status(302).header("Cache-Control", "private, max-age=300").header("Vary", "Accept, Cookie"))
}

/// A decoded post's full-size image URL (with its access key).
pub(crate) fn image_link(item: &Value) -> Option<String> {
    if item.s("media_kind").as_deref() == Some("image") {
        let p = item.s("preview_url")?;
        // GIFs link the file itself (animated); stills the large preview.
        Some(if p.contains("/preview.webp") { format!("{p}&size=detail") } else { p })
    } else {
        item.s("thumb_url").map(|t| t.replacen("w=640", "w=1440", 1))
    }
}

pub async fn watch(req: Req) -> R<Reply> {
    if wants_image(&req) {
        return media_image(req).await;
    }
    let Some(id) = req.p("media_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let item = fetch_by_id(&req, id, viewer).await;
    if media::ensure_visible(&req, item.as_ref(), viewer).await.is_err() {
        // A premiere that hasn't started: its countdown page.
        if let Some(p) = crate::watch::premieres::info(&req.app, id).await.filter(|p| p.until > 0.0 && (p.public || viewer == Some(p.user_id))) {
            return crate::watch::pages::premiere_countdown(&req, user.as_ref(), &p, item.as_ref()).await;
        }
        return not_found(&req).await;
    }
    let mut item = item.unwrap();
    let db = &req.app.db;
    let profile = crate::watch::profiles::active(&req.app, viewer).await;
    let is_video_post = item.s("media_kind").as_deref() == Some("video");
    let key = viewer.map(|v| format!("user:{v}")).unwrap_or_else(|| format!("ip:{}", req.client_ip));
    // Independent lookups: run them together.
    // A prefetch (hover / speculation rules) isn't a view: the page counts
    // it with POST /api/media/:id/view if it's really opened.
    let prefetch = is_prefetch(&req);
    let count_view = async {
        if prefetch {
            return;
        }
        if db.opt("INSERT INTO media_views (media_id, viewer_key) VALUES ($1, $2) ON CONFLICT (media_id, viewer_key) DO NOTHING RETURNING media_id", &[id.into(), key.into()]).await.is_some() {
            let _ = db.exec("UPDATE media_items SET views=views+1 WHERE id=$1", &[id.into()]).await;
        }
    };
    let comment_params = [id.into(), viewer.unwrap_or(0).to_string().into(), item.i("user_id").unwrap_or(0).into()];
    // Hearts, held comments and the pinned one (talk/comments.rs).
    let (cm_cols, cm_held) = crate::talk::comments::list_sql("$2", "$3");
    let comments_sql = format!(
        "SELECT cm.id, cm.body, cm.created_at, u.username, CASE WHEN u.public_profile THEN u.display_name ELSE u.username END AS display_name, \
           CASE WHEN u.public_profile THEN u.avatar_path ELSE NULL END AS avatar_path, u.id AS user_id{cm_cols} \
         FROM media_comments cm JOIN users u ON u.id = cm.user_id WHERE cm.media_id = $1 AND $2::text IS NOT NULL AND $3::bigint IS NOT NULL{cm_held} ORDER BY cm.created_at ASC LIMIT 80"
    );
    let comments_q = db.all(&comments_sql, &comment_params);
    let resume_q = async {
        match viewer {
            Some(v) => crate::watch::progress::resume(&req.app, v, profile.id, id).await,
            None => (0.0, false),
        }
    };
    // Up next: the viewer's queue first, then the next episode of a series.
    let queue_q = async {
        match viewer {
            Some(v) => {
                let next = crate::watch::queue::next_after(&req, v, profile.id, id).await;
                crate::watch::queue::consume(&req.app, v, profile.id, id).await;
                next
            }
            None => None,
        }
    };
    let series_q = async { if is_video_post { crate::watch::series::for_media(&req.app, id).await } else { Value::Null } };
    let auto_chapters_q = async { if is_video_post { crate::watch::chapters::load(&req.app, id).await } else { Vec::new() } };
    let is_image = item.s("media_kind").as_deref() == Some("image");
    let palette_params = [id.into()];
    let palette_q = db.opt("SELECT palette FROM media_items WHERE id=$1", &palette_params);
    let variants_q = async {
        if is_image { crate::nocturne::variants::for_post(&req, id, viewer, adult).await } else { Vec::new() }
    };
    let embeddable_q = crate::nocturne::embed::embeddable(&req, Some(&item));
    let similar_q = async {
        let mut v = crate::routes::media_actions::compute_similar(&req, id, &item, adult, 16, 0).await;
        crate::watch::hide::retain(&req.app, viewer, &mut v).await;
        v
    };
    let ((similar, (), comments, external, about, (resume, watched_before), palette_row, variants, embeddable), (queued_next, series, auto_chapters)) = tokio::join!(async { tokio::join!(
        similar_q,
        count_view,
        comments_q,
        crate::external_comments::load(&req.app, id),
        crate::external_comments::load_about(&req.app, id),
        resume_q,
        palette_q,
        variants_q,
        embeddable_q,
    ) }, async { tokio::join!(queue_q, series_q, auto_chapters_q) });
    let mut comments = comments;
    let (repost_count, my_repost) = if crate::talk::ready() {
        let pinned = db.opt("SELECT pinned_comment_id FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.i("pinned_comment_id"));
        crate::talk::comments::pin_first(&mut comments, pinned);
        tokio::join!(crate::talk::reposts::count(&req.app, id), crate::talk::reposts::mine(&req.app, viewer, id))
    } else {
        (0, None)
    };
    let is_owner = viewer.is_some() && viewer == item.i("user_id");
    // A premiere on now: everyone watches together in its room.
    let premiere_room = if is_video_post && req.q("party").is_none() { crate::watch::premieres::live_room(&req.app, id).await } else { None };
    let palette = palette_row.and_then(|r| r.s("palette")).map(|p| crate::nocturne::palette::decode(&p)).unwrap_or_default();
    // Clip links (?t=1:05&end=1:20) and watch parties (?party=CODE).
    let start_at = req.q("t").and_then(|t| nyxframe_player::clip::parse_time(&t));
    let clip = nyxframe_player::clip::range(req.q("t").as_deref(), req.q("end").as_deref(), None);
    let party = req.q("party").and_then(|c| nyxframe_player::party::normalize_code(&c)).or(premiere_room.clone());
    decode_media_row(&req, &mut item, adult);
    let ext_threads = external["comments"].as_array().cloned().unwrap_or_default();
    let own_desc = item.s("description").filter(|d| !d.trim().is_empty());
    let yt_desc = about.s("description").filter(|d| !d.trim().is_empty());
    let chapters: Vec<(f64, String)> = {
        let own = nyxframe_player::chapters::parse(own_desc.as_deref().unwrap_or(""));
        if !own.is_empty() {
            own.into_iter().map(|c| (c.start, c.title)).collect()
        } else {
            let yt: Vec<(f64, String)> = about["chapters"].as_array().into_iter().flatten().filter_map(|c| Some((c.get("start")?.as_f64()?, c.s("title")?))).collect();
            // Neither the uploader nor YouTube wrote any: the auto chapters.
            if yt.is_empty() { auto_chapters.iter().filter_map(|c| Some((c.get("start")?.as_f64()?, c.s("title")?))).collect() } else { yt }
        }
    };
    let auto_chaptered = own_desc.as_deref().is_none_or(|d| nyxframe_player::chapters::parse(d).is_empty()) && about["chapters"].as_array().is_none_or(|a| a.is_empty()) && !chapters.is_empty();
    let locked = tobool(item.get("locked"));
    let video = item.s("media_kind").as_deref() == Some("video");
    let qs = item.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default();
    let who = item.s("display_name").or(item.s("username")).unwrap_or_default();
    let tags = json_list(item.get("tags"));
    let poster = item.s("thumb_url").map(|t| big(&t, "1440"));
    let body = html! {
        @if prefetch { span #count-view hidden data-id=(id) {} }
        section.theatre {
            div.stage.image[!video || locked] {
                @if locked {
                    div.empty { "This post is marked 18+. " a.btn href="/settings" { "Verify your age" } " to view it." }
                } @else if video {
                    @let similar_next = similar.iter().find(|m| m.s("media_kind").as_deref() == Some("video") && !tobool(m.get("locked")));
                    @let episode_next = series["next"].as_i64().and_then(|n| similar.iter().find(|m| m.i("id") == Some(n)).map(|m| json!({ "href": format!("/media/{n}"), "title": title_of(m), "thumb": m.s("thumb_url") })).or_else(|| Some(json!({ "href": format!("/media/{n}"), "title": format!("Episode {}", series["episode"].as_i64().unwrap_or(0) + 1), "thumb": format!("/api/media/{n}/thumb.webp?w=640") }))));
                    @let next_card = queued_next.as_ref().map(|n| json!({ "href": format!("/media/{}", n.i("id").unwrap_or(0)), "title": title_of(n), "thumb": n.s("thumb_url"), "why": "queue" }))
                        .or(episode_next.map(|mut e| { e["why"] = json!("episode"); e }))
                        .or_else(|| similar_next.map(|n| json!({ "href": format!("/media/{}", n.i("id").unwrap_or(0)), "title": title_of(n), "thumb": n.s("thumb_url"), "why": "similar" })));
                    @let cfg = json!({
                        "id": id, "qs": qs, "poster": poster, "resume": resume, "watched": watched_before, "start": start_at, "title": title_of(&item), "creator": who, "creatorId": item.i("user_id"),
                        "series": if series.is_null() { None } else { Some(&series) }, "profile": profile.id, "premiere": premiere_room.is_some(),
                        "direct": item.s("url").map(|u| crate::mp4sync::direct_url(&u)), "directPlay": tobool(item.get("direct_play")), "signedIn": viewer.is_some(), "reencoding": crate::squeeze::reencoding(id),
                        "next": if party.is_some() || clip.is_some() { None } else { next_card },
                        "clip": clip.map(|c| [c.start, c.end]), "party": party,
                        "downloads": tobool(item.get("downloads_enabled")) || (viewer.is_some() && viewer == item.i("user_id")),
                        "keys": user.as_ref().map(|u| u["user_settings"]["player_keys"].clone()).filter(|k| k.as_object().is_some_and(|o| !o.is_empty())),
                        "lowPower": user.as_ref().is_some_and(|u| u["user_settings"]["player_low_power"].as_bool() == Some(true)),
                    });
                    div #nyx-player data-config=(cfg.to_string()) {
                        @if let Some(p) = &poster { img.poster-fallback src=(p) alt=""; }
                    }
                } @else {
                    img #stage-image src=(item.s("preview_url").map(|p| crate::util::append_query(&p, "size", "detail")).unwrap_or_default()) alt=(title_of(&item)) data-full=[item.s("url")] title="Click to view full size";
                }
            }
        }
        @if video && !locked { div.scenes #scene-strip hidden { div.scenes-head { b { "Scenes" } span.dim { "found from the preview frames" } } div.scenes-row {} } }
        div.watch {
            div {
                h1 { (title_of(&item)) }
                div.byline {
                    a.who href=(format!("/users/{}", s(&item, "username"))) {
                        @if let Some(av) = item.s("user_avatar_url") { img.avatar src=(av) alt=""; } @else { span.avatar { (initials(&who)) } }
                        div { b { (who) } span { (ago(&s(&item, "created_at"))) } }
                    }
                    button.btn.on[tobool(item.get("liked_by_me"))] data-toggle="like" data-id=(id) { (icon("heart")) span data-count { (item.i("like_count").unwrap_or(0)) } }
                    button.btn.on[tobool(item.get("bookmarked_by_me"))] data-toggle="bookmark" data-id=(id) { (icon("bookmark")) "Save" }
                    @if crate::talk::ready() && !is_owner && !locked && item.s("visibility").as_deref() == Some("public") {
                        @if my_repost.is_some() {
                            button.btn.on data-api=(format!("/api/media/{id}/repost")) data-method="DELETE" data-reload title="Undo repost" { (icon("share")) "Reposted" @if repost_count > 0 { " · " (repost_count) } }
                        } @else {
                            button.btn data-api=(format!("/api/media/{id}/repost")) data-prompt="Add a note (optional)" data-key="note" data-done="Reposted to your channel" data-reload title="Repost to your channel" { (icon("share")) "Repost" @if repost_count > 0 { " · " (repost_count) } }
                        }
                    }
                    div.menu.collect { button.btn data-collect=(id) { (icon("folder")) "Collect" } div.panel {} }
                    @if !locked {
                        div.menu.share {
                            button.btn data-share-menu { (icon("share")) "Share" }
                            div.panel {
                                button data-share="link" data-id=(id) { (icon("link")) "Copy link" }
                                @if video {
                                    button data-share="time" data-id=(id) { (icon("clock")) "Copy link at this moment" }
                                    button data-share="clip" data-id=(id) { (icon("scissors")) "Make a clip…" }
                                    button data-share="party" data-id=(id) { (icon("party")) "Start a watch party" }
                                    button data-share="handoff" data-id=(id) { (icon("handoff")) "Continue on another device…" }
                                }
                                @if embeddable { button data-share="embed" data-id=(id) data-video=[video.then_some("1")] { (icon("code")) "Copy embed code" } }
                                @if !video { a href=(format!("/night-gallery?user={}", urlencoding::encode(&s(&item, "username")))) data-no-prefetch { (icon("moon")) "Night Gallery of @" (s(&item, "username")) } }
                            }
                        }
                    }
                    @if tobool(item.get("downloads_enabled")) && !locked { a.btn href=(format!("/media/{id}/download")) rel="nofollow" { (icon("download")) "Download" } }
                    // iPhone / iPad only (the page module shows it there): the
                    // app's nyxframe:// link, keeping a clip's ?t= / party code.
                    @let app_link = {
                        let mut l = format!("nyxframe://media/{id}");
                        let q: Vec<String> = ["t", "end", "party"].iter().filter_map(|k| req.q(k).filter(|v| !v.is_empty()).map(|v| format!("{k}={}", urlencoding::encode(&v)))).collect();
                        if !q.is_empty() { l.push('?'); l.push_str(&q.join("&")); }
                        l
                    };
                    a.btn.open-app href=(app_link) hidden data-no-prefetch { (icon("play")) "Open in app" }
                    @if !locked { @if let Some(link) = image_link(&item) {
                        button.iconbtn data-copy-image=(link) title="Copy image link (for backgrounds, banners and avatars on other sites)" aria-label="Copy image link" { (icon("link")) }
                    } }
                    @if viewer.is_some() && viewer == item.i("user_id") {
                        a.btn href=(format!("/studio?edit={id}")) { (icon("edit")) "Edit" }
                        button.iconbtn data-delete-post=(id) title="Delete" aria-label="Delete" { (icon("trash")) }
                    } @else { button.iconbtn data-report=(id) title="Report" aria-label="Report" { (icon("shield")) } }
                }
                div.desc {
                    div.stats {
                        (compact(item.i("views").unwrap_or(0))) " views · "
                        @if let Some(c) = item.s("category_name") { a href=(format!("/category/{}", item.i("category_id").unwrap_or(0))) { (c) } }
                        @for c in item["extra_categories"].as_array().into_iter().flatten() { ", " a href=(format!("/category/{}", c.i("id").unwrap_or(0))) { (s(c, "name")) } }
                        @for sub in item["subcategory_names"].as_array().into_iter().flatten() { " · " (sub.as_str().unwrap_or("")) }
                    }
                    @match (&own_desc, &yt_desc) {
                        (Some(d), _) => (rich_text(d)),
                        (None, Some(d)) => div.from-src { span.src-label { (icon("play")) "From the YouTube video" } (rich_text(d)) },
                        (None, None) => span style="color:var(--dim)" { "No description." },
                    }
                    @if let (Some(_), Some(d)) = (&own_desc, &yt_desc) {
                        details.ext-desc {
                            summary { (icon("play")) "Description from YouTube" }
                            div { (rich_text(d)) }
                        }
                    }
                    @if video && !chapters.is_empty() {
                        div.chapters {
                            b { "Chapters" } @if auto_chaptered { span.dim.auto-note { " · made automatically" } }
                            @for (t, name) in &chapters { button.chapter type="button" data-seek=(t) { span { (nyxframe_player::policy::format_time(*t)) } (name) } }
                        }
                    }
                    @if let Some(src) = item.s("source_url") { div style="margin-top:8px" { "Source: " a href=(src) rel="nofollow noopener" target="_blank" style="color:var(--accent2)" { (cut(&src, 80)) } } }
                    div.tags { @for t in tags.as_array().into_iter().flatten() { @let t = t.as_str().unwrap_or(""); a href=(format!("/search?tags={}", urlencoding::encode(t))) { "#" (t) } } }
                    @if !palette.is_empty() && !locked {
                        div.palette {
                            span.palette-label { "Palette" }
                            div.palette-strip {
                                @for (hex, pct) in &palette {
                                    a.swatch href=(format!("/search?color={}", &hex[1..])) style=(format!("--sw:{hex};flex-grow:{}", (*pct).max(4))) title=(format!("{hex} · {pct}% — find posts in this colour")) data-hex=(hex) { span { (hex) } }
                                }
                            }
                        }
                    }
                }
                @if !variants.is_empty() {
                    section.lookalike-row {
                        div.side-head { h3 { "Look-alikes " span.count { (variants.len()) } } span.dim { "Other versions of this picture" } }
                        div.lookalikes {
                            @for v in &variants {
                                a.lookalike href=(format!("/media/{}", v.i("id").unwrap_or(0))) {
                                    @if let Some(t) = v.s("thumb_url") { img src=(t) alt="" loading="lazy"; }
                                    span { (v.i("image_width").unwrap_or(0)) "×" (v.i("image_height").unwrap_or(0)) }
                                    b { (title_of(v)) }
                                }
                            }
                        }
                    }
                }
                section.comments {
                    h3 { (comments.len()) " comments" }
                    @if tobool(item.get("comments_enabled")) {
                        @if user.is_some() {
                            form.compose #comment-form data-id=(id) {
                                textarea rows="2" placeholder=(if video { "Add a comment… (a time like 1:24 becomes a moment on the seek bar)" } else { "Add a comment…" }) maxlength="500" {}
                                @if video { button.btn.sm type="button" data-stamp-now title="Add the current time" { (icon("clock")) span { "Now" } } }
                                button.btn.primary type="submit" { "Post" }
                            }
                        } @else { p { a href=(format!("/login?next=/media/{id}")) style="color:var(--accent2)" { "Sign in" } " to comment." } }
                    }
                    @for c in &comments {
                        @let cid = c.i("id").unwrap_or(0);
                        div.comment.pinned[tobool(c.get("pinned"))].held[tobool(c.get("held"))] {
                            @if c.s("avatar_path").is_some() { img.avatar src=(format!("/api/users/{}/avatar", c.i("user_id").unwrap_or(0))) alt=""; } @else { span.avatar { (initials(&s(c, "username"))) } }
                            div.grow {
                                @if tobool(c.get("pinned")) { small.cm-flag { "📌 Pinned by the creator" } }
                                @if tobool(c.get("held")) { small.cm-flag { "Waiting for the creator's approval" } }
                                b { (c.s("display_name").unwrap_or_default()) } span { (ago(&s(c, "created_at"))) }
                                @if tobool(c.get("hearted")) { span.cm-heart title="The creator loved this" { "❤️" } }
                                p { @if video { (rich_text(&s(c, "body"))) } @else { (s(c, "body")) } }
                            }
                            @if is_owner && crate::talk::ready() {
                                @if tobool(c.get("held")) { button.btn.sm data-api=(format!("/api/comments/{cid}/approve")) data-reload { "Approve" } }
                                @else {
                                    button.iconbtn.sm.on[tobool(c.get("hearted"))] data-api=(format!("/api/comments/{cid}/heart")) title="Heart" aria-label="Heart this comment" { "♥" }
                                    button.iconbtn.sm data-api=(format!("/api/comments/{cid}/pin")) data-reload title=(if tobool(c.get("pinned")) { "Unpin" } else { "Pin to the top" }) aria-label="Pin" { "📌" }
                                }
                            }
                            @if viewer.is_some() && (viewer == c.i("user_id") || viewer == item.i("user_id")) { button.iconbtn.sm data-delete-comment=(cid) title="Delete comment" aria-label="Delete comment" { (icon("trash")) } }
                        }
                    }
                }
                @if !ext_threads.is_empty() {
                    section.comments.external #yt-comments {
                        div.ext-head {
                            h3 { (icon("play")) "From YouTube " span.count { (external.i("count").unwrap_or(0)) } }
                            @if let Some(u) = external.s("video_url") { a.dim href=(u) target="_blank" rel="noopener nofollow" { "Original video ↗" } }
                        }
                        @for (i, c) in ext_threads.iter().enumerate() {
                            (external_comment(c, i >= 20))
                        }
                        @if ext_threads.len() > 20 { button.btn.sm #yt-more type="button" { "Show " (ext_threads.len() - 20) " more" } }
                    }
                }
            }
            aside.side {
                @if let (Some(code), true) = (&party, video) {
                    section.party #party data-code=(code) data-id=(id) data-signed-in=[viewer.map(|_| "1")] {
                        div.party-head {
                            span.party-live { i {} "Watch party" }
                            b.party-code title="Room code" { (code) }
                            button.iconbtn.sm data-party="copy" title="Copy invite link" aria-label="Copy invite link" { (icon("link")) }
                            button.iconbtn.sm data-party="leave" title="Leave" aria-label="Leave the party" { (icon("x")) }
                        }
                        p.party-status.dim { "Connecting…" }
                        div.party-host hidden {
                            label.check { input type="checkbox" data-party="anyone"; " Let everyone control playback" }
                            button.btn.sm data-party="end" { "End for everyone" }
                        }
                        div.party-members {}
                        div.party-reacts { @for e in crate::nocturne::party::REACTIONS { button type="button" data-react=(e) { (e) } } }
                        div.party-chat {}
                        form.party-say { input maxlength="300" placeholder="Say something…" autocomplete="off" aria-label="Chat message"; button.btn.sm.primary type="submit" { (icon("send")) } }
                    }
                }
                @if !series.is_null() { (crate::watch::pages::series_panel(&series, id)) }
                div.side-head { h3 { "Up next" } a href=(format!("/media/{id}/similar")) { "More like this →" } }
                @for m in &similar { (card(m, false, None)) }
                @if similar.is_empty() { p style="color:var(--dim)" { "Nothing similar yet." } }
            }
        }
    };
    let head = Head { title: title_of(&item), description: item.s("description").map(|d| cut(&d, 200)).or(Some(format!("Shared by @{} on Nyxframe", s(&item, "username")))), image: if locked { None } else { poster } };
    let tags = crate::nocturne::embed::head_tags(&req.origin(), &item, embeddable && !locked);
    // "Accent follows the video": the page's accent takes the video's own colour.
    let follow = user.as_ref().is_some_and(|u| u["user_settings"]["accent_follow_video"].as_bool() == Some(true));
    let video_accent = follow.then(|| item.s("dominant_color")).flatten().and_then(|c| nyxframe_forms::look::video_accent(&c));
    let extra = html! { (tags) @if let Some(a) = video_accent { style #video-accent { (maud::PreEscaped(format!("html:root{{--accent:{a};--accent2:{a}}}"))) } } };
    Ok(layout_with(&req, user.as_ref(), "", head, Some(extra), body))
}

/// Text with its timestamps as seek links (on a video page they jump the
/// player) and its web links clickable. Line breaks stay (the box is
/// pre-wrap).
pub(crate) fn rich_text(text: &str) -> Markup {
    use nyxframe_player::text::Piece;
    let pieces = nyxframe_player::text::pieces(text);
    html! {
        @for p in &pieces {
            @match p {
                Piece::Link { url, rest } => { a href=(url) rel="nofollow noopener ugc" target="_blank" { (cut(url, 80)) } (rest) }
                Piece::Stamp { seconds, word } => { a.ts href=(format!("#t={}", *seconds as i64)) data-seek=(seconds) { (word) } }
                Piece::Text(t) => (t),
            }
        }
    }
}

fn external_comment(c: &Value, hidden: bool) -> Markup {
    let author = s(c, "author");
    let replies = c["replies"].as_array().cloned().unwrap_or_default();
    html! {
        div.comment.ext.more-hidden[hidden] {
            @if let Some(a) = c.s("avatar_url") { img.avatar src=(a) alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.style.visibility='hidden'"; } @else { span.avatar { (initials(&author)) } }
            div.grow {
                b { (author) } @if c["uploader"].as_bool() == Some(true) { em.badge-creator { "Creator" } } @if c["pinned"].as_bool() == Some(true) { em.badge-pin { "Pinned" } }
                span { (ago(&s(c, "created_at"))) }
                p { (s(c, "body")) }
                @if c.i("likes").unwrap_or(0) > 0 { span.likes { "♥ " (compact(c.i("likes").unwrap_or(0))) } }
                @if !replies.is_empty() {
                    details.replies {
                        summary { (replies.len()) @if replies.len() == 1 { " reply" } @else { " replies" } }
                        @for r in &replies {
                            div.comment.ext.reply {
                                @if let Some(a) = r.s("avatar_url") { img.avatar.sm src=(a) alt="" loading="lazy" referrerpolicy="no-referrer" onerror="this.style.visibility='hidden'"; } @else { span.avatar.sm { (initials(&s(r, "author"))) } }
                                div.grow { b { (s(r, "author")) } @if r["uploader"].as_bool() == Some(true) { em.badge-creator { "Creator" } } span { (ago(&s(r, "created_at"))) } p { (s(r, "body")) } }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ---- browse / category / search / trending -------------------------------------------------------
pub(crate) fn pager(req: &Req, offset: i64, limit: i64, got: usize) -> Markup {
    if (got as i64) < limit {
        return html! {};
    }
    let mut q: Vec<String> = req.query.iter().filter(|(k, _)| k.as_str() != "offset").map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
    q.push(format!("offset={}", offset + limit));
    html! { div.more { a.btn href=(format!("{}?{}", req.path, q.join("&"))) { "Load more" } } }
}

/// The viewer's default sort (Appearance → "Default sort") when the URL
/// doesn't pick one.
fn default_sort(req: &Req, user: Option<&Value>) -> String {
    req.q("sort")
        .or_else(|| user.and_then(|u| u["user_settings"]["default_sort"].as_str()).filter(|s| nyxframe_forms::look::choices("default_sort").is_some_and(|c| c.contains(s))).map(str::to_string))
        .unwrap_or_else(|| "new".into())
}

pub(crate) async fn listing(req: &Req, user: Option<&Value>, mut f: MediaFilter) -> (Vec<Value>, i64, i64) {
    let viewer = user.map(uid);
    // Appearance → "Posts per page" (12-60); 48 for visitors.
    let limit = user.and_then(|u| u["user_settings"]["items_per_page"].as_i64()).map(|n| n.clamp(12, 60)).unwrap_or(48);
    let offset = req.qi("offset").unwrap_or(0).max(0);
    if req.q("sort").is_none() {
        f.sort = default_sort(req, user);
    }
    if let Some(k) = req.q("kind") {
        f.media_kind = Some(k);
    }
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let rows = query_media(req, viewer, adult, &f, limit, offset).await.map(|(r, _)| r).unwrap_or_default();
    (rows, offset, limit)
}

pub(crate) fn sort_chips(req: &Req, user: Option<&Value>) -> Markup {
    let cur = default_sort(req, user);
    let kind = req.q("kind");
    let length = req.q("length");
    let unwatched = req.q("unwatched").is_some_and(|v| v == "1");
    // A chip's link: the page's query with one value changed (None drops it).
    let link = |key: &str, val: Option<&str>| {
        let mut q: Vec<String> = req.query.iter().filter(|(k, _)| k.as_str() != key && k.as_str() != "offset").map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
        if let Some(v) = val {
            q.push(format!("{key}={}", urlencoding::encode(v)));
        }
        q.sort();
        if q.is_empty() { req.path.clone() } else { format!("{}?{}", req.path, q.join("&")) }
    };
    html! {
        div.chips {
            @for (k, l) in [("new", "Newest"), ("trending", "Trending"), ("popular", "Most liked"), ("views", "Most viewed"), ("downloads", "Most downloaded"), ("old", "Oldest")] {
                a.chip.on[cur == k] href=(link("sort", Some(k))) { (l) }
            }
            a.chip.on[kind.is_none()] href=(link("kind", None)) { "All" }
            a.chip.on[kind.as_deref() == Some("video")] href=(link("kind", Some("video"))) { "Videos" }
            a.chip.on[kind.as_deref() == Some("image")] href=(link("kind", Some("image"))) { "Images" }
        }
        div.chips.length-chips {
            @for (k, l) in [("short", "Under 1 min"), ("medium", "1–5 min"), ("long", "5–20 min"), ("xl", "Over 20 min")] {
                @let on = length.as_deref() == Some(k);
                a.chip.on[on] href=(link("length", (!on).then_some(k))) { (icon("clock")) (l) }
            }
            @if user.is_some() {
                a.chip.on[unwatched] href=(link("unwatched", (!unwatched).then_some("1"))) { (icon("eye")) "Hide watched" }
            }
        }
    }
}

pub async fn browse(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;

    let cats = req
        .app
        .db
        .cached(
            &format!(
                "SELECT c.id, c.name, COUNT(m.id) AS n, MAX(m.id) FILTER (WHERE m.is_adult=false AND m.visibility='public') AS cover FROM categories c \
                 JOIN {} cl ON cl.category_id=c.id JOIN media_items m ON m.id=cl.media_id AND m.deleted_at IS NULL GROUP BY c.id ORDER BY lower(c.name), c.id",
                crate::media::CATEGORY_LINKS
            ),
            std::time::Duration::from_secs(60),
        )
        .await;
    let (rows, offset, limit) = listing(&req, user.as_ref(), MediaFilter::from_query(&req)).await;
    let body = html! {
        main.page {
            div.page-head {
                div.grow { h1 { "Browse" } p { "Every category, A to Z. Posts below are newest first." } }
                a.btn href="/constellation" { (icon("sparkle")) "Constellation map" }
                a.btn href="/night-gallery" data-no-prefetch { (icon("moon")) "Night Gallery" }
            }
            div.tiles style="margin-bottom:34px" {
                @for c in &cats {
                    a.tile href=(format!("/category/{}", c.i("id").unwrap_or(0))) {
                        @if let Some(cv) = c.i("cover") { img src=(format!("/api/media/{cv}/thumb.webp?w=640")) alt="" loading="lazy"; }
                        div { b { (s(c, "name")) } span { (c.i("n").unwrap_or(0)) " posts" } }
                    }
                }
            }
            (sort_chips(&req, user.as_ref()))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
        }
    };
    Ok(layout(&req, user.as_ref(), "/browse", Head { title: "Browse".into(), description: None, image: None }, body))
}

pub async fn category(req: Req) -> R<Reply> {
    let Some(cid) = req.p("category_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;

    let Some(c) = req.app.db.opt("SELECT id, name FROM categories WHERE id=$1", &[cid.into()]).await else { return not_found(&req).await };
    let subs = req
        .app
        .db
        .all("SELECT s.id, s.name, COUNT(ms.media_id) AS n FROM subcategories s JOIN media_item_subcategories ms ON ms.subcategory_id=s.id WHERE s.category_id=$1 GROUP BY s.id ORDER BY n DESC LIMIT 30", &[cid.into()])
        .await;
    let mut f = MediaFilter::from_query(&req);
    f.category_id = Some(cid);
    let (rows, offset, limit) = listing(&req, user.as_ref(), f).await;
    let cur_sub = req.qi("subcategory_id");
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { (s(&c, "name")) } } a.btn href=(format!("/night-gallery?category={cid}")) data-no-prefetch { (icon("moon")) "Night Gallery" } }
            @if !subs.is_empty() {
                div.chips {
                    a.chip.on[cur_sub.is_none()] href=(format!("/category/{cid}")) { "Everything" }
                    @for sb in &subs { a.chip.on[cur_sub == sb.i("id")] href=(format!("/category/{cid}?subcategory_id={}", sb.i("id").unwrap_or(0))) { (s(sb, "name")) } }
                }
            }
            (sort_chips(&req, user.as_ref()))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
        }
    };
    Ok(layout(&req, user.as_ref(), "/browse", Head { title: s(&c, "name"), description: None, image: None }, body))
}

pub async fn search(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;

    let q = req.q("q").unwrap_or_default();
    let tags = req.q("tags");
    let (mut rows, offset, limit) = listing(&req, user.as_ref(), MediaFilter::from_query(&req)).await;
    // Nothing matched the words exactly: titles that are close (typos).
    let mut fuzzy = false;
    if rows.is_empty() && offset == 0 && tags.is_none() && q.trim().chars().count() >= 3 {
        rows = crate::watch::search::fuzzy(&req, user.as_ref().map(uid), &q, limit).await;
        fuzzy = !rows.is_empty();
    }
    let searched: Vec<String> = tags.as_deref().map(|t| t.split([',', ' ', '+']).map(|x| x.trim_start_matches('-').to_lowercase()).filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    let related = crate::watch::search::related_tags(&rows, &searched, 10);
    let people = if q.trim().len() >= 2 {
        let like = crate::routes::browse::like_escape(q.trim());
        req.app.db.all("SELECT id, username, display_name, avatar_path FROM users WHERE public_profile AND (username ILIKE $1 OR display_name ILIKE $1) ORDER BY username LIMIT 8", &[like.into()]).await
    } else {
        vec![]
    };
    let heading = if let Some(t) = &tags { format!("#{t}") } else if q.is_empty() { "Search".into() } else { format!("“{q}”") };
    let body = html! {
        main.page {
            form.search action="/search" style="margin-bottom:18px" { (icon("search")) input name="q" value=(q) placeholder="Search titles, tags, people" autocomplete="off" data-suggest style="width:100%;max-width:560px;padding:12px 14px 12px 38px"; }
            div.page-head {
                div.grow { h1 { (heading) } @if !q.is_empty() || tags.is_some() { p { (rows.len()) @if rows.len() as i64 >= limit { "+" } " results" } } }
                @if !q.is_empty() || tags.is_some() || req.q("color").is_some() {
                    @let gq = [("q", Some(q.clone()).filter(|x| !x.is_empty())), ("tag", tags.clone()), ("color", req.q("color"))].iter().filter_map(|(k, v)| v.as_ref().map(|v| format!("{k}={}", urlencoding::encode(v)))).collect::<Vec<_>>().join("&");
                    a.btn href=(format!("/night-gallery?{gq}")) data-no-prefetch { (icon("moon")) "Night Gallery" }
                }
            }
            @if !people.is_empty() {
                div.chips { @for p in &people { a.chip href=(format!("/users/{}", s(p, "username"))) { "@" (s(p, "username")) } } }
            }
            @if !related.is_empty() {
                div.chips.related-tags {
                    span.dim { "Related:" }
                    @for (t, _) in &related {
                        @let with = match &tags { Some(cur) => format!("{cur} {t}"), None => t.clone() };
                        a.chip href=(format!("/search?tags={}", urlencoding::encode(&with))) { "#" (t) }
                    }
                }
            }
            @if fuzzy { p.dim.fuzzy-note { "No exact matches. Showing titles close to “" (q.trim()) "”." } }
            (sort_chips(&req, user.as_ref()))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
            // Search by meaning (localai.rs): filled in by the page module
            // from /api/search/meaning, so the words results never wait on it.
            @if !q.trim().is_empty() && offset == 0 && crate::localai::search_ready() {
                section.meaning #meaning data-q=(q.trim()) hidden {
                    div.page-head { div.grow { h2 { (icon("sparkle")) " By what's in the picture" } p { "Posts that look like “" (q.trim()) "”, even without those words." } } }
                    div.grid #meaning-grid {}
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "search", Head { title: heading.clone(), description: None, image: None }, body))
}

pub async fn trending(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let days = req.q("days").filter(|d| matches!(d.as_str(), "1" | "7" | "30")).unwrap_or_else(|| "7".into());
    let d = days.clone();
    let rows = fetch_feed(&req, viewer, move |q| Some(format!("m.created_at > now() - ({} || ' days')::interval", q.bind(d))), HOT, 60, 0).await.unwrap_or_default();
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "Trending" } p { "Ranked by views, likes and comments." } } }
            div.chips { @for (k, l) in [("1", "Today"), ("7", "This week"), ("30", "This month")] { a.chip.on[days == k] href=(format!("/trending?days={k}")) { (l) } } }
            (grid(&rows))
        }
    };
    Ok(layout(&req, user.as_ref(), "/trending", Head { title: "Trending".into(), description: None, image: None }, body))
}

// ---- profile / library ----------------------------------------------------------------------------
pub async fn profile(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let username = crate::http::url_decode(&req.p("username"));
    let Some(p) = crate::routes::social::public_profile_row(&req, &username, viewer).await else {
        // A former name: send old links and bookmarks to the current one.
        if let Some(now) = crate::routes::social::renamed_to(&req.app, &username).await {
            let qs: Vec<String> = req.query.iter().map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v))).collect();
            let to = format!("/users/{}{}", urlencoding::encode(&now), if qs.is_empty() { String::new() } else { format!("?{}", qs.join("&")) });
            return Ok(Reply::redirect(&to).status(301));
        }
        return not_found(&req).await;
    };
    if let Some(v) = viewer {
        if crate::routes::notify::is_blocked_either_way(&req.app, v, p.i("id").unwrap_or(0)).await {
            return not_found(&req).await;
        }
    }
    let p = req.with_user_urls(p);
    let pid = p.i("id").unwrap_or(0);
    let owner = viewer == Some(pid);
    let settings = p["user_settings"].clone();
    // Same rule as GET /api/users/:name/page: an explicit true in the
    // channel settings, or the profile column, shows a section.
    let pick = |k: &str, col: &str| owner || crate::util::truthy(settings.get(k)) || tobool(p.get(col));
    let (show_up, show_col, show_fr) = (pick("profile_show_uploads", "show_recent_uploads"), pick("profile_show_collections", "show_collections"), pick("profile_show_friends", "show_friends"));
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let rows = if show_up {
        let mut q = Sql::new();
        let vt = q.bind(viewer.unwrap_or(0).to_string());
        let t = q.bind(pid);
        let adult_clause = if adult { "" } else { "AND m.is_adult=false" };
        let sql = format!("{} {FROM_JOINS} WHERE m.user_id={t} AND m.deleted_at IS NULL AND (m.visibility='public' OR m.user_id::text={vt}) {adult_clause} ORDER BY m.pinned_at DESC NULLS LAST, m.created_at DESC LIMIT 96", select_cols_own(&vt));
        let mut rows = req.app.db.all(&sql, &q.params).await;
        finish_rows(&req, &mut rows, adult).await;
        rows
    } else {
        vec![]
    };
    let (videos, images): (Vec<Value>, Vec<Value>) = rows.iter().cloned().partition(|m| m.s("media_kind").as_deref() == Some("video"));
    let colls = if show_col { crate::routes::collections::for_profile(&req, pid, viewer, adult, 12).await } else { vec![] };
    let friends: Vec<Value> = if show_fr { crate::routes::social::profile_friends(&req, pid, viewer, 18).await.into_iter().map(|f| req.with_user_urls(f)).collect() } else { vec![] };
    let name = p.s("display_name").unwrap_or_else(|| s(&p, "username"));
    // Channel extras (channel/): trailer, start here, shelves, status, stats.
    let ch = crate::channel::load(&req.app, pid).await;
    let now = crate::util::now();
    let status = ch.live_status(now).cloned();
    let r = &req;
    let pick_one = move |id: i64| async move {
        if id <= 0 {
            return None;
        }
        fetch_feed(r, viewer, move |q| Some(format!("m.id={}", q.bind(id))), RECENT, 1, 0).await.ok().and_then(|mut v| v.pop()).filter(|m| adult || !tobool(m.get("is_adult")))
    };
    let (trailer, start_post) = tokio::join!(pick_one(ch.trailer), pick_one(ch.start_post));
    let trailer = trailer.filter(|m| m.s("media_kind").as_deref() == Some("video") && !tobool(m.get("locked")));
    let start_series = if ch.start_series > 0 {
        req.app.db.opt("SELECT id, title FROM series WHERE id=$1 AND user_id=$2", &[ch.start_series.into(), pid.into()]).await
    } else {
        None
    };
    let mut shelves: Vec<(String, Vec<Value>)> = Vec::new();
    for sh in &ch.shelves {
        if !crate::channel::can_see(&req.app, &sh.vis, pid, viewer).await {
            continue;
        }
        let (kind, r) = (sh.kind.clone(), sh.r#ref);
        let viewer_s = viewer.unwrap_or(0);
        let items = fetch_feed(
            &req,
            viewer,
            move |q| {
                let o = q.bind(pid);
                Some(match kind.as_str() {
                    "videos" => format!("m.user_id={o} AND m.media_kind='video'"),
                    "pictures" => format!("m.user_id={o} AND m.media_kind<>'video'"),
                    "collection" => format!(
                        "m.id IN (SELECT mci.media_id FROM media_collection_items mci JOIN media_collections mc ON mc.id=mci.collection_id WHERE mc.id={} AND mc.user_id={o} AND (mc.is_public OR mc.user_id={}))",
                        q.bind(r),
                        q.bind(viewer_s)
                    ),
                    "series" => format!("m.id IN (SELECT si.media_id FROM series_items si JOIN series se ON se.id=si.series_id WHERE se.id={} AND se.user_id={o})", q.bind(r)),
                    "likes" => format!("m.id IN (SELECT ml.media_id FROM media_likes ml WHERE ml.user_id={o})"),
                    _ => format!("m.user_id={o}"),
                })
            },
            RECENT,
            24,
            0,
        )
        .await
        .unwrap_or_default();
        let items: Vec<Value> = items.into_iter().filter(|m| adult || !tobool(m.get("is_adult"))).collect();
        if !items.is_empty() {
            let title = if sh.title.is_empty() {
                match sh.kind.as_str() {
                    "videos" => "Videos",
                    "pictures" => "Pictures",
                    "collection" => "Collection",
                    "series" => "Series",
                    "likes" => "Liked",
                    _ => "Uploads",
                }
                .to_string()
            } else {
                sh.title.clone()
            };
            shelves.push((title, items));
        }
    }
    let ch_stats = if ch.show_stats || ch.show_calendar { Some(crate::channel::stats::read(&req.app, pid).await) } else { None };
    // Community posts and reposts (talk/).
    let (community, reposts) = tokio::join!(crate::talk::posts::for_channel(&req, pid, viewer, 10), crate::talk::reposts::for_profile(&req, pid, viewer, 24));
    let close = match viewer {
        Some(v) if !owner => crate::talk::circle::is_close(&req.app, pid, v).await,
        _ => false,
    };
    let my_close = match viewer {
        Some(v) if !owner && crate::talk::ready() => req.app.db.opt("SELECT 1 AS x FROM close_friends WHERE user_id=$1 AND friend_id=$2", &[v.into(), pid.into()]).await.is_some(),
        _ => false,
    };
    let _ = close;
    let following = tobool(p.get("followed_by_me"));
    let look = nyxframe_forms::look::channel(&crate::user_settings::lookup(&settings));
    let la = |n: &str| look.attrs.iter().find(|(k, _)| *k == n).map(|(_, v)| v.clone());
    let playout = la("data-playout").unwrap_or_else(|| "spotlight".into());
    // Section order: the content focus wins, else the featured panel.
    let first = match la("data-focus").as_deref() {
        Some("gallery") => "uploads",
        Some("collections") => "collections",
        Some("social") => "friends",
        _ => match la("data-featured").as_deref() {
            Some("collections") => "collections",
            Some("friends") => "friends",
            _ => "uploads",
        },
    };
    let mut order = vec!["uploads", "collections", "friends"];
    order.retain(|x| *x != first);
    order.insert(0, first);
    let stat = |n: Option<i64>, label: &str| html! { @if let Some(n) = n { span.ch-stat { b { (compact(n)) } i { (label) } } } };
    let joined = p.s("created_at").and_then(|c| chrono::NaiveDate::parse_from_str(&cut(&c, 10), "%Y-%m-%d").ok()).map(|d| d.format("%B %Y").to_string());
    let tags: Vec<String> = json_list(p.get("featured_tags")).as_array().map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let section = |which: &str| -> Markup {
        match which {
            "uploads" => html! {
                @if !videos.is_empty() {
                    @if playout == "spotlight" { (row("Videos", None, &videos, false)) }
                    @else { section.row.ch-sec { div.row-head { h2 { "Videos" } span.dim { (videos.len()) } } div.ch-pad { (grid(&videos)) } } }
                }
                @if !images.is_empty() { section.row.ch-sec { div.row-head { h2 { "Gallery" } span.dim { (images.len()) } } div.ch-pad { (grid(&images)) } } }
            },
            "collections" => html! {
                @if !colls.is_empty() { section.row.ch-sec { div.row-head { h2 { "Collections" } } div.colls.ch-pad { @for c in &colls { (social::collection_tile(c)) } } } }
            },
            _ => html! {
                @if !friends.is_empty() {
                    section.row.ch-sec {
                        div.row-head { h2 { "Friends" } @if let Some(n) = p.i("friend_count") { span.dim { (n) } } }
                        div.ch-pad { div.ch-friends {
                            @for f in &friends {
                                a.ch-friend href=(format!("/users/{}", s(f, "username"))) {
                                    (social::avatar(f, ""))
                                    div { b { (f.s("display_name").unwrap_or_else(|| s(f, "username"))) } span { "@" (s(f, "username")) } }
                                }
                            }
                        } }
                    }
                }
            },
        }
    };
    let body = html! {
        div.channel data-playout=(playout) data-banner=[la("data-banner")] data-card=[la("data-card")] data-stats=[la("data-stats")] data-align=[la("data-align")]
            data-avatar=[la("data-avatar")] data-media=[la("data-media")] data-surface=[la("data-surface")] data-social=[la("data-social")] data-name=[la("data-name")]
            data-header=[la("data-header")] data-backdrop=[la("data-backdrop")] style=[(!look.vars.is_empty()).then(|| look.declarations())] {
            @if la("data-backdrop").is_some() { div.ch-backdrop aria-hidden="true" {} }
            section.ch-hero {
                div.ch-banner aria-hidden="true" { i {} i {} i {} }
                div.ch-id {
                    div.ch-av { @if let Some(av) = p.s("avatar_url") { img.avatar src=(av) alt=""; } @else { span.avatar { (initials(&name)) } } }
                    div.ch-who {
                        h1.ch-name { (name) }
                        div.ch-handle { "@" (s(&p, "username")) @if let Some(h) = p.s("profile_headline") { " · " (h) } }
                        @if let Some(st) = &status {
                            div.ch-status title=[(st.until > 0).then(|| format!("Until {}", chrono::DateTime::from_timestamp(st.until, 0).map(|d| d.format("%b %-d").to_string()).unwrap_or_default()))] { span.nx-dot {} (st.text) }
                        }
                        @if let Some(qt) = p.s("profile_quote").filter(|q| !q.is_empty()) { blockquote.ch-quote { (qt) } }
                        @if let Some(b) = p.s("bio").filter(|b| !b.is_empty()) { p.ch-bio { (b) } }
                        div.ch-meta {
                            @if let Some(l) = p.s("location_label").filter(|l| !l.is_empty()) { span { (l) } }
                            @if let Some(w) = p.s("website_url").filter(|w| w.starts_with("http")) { a href=(w) target="_blank" rel="noopener nofollow ugc" { (w.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/')) } }
                            @if let Some(j) = &joined { span { "Joined " (j) } }
                            @for v in &ch.verified {
                                a.ch-verified href=(v.url) target="_blank" rel="me noopener" title="Verified: this site links back to the channel" {
                                    "✓ " (v.url.trim_start_matches("https://").trim_end_matches('/'))
                                }
                            }
                        }
                        @if !tags.is_empty() { div.ch-tags { @for t in &tags { a.chip href=(format!("/search?tags={}", urlencoding::encode(t))) { "#" (t) } } } }
                    }
                    div.ch-stats {
                        (stat(p.i("media_count"), "posts"))
                        @if let Some(n) = p.i("follower_count") { span.ch-stat { b data-follower-count { (n) } i { "followers" } } }
                        (stat(p.i("following_count"), "following"))
                        (stat(p.i("like_count"), "likes"))
                        @if show_fr { (stat(p.i("friend_count"), "friends")) }
                    }
                    form.ch-search data-channel-search=(s(&p, "username")) role="search" {
                        input type="search" name="q" placeholder=(format!("Search {name}")) aria-label="Search this channel" minlength="2" maxlength="80";
                        div.ch-search-out {}
                    }
                    div.acts {
                        @if viewer.is_some() && !owner {
                            @let fs = p.s("friend_status").unwrap_or_else(|| "none".into());
                            button.btn.primary[!following] data-follow=(pid) data-on=(following) { @if following { "Following" } @else { "Follow" } }
                            @match fs.as_str() {
                                "friends" => { a.btn href=(format!("/messages?user={pid}")) { (icon("chat")) "Message" } }
                                "pending_out" => { button.btn disabled { "Request sent" } }
                                "pending_in" => { a.btn href="/friends" { "Respond to request" } }
                                _ => { button.btn data-friend-request=(pid) { (icon("users")) "Add friend" } }
                            }
                            div.menu.more-menu {
                                button.iconbtn aria-label="More" { "⋯" }
                                div {
                                    @if crate::talk::ready() && fs == "friends" {
                                        button data-api="/api/me/close-friends" data-body=(json!({ "user_id": pid, "on": !my_close }).to_string()) data-reload { @if my_close { "Remove from close friends" } @else { "Add to close friends" } }
                                    }
                                    button data-block=(pid) data-kind="mute" { "Mute" }
                                    @if crate::talk::ready() { button data-block=(pid) data-kind="restrict" title="Their comments wait for your approval and their messages arrive quietly" { "Restrict" } }
                                    button data-block=(pid) data-kind="block" { "Block" }
                                }
                            }
                        } @else if owner {
                            a.btn href="/settings#channel-look" { (icon("edit")) "Customize channel" }
                            a.btn href="/studio" { (icon("film")) "Studio" }
                        } @else {
                            a.btn.primary href=(format!("/login?next=/users/{}", s(&p, "username"))) { "Follow" }
                        }
                    }
                }
            }
            main.rows.ch-body {
                @if let Some(t) = &trailer {
                    @let tid = t.i("id").unwrap_or(0);
                    section.ch-trailer.ch-pad {
                        a.card.wide href=(format!("/media/{tid}")) data-trailer=(format!("/api/media/{tid}/hls/480p/playlist.m3u8{}", t.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default())) {
                            div.poster { @if let Some(src) = t.s("thumb_url") { img src=(src) alt="" decoding="async" fetchpriority="high"; } }
                            div.ch-trailer-cap { span.dim { "Channel trailer" } b { (t.s("title").unwrap_or_default()) } }
                        }
                    }
                }
                @if start_post.is_some() || start_series.is_some() {
                    section.row.ch-sec.ch-start {
                        div.row-head { h2 { "Start here" } }
                        div.ch-pad.ch-start-grid {
                            @if let Some(m) = &start_post { (card(m, false, None)) }
                            @if let Some(se) = &start_series {
                                a.ch-series-link href=(format!("/series/{}", se.i("id").unwrap_or(0))) { (icon("film")) span { "Series" } b { (se.s("title").unwrap_or_default()) } }
                            }
                        }
                    }
                }
                @if let Some(st) = &ch_stats {
                    @if ch.show_stats && !st["pending"].as_bool().unwrap_or(false) {
                        section.row.ch-sec { div.row-head { h2 { "Channel stats" } } div.ch-pad.ch-statgrid {
                            span.ch-stat { b { (compact(st["views"].as_i64().unwrap_or(0))) } i { "views" } }
                            span.ch-stat { b { (compact(st["likes"].as_i64().unwrap_or(0))) } i { "likes" } }
                            span.ch-stat { b { (st["watch_hours"].as_f64().unwrap_or(0.0)) } i { "hours watched" } }
                            @if let Some(tags) = st["top_tags"].as_array() { @if !tags.is_empty() { div.ch-tags { @for t in tags { @if let Some(tag) = t["tag"].as_str() { a.chip href=(format!("/search?tags={}", urlencoding::encode(tag))) { "#" (tag) } } } } } }
                        } }
                    }
                    @if ch.show_calendar { (calendar(&st["calendar"], now)) }
                }
                @for (title, items) in &shelves { (row(title, None, items, false)) }
                @if owner && crate::talk::ready() {
                    section.row.ch-sec #community-new {
                        div.row-head { h2 { "Post to your community" } }
                        form.ch-pad.community-form data-api-form="/api/community" data-reload {
                            textarea name="body" rows="2" maxlength="1000" placeholder="Share an update, ask your followers something…" {}
                            details { summary { "Add a poll" }
                                textarea name="lines:poll.choices" rows="3" placeholder="One choice per line (2 to 4)" {}
                                label { "Open for " input type="number" name="poll.days" min="1" max="7" value="1"; " days" }
                            }
                            div.btn-row {
                                select name="vis" aria-label="Who sees it" { option value="public" { "Everyone" } option value="followers" { "Followers" } option value="friends" { "Friends" } option value="close" { "Close friends" } }
                                button.btn.primary type="submit" { "Post" }
                            }
                        }
                    }
                }
                @if !community.is_empty() {
                    section.row.ch-sec #community {
                        div.row-head { h2 { "Community" } }
                        div.ch-pad.community {
                            @for c in &community {
                                @let cid = c.i("id").unwrap_or(0);
                                article.cpost {
                                    div.cpost-meta { span.dim { (ago(&s(c, "created_at"))) } @if c.s("vis").as_deref() != Some("public") { span.chip { (match c.s("vis").as_deref() { Some("followers") => "Followers", Some("friends") => "Friends", Some("close") => "Close friends", _ => "" }) } } @if owner { button.iconbtn.sm data-api=(format!("/api/community/{cid}")) data-method="DELETE" data-confirm="Delete this post?" data-reload aria-label="Delete" { (icon("trash")) } } }
                                    @if let Some(b) = c.s("body").filter(|b| !b.is_empty()) { p { (b) } }
                                    @if let (Some(m), Some(t)) = (c.i("media_id"), c.s("media_thumb")) { a.cpost-media href=(format!("/media/{m}")) { img src=(t) alt="" loading="lazy"; } }
                                    @if let Some(pl) = c.get("poll").filter(|p| p.is_object()) {
                                        @let total = pl["total"].as_i64().unwrap_or(0).max(1);
                                        div.poll {
                                            @for (i, ch) in pl["choices"].as_array().cloned().unwrap_or_default().iter().enumerate() {
                                                @let n = pl["votes"].get(i).and_then(Value::as_i64);
                                                @let mine = pl["my_choice"].as_i64() == Some(i as i64);
                                                @if let Some(n) = n {
                                                    div.poll-res.on[mine] { i style=(format!("width:{}%", n * 100 / total)) {} span { (ch.as_str().unwrap_or("")) } b { (n * 100 / total) "%" } }
                                                } @else {
                                                    button.poll-opt data-api=(format!("/api/community/{cid}/vote")) data-body=(json!({ "choice": i }).to_string()) data-reload { (ch.as_str().unwrap_or("")) }
                                                }
                                            }
                                            small.dim { (pl["total"].as_i64().unwrap_or(0)) " votes" @if pl["closed"].as_bool() == Some(true) { " · closed" } }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                @if !reposts.is_empty() { (row("Reposts", None, &reposts, false)) }
                @for which in &order { (section(which)) }
                @if rows.is_empty() && colls.is_empty() && friends.is_empty() { div.empty { "Nothing public here yet." } }
            }
        }
    };
    let card_img = Some(format!("{}/users/{}/card.png", req.origin(), urlencoding::encode(&s(&p, "username"))));
    Ok(layout(&req, user.as_ref(), "", Head { title: name, description: p.s("bio").map(|b| cut(&b, 200)), image: card_img }, body))
}

/// The upload calendar: the last 53 weeks, one square per day, darker for more posts.
fn calendar(cal: &Value, now: i64) -> Markup {
    let today = chrono::DateTime::from_timestamp(now, 0).map(|d| d.date_naive()).unwrap_or_default();
    let start = today - chrono::Duration::days(370);
    let start = start - chrono::Duration::days(chrono::Datelike::weekday(&start).num_days_from_sunday() as i64);
    let days = (today - start).num_days() + 1;
    let total: i64 = cal.as_object().map(|o| o.values().filter_map(Value::as_i64).sum()).unwrap_or(0);
    html! {
        section.row.ch-sec {
            div.row-head { h2 { "Upload calendar" } span.dim { (total) " posts this year" } }
            div.ch-pad { div.ch-cal role="img" aria-label=(format!("{total} posts in the last year")) {
                @for i in 0..days {
                    @let d = start + chrono::Duration::days(i);
                    @let k = d.format("%Y-%m-%d").to_string();
                    @let n = cal.get(&k).and_then(Value::as_i64).unwrap_or(0);
                    i data-l=(match n { 0 => 0, 1 => 1, 2..=3 => 2, _ => 3 }) title=(format!("{k}: {n}")) {}
                }
            } }
        }
    }
}

pub async fn library(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/library")) };
    let v = uid(&user);
    let cont = continue_rows(&req, v).await;
    let profile = crate::watch::profiles::active(&req.app, Some(v)).await;
    let queue_ids = crate::watch::queue::ids(&req.app, v, profile.id, 30).await;
    let queued = crate::watch::queue::rows_in_order(&req, v, &queue_ids).await;
    let liked = fetch_feed(&req, Some(v), move |q| Some(format!("EXISTS (SELECT 1 FROM media_likes ml WHERE ml.media_id=m.id AND ml.user_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let saved = fetch_feed(&req, Some(v), move |q| Some(format!("EXISTS (SELECT 1 FROM media_bookmarks b2 WHERE b2.media_id=m.id AND b2.user_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let following = fetch_feed(&req, Some(v), move |q| Some(format!("m.user_id IN (SELECT followed_id FROM user_follows WHERE follower_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let mine = fetch_feed(&req, Some(v), move |q| Some(format!("m.user_id={}", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let watching = crate::talk::circle::watching_now(&req.app, v).await;
    let body = html! {
        main.page style="padding-left:0;padding-right:0" {
            div.page-head style="padding:0 var(--gutter)" {
                div.grow { h1 { "My Library" } p { "Pick up where you left off." } }
                a.btn href="/library/notes" { (icon("edit")) "Notes" }
                a.btn href="/profiles" { (icon("users")) "Profiles" }
                a.btn href="/settings/hidden" { (icon("eye")) "Hidden & muted" }
                a.btn href="/studio" { "Open Studio" }
            }
            @if !watching.is_empty() {
                section.row #friends-watching {
                    div.row-head { h2 { "Friends watching now" } }
                    div.ch-pad.fw-list {
                        @for f in &watching {
                            a.fw href=(format!("/media/{}", f.i("media_id").unwrap_or(0))) {
                                img src=(format!("/api/media/{}/thumb", f.i("media_id").unwrap_or(0))) alt="" loading="lazy";
                                span { b { (f.s("display_name").filter(|d| !d.is_empty()).or(f.s("username")).unwrap_or_default()) } " is watching " (f.s("title").unwrap_or_default()) }
                            }
                        }
                    }
                }
            }
            (row("Continue watching", None, &cont, false))
            @if !queued.is_empty() {
                section.row #queue-row {
                    div.row-head { h2 { "Your queue" } button.btn.sm data-queue-clear { "Clear" } }
                    div.strip {
                        button.arrow.l aria-label="Scroll left" { "‹" }
                        div.track { @for m in &queued { (card(m, false, None)) } }
                        button.arrow.r aria-label="Scroll right" { "›" }
                    }
                }
            }
            (row("Saved", None, &saved, false))
            (row("Liked", Some("/liked"), &liked, false))
            (row("From people you follow", Some("/following"), &following, false))
            (row("Your uploads", Some("/studio"), &mine, false))
            @if cont.is_empty() && liked.is_empty() && saved.is_empty() && following.is_empty() && mine.is_empty() { div.empty { "Like, save or watch something and it will show up here." } }
        }
    };
    Ok(layout(&req, Some(&user), "/library", Head { title: "My Library".into(), description: None, image: None }, body))
}

// ---- sign in / upload ------------------------------------------------------------------------------
pub async fn login(req: Req) -> R<Reply> {
    if signed_in(&req).await.is_some() {
        return Ok(Reply::redirect(&req.q("next").filter(|n| n.starts_with('/')).unwrap_or_else(|| "/".into())));
    }
    let body = html! {
        main.auth {
            div.box #auth {
                h1 { "Welcome back" }
                p { "Sign in to like, save, comment and upload." }
                div.tabs { button.on data-form="login-form" { "Sign in" } button data-form="register-form" { "Create account" } }
                form #login-form {
                    div.field { label { "Username" } input name="username" autocomplete="username" required; }
                    div.field { label { "Password" } input name="password" type="password" autocomplete="current-password" required; }
                    div.field #code-field hidden { label { "Authentication code" } input name="code" inputmode="numeric" autocomplete="one-time-code"; }
                    button.btn.primary type="submit" style="width:100%;justify-content:center" { "Sign in" }
                    button.btn type="button" data-passkey-login hidden style="width:100%;justify-content:center;margin-top:8px" { "🔑 Sign in with a passkey" }
                    button.btn type="button" data-phone-login style="width:100%;justify-content:center;margin-top:8px" { "📱 Sign in with your phone" }
                    div.phone-login data-phone-login-box hidden {}
                }
                form #register-form hidden {
                    div.field { label { "Username" } input name="username" minlength="3" pattern="[A-Za-z0-9_.\\-]+" required; }
                    div.field { label { "Display name" } input name="display_name"; }
                    div.field { label { "Email (optional)" } input name="email" type="email"; }
                    div.field { label { "Password" } input name="password" type="password" minlength="8" autocomplete="new-password" required; }
                    button.btn.primary type="submit" style="width:100%;justify-content:center" { "Create account" }
                }
                div.err {}
            }
        }
    };
    Ok(layout(&req, None, "", Head { title: "Sign in".into(), description: None, image: None }, body))
}

/// GET /app-auth?state=..&challenge=..[&redirect=nyxframe://auth][&mode=create]:
/// the iPhone / Apple TV apps open this in Apple's sign-in sheet. Sign in
/// with a passkey (or a password), or -- `mode=create`, or any signed-in
/// visitor -- add a passkey first; the page then hands the account to the
/// app (`nyxframe://auth?code=..&state=..`).
pub async fn app_auth(req: Req) -> R<Reply> {
    let m: std::collections::HashMap<String, String> = ["state", "challenge", "redirect"].iter().filter_map(|k| req.q(k).map(|v| (k.to_string(), v))).collect();
    let Some(ar) = crate::passkeys::AppRequest::from_map(&m) else {
        return Ok(layout(&req, None, "", Head { title: "Sign in".into(), description: None, image: None }, html! { main.auth { div.box { h1 { "This link isn't valid" } p { "Open sign-in again from the app." } } } }));
    };
    let app_json = ar.json().to_string();
    let create = req.q("mode").as_deref() == Some("create");
    let me = signed_in(&req).await;
    let body = html! {
        main.auth data-app-auth=(app_json) {
            div.box #auth {
                h1 { @if create { "Make a passkey" } @else { "Sign in to the app" } }
                @if let Some(u) = &me {
                    p { "Signed in as " b { (u.s("display_name").unwrap_or_else(|| u.s("username").unwrap_or_default())) } "." }
                    @if create {
                        p.dim { "Save a passkey for this account (it syncs with iCloud Keychain), then you're back in the app." }
                        div.field data-passkey-only hidden { label { "Name" } input #passkey-name value="iPhone" maxlength="60"; }
                        button.btn.primary data-passkey-register data-name-from="#passkey-name" data-then-app hidden style="width:100%;justify-content:center" { "🔑 Make a passkey" }
                        p.dim data-passkey-missing hidden { "This device can't make passkeys here." }
                    }
                    button.btn style="width:100%;justify-content:center;margin-top:8px" data-app-continue { "Continue to the app" }
                } @else {
                    p { "Use your passkey, or your username and password." @if create { " After signing in you can make a passkey." } }
                    button.btn.primary type="button" data-passkey-login hidden style="width:100%;justify-content:center" { "🔑 Sign in with a passkey" }
                    form #login-form data-then-app=(if create { "create" } else { "" }) {
                        div.field { label { "Username" } input name="username" autocomplete="username" required; }
                        div.field { label { "Password" } input name="password" type="password" autocomplete="current-password" required; }
                        div.field #code-field hidden { label { "Authentication code" } input name="code" inputmode="numeric" autocomplete="one-time-code"; }
                        button.btn type="submit" style="width:100%;justify-content:center" { "Sign in with password" }
                    }
                }
                div.err {}
            }
        }
    };
    Ok(layout(&req, None, "", Head { title: "Sign in".into(), description: None, image: None }, body))
}

pub async fn upload(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/upload")) };
    let cats = api(&req, crate::routes::browse::list_categories, &[], &[]).await;
    let limit = crate::upload::limit_label(&req.app);
    let room = crate::upload::usage_line(&req.app, &user).await;
    let toggle = |name: &str, label: &str, hint: &str, on: bool| html! {
        label.toggle { input type="checkbox" name=(name) checked[on]; span.sw {} span { b { (label) } small { (hint) } } }
    };
    let body = html! {
        main.page data-page="upload" {
            div.page-head { div.grow { h1 { "Upload" } p { "Videos and images up to " (limit) " each. Leave details blank and AI fills them in." } @if let Some(r) = &room { p.dim.small #up-room { (r) } } } }
            (upload_tabs("files"))
            div.up-steps #up-steps hidden {}
            form.upload #upload novalidate {
                div.up-media {
                    label.drop.big #drop {
                        input type="file" #file accept="image/*,video/*" multiple hidden;
                        div.drop-empty { (icon("upload")) b { "Drop files here or click to choose" } span { "Add several at once: you fill in the details for each one in turn, then they upload in the order you picked them." } }
                        div.drop-preview hidden {}
                    }
                    div.drop-more {
                        label.btn.sm title="Every picture and video in a folder; each file's folder becomes its subcategory" { (icon("library")) "Choose a folder" input type="file" #folder multiple hidden; }
                        button.btn.sm type="button" #handoff-open title="Show a QR code: scan it to send photos and videos from your phone here" { (icon("upload")) "Send from your phone" }
                    }
                    div.file-info #file-info hidden {}
                    div.thumb-chooser #thumb-chooser hidden {
                        div.set-head { span.set-ico { (icon("camera")) } div { h3 { "Thumbnail" } p { "Pause the preview where you like and capture it, use an image, or take it from the source link." } } }
                        div.thumb-row {
                            div.thumb-box #thumb-box { span.dim { "Automatic" } }
                            div.thumb-acts {
                                button.btn.sm type="button" #thumb-capture { (icon("camera")) "Use current frame" }
                                label.btn.sm { (icon("upload")) "Upload image" input type="file" accept="image/*" #thumb-file hidden; }
                                button.btn.sm type="button" #thumb-source title="Use the thumbnail from the page in Source link (works with age-gated sites too)" { (icon("link")) "From source link" }
                                button.link type="button" #thumb-clear hidden { "Back to automatic" }
                            }
                        }
                        input.thumb-scrub type="range" #thumb-scrub min="0" max="1000" value="0" aria-label="Choose a frame";
                    }
                    section.queue #queue hidden {
                        div.queue-head { h3 { "Your files" } span.dim #queue-count {} }
                        button.btn.sm type="button" #apply-all title="Copy this file's categories, tags, visibility and options to every other file (their titles stay)" { "Use these details for all files" }
                        p.dim.small { "Fill in each file's details, then upload them all. Click a file to go back to it." }
                        ol.list #queue-list {}
                    }
                    section.ai-panel #ai-panel hidden {
                        div.set-head { span.set-ico { (icon("spark")) } div { h3 { "AI auto-fill" } p { "Suggest a title, category, subcategories and tags from the file. Fills only what's empty." } } }
                        button.btn #analyze type="button" { (icon("spark")) "Analyze" }
                        div #ai-result {}
                    }
                }
                div.up-form {
                    div.draft-row {
                        select #draft-pick aria-label="Saved details" { option value="" { "Use saved details…" } }
                        button.link type="button" #draft-save { "Save these details" }
                        button.link type="button" #draft-del hidden { "Delete" }
                    }
                    section.set-card {
                        h2 { "Details" }
                        div.field { label { "Title" } input name="title" maxlength="160" placeholder="Leave blank for AI"; }
                        div.field { label { "Description" } textarea name="description" rows="4" maxlength="2000" {} }
                        div.field { label { "Source link" } input name="source_url" type="url" inputmode="url" placeholder="https://"; }
                        div.field {
                            label { "Tags" }
                            div.tag-input #tag-input { input #tag-entry placeholder="Type a tag and press Enter"; }
                            input type="hidden" name="tags";
                            div.tag-tools { button.link type="button" #reuse-tags { (icon("library")) "Reuse tags from a post" } button.link type="button" #clear-tags hidden { "Clear tags" } }
                        }
                    }
                    section.set-card {
                        h2 { "Where it goes" }
                        div.field { label { "Category" } input name="category" data-suggest="cat-list" autocomplete="off" placeholder="Pick one or type a new one"; datalist #cat-list { @for c in cats["categories"].as_array().into_iter().flatten() { option value=(s(c, "name")) {} } } }
                        div #sub-slots {}
                        p.dim.small { "Subcategories nest under the main category: series, then character, then variant (up to " (nyxframe_forms::MAX_SUBCATEGORIES) "). New names are created for you." }
                        div #extra-cats {}
                        button.link #add-cat type="button" { (icon("plus")) "Also list it in another category" }
                        p.dim.small #extra-hint hidden { "Fits more than one? It shows up in every category you add here (up to " (nyxframe_forms::MAX_CATEGORIES) " in all)." }
                        div.place-err #place-err hidden {}
                        div.tag-tools { button.link type="button" #reuse-place { (icon("library")) "Reuse categories & subcategories from a post" } button.link type="button" #clear-place hidden { "Clear" } }
                    }
                    section.set-card {
                        h2 { "Visibility and options" }
                        div.row2 {
                            div.field { label { "Who can see it" } select name="visibility" { option value="public" { "Public" } option value="unlisted" { "Unlisted (link only)" } option value="private" { "Private" } } }
                            div.field { label { "Publish" } input type="datetime-local" name="publish_at"; }
                        }
                        div.field { label { "Delete automatically" } select name="expires_in_hours" { option value="" { "Never" } option value="24" { "After 1 day" } option value="72" { "After 3 days" } option value="168" { "After 7 days" } } }
                        div.toggles {
                            (toggle("auto_ai", "AI metadata", "Fill in a blank title, category or tags after upload.", true))
                            (toggle("is_adult", "18+", "Only shown to viewers who verified their age.", false))
                            (toggle("comments_enabled", "Comments", "Let people comment.", true))
                            (toggle("downloads_enabled", "Downloads", "Show the download button.", true))
                            (toggle("pinned", "Pin to channel", "Keep it at the top of your channel.", false))
                            (toggle("check_site_duplicates", "Check the whole site for duplicates", "Warn when something similar is already on Nyxframe.", true))
                            (toggle("keep_metadata", "Keep camera info", "Pictures keep their location, camera and time taken. Off: removed before they leave your device.", false))
                        }
                    }
                    section.set-card {
                        h2 { "Edit" }
                        div.field { label { "Turn" } select name="rotate" { option value="0" { "As it is" } option value="90" { "90° right" } option value="180" { "Upside down" } option value="270" { "90° left" } } }
                        div #edit-trim hidden {
                            div.row2 {
                                div.field { label { "Start at" } input name="trim_start" placeholder="0:00" inputmode="decimal"; button.link type="button" #trim-from-here { "From the preview" } }
                                div.field { label { "End at" } input name="trim_end" placeholder="the end" inputmode="decimal"; button.link type="button" #trim-to-here { "From the preview" } }
                            }
                            p.dim.small { "Cuts land on the nearest keyframe, without re-encoding. " button.link type="button" #trim-clear { "Clear" } }
                        }
                    }
                    div.up-submit {
                        div.progress #up-progress hidden { div {} }
                        div.up-status #up-status {}
                        div.err {}
                        div.row-actions {
                            button.btn type="button" #up-prev hidden { "Previous file" }
                            button.btn.primary type="submit" #up-go { (icon("upload")) "Upload" }
                            button.btn type="button" #up-cancel hidden { "Cancel" }
                        }
                    }
                }
            }
            section.set-card.up-history #up-history hidden {
                h2 { "Recent uploads" }
                ol.list {}
            }
            dialog #handoff-dialog {
                div.picker.handoff {
                    div.drawer-head { h2 { "Send from your phone" } button.iconbtn type="button" #handoff-close aria-label="Close" { (icon("x")) } }
                    p { "Scan this with your phone's camera. For the next 30 minutes it can send photos and videos to your account without signing in. They arrive private; finish their details here." }
                    div.handoff-qr #handoff-qr {}
                    input #handoff-link readonly aria-label="Link";
                }
            }
            dialog #picker-dialog {
                div.picker {
                    div.drawer-head { h2 #picker-title { "Reuse tags from a post" } button.iconbtn type="button" #picker-close aria-label="Close" { (icon("x")) } }
                    div.search.wide { (icon("search")) input #picker-q placeholder="Search your posts"; }
                    div.chips #picker-modes { label.chip { input type="radio" name="picker-mode" value="add" checked; " Add to my tags" } label.chip { input type="radio" name="picker-mode" value="replace"; " Replace my tags" } }
                    div.picker-grid #picker-grid {}
                }
            }
            (boot(&json!({ "categories": cats["categories"], "chunk": 4 * 1024 * 1024, "max_categories": nyxframe_forms::MAX_CATEGORIES, "max_subcategories": nyxframe_forms::MAX_SUBCATEGORIES })))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Upload"), body))
}

/// /upload/phone#<token>: sending files from a phone (see `upload_more::handoff`).
pub async fn upload_phone(req: Req) -> R<Reply> {
    let body = html! {
        main.page.narrow data-page="upload_phone" {
            div.page-head { div.grow { h1 { "Send to Nyxframe" } p { "Pick photos or videos. They go to the account that showed the QR code, as private posts to finish on the computer." } } }
            label.drop.big {
                input type="file" #phone-file accept="image/*,video/*" multiple hidden;
                div.drop-empty { (icon("upload")) b { "Choose photos or videos" } }
            }
            ol.list #phone-list {}
        }
    };
    Ok(layout(&req, None, "", Head::t("Send to Nyxframe"), body).header("Referrer-Policy", "no-referrer").header("X-Robots-Tag", "noindex, nofollow"))
}

/// The tabs over both upload pages.
fn upload_tabs(on: &str) -> Markup {
    let tab = |key: &str, href: &str, ico: &str, title: &str, sub: &str| html! {
        a.up-mode.on[on == key] href=(href) aria-current=[(on == key).then_some("page")] {
            span.up-mode-ico { (icon(ico)) }
            span.up-mode-txt { b { (title) } small { (sub) } }
        }
    };
    html! {
        nav.up-modes aria-label="Upload" {
            (tab("files", "/upload", "upload", "From your device", "Videos and images, one or many"))
            (tab("playlists", "/upload/playlists", "library", "From YouTube", "Playlists and channels, kept in sync"))
        }
    }
}

/// /upload/playlists: follow a YouTube playlist; its videos are downloaded
/// and posted with their own titles, in the categories set here.
/// /downloader (private, see `crate::downloader`): the shell the browser
/// module fills in.
pub(crate) fn downloader_page(req: &Req, user: &Value) -> Reply {
    let body = html! {
        main.page data-page="downloader" {
            div.page-head {
                div.grow { h1 { "Downloader" } p { "Paste a link from YouTube or any site yt-dlp knows, or a direct link to a video file. It's looked up as soon as you paste it, then downloaded to your device. Nothing is posted, and files are deleted from the server after a day." } }
            }
            div.dl-layout {
                section.set-card.dl-input {
                    div.field {
                        label for="dl-url" { "Link" }
                        div.dl-row {
                            input #dl-url type="url" inputmode="url" autocomplete="off" spellcheck="false" placeholder="https://www.youtube.com/watch?v=…";
                            button.btn #dl-clear type="button" hidden { (icon("x")) "Clear" }
                        }
                    }
                    p.dim.small #dl-status aria-live="polite" {}
                }
                section.set-card.dl-card #dl-card hidden {}
                section.set-card #dl-jobs-card {
                    h2 { "Your downloads" }
                    div #dl-jobs { p.dim { "Nothing yet." } }
                }
            }
        }
    };
    layout(req, Some(user), "", Head::t("Downloader"), body)
}

pub async fn upload_playlists(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/upload/playlists")) };
    let cats = api(&req, crate::routes::browse::list_categories, &[], &[]).await;
    let toggle = |name: &str, label: &str, hint: &str, on: bool| html! {
        label.toggle { input type="checkbox" name=(name) checked[on]; span.sw {} span { b { (label) } small { (hint) } } }
    };
    let body = html! {
        main.page data-page="playlists" {
            div.page-head {
                div.grow { h1 { "Upload" } p { "Follow a YouTube playlist or channel: every video is downloaded and posted with its own title, and each one is checked for new videos on its schedule (hourly unless you pick another). Every link you add stays saved." } }
                button.btn type="button" #pl-check-all { (icon("search")) "Check all now" }
            }
            (upload_tabs("playlists"))
            div.pl-layout {
                details.set-card #subs-import {
                    summary { b { "Import your YouTube subscriptions" } }
                    p.dim.small { "In Google Takeout choose YouTube and YouTube Music > subscriptions, then pick subscriptions.csv here. You choose which channels to follow; each one brings only its new videos from now on." }
                    div.row2 {
                        div.field { label { "File" } input type="file" #subs-file accept=".csv,.json,text/csv,application/json"; }
                        div.field { label { "Main category for their videos" } input #subs-cat value="YouTube" maxlength="80"; }
                    }
                    div #subs-list {}
                    div.btn-row { button.btn.primary type="button" #subs-follow hidden { "Follow selected" } span.dim #subs-state {} }
                }
                form.set-card #pl-form novalidate {
                    h2 #pl-form-title { "Add a playlist" }
                    div.field #pl-url-field { label { "Playlist or channel link" } input name="url" inputmode="url" placeholder="youtube.com/playlist?list=… or youtube.com/@channel" required; }
                    h3.pl-sub { "Categories" }
                    p.dim.small { "The main category, plus up to " (nyxframe_forms::MAX_CATEGORIES - 1) " more the videos are also listed in. Leave extra ones empty if you don't need them." }
                    div.field { label { "Main category" } input name="category" data-suggest="pl-cat-list" autocomplete="off" placeholder="Pick one or type a new one"; datalist #pl-cat-list { @for c in cats["categories"].as_array().into_iter().flatten() { option value=(s(c, "name")) {} } } }
                    div.pl-grid #pl-extras {}
                    h3.pl-sub { "Subcategories" }
                    p.dim.small { "Up to " (nyxframe_forms::MAX_SUBCATEGORIES) ", under the main category. New names are created for you." }
                    div.pl-grid #pl-subs {}
                    div.place-err #pl-err hidden {}
                    div.field { label { "Tags" } input name="tags" placeholder="Comma separated (optional)"; }
                    div.field { label { "Who can see them" } select name="visibility" { option value="public" { "Public" } option value="unlisted" { "Unlisted (link only)" } option value="private" { "Private" } } }
                    div.toggles {
                        (toggle("import_existing", "Import videos already in it", "Off: only videos added from now on.", true))
                        (toggle("is_adult", "18+", "Only shown to viewers who verified their age.", false))
                        (toggle("comments_enabled", "Comments", "Let people comment.", true))
                        (toggle("downloads_enabled", "Downloads", "Show the download button.", true))
                    }
                    h3.pl-sub { "Schedule" }
                    div.field { label { "Check for new videos" } select name="check_every_minutes" {
                        @for (m, l) in [(15, "Every 15 minutes"), (30, "Every 30 minutes"), (60, "Every hour"), (180, "Every 3 hours"), (360, "Every 6 hours"), (720, "Every 12 hours"), (1440, "Once a day")] {
                            option value=(m) selected[m == crate::playlists::CHECK_EVERY_MINUTES] { (l) }
                        }
                    } }
                    h3.pl-sub { "Filters" }
                    div.toggles { (toggle("skip_shorts", "Skip Shorts", "Leave out Shorts (a minute or less).", false)) }
                    div.pl-grid {
                        div.field { label { "Shortest (minutes)" } input name="min_minutes" type="number" min="0" step="1" placeholder="Any"; }
                        div.field { label { "Longest (minutes)" } input name="max_minutes" type="number" min="0" step="1" placeholder="Any"; }
                    }
                    div.field { label { "Title must include one of" } input name="include_words" placeholder="Comma separated, e.g. Ep, Episode"; }
                    div.field { label { "Skip titles with" } input name="exclude_words" placeholder="Comma separated, e.g. trailer, teaser"; }
                    div.pl-grid {
                        div.field { label { "At least this many views" } input name="min_views" type="number" min="0" step="1" placeholder="Any"; }
                        div.field { label { "Published on or after" } input name="published_after" type="date"; }
                    }
                    div.toggles { (toggle("skip_reuploads", "Skip re-uploads", "Leave out a video when one of your posts has the same title and length.", true)) }
                    h3.pl-sub { "Downloads" }
                    div.pl-grid {
                        div.field { label { "Quality" } select name="quality" { option value="1080" { "Up to 1080p" } option value="720" { "Up to 720p (smaller files)" } option value="480" { "Up to 480p (smallest)" } } }
                        div.field { label { "When a video leaves the playlist" } select name="on_removed" { option value="keep" { "Keep the post" } option value="flag" { "Keep it and tell me" } option value="hide" { "Make the post private" } } }
                    }
                    div.toggles { (toggle("squeeze", "Shrink big files later", "Big videos nobody is watching get re-encoded smaller to save room.", true)) }
                    h3.pl-sub { "Titles and extras" }
                    div.field { label { "Remove from titles" } input name="title_remove" placeholder="Comma separated, e.g.  - Nekopara Vol. 0"; }
                    div.toggles {
                        (toggle("add_to_collection", "Add to a collection", "Posts also go in a collection named after the playlist.", false))
                        (toggle("notify_owner", "Notify me", "A notification when videos are posted or fail.", true))
                        (toggle("digest", "Weekly summary instead", "One notification a week with what was posted and what failed.", false))
                    }
                    div.pl-preview #pl-preview hidden {}
                    p.dim.small { "Every video is checked against the whole site first: one that's already on Nyxframe isn't posted again." }
                    div.err {}
                    div.row-actions {
                        button.btn type="button" #pl-preview-go { (icon("search")) "Preview" }
                        button.btn.primary type="submit" #pl-go { (icon("plus")) "Start importing" }
                        button.btn type="button" #pl-cancel hidden { "Cancel" }
                    }
                }
                section.pl-list-wrap {
                    div.queue-head { h3 { "Your playlists" } span.dim #pl-count {} }
                    div #pl-list { p.dim { "Loading…" } }
                    div #pl-saved-wrap hidden {
                        div.queue-head { h3 { "Saved playlists" } span.dim #pl-saved-count {} }
                        p.dim.small { "Playlists you removed. Restore one to pick up where it left off (videos already done aren't downloaded again)." }
                        div #pl-saved {}
                    }
                }
            }
            (boot(&json!({ "max_categories": nyxframe_forms::MAX_CATEGORIES, "max_subcategories": nyxframe_forms::MAX_SUBCATEGORIES })))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Playlist imports"), body))
}

pub(crate) async fn not_found(req: &Req) -> R<Reply> {
    let user = signed_in(req).await;
    let body = html! { main.page { div.empty { h1 { "Not found" } p { "That page or post doesn't exist, or isn't visible to you." } a.btn.primary href="/" { "Go home" } } } };
    Ok(layout(req, user.as_ref(), "", Head { title: "Not found".into(), description: None, image: None }, body).status(404))
}
