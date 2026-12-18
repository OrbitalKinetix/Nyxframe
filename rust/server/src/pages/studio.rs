//! Studio: creator dashboard (totals, 30-day viewers, top posts) and the
//! content manager (filter, bulk edit, edit drawer, delete/restore).

use super::{Head, ago, api, boot, compact, icon, layout, s, signed_in, title_of};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::browse as brw;
use crate::util::tobool;
use maud::{Markup, PreEscaped, html};
use serde_json::{Value, json};

/// 30 bars, one per day, as inline SVG.
fn viewers_chart(daily: &[Value]) -> Markup {
    let today = chrono::Utc::now().date_naive();
    let mut counts = [0i64; 30];
    for d in daily {
        let day = d.s("day").unwrap_or_default();
        if let Ok(dt) = chrono::NaiveDate::parse_from_str(&crate::util::cut(&day, 10), "%Y-%m-%d") {
            let back = (today - dt).num_days();
            if (0..30).contains(&back) {
                counts[29 - back as usize] += d.i("new_viewers").unwrap_or(0);
            }
        }
    }
    let max = (*counts.iter().max().unwrap_or(&0)).max(1) as f64;
    let total: i64 = counts.iter().sum();
    let mut bars = String::new();
    for (i, n) in counts.iter().enumerate() {
        let h = (*n as f64 / max * 100.0).max(if *n > 0 { 3.0 } else { 1.0 });
        let day = today - chrono::Duration::days(29 - i as i64);
        bars.push_str(&format!(r#"<rect x="{}" y="{:.1}" width="7" height="{:.1}" rx="1.5"><title>{}: {} new viewers</title></rect>"#, i * 10, 100.0 - h, h, day.format("%b %-d"), n));
    }
    html! {
        div.chart {
            div.chart-head { b { (compact(total)) } span.dim { " new viewers in the last 30 days" } }
            svg viewBox="0 0 300 100" preserveAspectRatio="none" role="img" aria-label="New viewers per day" { (PreEscaped(bars)) }
            div.chart-axis { span { "30 days ago" } span { "Today" } }
        }
    }
}

fn vis_pill(m: &Value) -> Markup {
    if !m["deleted_at"].is_null() {
        return html! { span.pill.bad { "In trash" } };
    }
    let v = m.s("visibility").unwrap_or_else(|| "public".into());
    let scheduled = m.s("publish_at").is_some_and(|p| !p.is_empty());
    html! {
        span.pill.(v) { (v) }
        @if scheduled { span.pill.sched { "Scheduled" } }
        @if tobool(m.get("is_adult")) { span.pill.bad { "18+" } }
        @if !m["pinned_at"].is_null() { span.pill { "Pinned" } }
    }
}

pub async fn studio(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/studio")) };
    let stats = api(&req, brw::creator_stats, &[], &[]).await;
    let media: Vec<Value> = api(&req, brw::my_media, &[], &[]).await["media"].as_array().cloned().unwrap_or_default();
    let memories: Vec<Value> = api(&req, brw::on_this_day, &[], &[]).await["media"].as_array().cloned().unwrap_or_default();
    let cats = api(&req, brw::list_categories, &[], &[]).await;
    let t = &stats["totals"];
    let live = media.iter().filter(|m| m["deleted_at"].is_null()).count();
    let top: Vec<Value> = stats["top_posts"].as_array().cloned().unwrap_or_default();
    let slim: Vec<Value> = media
        .iter()
        .map(|m| {
            json!({
                "id": m["id"], "title": m["title"], "description": m["description"], "tags": m["tags"], "visibility": m["visibility"],
                "category_id": m["category_id"], "subcategory_ids": m["subcategory_ids"], "extra_category_ids": m["extra_category_ids"], "is_adult": m["is_adult"], "comments_enabled": m["comments_enabled"],
                "downloads_enabled": m["downloads_enabled"], "pinned": !m["pinned_at"].is_null(), "publish_at": m["publish_at"], "source_url": m["source_url"],
                "deleted": !m["deleted_at"].is_null(), "media_kind": m["media_kind"], "thumb_url": m["thumb_url"],
            })
        })
        .collect();
    let body = html! {
        main.page data-page="studio" {
            div.page-head {
                div.grow { div.kicker { "Studio" } h1 { "Your channel" } p { "How your posts are doing, and everything you've uploaded." } }
                a.btn href=(format!("/users/{}", s(&user, "username"))) { (icon("eye")) "View channel" }
                a.btn.primary href="/upload" { (icon("upload")) "Upload" }
            }
            section.kpis {
                div.kpi { span { "Views" } b { (compact(t.i("total_views").unwrap_or(0))) } }
                div.kpi { span { "Likes" } b { (compact(t.i("total_likes").unwrap_or(0))) } }
                div.kpi { span { "Saves" } b { (compact(t.i("total_saves").unwrap_or(0))) } }
                div.kpi { span { "Posts" } b { (live) } }
            }
            div.studio-top {
                (viewers_chart(stats["daily_new_viewers"].as_array().map(Vec::as_slice).unwrap_or(&[])))
                div.toplist {
                    h3 { "Top posts" }
                    @for (i, m) in top.iter().take(5).enumerate() {
                        a.toprow href=(format!("/media/{}", m.i("id").unwrap_or(0))) {
                            span.rank { (i + 1) }
                            @if let Some(th) = m.s("thumb_url") { img src=(th) alt="" loading="lazy"; }
                            div { b { (title_of(m)) } span.dim { (compact(m.i("views").unwrap_or(0))) " views · " (m.i("like_count").unwrap_or(0)) " likes · " (m.i("comment_count").unwrap_or(0)) " comments" } }
                        }
                    }
                    @if top.is_empty() { p.dim { "Upload something to see stats here." } }
                }
            }
            @if !memories.is_empty() {
                section.row.flush {
                    div.row-head { h2 { "On this day" } }
                    div.strip { div.track { @for m in &memories { (super::card(m, false, None)) } } }
                }
            }
            h2.sub { "Content" }
            div.toolbar {
                div.search.grow { (icon("search")) input #studio-filter placeholder="Filter by title or tag" autocomplete="off"; }
                select #studio-status aria-label="Status" { option value="" { "All" } option value="public" { "Public" } option value="unlisted" { "Unlisted" } option value="private" { "Private" } option value="deleted" { "Trash (restorable for 30 days)" } }
                select #studio-kind aria-label="Type" { option value="" { "All types" } option value="video" { "Videos" } option value="image" { "Images" } }
            }
            div.bulkbar #bulkbar hidden {
                b #bulk-count { "0 selected" }
                select #bulk-vis aria-label="Set visibility" { option value="" { "Set visibility…" } option value="public" { "Public" } option value="unlisted" { "Unlisted" } option value="private" { "Private" } }
                button.btn.sm #bulk-tag { (icon("plus")) "Add tag" }
                button.btn.sm #bulk-download { (icon("download")) "Download" }
                button.btn.sm.danger #bulk-delete { (icon("trash")) "Delete" }
                button.link #bulk-clear { "Clear" }
            }
            div.table {
                div.tr.th { label.cb { input type="checkbox" #select-all aria-label="Select all"; } span { "Post" } span { "Status" } span.num { "Views" } span.num { "Likes" } span { "Date" } span {} }
                @for m in &media {
                    @let id = m.i("id").unwrap_or(0);
                    @let deleted = !m["deleted_at"].is_null();
                    div.tr data-row=(id) data-vis=(if deleted { "deleted".to_string() } else { m.s("visibility").unwrap_or_default() }) data-kind=(s(m, "media_kind")) data-text=(format!("{} {}", title_of(m), crate::util::json_list(m.get("tags")).as_array().map(|a| a.iter().filter_map(|t| t.as_str()).collect::<Vec<_>>().join(" ")).unwrap_or_default()).to_lowercase()) {
                        label.cb { input type="checkbox" data-select=(id) aria-label="Select"; }
                        a.post href=(format!("/media/{id}")) {
                            span.th { @if let Some(th) = m.s("thumb_url") { img src=(th) alt="" loading="lazy"; } @if m.s("media_kind").as_deref() == Some("video") { span.badge.play { "▶" } } }
                            span.ttl { (title_of(m)) }
                        }
                        span.status { (vis_pill(m)) }
                        span.num { (compact(m.i("views").unwrap_or(0))) }
                        span.num { (m.i("like_count").unwrap_or(0)) }
                        span.dim { (ago(&s(m, "created_at"))) }
                        span.rowacts {
                            @if deleted { button.btn.sm data-restore=(id) { "Restore" } }
                            @else { button.iconbtn data-edit=(id) title="Edit" aria-label="Edit" { (icon("edit")) } }
                        }
                    }
                }
                @if media.is_empty() { div.empty { "Nothing uploaded yet. " a.btn.primary href="/upload" { "Upload your first post" } } }
            }
            dialog.drawer #edit-dialog {
                form method="dialog" #edit-form {
                    div.drawer-head { h2 { "Edit post" } button.iconbtn value="cancel" formnovalidate aria-label="Close" { (icon("x")) } }
                    div.edit-thumb {
                        img #edit-thumb alt="";
                        div.row-actions {
                            label.btn.sm.video-only { (icon("camera")) "Custom thumbnail" input type="file" accept="image/*" #edit-thumb-file hidden; }
                            button.btn.sm.video-only type="button" #edit-thumb-source title="Use the thumbnail from the page in Source link" { (icon("link")) "From source link" }
                            label.btn.sm.image-only title="Swap in a better copy (an upscale, a cleaner scan). Likes, comments and links stay." { (icon("upload")) "Replace image" input type="file" accept="image/*" #edit-replace-file hidden; }
                            span.dim.small.image-only #edit-replace-note {}
                        }
                    }
                    div.field { label { "Title" } input name="title" maxlength="160"; }
                    div.field { label { "Description" } textarea name="description" rows="4" maxlength="2000" {} }
                    div.field { label { "Tags (comma separated)" } input name="tags"; }
                    div.row2 {
                        div.field { label { "Category" } select name="category_id" required { @for c in cats["categories"].as_array().into_iter().flatten() { option value=(c.i("id").unwrap_or(0)) { (s(c, "name")) } } } }
                        div.field { label { "Visibility" } select name="visibility" { option value="public" { "Public" } option value="unlisted" { "Unlisted" } option value="private" { "Private" } } }
                    }
                    // Extra categories 2-7: empty selects the page fills from
                    // the main one's options (one copy of the list in the HTML).
                    div.row2.extra-cats {
                        @for n in 0..(nyxframe_forms::MAX_CATEGORIES - 1) {
                            div.field { label { (["Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh"][n]) " category (optional)" } select name=(format!("extra_category_{n}")) data-extra-cat { option value="" { "None" } } }
                        }
                    }
                    div.place-err #edit-place-err hidden {}
                    div.row2 {
                        div.field { label { "Publish at (optional)" } input type="datetime-local" name="publish_at"; }
                        div.field { label { "Source link" } input type="url" name="source_url" placeholder="https://"; }
                    }
                    div.checks {
                        label.check { input type="checkbox" name="comments_enabled"; " Comments" }
                        label.check { input type="checkbox" name="downloads_enabled"; " Downloads" }
                        label.check { input type="checkbox" name="pinned"; " Pin to channel" }
                        label.check { input type="checkbox" name="is_adult"; " 18+" }
                        label.check.video-only title="At the publish time everyone watches it together, with live chat; until then its page counts down" { input type="checkbox" name="premiere"; " Premiere at the publish time" }
                    }
                    div.field.video-only { label { "Chapters (one per line, like 0:00 Intro; empty = automatic)" } textarea name="chapters" rows="4" placeholder="0:00 Intro\n1:30 The build" {} }
                    details.history { summary { "Edit history" } div #edit-history { p.dim { "Loading…" } } }
                    div.err {}
                    div.dialog-actions {
                        button.btn.danger type="button" #edit-delete { (icon("trash")) "Delete" }
                        span.grow {}
                        button.btn value="cancel" formnovalidate { "Cancel" }
                        button.btn.primary value="ok" { "Save" }
                    }
                }
            }
            (boot(&json!({ "media": slim, "categories": cats["categories"] })))
        }
    };
    Ok(layout(&req, Some(&user), "/studio", Head::t("Studio"), body))
}
