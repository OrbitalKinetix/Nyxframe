//! The website (cinema layout): server-rendered pages for home, watch,
//! browse/category, search, trending, profiles, library, sign-in and upload.
//! Pages call the same query functions as the JSON API. Tools not rebuilt
//! here yet (Studio, Settings, Messages, Admin, ...) are still served by the
//! React app through the SPA fallback.

use crate::app::{is_site_owner, uid};
use crate::db::{J, Sql};
use crate::http::{R, Reply, Req};
use crate::media::{self, FROM_JOINS, decode_media_row, fetch_by_id, fetch_feed, finish_rows, select_cols_own};
use crate::routes::browse::{MediaFilter, query_media};
use crate::util::{cut, json_list, tobool};
use maud::{DOCTYPE, Markup, html};
use serde_json::{Value, json};

pub static SITE_CSS: &str = include_str!("../static/site.css");
pub static SITE_JS: &str = include_str!("../static/site.js");

pub async fn css(_req: Req) -> R<Reply> {
    Ok(Reply::text(200, SITE_CSS, "text/css; charset=utf-8").header("Cache-Control", "public, max-age=3600"))
}
pub async fn js(_req: Req) -> R<Reply> {
    Ok(Reply::text(200, SITE_JS, "application/javascript; charset=utf-8").header("Cache-Control", "public, max-age=3600"))
}

// ---- small formatting helpers ------------------------------------------------------------------
fn s(v: &Value, k: &str) -> String {
    v.s(k).unwrap_or_default()
}

fn compact(n: i64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M", n as f64 / 1e6),
        n if n >= 10_000 => format!("{}K", n / 1000),
        n if n >= 1_000 => format!("{:.1}K", n as f64 / 1e3),
        n => n.to_string(),
    }
}

fn ago(ts: &str) -> String {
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

fn title_of(m: &Value) -> String {
    m.s("title").filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled".into())
}

fn initials(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "?".into())
}

fn big(url: &str, w: &str) -> String {
    url.replacen("w=640", &format!("w={w}"), 1)
}

fn icon(name: &str) -> Markup {
    let d = match name {
        "search" => "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14Zm9 16-4.35-4.35",
        "play" => "M7 4v16l13-8z",
        "heart" => "M12 20s-7-4.4-7-10a4 4 0 0 1 7-2.6A4 4 0 0 1 19 10c0 5.6-7 10-7 10Z",
        "bookmark" => "M6 4h12v16l-6-4-6 4z",
        "download" => "M12 4v11m0 0-4-4m4 4 4-4M5 20h14",
        "upload" => "M12 20V9m0 0-4 4m4-4 4 4M5 4h14",
        "home" => "M4 11 12 4l8 7v9h-5v-6H9v6H4z",
        "grid" => "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z",
        "library" => "M5 4v16M10 4v16M15 5l4 15",
        "info" => "M12 8h.01M11 12h1v5h1M12 3a9 9 0 1 0 0 18 9 9 0 0 0 0-18Z",
        _ => "",
    };
    html! { svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" { path d=(d) {} } }
}

// ---- layout ------------------------------------------------------------------------------------
struct Head {
    title: String,
    description: Option<String>,
    image: Option<String>,
}

fn layout(req: &Req, user: Option<&Value>, active: &str, head: Head, body: Markup) -> Reply {
    let nav = [("/", "Home"), ("/browse", "Browse"), ("/trending", "Trending"), ("/library", "My Library")];
    let page = html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                meta name="theme-color" content="#07080c";
                title { (head.title) " · Nyxframe" }
                @if let Some(d) = &head.description { meta name="description" content=(d); meta property="og:description" content=(d); }
                meta property="og:title" content=(head.title);
                meta property="og:site_name" content="Nyxframe";
                @if let Some(i) = &head.image { meta property="og:image" content=(i); meta name="twitter:card" content="summary_large_image"; }
                link rel="icon" href="/favicon.ico";
                link rel="preconnect" href="https://fonts.googleapis.com";
                link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter:wght@400;500;600;700&family=Outfit:wght@600;700&display=swap";
                link rel="stylesheet" href="/site/site.css";
            }
            body data-signed-in=[user.map(|_| "1")] {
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
                    }
                    @match user {
                        Some(u) => {
                            a.btn href="/upload" { (icon("upload")) "Upload" }
                            div.menu {
                                @if let Some(av) = u.s("avatar_url") { img.avatar src=(av) alt="" tabindex="0"; }
                                @else { button.avatar { (initials(&s(u, "username"))) } }
                                div {
                                    a href=(format!("/users/{}", s(u, "username"))) { "Profile" }
                                    a href="/library" { "My Library" }
                                    a href="/studio" { "Studio" }
                                    a href="/collections" { "Collections" }
                                    a href="/messages" { "Messages" }
                                    a href="/settings" { "Settings" }
                                    @if is_site_owner(u) { a href="/admin" { "Admin" } }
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
                    a href="/upload" { (icon("upload")) "Upload" }
                }
                footer {
                    span { "Nyxframe" }
                    a href="/status" { "Status" }
                    a href="/other-projects" { "Apps" }
                    a href="/api-docs" { "API" }
                    a href="/feed.xml" { "RSS" }
                }
                script src="/site/site.js" defer {}
            }
        }
    };
    Reply::html(page.into_string()).header("Cache-Control", "private, no-cache")
}

async fn signed_in(req: &Req) -> Option<Value> {
    let id = req.viewer().await?;
    req.app.get_user(id).await.map(|u| req.with_user_urls(u))
}

// ---- cards / rows ------------------------------------------------------------------------------
fn card(m: &Value, tall: bool, progress: Option<f64>) -> Markup {
    let id = m.i("id").unwrap_or(0);
    let locked = tobool(m.get("locked"));
    let video = m.s("media_kind").as_deref() == Some("video");
    let img = if tall { m.s("preview_url").or(m.s("thumb_url")) } else { m.s("thumb_url").or(m.s("preview_url")) };
    let who = m.s("display_name").or(m.s("username")).unwrap_or_default();
    html! {
        a.card href=(format!("/media/{id}")) {
            div.poster.locked[locked] {
                @if let Some(src) = &img { img src=(src) alt="" loading="lazy" decoding="async"; }
                @if locked { div.lock { "18+" } }
                @if video { span.badge.play { "▶" } }
                @if let Some(p) = progress { div.bar style=(format!("width:{:.0}%", (p * 100.0).clamp(2.0, 100.0))) {} }
            }
            div.t { (title_of(m)) }
            div.s { (who) " · " (compact(m.i("views").unwrap_or(0))) " views" }
        }
    }
}

fn row(title: &str, more: Option<&str>, items: &[Value], tall: bool) -> Markup {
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

fn grid(items: &[Value]) -> Markup {
    if items.is_empty() {
        return html! { div.empty { "Nothing here yet." } };
    }
    html! { div.grid { @for m in items { (card(m, false, None)) } } }
}

const RECENT: &str = "m.pinned_at DESC NULLS LAST, m.created_at DESC";
const HOT: &str = "(m.views + (SELECT COUNT(DISTINCT lk.user_id) FROM media_likes lk WHERE lk.media_id = m.id) * 3 + (SELECT COUNT(*) FROM media_comments cmc WHERE cmc.media_id = m.id) * 2) DESC, m.created_at DESC";

async fn continue_rows(req: &Req, uid_: i64) -> Vec<Value> {
    let adult = req.app.viewer_adult_allowed(Some(uid_)).await;
    let prog = req
        .app
        .db
        .all(
            "SELECT wp.media_id, wp.position_seconds, wp.duration_seconds FROM media_watch_progress wp JOIN media_items m ON m.id = wp.media_id AND m.deleted_at IS NULL WHERE wp.user_id=$1 ORDER BY wp.updated_at DESC LIMIT 12",
            &[uid_.into()],
        )
        .await;
    let mut out = vec![];
    for p in prog {
        if let Some(mut it) = fetch_by_id(req, p.i("media_id").unwrap_or(0), Some(uid_)).await {
            decode_media_row(req, &mut it, adult);
            if let (Some(pos), Some(d)) = (p.f("position_seconds"), p.f("duration_seconds").filter(|d| *d > 0.0)) {
                it["watch_progress"] = json!(pos / d);
            }
            out.push(it);
        }
    }
    out
}

// ---- home ----------------------------------------------------------------------------------------
pub async fn home(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let week = fetch_feed(&req, viewer, |q| Some(format!("m.created_at > now() - ({} || ' days')::interval", q.bind("14"))), HOT, 18, 0).await.unwrap_or_default();
    let fresh = fetch_feed(&req, viewer, |_| None, RECENT, 20, 0).await.unwrap_or_default();
    let videos = fetch_feed(&req, viewer, |_| Some("m.media_kind='video'".into()), RECENT, 18, 0).await.unwrap_or_default();
    let all_time = fetch_feed(&req, viewer, |_| None, "m.views DESC, m.created_at DESC", 18, 0).await.unwrap_or_default();
    let hero = week.iter().chain(fresh.iter()).find(|m| m.s("media_kind").as_deref() == Some("video") && !tobool(m.get("locked"))).or_else(|| week.first()).or_else(|| fresh.first()).cloned();
    let cats = req
        .app
        .db
        .all(
            "SELECT c.id, c.name, COUNT(m.id) AS n FROM categories c JOIN media_items m ON m.category_id=c.id AND m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false GROUP BY c.id HAVING COUNT(m.id) >= 4 ORDER BY n DESC LIMIT 6",
            &[],
        )
        .await;
    let mut cat_rows = vec![];
    for c in &cats {
        let cid = c.i("id").unwrap_or(0);
        let items = fetch_feed(&req, viewer, move |q| Some(format!("m.category_id={}", q.bind(cid))), RECENT, 18, 0).await.unwrap_or_default();
        cat_rows.push((s(c, "name"), cid, items));
    }
    let (cont, for_you) = match viewer {
        Some(v) => {
            let fy = fetch_feed(&req, viewer, move |q| Some(format!("m.user_id IN (SELECT followed_id FROM user_follows WHERE follower_id={})", q.bind(v))), RECENT, 18, 0).await.unwrap_or_default();
            (continue_rows(&req, v).await, fy)
        }
        None => (vec![], vec![]),
    };
    let body = html! {
        @if let Some(h) = &hero {
            @let id = h.i("id").unwrap_or(0);
            @let video = h.s("media_kind").as_deref() == Some("video");
            @let bg = h.s("thumb_url").map(|t| big(&t, "1440")).unwrap_or_default();
            section.hero {
                @if video {
                    video.bg muted loop playsinline poster=(bg) data-src=(format!("/api/media/{id}/hls/480p/playlist.m3u8{}", h.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default())) data-autoplay="1" {}
                } @else {
                    div.bg style=(format!("background-image:url('{bg}')")) {}
                }
                div.info {
                    div.kicker { "Featured this week" }
                    h1 { (title_of(h)) }
                    div.meta {
                        span { (h.s("display_name").or(h.s("username")).unwrap_or_default()) }
                        span { (compact(h.i("views").unwrap_or(0))) " views" }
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
            (row("Trending now", Some("/trending"), &week, false))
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
pub async fn watch(req: Req) -> R<Reply> {
    let Some(id) = req.p("media_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let item = fetch_by_id(&req, id, viewer).await;
    if media::ensure_visible(&req, item.as_ref(), viewer).await.is_err() {
        return not_found(&req).await;
    }
    let mut item = item.unwrap();
    let similar = crate::routes::media_actions::compute_similar(&req, id, &item, adult, 16, 0).await;
    let db = &req.app.db;
    let key = viewer.map(|v| format!("user:{v}")).unwrap_or_else(|| format!("ip:{}", req.client_ip));
    if db.opt("INSERT INTO media_views (media_id, viewer_key) VALUES ($1, $2) ON CONFLICT (media_id, viewer_key) DO NOTHING RETURNING media_id", &[id.into(), key.into()]).await.is_some() {
        let _ = db.exec("UPDATE media_items SET views=views+1 WHERE id=$1", &[id.into()]).await;
    }
    decode_media_row(&req, &mut item, adult);
    let comments = db
        .all(
            "SELECT cm.id, cm.body, cm.created_at, u.username, CASE WHEN u.public_profile THEN u.display_name ELSE u.username END AS display_name, \
               CASE WHEN u.public_profile THEN u.avatar_path ELSE NULL END AS avatar_path, u.id AS user_id \
             FROM media_comments cm JOIN users u ON u.id = cm.user_id WHERE cm.media_id = $1 ORDER BY cm.created_at ASC LIMIT 80",
            &[id.into()],
        )
        .await;
    let resume = match viewer {
        Some(v) => db.opt("SELECT position_seconds FROM media_watch_progress WHERE user_id=$1 AND media_id=$2", &[v.into(), id.into()]).await.and_then(|r| r.f("position_seconds")).unwrap_or(0.0),
        None => 0.0,
    };
    let locked = tobool(item.get("locked"));
    let video = item.s("media_kind").as_deref() == Some("video");
    let qs = item.s("url").and_then(|u| u.split_once('?').map(|(_, q)| format!("?{q}"))).unwrap_or_default();
    let who = item.s("display_name").or(item.s("username")).unwrap_or_default();
    let tags = json_list(item.get("tags"));
    let poster = item.s("thumb_url").map(|t| big(&t, "1440"));
    let body = html! {
        section.theatre {
            div.stage {
                @if locked {
                    div.empty { "This post is marked 18+. " a.btn href="/settings" { "Verify your age" } " to view it." }
                } @else if video {
                    div.quality {
                        select #quality aria-label="Quality" {
                            option value="auto" { "Auto" }
                            @if tobool(item.get("direct_play")) { option value="direct" { "Original (direct)" } }
                            option value="original" { "Original" }
                            @for q in ["1080p", "720p", "480p", "144p"] { option value=(q) { (q) } }
                        }
                    }
                    video #player controls playsinline preload="metadata" poster=[poster.as_deref()] data-id=(id) data-qs=(qs) data-resume=(resume) data-direct=(item.s("url").unwrap_or_default()) {}
                } @else {
                    img src=(item.s("preview_url").map(|p| crate::util::append_query(&p, "size", "detail")).unwrap_or_default()) alt=(title_of(&item));
                }
            }
        }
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
                    @if tobool(item.get("downloads_enabled")) && !locked { a.btn href=(item.s("download_url").unwrap_or_default()) { (icon("download")) "Download" } }
                }
                div.desc {
                    div.stats {
                        (compact(item.i("views").unwrap_or(0))) " views · "
                        @if let Some(c) = item.s("category_name") { a href=(format!("/category/{}", item.i("category_id").unwrap_or(0))) { (c) } }
                        @for sub in item["subcategory_names"].as_array().into_iter().flatten() { " · " (sub.as_str().unwrap_or("")) }
                    }
                    @match item.s("description").filter(|d| !d.is_empty()) { Some(d) => (d), None => span style="color:var(--dim)" { "No description." } }
                    @if let Some(src) = item.s("source_url") { div style="margin-top:8px" { "Source: " a href=(src) rel="nofollow noopener" target="_blank" style="color:var(--accent2)" { (cut(&src, 80)) } } }
                    div.tags { @for t in tags.as_array().into_iter().flatten() { @let t = t.as_str().unwrap_or(""); a href=(format!("/search?tags={}", urlencoding::encode(t))) { "#" (t) } } }
                }
                section.comments {
                    h3 { (comments.len()) " comments" }
                    @if tobool(item.get("comments_enabled")) {
                        @if user.is_some() {
                            form.compose #comment-form data-id=(id) { textarea rows="2" placeholder="Add a comment…" maxlength="500" {} button.btn.primary type="submit" { "Post" } }
                        } @else { p { a href=(format!("/login?next=/media/{id}")) style="color:var(--accent2)" { "Sign in" } " to comment." } }
                    }
                    @for c in &comments {
                        div.comment {
                            @if c.s("avatar_path").is_some() { img.avatar src=(format!("/api/users/{}/avatar", c.i("user_id").unwrap_or(0))) alt=""; } @else { span.avatar { (initials(&s(c, "username"))) } }
                            div { b { (c.s("display_name").unwrap_or_default()) } span { (ago(&s(c, "created_at"))) } p { (s(c, "body")) } }
                        }
                    }
                }
            }
            aside.side {
                h3 { "Up next" }
                @for m in &similar { (card(m, false, None)) }
                @if similar.is_empty() { p style="color:var(--dim)" { "Nothing similar yet." } }
            }
        }
    };
    let head = Head { title: title_of(&item), description: item.s("description").map(|d| cut(&d, 200)).or(Some(format!("Shared by @{} on Nyxframe", s(&item, "username")))), image: if locked { None } else { poster } };
    Ok(layout(&req, user.as_ref(), "", head, body))
}

// ---- browse / category / search / trending -------------------------------------------------------
fn pager(req: &Req, offset: i64, limit: i64, got: usize) -> Markup {
    if (got as i64) < limit {
        return html! {};
    }
    let mut q: Vec<String> = req.query.iter().filter(|(k, _)| k.as_str() != "offset").map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
    q.push(format!("offset={}", offset + limit));
    html! { div.more { a.btn href=(format!("{}?{}", req.path, q.join("&"))) { "Load more" } } }
}

async fn listing(req: &Req, viewer: Option<i64>, mut f: MediaFilter) -> (Vec<Value>, i64, i64) {
    let limit = 48;
    let offset = req.qi("offset").unwrap_or(0).max(0);
    if let Some(k) = req.q("kind") {
        f.media_kind = Some(k);
    }
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let rows = query_media(req, viewer, adult, &f, limit, offset).await.map(|(r, _)| r).unwrap_or_default();
    (rows, offset, limit)
}

fn sort_chips(req: &Req) -> Markup {
    let cur = req.q("sort").unwrap_or_else(|| "new".into());
    let kind = req.q("kind");
    let link = |sort: &str, kind: Option<&str>| {
        let mut q = vec![format!("sort={sort}")];
        if let Some(k) = kind {
            q.push(format!("kind={k}"));
        }
        if let Some(t) = req.q("q") {
            q.push(format!("q={}", urlencoding::encode(&t)));
        }
        format!("{}?{}", req.path, q.join("&"))
    };
    html! {
        div.chips {
            @for (k, l) in [("new", "Newest"), ("trending", "Trending"), ("popular", "Most liked"), ("views", "Most viewed"), ("old", "Oldest")] {
                a.chip.on[cur == k] href=(link(k, kind.as_deref())) { (l) }
            }
            a.chip.on[kind.is_none()] href=(link(&cur, None)) { "All" }
            a.chip.on[kind.as_deref() == Some("video")] href=(link(&cur, Some("video"))) { "Videos" }
            a.chip.on[kind.as_deref() == Some("image")] href=(link(&cur, Some("image"))) { "Images" }
        }
    }
}

pub async fn browse(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let cats = req
        .app
        .db
        .all(
            "SELECT c.id, c.name, COUNT(m.id) AS n, MAX(m.id) FILTER (WHERE m.is_adult=false AND m.visibility='public') AS cover FROM categories c \
             LEFT JOIN media_items m ON m.category_id=c.id AND m.deleted_at IS NULL GROUP BY c.id HAVING COUNT(m.id) > 0 ORDER BY n DESC",
            &[],
        )
        .await;
    let (rows, offset, limit) = listing(&req, viewer, MediaFilter::from_query(&req)).await;
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "Browse" } p { "Every category, newest first." } } }
            div.tiles style="margin-bottom:34px" {
                @for c in &cats {
                    a.tile href=(format!("/category/{}", c.i("id").unwrap_or(0))) {
                        @if let Some(cv) = c.i("cover") { img src=(format!("/api/media/{cv}/thumb.webp?w=640")) alt="" loading="lazy"; }
                        div { b { (s(c, "name")) } span { (c.i("n").unwrap_or(0)) " posts" } }
                    }
                }
            }
            (sort_chips(&req))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
        }
    };
    Ok(layout(&req, user.as_ref(), "/browse", Head { title: "Browse".into(), description: None, image: None }, body))
}

pub async fn category(req: Req) -> R<Reply> {
    let Some(cid) = req.p("category_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let Some(c) = req.app.db.opt("SELECT id, name FROM categories WHERE id=$1", &[cid.into()]).await else { return not_found(&req).await };
    let subs = req
        .app
        .db
        .all("SELECT s.id, s.name, COUNT(ms.media_id) AS n FROM subcategories s JOIN media_item_subcategories ms ON ms.subcategory_id=s.id WHERE s.category_id=$1 GROUP BY s.id ORDER BY n DESC LIMIT 30", &[cid.into()])
        .await;
    let mut f = MediaFilter::from_query(&req);
    f.category_id = Some(cid);
    let (rows, offset, limit) = listing(&req, viewer, f).await;
    let cur_sub = req.qi("subcategory_id");
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { (s(&c, "name")) } } }
            @if !subs.is_empty() {
                div.chips {
                    a.chip.on[cur_sub.is_none()] href=(format!("/category/{cid}")) { "Everything" }
                    @for sb in &subs { a.chip.on[cur_sub == sb.i("id")] href=(format!("/category/{cid}?subcategory_id={}", sb.i("id").unwrap_or(0))) { (s(sb, "name")) } }
                }
            }
            (sort_chips(&req))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
        }
    };
    Ok(layout(&req, user.as_ref(), "/browse", Head { title: s(&c, "name"), description: None, image: None }, body))
}

pub async fn search(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let q = req.q("q").unwrap_or_default();
    let tags = req.q("tags");
    let (rows, offset, limit) = listing(&req, viewer, MediaFilter::from_query(&req)).await;
    let people = if q.trim().len() >= 2 {
        let like = crate::routes::browse::like_escape(q.trim());
        req.app.db.all("SELECT id, username, display_name, avatar_path FROM users WHERE public_profile AND (username ILIKE $1 OR display_name ILIKE $1) ORDER BY username LIMIT 8", &[like.into()]).await
    } else {
        vec![]
    };
    let heading = if let Some(t) = &tags { format!("#{t}") } else if q.is_empty() { "Search".into() } else { format!("“{q}”") };
    let body = html! {
        main.page {
            form.search action="/search" style="margin-bottom:18px" { (icon("search")) input name="q" value=(q) placeholder="Search titles, tags, people" style="width:100%;max-width:560px;padding:12px 14px 12px 38px"; }
            div.page-head { div.grow { h1 { (heading) } @if !q.is_empty() || tags.is_some() { p { (rows.len()) @if rows.len() as i64 >= limit { "+" } " results" } } } }
            @if !people.is_empty() {
                div.chips { @for p in &people { a.chip href=(format!("/users/{}", s(p, "username"))) { "@" (s(p, "username")) } } }
            }
            (sort_chips(&req))
            (grid(&rows))
            (pager(&req, offset, limit, rows.len()))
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
    let Some(p) = crate::routes::social::public_profile_row(&req, &username, viewer).await else { return not_found(&req).await };
    let p = req.with_user_urls(p);
    let pid = p.i("id").unwrap_or(0);
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let mut q = Sql::new();
    let vt = q.bind(viewer.unwrap_or(0).to_string());
    let t = q.bind(pid);
    let adult_clause = if adult { "" } else { "AND m.is_adult=false" };
    let sql = format!("{} {FROM_JOINS} WHERE m.user_id={t} AND m.deleted_at IS NULL AND (m.visibility='public' OR m.user_id::text={vt}) {adult_clause} ORDER BY m.pinned_at DESC NULLS LAST, m.created_at DESC LIMIT 96", select_cols_own(&vt));
    let mut rows = req.app.db.all(&sql, &q.params).await;
    finish_rows(&req, &mut rows, adult).await;
    let (videos, images): (Vec<Value>, Vec<Value>) = rows.iter().cloned().partition(|m| m.s("media_kind").as_deref() == Some("video"));
    let name = p.s("display_name").unwrap_or_else(|| s(&p, "username"));
    let following = tobool(p.get("followed_by_me"));
    let body = html! {
        section.profile-hero {
            @if let Some(av) = p.s("avatar_url") { img.avatar src=(av) alt=""; } @else { span.avatar { (initials(&name)) } }
            div style="flex:1;min-width:240px" {
                h1 { (name) }
                div style="color:var(--dim)" { "@" (s(&p, "username")) @if let Some(h) = p.s("profile_headline") { " · " (h) } }
                @if let Some(b) = p.s("bio") { p { (b) } }
                div.counts {
                    span { b { (p.i("media_count").unwrap_or(0)) } "posts" }
                    @if let Some(n) = p.i("follower_count") { span { b { (n) } "followers" } }
                    @if let Some(n) = p.i("following_count") { span { b { (n) } "following" } }
                }
            }
            @if viewer.is_some() && viewer != Some(pid) {
                button.btn.primary[!following] #follow data-id=(pid) data-following=(following) onclick="fetch('/api/users/'+this.dataset.id+'/follow',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({following:this.dataset.following!=='true'})}).then(()=>location.reload())" { @if following { "Following" } @else { "Follow" } }
            } @else if viewer == Some(pid) { a.btn href="/settings" { "Edit profile" } }
        }
        main.rows style="margin-top:0" {
            (row("Videos", None, &videos, false))
            @if !images.is_empty() { section.row { div.row-head { h2 { "Gallery" } } div style="padding:0 var(--gutter)" { (grid(&images)) } } }
            @if rows.is_empty() { div.empty { "No public posts yet." } }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head { title: name, description: p.s("bio").map(|b| cut(&b, 200)), image: p.s("avatar_url") }, body))
}

pub async fn library(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/library")) };
    let v = uid(&user);
    let cont = continue_rows(&req, v).await;
    let liked = fetch_feed(&req, Some(v), move |q| Some(format!("EXISTS (SELECT 1 FROM media_likes ml WHERE ml.media_id=m.id AND ml.user_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let saved = fetch_feed(&req, Some(v), move |q| Some(format!("EXISTS (SELECT 1 FROM media_bookmarks b2 WHERE b2.media_id=m.id AND b2.user_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let following = fetch_feed(&req, Some(v), move |q| Some(format!("m.user_id IN (SELECT followed_id FROM user_follows WHERE follower_id={})", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let mine = fetch_feed(&req, Some(v), move |q| Some(format!("m.user_id={}", q.bind(v))), RECENT, 30, 0).await.unwrap_or_default();
    let body = html! {
        main.page style="padding-left:0;padding-right:0" {
            div.page-head style="padding:0 var(--gutter)" { div.grow { h1 { "My Library" } p { "Pick up where you left off." } } a.btn href="/studio" { "Open Studio" } }
            (row("Continue watching", None, &cont, false))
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

pub async fn upload(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/upload")) };
    let cats = req.app.db.all("SELECT id, name FROM categories ORDER BY name", &[]).await;
    let body = html! {
        main.page {
            div.upload-wrap {
                div.page-head { div.grow { h1 { "Upload" } p { "Videos and images up to " (crate::upload::limit_label(&req.app)) ". Leave the details blank and AI will suggest them." } } }
                form #upload {
                    div.drop { "Drop a file or click to choose" }
                    input type="file" name="file" accept="image/*,video/*" hidden;
                    div.field { label { "Title" } input name="title" maxlength="160"; }
                    div.field { label { "Description" } textarea name="description" rows="3" maxlength="2000" {} }
                    div.row2 {
                        div.field { label { "Category" } select name="category_id" { option value="" { "Let AI choose" } @for c in &cats { option value=(c.i("id").unwrap_or(0)) { (s(c, "name")) } } } }
                        div.field { label { "Visibility" } select name="visibility" { option value="public" { "Public" } option value="unlisted" { "Unlisted" } option value="private" { "Private" } } }
                    }
                    div.field { label { "Tags (comma separated)" } input name="tags"; }
                    div.field { label { input type="checkbox" name="auto_ai" checked; " Suggest title, tags and category with AI" } }
                    div.field { label { input type="checkbox" name="is_adult"; " This post is 18+" } }
                    div.progress { div {} }
                    div.err {}
                    button.btn.primary type="submit" { (icon("upload")) "Upload" }
                }
            }
        }
    };
    Ok(layout(&req, Some(&user), "", Head { title: "Upload".into(), description: None, image: None }, body))
}

async fn not_found(req: &Req) -> R<Reply> {
    let user = signed_in(req).await;
    let body = html! { main.page { div.empty { h1 { "Not found" } p { "That page or post doesn't exist, or isn't visible to you." } a.btn.primary href="/" { "Go home" } } } };
    Ok(layout(req, user.as_ref(), "", Head { title: "Not found".into(), description: None, image: None }, body).status(404))
}
