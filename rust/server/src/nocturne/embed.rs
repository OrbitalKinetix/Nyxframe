//! Embeds: `/embed/:id` is a bare player (or picture) other sites can put
//! in an iframe; `/oembed?url=` describes a post the oEmbed way (forums,
//! Notion, WordPress, Discord bots); watch pages advertise both and carry
//! `og:video` so chat apps can play videos inline.
//!
//! Only posts anyone could see are embeddable: public, published, not 18+.

use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::fetch_by_id;
use crate::pages::{assets, s, title_of};
use crate::util::tobool;
use maud::{DOCTYPE, Markup, PreEscaped, html};
use serde_json::{Value, json};

/// Public, published, not 18+, not deleted.
pub async fn embeddable(req: &Req, item: Option<&Value>) -> bool {
    let Some(i) = item else { return false };
    if !i["deleted_at"].is_null() || i.s("visibility").as_deref() != Some("public") || tobool(i.get("is_adult")) {
        return false;
    }
    crate::media::ensure_visible(req, Some(i), None).await.is_ok()
}

fn frameable(r: Reply) -> Reply {
    // Framing allowed anywhere (the middleware skips X-Frame-Options when
    // a frame-ancestors policy is set).
    r.header("Content-Security-Policy", "frame-ancestors http: https: *").header("Cache-Control", "public, max-age=300")
}

fn shell(title: &str, body: Markup) -> String {
    html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="robots" content="noindex";
                title { (title) " · Nyxframe" }
                link rel="stylesheet" href=(assets::url("site.css"));
            }
            body.embed { (body) }
        }
    }
    .into_string()
}

/// GET /embed/:id
pub async fn page(req: Req) -> R<Reply> {
    let id = req.p("media_id").parse::<i64>().unwrap_or(0);
    let item = fetch_by_id(&req, id, None).await;
    if !embeddable(&req, item.as_ref()).await {
        let body = html! { div.embed-off { a href=(format!("/media/{id}")) target="_blank" rel="noopener" { "This post can't be shown here. " b { "Open it on Nyxframe ↗" } } } };
        return Ok(frameable(Reply::html(shell("Not available", body)).status(404)));
    }
    let mut item = item.unwrap();
    crate::media::decode_media_row(&req, &mut item, false);
    let video = item.s("media_kind").as_deref() == Some("video");
    let title = title_of(&item);
    let who = item.s("display_name").or(item.s("username")).unwrap_or_default();
    let watch = format!("{}/media/{id}", req.origin());
    let start = req.q("t").and_then(|t| nyxframe_player::clip::parse_time(&t)).unwrap_or(0.0);
    let body = html! {
        @if video {
            @let poster = item.s("thumb_url").map(|t| crate::pages::big(&t, "1440"));
            @let cfg = json!({ "id": id, "qs": "", "poster": poster, "start": start, "title": title, "creator": who, "direct": item.s("url"), "directPlay": tobool(item.get("direct_play")), "signedIn": false, "embed": true });
            div #nyx-player data-config=(cfg.to_string()) { @if let Some(p) = &poster { img.poster-fallback src=(p) alt=""; } }
            script type="module" { (PreEscaped(format!("import {{ NyxPlayer }} from '{}'; const el = document.getElementById('nyx-player'); window.nyxPlayer = new NyxPlayer(el, JSON.parse(el.dataset.config));", assets::url("nyx-player.js")))) }
        } @else {
            img.embed-img src=(item.s("preview_url").map(|p| crate::util::append_query(&p, "size", "detail")).unwrap_or_default()) alt=(title);
        }
        a.embed-bar href=(watch) target="_blank" rel="noopener" {
            span.embed-brand { "NYX" b { "FRAME" } }
            span.embed-title { (title) }
            span.embed-who { "@" (s(&item, "username")) }
        }
    };
    Ok(frameable(Reply::html(shell(&title, body))))
}

/// The id in a Nyxframe post URL (`…/media/123`, `…/embed/123`).
pub fn id_from_url(url: &str) -> Option<i64> {
    let path = url.split(['?', '#']).next()?;
    let mut parts = path.trim_end_matches('/').rsplit('/');
    let id = parts.next()?.parse::<i64>().ok()?;
    matches!(parts.next(), Some("media") | Some("embed")).then_some(id)
}

/// Fits `w`x`h` inside the caller's max box, keeping the shape.
pub fn fit_box(w: i64, h: i64, max_w: Option<i64>, max_h: Option<i64>) -> (i64, i64) {
    let (mut w, mut h) = (w.max(1) as f64, h.max(1) as f64);
    if let Some(m) = max_w.filter(|m| *m > 0) {
        if w > m as f64 {
            h *= m as f64 / w;
            w = m as f64;
        }
    }
    if let Some(m) = max_h.filter(|m| *m > 0) {
        if h > m as f64 {
            w *= m as f64 / h;
            h = m as f64;
        }
    }
    (w.round() as i64, h.round() as i64)
}

/// GET /oembed?url=&maxwidth=&maxheight=&format=json
pub async fn oembed(req: Req) -> R<Reply> {
    if req.q("format").is_some_and(|f| f != "json") {
        return Err(Reply::err(501, "Only JSON is offered."));
    }
    let url = req.q("url").unwrap_or_default();
    let id = id_from_url(&url).ok_or_else(|| Reply::err(404, "Not a Nyxframe post link."))?;
    let item = fetch_by_id(&req, id, None).await;
    if !embeddable(&req, item.as_ref()).await {
        return Err(Reply::err(404, "That post can't be embedded."));
    }
    let mut item = item.unwrap();
    crate::media::decode_media_row(&req, &mut item, false);
    let origin = req.origin();
    let (iw, ih) = (item.i("image_width").unwrap_or(1280), item.i("image_height").unwrap_or(720));
    let video = item.s("media_kind").as_deref() == Some("video");
    let (bw, bh) = if video { (1280, 720) } else { (iw, ih) };
    let (w, h) = fit_box(bw, bh, req.qi("maxwidth").or(Some(960)), req.qi("maxheight"));
    let mut out = json!({
        "version": "1.0", "provider_name": "Nyxframe", "provider_url": origin,
        "title": title_of(&item), "author_name": item.s("display_name").or(item.s("username")),
        "author_url": format!("{origin}/users/{}", s(&item, "username")),
        "cache_age": 3600, "width": w, "height": h,
    });
    if let Some(t) = item.s("thumb_url") {
        let (tw, th) = fit_box(bw, bh, Some(640), None);
        out["thumbnail_url"] = json!(t);
        out["thumbnail_width"] = json!(tw);
        out["thumbnail_height"] = json!(th);
    }
    if video {
        out["type"] = json!("video");
        out["html"] = json!(format!(r#"<iframe src="{origin}/embed/{id}" width="{w}" height="{h}" frameborder="0" allow="autoplay; fullscreen; picture-in-picture" allowfullscreen title="{}"></iframe>"#, crate::util::esc(&title_of(&item))));
    } else {
        out["type"] = json!("photo");
        out["url"] = json!(item.s("preview_url").map(|p| crate::util::append_query(&p, "size", "detail")));
    }
    Ok(Reply::ok(out).header("Cache-Control", "public, max-age=600"))
}

/// Extra `<head>` tags for a watch page: oEmbed discovery and, for public
/// MP4 videos, `og:video` so chat apps play it inline.
pub fn head_tags(origin: &str, item: &Value, embeddable: bool) -> Markup {
    let id = item.i("id").unwrap_or(0);
    let watch = format!("{origin}/media/{id}");
    let video = item.s("media_kind").as_deref() == Some("video");
    let mp4 = item.s("mime_type").is_some_and(|m| m == "video/mp4");
    html! {
        @if embeddable {
            link rel="alternate" type="application/json+oembed" href=(format!("{origin}/oembed?url={}&format=json", urlencoding::encode(&watch))) title=(title_of(item));
            @if video && mp4 {
                meta property="og:video" content=(format!("{origin}/api/media/{id}/file"));
                meta property="og:video:secure_url" content=(format!("{origin}/api/media/{id}/file"));
                meta property="og:video:type" content="video/mp4";
                meta property="og:video:width" content="1280";
                meta property="og:video:height" content="720";
                meta name="twitter:card" content="player";
                meta name="twitter:player" content=(format!("{origin}/embed/{id}"));
                meta name="twitter:player:width" content="1280";
                meta name="twitter:player:height" content="720";
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ids_from_links() {
        assert_eq!(id_from_url("https://nyx.example/media/123"), Some(123));
        assert_eq!(id_from_url("https://nyx.example/media/123/?t=4"), Some(123));
        assert_eq!(id_from_url("https://nyx.example/embed/9#x"), Some(9));
        assert_eq!(id_from_url("https://nyx.example/users/123"), None);
        assert_eq!(id_from_url("nonsense"), None);
    }
    #[test]
    fn boxes_keep_shape() {
        assert_eq!(fit_box(1920, 1080, Some(960), None), (960, 540));
        assert_eq!(fit_box(1000, 2000, Some(960), Some(500)), (250, 500));
        assert_eq!(fit_box(400, 300, Some(960), None), (400, 300));
    }
}
