//! Verified links: a channel's website gets a badge once that site links
//! back to the channel with `rel="me"` (the IndieWeb way: Mastodon does the
//! same), or serves `/.well-known/nyxframe.txt` containing
//! `nyxframe:<username>`. Fetched with the downloader's guarded client
//! (public addresses only, pinned to the address checked, redirects checked
//! hop by hop), at most 512 KB, a few tries an hour.

use super::{Channel, Verified, load};
use crate::app::uid;
use crate::http::{R, Reply, Req};
use serde_json::json;

const MAX_LINKS: usize = 5;
const MAX_BYTES: usize = 512 * 1024;

/// Whether `html` has a rel="me" link (a or link tag) to one of `targets`.
pub fn has_rel_me(html: &str, targets: &[String]) -> bool {
    let lower = html.to_ascii_lowercase();
    let mut i = 0;
    while let Some(start) = lower[i..].find('<').map(|p| p + i) {
        let end = lower[start..].find('>').map(|p| p + start).unwrap_or(lower.len());
        let tag = &lower[start..end];
        i = end.max(start + 1);
        if !(tag.starts_with("<a ") || tag.starts_with("<link ")) {
            continue;
        }
        let rel_me = attr(tag, "rel").is_some_and(|r| r.split_whitespace().any(|w| w == "me"));
        if !rel_me {
            continue;
        }
        if let Some(h) = attr(tag, "href") {
            let h = h.trim_end_matches('/');
            if targets.iter().any(|t| t.to_ascii_lowercase().trim_end_matches('/') == h) {
                return true;
            }
        }
        if i >= lower.len() {
            break;
        }
    }
    false
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}="))? + name.len() + 2;
    let rest = &tag[at..];
    let (q, body) = match rest.chars().next()? {
        c @ ('"' | '\'') => (c, &rest[1..]),
        _ => (' ', rest),
    };
    Some(body.split(q).next().unwrap_or("").trim_end_matches('/').trim_end_matches(' '))
}

async fn fetch(url: &str) -> Option<String> {
    let resp = tokio::time::timeout(std::time::Duration::from_secs(10), crate::downloader::get_public(url, None)).await.ok()?.ok()?;
    let mut body = Vec::new();
    let mut resp = resp;
    while let Ok(Some(chunk)) = resp.chunk().await {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BYTES {
            break;
        }
    }
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// POST /api/me/channel/verify `{ url }`.
pub async fn verify(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if !super::ready() {
        return Err(Reply::err(503, "Link checks are switched off right now."));
    }
    req.app.rate_check(&format!("ch-verify:{id}"), 6, 3600).await?;
    let raw = req.js("url").unwrap_or_default();
    let url = reqwest::Url::parse(raw.trim()).ok().filter(|u| u.scheme() == "https").ok_or_else(|| Reply::err(400, "Use the site's full https:// address."))?;
    let mut ch: Channel = load(&req.app, id).await;
    if ch.verified.len() >= MAX_LINKS && !ch.verified.iter().any(|v| v.url == url.as_str()) {
        return Err(Reply::err(400, format!("A channel can show {MAX_LINKS} verified links.")));
    }
    let username = user["username"].as_str().unwrap_or("").to_string();
    let origin = req.origin();
    let targets = vec![format!("{origin}/users/{username}"), format!("{origin}/@{username}"), format!("{}/users/{username}", req.app.settings.public_origin.trim_end_matches('/'))];
    let page_ok = match fetch(url.as_str()).await {
        Some(html) => has_rel_me(&html, &targets),
        None => false,
    };
    let file_ok = !page_ok && {
        let well = url.join("/.well-known/nyxframe.txt").map(|u| u.to_string()).unwrap_or_default();
        fetch(&well).await.is_some_and(|t| t.lines().any(|l| l.trim().eq_ignore_ascii_case(&format!("nyxframe:{username}"))))
    };
    if !page_ok && !file_ok {
        return Err(Reply::err(
            400,
            format!("Couldn't find the link back. Add <a rel=\"me\" href=\"{origin}/users/{username}\"> to that page, or a /.well-known/nyxframe.txt file containing nyxframe:{username}, then try again."),
        ));
    }
    ch.verified.retain(|v| v.url != url.as_str());
    ch.verified.push(Verified { url: url.to_string(), at: crate::util::now() });
    req.app.db.exec("UPDATE users SET channel=$2 WHERE id=$1", &[id.into(), crate::db::P::Json(json!(ch))]).await.map_err(|e| Reply::err(500, e))?;
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "verified": ch.verified })))
}

/// POST /api/me/channel/unverify `{ url }`.
pub async fn unverify(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let url = req.js("url").unwrap_or_default();
    let mut ch = load(&req.app, id).await;
    ch.verified.retain(|v| v.url != url);
    req.app.db.exec("UPDATE users SET channel=$2 WHERE id=$1", &[id.into(), crate::db::P::Json(json!(ch))]).await.map_err(|e| Reply::err(500, e))?;
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "verified": ch.verified })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn finds_rel_me() {
        let t = vec!["https://nyx.example/users/ava".to_string()];
        assert!(super::has_rel_me(r#"<p><a href="https://nyx.example/users/ava/" rel="me noopener">me</a></p>"#, &t));
        assert!(super::has_rel_me(r#"<link rel='me' href='https://NYX.example/users/ava'>"#, &t));
        assert!(!super::has_rel_me(r#"<a href="https://nyx.example/users/ava">no rel</a>"#, &t));
        assert!(!super::has_rel_me(r#"<a rel="me" href="https://nyx.example/users/bob">other</a>"#, &t));
    }
}
