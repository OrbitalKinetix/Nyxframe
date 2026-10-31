//! Personal feeds (following, liked, for you), "more like this" and visual
//! search.

use super::{Head, api, card, grid, icon, layout, not_found, signed_in, title_of};
use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::fetch_by_id;
use crate::routes::{browse as brw, media_actions as ma};
use maud::html;
use serde_json::Value;

fn items(v: &Value) -> Vec<Value> {
    v["media"].as_array().cloned().unwrap_or_default()
}

fn more_link(req: &Req, offset: i64, limit: i64, got: usize) -> maud::Markup {
    if (got as i64) < limit {
        return html! {};
    }
    html! { div.more { a.btn href=(format!("{}?offset={}", req.path, offset + limit)) { "Load more" } } }
}

async fn feed_page(req: Req, kind: &str) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect(&format!("/login?next={}", req.path))) };
    let limit = 48;
    let offset = req.qi("offset").unwrap_or(0).max(0);
    let q = [("limit", limit.to_string()), ("offset", offset.to_string())];
    let (title, sub, data) = match kind {
        "following" => ("Following", "New posts from people you follow.", api(&req, brw::feed_following, &[], &q).await),
        "liked" => ("Liked", "Everything you've liked, newest first.", api(&req, brw::feed_liked, &[], &q).await),
        _ => ("For you", "Picked from the tags you like and the people you follow.", api(&req, brw::feed_for_you, &[], &q).await),
    };
    let rows = items(&data);
    let tabs = [("/for-you", "For you"), ("/following", "Following"), ("/liked", "Liked")];
    let body = html! {
        main.page {
            div.page-head { div.grow { h1 { (title) } p { (sub) } } }
            div.chips { @for (href, l) in tabs { a.chip.on[req.path == href] href=(href) { (l) } } }
            @if rows.is_empty() {
                div.empty {
                    @match kind {
                        "following" => { "Follow some creators and their new posts land here. " a.btn href="/users" { (icon("users")) "Find people" } }
                        "liked" => { "Tap the heart on anything you enjoy and it shows up here." }
                        _ => { "Like a few posts and this fills up with more of what you enjoy." }
                    }
                }
            } @else { (grid(&rows)) }
            (more_link(&req, offset, limit, rows.len()))
        }
    };
    Ok(layout(&req, Some(&user), "/library", Head::t(title), body))
}

pub async fn following(req: Req) -> R<Reply> {
    feed_page(req, "following").await
}
pub async fn liked(req: Req) -> R<Reply> {
    feed_page(req, "liked").await
}
pub async fn for_you(req: Req) -> R<Reply> {
    feed_page(req, "for-you").await
}

pub async fn similar(req: Req) -> R<Reply> {
    let Some(id) = req.p("media_id").parse::<i64>().ok() else { return not_found(&req).await };
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(uid);
    let Some(src) = fetch_by_id(&req, id, viewer).await.filter(|s| s["deleted_at"].is_null()) else { return not_found(&req).await };
    if crate::media::ensure_visible(&req, Some(&src), viewer).await.is_err() {
        return not_found(&req).await;
    }
    let p = [("media_id", id.to_string())];
    let rows = items(&api(&req, ma::similar_media, &p, &[("limit", "48".into())]).await);
    let visual = if src.s("media_kind").as_deref() == Some("image") { items(&api(&req, crate::upload::visual_search_from_media, &p, &[]).await) } else { vec![] };
    let mut seed = src.clone();
    let adult = req.app.viewer_adult_allowed(viewer).await;
    crate::media::decode_media_row(&req, &mut seed, adult);
    let body = html! {
        main.page {
            div.seed {
                div.seed-card { (card(&seed, false, None)) }
                div { div.kicker { "More like this" } h1 { (title_of(&seed)) } p.dim { "Posts that share tags, category or creator, plus images that look alike." } }
            }
            @if !visual.is_empty() { h2.sub { "Looks similar" } (grid(&visual)) }
            h2.sub { "Related" }
            (grid(&rows))
        }
    };
    Ok(layout(&req, user.as_ref(), "", Head::t(&format!("Like {}", title_of(&seed))), body))
}

pub async fn visual_search(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let body = html! {
        main.page data-page="visual" {
            div.page-head { div.grow { h1 { "Search by image" } p { "Drop a picture to find posts that look like it." } } }
            form #visual {
                div.drop.big { (icon("camera")) span { "Drop an image or click to choose" } }
                input type="file" name="file" accept="image/*" hidden;
                div.err {}
            }
            div #visual-results {}
        }
    };
    Ok(layout(&req, user.as_ref(), "search", Head::t("Search by image"), body))
}
