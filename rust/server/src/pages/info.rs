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
                @let disk = &st["storage"];
                @let state = disk.s("state").unwrap_or_default();
                div.check-tile title=(format!("I/O pressure {}% · lookup {} ms", disk["io_pressure_full_pct"], disk["probe_ms"])) {
                    span { "Media storage" }
                    @match state.as_str() { "ok" => { b.ok { "Fast" } } "busy" => { b.warn { "Busy" } } _ => { b.bad { "Slow right now" } } }
                }
            }
            @if disk_note(&st) { p.dim.small { "The media drive is busy writing (usually an upload). Pages use cached thumbnails meanwhile; new videos may take longer to start." } }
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

fn disk_note(st: &serde_json::Value) -> bool {
    matches!(st["storage"]["state"].as_str(), Some("busy" | "stalled"))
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
    // (id, name, blurb, website). Builds come from the hosthub mirror's newest successful CI run.
    let apps = crate::routes::projects::APPS;
    let mut cards = Vec::with_capacity(apps.len());
    for &(id, name, tag, link) in apps {
        cards.push((id, name, tag, link, crate::routes::projects::builds(id).await));
    }
    // Lumisound on Discord (desktop RPC app): its own card under Lumisound.
    let rpc = crate::routes::projects::rpc_builds().await;
    let label = |p: &str| match p {
        "ios" => "iPhone",
        "tvos" => "Apple TV",
        "android" => "Android",
        other => other,
    }
    .to_string();
    let mb = |b: u64| format!("{:.1} MB", b as f64 / 1048576.0);
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { "Apps" } p { "Other things made alongside Nyxframe. Always the latest build. iPhone and Apple TV apps install with AltStore or a signing tool; the Android app installs directly." } } }
            (crate::community::panel(true))
            div.apps {
                @for (id, name, tag, link, builds) in &cards {
                    div.app-card {
                        img src=(img_url(id)) alt="" loading="lazy";
                        div {
                            h3 { (name) }
                            p { (tag) }
                            @if let Some(b) = builds.first() {
                                p.dim { @if let Some(v) = &b.version { "v" (v) " · " } @if let Some(n) = &b.build { "build " (n) " · " } "built " (b.built_at.get(..10).unwrap_or("")) }
                            }
                        }
                        div.app-dl {
                            @for b in builds {
                                a.btn.primary[b.platform == "ios" || builds.len() == 1] href=(format!("/api/projects/{id}/download?platform={}", b.platform)) download {
                                    (icon("download")) (label(&b.platform)) span.dim { " · " (mb(b.size)) }
                                }
                            }
                            @if builds.is_empty() { span.dim { "No build available yet." } }
                            @if let Some(l) = link { a.btn href=(l) target="_blank" rel="noopener" { "Open" } }
                        }
                    }
                    @if *id == "lumisound" && !rpc.is_empty() {
                        div.app-card.app-card-sub {
                            img src=(img_url("lumisound")) alt="" loading="lazy";
                            div {
                                h3 { "Lumisound on Discord" }
                                p { "Desktop companion for Windows, macOS and Linux: shows what you're playing in Lumisound on your Discord profile. Run it with Discord open, then enter the setup code from Lumisound → Settings → Discord on your computer." }
                                @if let Some(b) = rpc.first() {
                                    p.dim { @if let Some(v) = &b.version { "v" (v) " · " } "built " (b.built_at.get(..10).unwrap_or("")) }
                                }
                            }
                            div.app-dl {
                                @for b in &rpc {
                                    a.btn.primary[!b.platform.ends_with("exe") && !b.platform.ends_with("bin")] href=(format!("/api/projects/lumisound/download?platform={}", b.platform)) download {
                                        (icon("download")) (crate::routes::projects::rpc_label(&b.platform)) span.dim { " · " (mb(b.size)) }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    };
    Ok(layout(&req, user.as_ref(), "/other-projects", Head::t("Apps"), body))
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
        "manifest.webmanifest" => (asset!("manifest.webmanifest"), "application/manifest+json"),
        "service-worker.js" => (asset!("service-worker.js"), "application/javascript; charset=utf-8"),
        "nyxframe.png" => (asset!("nyxframe.png"), "image/png"),
        "lumisound.png" => (asset!("lumisound.png"), "image/png"),
        "swarmpanel.png" => (asset!("swarmpanel.png"), "image/png"),
        "pixelboost.png" => (asset!("pixelboost.png"), "image/png"),
        "lumimusic.png" => (asset!("lumimusic.png"), "image/png"),
        _ => return None,
    })
}

/// `/site/img/<name>.png?v=<content hash>`: the hash changes whenever the icon does, so AltStore/SideStore
/// and browsers fetch the new image instead of showing a cached old one. Hashed once per name.
pub fn img_url(name: &str) -> String {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static REV: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    let file_name = format!("{name}.png");
    let mut cache = REV.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let rev = *cache.entry(file_name.clone()).or_insert_with(|| {
        // FNV-1a (32-bit) of the embedded bytes; 0 for an unknown name.
        file(&file_name).map_or(0, |(data, _)| data.iter().fold(0x811c_9dc5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x0100_0193)))
    });
    format!("/site/img/{file_name}?v={rev:08x}")
}

/// /favicon.ico, /manifest.webmanifest, /service-worker.js, /site/img/<name>.
pub async fn static_file(req: Req) -> R<Reply> {
    let name = req.path.rsplit('/').next().unwrap_or("");
    let Some((data, ctype)) = file(name) else { return Err(Reply::err(404, "Not found")) };
    let cc = if name == "service-worker.js" || name == "manifest.webmanifest" { "no-cache" } else { "public, max-age=86400" };
    Ok(Reply { status: 200, payload: crate::http::Payload::Bytes(data.to_vec(), ctype.into()), headers: vec![("Cache-Control".into(), cc.into())] })
}
