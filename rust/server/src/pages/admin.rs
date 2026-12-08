//! Admin console (site owner only). The overview is rendered here; the other
//! tabs load from the /api/admin endpoints in the browser module (rust/web).

use super::{Head, api, boot, compact, icon, layout, not_found, signed_in};
use crate::app::is_site_owner;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::{account as acc, admin as adm, site};
use maud::html;
use serde_json::json;

pub(crate) fn bytes(n: i64) -> String {
    let f = n as f64;
    match n {
        n if n >= 1 << 40 => format!("{:.2} TB", f / (1u64 << 40) as f64),
        n if n >= 1 << 30 => format!("{:.1} GB", f / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MB", f / (1u64 << 20) as f64),
        n => format!("{} KB", n / 1024),
    }
}

pub async fn admin(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/admin")) };
    if !is_site_owner(&user) {
        return not_found(&req).await;
    }
    let stats = api(&req, adm::stats, &[], &[]).await;
    let st = &stats["stats"];
    let tel = api(&req, adm::telemetry, &[], &[("limit", "1".into())]).await;
    let status = api(&req, acc::public_status, &[], &[]).await;
    let ann = api(&req, site::announcement, &[], &[]).await;
    let tabs = [("overview", "Overview", "chart"), ("users", "Users", "users"), ("reports", "Reports", "shield"), ("flagged", "Flagged", "eye"), ("site", "Site", "gear"), ("music", "Music", "play"), ("youtube", "YouTube", "key"), ("tags", "Tags", "grid"), ("storage", "Storage", "folder"), ("speed", "Speed", "clock"), ("audit", "Audit log", "library")];
    let body = html! {
        main.page data-page="admin" {
            div.page-head { div.grow { div.kicker { "Admin" } h1 { "Console" } } }
            div.admin {
                nav.admin-tabs { @for (id, l, ic) in tabs { button.on[id == "overview"] data-tab=(id) { (icon(ic)) span { (l) } } } }
                div.admin-body {
                    section data-panel="overview" {
                        div.kpis {
                            div.kpi { span { "Users" } b { (compact(st.i("users").unwrap_or(0))) } }
                            div.kpi { span { "Posts" } b { (compact(st.i("media").unwrap_or(0))) } }
                            div.kpi { span { "Likes" } b { (compact(st.i("likes").unwrap_or(0))) } }
                            div.kpi { span { "Library size" } b { (bytes(st.i("bytes").unwrap_or(0))) } }
                        }
                        div.kpis {
                            div.kpi { span { "Status" } b.ok[status["ok"].as_bool() == Some(true)] { @if status["ok"].as_bool() == Some(true) { "Healthy" } @else { "Attention" } } }
                            div.kpi { span { "Open incidents" } b { (status.i("active_incident_count").unwrap_or(0)) } }
                            div.kpi { span { "Transcodes running" } b { (tel.i("transcode_active_slots").unwrap_or(0)) " / " (tel.i("transcode_max_concurrent").unwrap_or(0)) } }
                            div.kpi { span { "Stats since" } b.small { (tel.i("request_stats_since").and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| super::ago(&d.format("%Y-%m-%dT%H:%M:%S").to_string())).unwrap_or_default()) } }
                        }
                        h3 { "Busiest endpoints" }
                        div #endpoint-table { p.dim { "Loading…" } }
                    }
                    section data-panel="users" hidden {
                        div.toolbar {
                            div.search.grow { (icon("search")) input #admin-user-q placeholder="Search users"; }
                            select #admin-user-sort { option value="newest" { "Newest" } option value="last_seen" { "Last seen" } option value="posts" { "Most posts" } option value="storage" { "Most storage" } option value="name" { "Name" } option value="oldest" { "Oldest" } }
                        }
                        div #admin-users {}
                        div.more { button.btn #admin-users-more hidden { "Load more" } }
                    }
                    section data-panel="reports" hidden { div.chips { button.chip.on data-report-status="open" { "Open" } button.chip data-report-status="reviewed" { "Reviewed" } button.chip data-report-status="dismissed" { "Dismissed" } } div #admin-reports {} }
                    section data-panel="flagged" hidden { p.dim { "Posts the automatic checks think might be 18+ but aren't marked." } div #admin-flagged {} }
                    section data-panel="site" hidden {
                        form data-form="site" {
                            h3 { "Announcement banner" }
                            div.field { label { "Message" } textarea name="announcement_message" rows="2" maxlength="500" { (ann.s("announcement_message").unwrap_or_default()) } }
                            div.row2 {
                                div.field { label { "Style" } select name="announcement_level" { @for l in ["info", "success", "warning", "critical"] { option value=(l) selected[ann.s("announcement_level").as_deref() == Some(l)] { (l) } } } }
                                div.field.end { label.check { input type="checkbox" name="announcement_active" checked[ann["announcement_active"].as_bool() == Some(true)]; " Show banner" } }
                            }
                            h3 { "Maintenance" }
                            div.field { label { "Message" } input name="maintenance_message" maxlength="500" value=(ann.s("maintenance_message").unwrap_or_default()); }
                            div.field { label.check { input type="checkbox" name="maintenance_mode" checked[ann["maintenance_mode"].as_bool() == Some(true)]; " Maintenance mode (only you can upload)" } }
                            div.form-foot { span.err {} button.btn.primary { "Save" } }
                        }
                        hr;
                        h3 { "Status incidents" }
                        form data-form="incident" {
                            div.row2 { div.field { label { "Title" } input name="title" required maxlength="160"; } div.field { label { "Severity" } select name="severity" { option value="minor" { "Minor" } option value="major" { "Major" } option value="critical" { "Critical" } } } }
                            div.field { label { "Details" } textarea name="description" rows="2" {} }
                            div.form-foot { span.err {} button.btn { "Open incident" } }
                        }
                        div.list {
                            @for i in status["incidents"].as_array().into_iter().flatten() {
                                div.li {
                                    span.pill.(i.s("severity").unwrap_or_default()) { (i.s("severity").unwrap_or_default()) }
                                    b { (i.s("title").unwrap_or_default()) }
                                    span.dim { " · " (super::ago(&i.s("started_at").unwrap_or_default())) }
                                    span.grow {}
                                    @if i["resolved"].as_bool() == Some(true) { span.dim { "Resolved" } } @else { button.btn.sm data-resolve-incident=(i.i("id").unwrap_or(0)) { "Resolve" } }
                                }
                            }
                        }
                    }
                    section data-panel="music" hidden {
                        p.dim { "Nyxframe Radio: one soundtrack for the whole site. The website, the iPhone app and the Apple TV all play the same track at the same moment: crossfaded, levelled, by station." }
                        div.row-actions {
                            label.btn { (icon("upload")) "Upload track" input type="file" accept="audio/*" #music-file hidden; }
                            form data-form="music-import" .inline {
                                input name="url" type="url" placeholder="YouTube / SoundCloud link or playlist" required;
                                select name="mode" { option value="single" { "One track" } option value="playlist" { "Playlist (random picks)" } }
                                input name="count" type="number" min="1" max="25" value="10" title="How many from a playlist" style="width:70px";
                                button.btn { "Import" } span.err {}
                            }
                        }
                        div #admin-music {}
                    }
                    section data-panel="youtube" hidden {
                        p.dim { "The site's own YouTube sign-in cookies (playlist imports, age-restricted videos, comments, end cards) and the yt-dlp nightly it runs. When YouTube invalidates the cookies, replace them here." }
                        div #admin-youtube { p.dim { "Loading…" } }
                        h3 { "Replace cookies" }
                        p.dim.small { "Sign in to YouTube in a private window, export the cookies for youtube.com (cookies.txt / Netscape format, or a cookie extension's JSON export), then close that window without signing out so YouTube doesn't rotate them." }
                        form data-form="yt-cookies" {
                            div.field { label { "Cookies" } textarea name="text" rows="6" spellcheck="false" autocomplete="off" placeholder="# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t…" {} }
                            div.row-actions {
                                label.btn.sm { (icon("upload")) "Choose exported file" input type="file" accept=".txt,.json,text/plain,application/json" #yt-cookie-file hidden; }
                                label.check { input type="checkbox" name="test" checked; " Test with YouTube before saving" }
                            }
                            div.form-foot { span.err {} button.btn.primary { "Replace cookies" } }
                        }
                    }
                    section data-panel="tags" hidden {
                        form data-form="tag-rename" {
                            div.row2 { div.field { label { "Tag" } input name="from" required; } div.field { label { "Rename to (blank removes it)" } input name="to"; } }
                            div.form-foot { span.err {} span.dim #tag-usage {} button.btn { "Apply to all posts" } }
                        }
                    }
                    section data-panel="storage" hidden { div #admin-storage { p.dim { "Loading…" } } }
                    section data-panel="speed" hidden {
                        p.dim { "Where the server's time goes: the heaviest database statements, requests slower than 250 ms, and Postgres's own statement timings. Every response also carries a Server-Timing header (DevTools > Network > Timing)." }
                        div #admin-speed { p.dim { "Loading…" } }
                    }
                    section data-panel="audit" hidden { div #admin-audit {} }
                }
            }
            (boot(&json!({ "request_stats": tel["request_stats"] })))
        }
    };
    Ok(layout(&req, Some(&user), "", Head::t("Admin"), body))
}
