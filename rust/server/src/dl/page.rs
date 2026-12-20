//! /media/{id}/download: every way to save a post, drawn on the server
//! (no browser code: the "save on my phone" and rule buttons use the page
//! module's generic `data-api` handlers).

use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::pages::{Head, icon, layout};
use maud::html;

pub fn size(b: u64) -> String {
    match b {
        b if b >= 1 << 30 => format!("{:.2} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.0} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

pub async fn page(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let (v, item) = super::options_of(&req, id).await?;
    let user = crate::pages::signed_in(&req).await;
    let owner = user.as_ref().and_then(|u| u.i("id")).is_some_and(|u| item.i("user_id") == Some(u));
    let title = item.s("title").filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Untitled".into());
    let access = item.s("download_url").and_then(|u| u.split_once("access=").map(|(_, a)| format!("&access={}", a.split('&').next().unwrap_or("")))).unwrap_or_default();
    let who = v.s("who").unwrap_or_else(|| "everyone".into());
    let body = html! {
        main.page data-page="download" {
            div.page-head {
                div.grow {
                    h1 { "Download" }
                    p { a href=(format!("/media/{id}")) { (title) } }
                }
            }
            section.set-card.dl-opts {
                h2 { "Video" }
                ul.dl-list {
                    @for q in v["qualities"].as_array().into_iter().flatten() {
                        @let qn = q.s("quality").unwrap_or_default();
                        @let b = q.i("bytes").unwrap_or(0).max(0) as u64;
                        li {
                            a.btn href=(format!("/api/media/{id}/download?quality={qn}{access}")) download { (icon("download")) (q.s("label").unwrap_or_default()) }
                            span.dim { @if !q["exact"].as_bool().unwrap_or(false) { "about " } (size(b)) }
                            @if qn == "original" { small.dim { "The file as it was uploaded, untouched." } }
                            @else if !q["ready"].as_bool().unwrap_or(false) { small.dim { "Made when you ask for it; the first time can take a while." } }
                        }
                    }
                }
                @if v["audio"].is_object() {
                    h2 { "Sound only" }
                    ul.dl-list {
                        li {
                            a.btn href=(format!("/api/media/{id}/download/audio.m4a?x=1{access}")) download { (icon("download")) "M4A audio" }
                            span.dim { "about " (size(v["audio"].i("bytes").unwrap_or(0).max(0) as u64)) }
                        }
                    }
                }
                @if v["extras"].as_array().is_some_and(|a| !a.is_empty()) {
                    h2 { "Captions and chapters" }
                    ul.dl-list {
                        li {
                            a.btn href=(format!("/api/media/{id}/download/extras.zip?x=1{access}")) download { (icon("download")) "Extras (.zip)" }
                            span.dim { (v["extras"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")) }
                        }
                    }
                }
                @if user.is_some() && v["queue"].as_bool().unwrap_or(false) {
                    h2 { "On your phone" }
                    p.dim.small { "Queue it and the Nyxframe app downloads it next time it opens, to watch offline." }
                    button.btn data-api="/api/me/offline-queue" data-body=(format!("{{\"media_id\":{id}}}")) data-done="Queued for your phone." { (icon("download")) "Save on my iPhone" }
                }
            }
            @if owner {
                section.set-card {
                    h2 { "Who can download" }
                    form data-api-form=(format!("/api/media/{id}/download-who")) data-method="PUT" data-done="Saved." {
                        @for (k, l, h) in [("everyone", "Everyone", "Anyone who can see the post."), ("followers", "Followers", "Only people who follow you."), ("app", "In the app only", "Saved for offline viewing inside Nyxframe, no file to keep.")] {
                            label.radio { input type="radio" name="who" value=(k) checked[who == k]; span { b { (l) } " " small.dim { (h) } } }
                        }
                        button.btn type="submit" { "Save" }
                    }
                    p.dim.small { "Turning downloads off for this post is in its edit settings." }
                }
            }
        }
    };
    let mut r = layout(&req, user.as_ref(), "", Head::t("Download"), body);
    r = r.header("Cache-Control", "private, no-store").header("X-Robots-Tag", "noindex");
    Ok(r)
}
