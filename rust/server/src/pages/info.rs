//! Status, API docs, other apps, year in review, and static files
//! (favicon, manifest, icons, service worker).

use super::{Head, ago, api, compact, icon, layout, signed_in, title_of};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::{account as acc, browse as brw};
use maud::html;

pub async fn status(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let st = api(&req, acc::public_status, &[], &[]).await;
    let ok = st["ok"].as_bool() == Some(true);
    let incidents = st["incidents"].as_array().cloned().unwrap_or_default();
    let body = html! {
        main.page.narrow {
            div.status-hero.good[ok] {
                span.big-dot {}
                div { h1 { @if ok { "All systems normal" } @else { "Some things need attention" } } p { "Checked " (ago(&st.s("server_time").unwrap_or_default())) } }
            }
            div.checks-grid {
                div.check-tile { span { "Website & API" } b.ok { "Up" } }
                div.check-tile { span { "Database" } @if st["database_reachable"].as_bool() == Some(true) { b.ok { "Reachable" } } @else { b.bad { "Unreachable" } } }
                div.check-tile { span { "Open incidents" } b { (st.i("active_incident_count").unwrap_or(0)) } }
            }
            h2.sub { "Incident history" }
            @if incidents.is_empty() { div.empty.small { "No incidents reported." } }
            div.timeline {
                @for i in &incidents {
                    div.ti.open[i["resolved"].as_bool() != Some(true)] {
                        span.pill.(i.s("severity").unwrap_or_default()) { (i.s("severity").unwrap_or_default()) }
                        b { (i.s("title").unwrap_or_default()) }
                        @if let Some(d) = i.s("description").filter(|d| !d.is_empty()) { p { (d) } }
                        span.dim { "Started " (ago(&i.s("started_at").unwrap_or_default())) @if let Some(r) = i.s("resolved_at") { " · resolved " (ago(&r)) } @else { " · ongoing" } }
                    }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t("Status"), body))
}

const ENDPOINTS: &[(&str, &str, &str)] = &[
    ("GET", "/api/media", "List or search public posts. Query: q, tags, category_id, media_kind, color, sort, limit, offset."),
    ("GET", "/api/media/:id", "One post with comments and reactions."),
    ("GET", "/api/media/trending", "Trending posts over days=1, 7 or 30."),
    ("GET", "/api/media/random", "One random post you're allowed to see."),
    ("GET", "/api/media/:id/thumb", "Thumbnail image; add ?w= for a width."),
    ("GET", "/api/media/:id/file", "The original file (supports Range requests)."),
    ("GET", "/api/media/:id/hls/master.m3u8", "Adaptive video stream (HLS)."),
    ("GET", "/api/users/:username", "A public profile."),
    ("GET", "/api/users/search", "Search people by name or bio (q=)."),
    ("GET", "/api/leaderboard", "Top creators (window=7d, 30d or all)."),
    ("GET", "/api/status", "Service health and incident history."),
    ("POST", "/api/media", "Upload a file (multipart: file, title, description, tags, visibility). Needs a key."),
    ("POST", "/api/media/:id/like", "Like or unlike: {\"liked\": true}. Needs a key."),
    ("GET", "/feed.xml", "RSS of new posts. Also /feed/user/<name>.xml, /feed/tag/<tag>.xml, /feed/category/<id>.xml."),
];

pub async fn api_docs(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let origin = req.origin();
    let body = html! {
        main.page.narrow {
            div.page-head { div.grow { div.kicker { "Developers" } h1 { "Nyxframe API" } p { "JSON over HTTPS. Public reads need no key; anything that writes needs an API key from Settings → Developer." } } }
            div.code-card {
                b { "Authenticate" }
                pre { "curl -H \"Authorization: Bearer gk_your_key\" " (origin) "/api/me" }
            }
            div.endpoints {
                @for (m, p, d) in ENDPOINTS {
                    div.ep { span.method.(m.to_lowercase()) { (m) } code { (p) } p { (d) } }
                }
            }
            p.dim { "Errors come back as {\"detail\": \"…\"} with a matching HTTP status. Lists take limit and offset." }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t("API"), body))
}

pub async fn other_projects(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let apps = [
        ("nyxframe", "Nyxframe for iPhone and Apple TV", "This site as a native app, with the swipe feed and the big-screen player.", Some("/api/projects/nyxframe/download"), None),
        ("lumisound", "Lumisound", "A music app for iPhone.", Some("/api/projects/lumisound/download"), None),
        ("swarmpanel", "SwarmPanel", "Dashboard and control panel for a Discord bot swarm.", None, Some("https://swarmpanel.xenusanimations.studio")),
    ];
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "Apps" } p { "Other things made alongside Nyxframe. iPhone apps install with AltStore or a signing tool." } } }
            div.apps {
                @for (id, name, tag, dl, link) in apps {
                    div.app-card {
                        img src=(format!("/site/img/{id}.png")) alt="" loading="lazy";
                        div { h3 { (name) } p { (tag) } }
                        @if let Some(d) = dl { a.btn.primary href=(d) data-ipa { (icon("download")) "Download latest" } }
                        @if let Some(l) = link { a.btn href=(l) target="_blank" rel="noopener" { "Open" } }
                    }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t("Apps"), body))
}

pub async fn year_recap(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/year-recap")) };
    let mut q = vec![];
    if let Some(y) = req.qi("year") {
        q.push(("year", y.to_string()));
    }
    let r = api(&req, brw::year_recap, &[], &q).await;
    let year = r.i("year").unwrap_or(2026);
    let tp = &r["top_post"];
    let body = html! {
        main.recap {
            div.recap-hero {
                div.kicker { "Your year on Nyxframe" }
                h1 { (year) }
                div.chips.center { @for y in (year - 2)..=(year + 1).min(chrono::Utc::now().format("%Y").to_string().parse().unwrap_or(year)) { a.chip.on[y == year] href=(format!("/year-recap?year={y}")) { (y) } } }
            }
            div.recap-grid {
                div.stat-big { b { (compact(r.i("post_count").unwrap_or(0))) } span { "posts" } }
                div.stat-big { b { (compact(r.i("total_views").unwrap_or(0))) } span { "views" } }
                div.stat-big { b { (compact(r.i("total_likes_received").unwrap_or(0))) } span { "likes received" } }
                div.stat-big { b { (compact(r.i("total_comments_received").unwrap_or(0))) } span { "comments" } }
                div.stat-big { b { (compact(r.i("likes_given").unwrap_or(0))) } span { "likes given" } }
                @if let Some(t) = r.s("top_tag") { div.stat-big { b { "#" (t) } span { "your top tag" } } }
            }
            @if let Some(id) = tp.i("id") {
                a.recap-top href=(format!("/media/{id}")) {
                    @if let Some(th) = tp.s("thumb_url") { img src=(super::big(&th, "1280")) alt=""; }
                    div { div.kicker { "Your biggest post" } h2 { (title_of(tp)) } span { (compact(tp.i("views").unwrap_or(0))) " views · " (tp.i("like_count").unwrap_or(0)) " likes" } }
                }
            }
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t(&format!("{year} in review")), body))
}

pub async fn my_profile(req: Req) -> R<Reply> {
    Ok(match signed_in(&req).await {
        Some(u) => Reply::redirect(&format!("/users/{}", u.s("username").unwrap_or_default())),
        None => Reply::redirect("/login?next=/profile"),
    })
}

// ---- static files ----------------------------------------------------------------------------------------
macro_rules! asset {
    ($name:literal) => {
        include_bytes!(concat!("../../static/public/", $name)).as_slice()
    };
}

fn file(name: &str) -> Option<(&'static [u8], &'static str)> {
    Some(match name {
        "favicon.ico" => (asset!("favicon.ico"), "image/x-icon"),
        "apple-touch-icon.png" => (asset!("apple-touch-icon.png"), "image/png"),
        "pwa-192.png" => (asset!("pwa-192.png"), "image/png"),
        "pwa-512.png" => (asset!("pwa-512.png"), "image/png"),
        "manifest.webmanifest" => (asset!("manifest.webmanifest"), "application/manifest+json"),
        "service-worker.js" => (asset!("service-worker.js"), "application/javascript; charset=utf-8"),
        "nyxframe.png" => (asset!("nyxframe.png"), "image/png"),
        "lumisound.png" => (asset!("lumisound.png"), "image/png"),
        "swarmpanel.png" => (asset!("swarmpanel.png"), "image/png"),
        _ => return None,
    })
}

/// /favicon.ico, /manifest.webmanifest, /service-worker.js, /site/img/<name>.
pub async fn static_file(req: Req) -> R<Reply> {
    let name = req.path.rsplit('/').next().unwrap_or("");
    let Some((data, ctype)) = file(name) else { return Err(Reply::err(404, "Not found")) };
    let cc = if name == "service-worker.js" || name == "manifest.webmanifest" { "no-cache" } else { "public, max-age=86400" };
    Ok(Reply { status: 200, payload: crate::http::Payload::Bytes(data.to_vec(), ctype.into()), headers: vec![("Cache-Control".into(), cc.into())] })
}
