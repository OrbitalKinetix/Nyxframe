//! Thumbnails from a post's source link.
//!
//! A video posted with a source link (any site, age-gated ones included)
//! gets that page's own thumbnail instead of a frame grab. The page and the
//! image are fetched with curl:
//! - every hop (redirects are followed by hand) must resolve to a public
//!   address, and curl is pinned to that address (`--resolve`), so a link
//!   can't reach this machine or the LAN;
//! - age gates are passed with the usual "I'm 18+" cookies, then (second
//!   try) with the site's signed-in cookies jar when one is configured;
//! - the image is read from `og:image` / `twitter:image` / JSON-LD
//!   `thumbnailUrl` / `<link rel="image_src">` / `<video poster>`, and when
//!   the page has none, from yt-dlp's metadata (it knows ~1800 sites).
//! - Reddit answers anything that isn't a browser with a JavaScript bot
//!   check (and 429s), so Reddit posts are read through Reddit's own API
//!   when the site has an app for it (`GALLERY_REDDIT_CLIENT_ID` /
//!   `GALLERY_REDDIT_CLIENT_SECRET`, a "script" app from
//!   reddit.com/prefs/apps; application-only OAuth, nothing posted).

use std::net::{IpAddr, SocketAddr};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use reqwest::Url;
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::app::App;
use crate::db::J;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// The cookies sites use to remember "I'm over 18" / "show mature content".
const AGE_COOKIES: &str = "age_verified=1; ageVerified=true; age_verified_at=1; agegate=1; age_gate=1; age_check=1; age_confirmed=1; \
     over18=1; over_18=1; adult=1; is_adult=1; mature=1; nsfw=1; show_nsfw=1; accessAgeDisclaimerPH=1; accessAgeDisclaimerUK=1; \
     birthtime=0; lastagecheckage=1-0-1990; wants_mature_content=1; disclaimer=1; warning=1; content_warning=accepted";
const MAX_PAGE: usize = 3 * 1024 * 1024;
const MAX_IMAGE: usize = 15 * 1024 * 1024;
const MAX_HOPS: usize = 6;

/// Signed-in cookies (Netscape format) shared with the YouTube importer.
fn cookie_file() -> Option<String> {
    crate::ytdlp::cookies_path()
}

// ---- address checks -----------------------------------------------------------------------------------

fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_unspecified()
                || v.is_broadcast()
                || v.is_multicast()
                || v.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 192 && o[1] == 0 && o[2] == 0)
                || (o[0] == 198 && (18..20).contains(&o[1]))
                || o[0] >= 240)
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return public_ip(IpAddr::V4(v4));
            }
            let s = v.segments();
            !(v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || s[0] == 0x2001 && s[1] == 0x0db8 || s[0] == 0x64 && s[1] == 0xff9b)
        }
    }
}

/// The link checked: http(s), and every address it resolves to is public.
/// Returns the address to pin curl to.
async fn check(url: &Url) -> Result<SocketAddr, String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Only http and https links can be used.".into());
    }
    let host = url.host_str().ok_or("That link has no host.")?.trim_start_matches('[').trim_end_matches(']').to_string();
    let port = url.port_or_known_default().unwrap_or(443);
    let addrs: Vec<SocketAddr> = tokio::time::timeout(Duration::from_secs(5), tokio::net::lookup_host((host.as_str(), port)))
        .await
        .map_err(|_| "Looking up that site timed out.".to_string())?
        .map_err(|_| "That site's address couldn't be found.".to_string())?
        .collect();
    if addrs.is_empty() || addrs.iter().any(|a| !public_ip(a.ip())) {
        return Err("That link points at a private address.".into());
    }
    // Prefer IPv4 (the container may have no IPv6 route).
    Ok(addrs.iter().find(|a| a.is_ipv4()).copied().unwrap_or(addrs[0]))
}

// ---- curl -------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Cookies {
    AgeGate,
    SignedIn,
}

struct Fetched {
    body: Vec<u8>,
    content_type: String,
    url: Url,
}

/// One GET with curl, following redirects by hand (each hop re-checked).
async fn curl(start: &Url, max: usize, accept: &str, cookies: Cookies, referer: Option<&str>) -> Result<Fetched, String> {
    let mut url = start.clone();
    for _ in 0..MAX_HOPS {
        let addr = check(&url).await?;
        let host = url.host_str().unwrap_or("").trim_start_matches('[').trim_end_matches(']').to_string();
        let port = url.port_or_known_default().unwrap_or(443);
        let pin = match addr.ip() {
            IpAddr::V4(ip) => format!("{host}:{port}:{ip}"),
            IpAddr::V6(ip) => format!("{host}:{port}:[{ip}]"),
        };
        let mut c = tokio::process::Command::new("curl");
        c.args(["-sS", "--compressed", "--proto", "=http,https", "--max-time", "20", "--connect-timeout", "8"])
            .args(["--max-filesize", &max.to_string(), "--resolve", &pin, "-A", UA, "-H", &format!("Accept: {accept}"), "-H", "Accept-Language: en-US,en;q=0.9"])
            .args(["-w", "%{stderr}\nNYXMETA %{http_code} %{redirect_url}\t%{content_type}\n"]);
        match cookies {
            Cookies::AgeGate => {
                c.args(["-b", AGE_COOKIES]);
            }
            Cookies::SignedIn => {
                if let Some(f) = cookie_file() {
                    c.args(["-b", &f]);
                }
            }
        }
        if let Some(r) = referer {
            c.args(["-e", r]);
        }
        c.arg("--").arg(url.as_str()).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        let mut child = c.spawn().map_err(|e| format!("curl isn't available: {e}"))?;
        let mut out = child.stdout.take().ok_or("curl gave no output")?;
        let mut err = child.stderr.take().ok_or("curl gave no output")?;
        let mut body = Vec::new();
        let read = async {
            let mut buf = [0u8; 64 * 1024];
            loop {
                let n = out.read(&mut buf).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    return Ok::<_, String>(());
                }
                body.extend_from_slice(&buf[..n]);
                if body.len() > max {
                    return Err("That file is too big.".to_string());
                }
            }
        };
        let r = tokio::time::timeout(Duration::from_secs(25), read).await;
        let mut meta = String::new();
        if !matches!(r, Ok(Ok(()))) {
            let _ = child.kill().await;
            return Err(match r {
                Ok(Err(e)) => e,
                _ => "That site took too long to answer.".into(),
            });
        }
        let _ = tokio::time::timeout(Duration::from_secs(5), err.read_to_string(&mut meta)).await;
        let exited = tokio::time::timeout(Duration::from_secs(5), child.wait()).await.ok().and_then(Result::ok);
        if !exited.is_some_and(|s| s.success()) {
            // A cut-off transfer (size cap, timeout, reset) is never used.
            let e = meta.lines().find(|l| l.starts_with("curl:")).unwrap_or("transfer failed").trim_start_matches("curl: ");
            return Err(format!("Couldn't load that link ({e})."));
        }
        let line = meta.lines().rev().find_map(|l| l.strip_prefix("NYXMETA ")).ok_or_else(|| {
            let e = meta.lines().find(|l| l.starts_with("curl:")).unwrap_or("no answer").trim_start_matches("curl: ");
            format!("Couldn't reach that site ({e}).")
        })?;
        let (head, ctype) = line.split_once('\t').unwrap_or((line, ""));
        let (code, redirect) = head.split_once(' ').unwrap_or((head, ""));
        let code: u16 = code.parse().unwrap_or(0);
        if (300..400).contains(&code) && !redirect.trim().is_empty() {
            url = url.join(redirect.trim()).map_err(|_| "That site redirected somewhere odd.".to_string())?;
            continue;
        }
        if code != 200 {
            return Err(format!("That site answered {code}."));
        }
        return Ok(Fetched { body, content_type: ctype.trim().to_lowercase(), url });
    }
    Err("That link redirects too many times.".into())
}

// ---- finding the image --------------------------------------------------------------------------

static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<meta\b[^>]*>"#).unwrap());
static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<link\b[^>]*>"#).unwrap());
static VIDEO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<video\b[^>]*>"#).unwrap());
static ATTR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)([a-z:_-]+)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap());
static LD_THUMB: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)"thumbnail(?:Url|_url)"\s*:\s*(?:\[\s*)?"([^"]+)""#).unwrap());

fn attrs(tag: &str) -> Vec<(String, String)> {
    ATTR.captures_iter(tag).map(|c| (c[1].to_lowercase(), c.get(2).or(c.get(3)).or(c.get(4)).map(|m| m.as_str()).unwrap_or("").to_string())).collect()
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&#38;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x2F;", "/").replace("&#47;", "/").replace("\\/", "/").replace("\\u0026", "&")
}

/// The page's own picture of itself, best first.
pub fn image_candidates(html: &str, base: &Url) -> Vec<Url> {
    const ORDER: &[&str] = &["og:image:secure_url", "og:image", "og:image:url", "twitter:image", "twitter:image:src", "thumbnailurl", "thumbnail", "image"];
    let mut found: Vec<(usize, String)> = Vec::new();
    for m in META.find_iter(html) {
        let a = attrs(m.as_str());
        let key = a.iter().find(|(k, _)| matches!(k.as_str(), "property" | "name" | "itemprop")).map(|(_, v)| v.to_lowercase());
        let content = a.iter().find(|(k, _)| k == "content").map(|(_, v)| v.clone());
        if let (Some(k), Some(c)) = (key, content) {
            if let Some(rank) = ORDER.iter().position(|o| *o == k) {
                found.push((rank, c));
            }
        }
    }
    for c in LD_THUMB.captures_iter(html) {
        found.push((5, c[1].to_string()));
    }
    for m in LINK.find_iter(html) {
        let a = attrs(m.as_str());
        if a.iter().any(|(k, v)| k == "rel" && v.eq_ignore_ascii_case("image_src")) {
            if let Some((_, h)) = a.iter().find(|(k, _)| k == "href") {
                found.push((6, h.clone()));
            }
        }
    }
    for m in VIDEO.find_iter(html) {
        if let Some((_, p)) = attrs(m.as_str()).into_iter().find(|(k, _)| k == "poster") {
            found.push((7, p));
        }
    }
    found.sort_by_key(|f| f.0);
    let mut out: Vec<Url> = Vec::new();
    for (_, raw) in found {
        let raw = unescape(raw.trim());
        if raw.is_empty() || raw.starts_with("data:") {
            continue;
        }
        if let Ok(u) = base.join(&raw) {
            if matches!(u.scheme(), "http" | "https") && !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

/// yt-dlp's idea of the thumbnail (it handles age gates and players).
async fn ytdlp_thumbnail(url: &Url) -> Option<Url> {
    check(url).await.ok()?;
    let mut c = crate::ytdlp::command(crate::ytdlp::Load::Background);
    c.args(["--no-playlist", "--skip-download", "--dump-single-json", "--no-warnings", "--socket-timeout", "15", "--playlist-items", "1"]);
    let mut copy = None;
    if let Some(f) = cookie_file() {
        // A private copy: yt-dlp writes the jar back.
        let p = std::env::temp_dir().join(format!("nyx_srcthumb_{}.txt", crate::auth::random_hex(6)));
        if tokio::fs::copy(&f, &p).await.is_ok() {
            c.arg("--cookies").arg(&p);
            copy = Some(p);
        }
    }
    c.arg("--").arg(url.as_str()).stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), c.output()).await;
    if let Some(p) = copy {
        let _ = tokio::fs::remove_file(p).await;
    }
    let out = out.ok()?.ok()?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    let pick = v.s("thumbnail").or_else(|| {
        v["thumbnails"].as_array().and_then(|t| t.iter().filter(|x| x.s("url").is_some()).max_by_key(|x| x.i("preference").unwrap_or(0) * 100000 + x.i("width").unwrap_or(0)).and_then(|x| x.s("url")))
    })?;
    Url::parse(&pick).ok()
}

/// A Reddit post's id from its link (`/comments/<id>/`, `redd.it/<id>`).
pub fn reddit_post_id(u: &Url) -> Option<String> {
    let host = u.host_str()?.to_ascii_lowercase();
    let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
    let id = if host == "redd.it" {
        segs.first().copied()
    } else if host == "reddit.com" || host.ends_with(".reddit.com") {
        segs.iter().position(|s| *s == "comments").and_then(|i| segs.get(i + 1).copied())
    } else {
        None
    }?;
    (id.len() <= 12 && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric())).then(|| id.to_ascii_lowercase())
}

/// The picture Reddit's API gives a post: the full-size preview, else the
/// gallery's first image, else its small thumbnail. Needs the site's Reddit
/// app (see the module notes); `None` without one.
async fn reddit_thumbnail(http: &reqwest::Client, post: &str) -> Option<Url> {
    let token = reddit_token(http).await?;
    let v: Value = http
        .get(format!("https://oauth.reddit.com/api/info?id=t3_{post}&raw_json=1"))
        .bearer_auth(token)
        .header("User-Agent", REDDIT_UA)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json()
        .await
        .ok()?;
    reddit_pick(&v["data"]["children"][0]["data"])
}

/// The best picture in one post's API data.
pub fn reddit_pick(d: &Value) -> Option<Url> {
    let preview = d["preview"]["images"][0]["source"]["url"].as_str();
    let gallery = d["media_metadata"].as_object().and_then(|m| {
        let first = d["gallery_data"]["items"][0]["media_id"].as_str().and_then(|id| m.get(id)).or_else(|| m.values().next())?;
        first["s"]["u"].as_str().or(first["s"]["gif"].as_str())
    });
    let thumb = d["thumbnail"].as_str().filter(|t| t.starts_with("https://"));
    let link = d["url_overridden_by_dest"].as_str().filter(|u| {
        let l = u.to_ascii_lowercase();
        l.starts_with("https://i.redd.it/") && [".jpg", ".jpeg", ".png", ".webp", ".gif"].iter().any(|e| l.ends_with(e))
    });
    [preview, gallery, link, thumb].into_iter().flatten().find_map(|s| Url::parse(&s.replace("&amp;", "&")).ok().filter(|u| u.scheme() == "https"))
}

const REDDIT_UA: &str = "server:nyxframe-gallery:1.0 (source thumbnails)";

/// Application-only OAuth token, cached until shortly before it expires.
async fn reddit_token(http: &reqwest::Client) -> Option<String> {
    static TOKEN: std::sync::Mutex<Option<(String, std::time::Instant)>> = std::sync::Mutex::new(None);
    if let Some((t, until)) = TOKEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && std::time::Instant::now() < *until
    {
        return Some(t.clone());
    }
    let id = std::env::var("GALLERY_REDDIT_CLIENT_ID").ok().filter(|v| !v.trim().is_empty())?;
    let secret = std::env::var("GALLERY_REDDIT_CLIENT_SECRET").unwrap_or_default();
    let v: Value = http
        .post("https://www.reddit.com/api/v1/access_token")
        .basic_auth(id.trim(), Some(secret.trim()))
        .header("User-Agent", REDDIT_UA)
        .form(&[("grant_type", "client_credentials")])
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?
        .json()
        .await
        .ok()?;
    let token = v.s("access_token")?;
    let life = v.i("expires_in").unwrap_or(3600).clamp(120, 86_400) as u64;
    *TOKEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((token.clone(), std::time::Instant::now() + Duration::from_secs(life - 60)));
    Some(token)
}

fn ext_of(bytes: &[u8]) -> Option<&'static str> {
    crate::serve::custom_thumb_ext(bytes).ok()
}

async fn image(u: &Url, cookies: Cookies, referer: &str) -> Option<(Vec<u8>, &'static str)> {
    let f = curl(u, MAX_IMAGE, "image/avif,image/webp,image/png,image/jpeg,image/*;q=0.8", cookies, Some(referer)).await.ok()?;
    // Tracking pixels and "no image" placeholders are tiny.
    if f.body.len() < 1500 {
        return None;
    }
    ext_of(&f.body).map(|e| (f.body, e))
}

/// The source link's thumbnail: (image bytes, ".jpg"/".png"/".webp"/".gif").
pub async fn fetch(app: &App, link: &str) -> Result<(Vec<u8>, &'static str), String> {
    let link = link.trim();
    if let Some(y) = crate::upload::youtube_id(link) {
        return crate::serve::youtube_thumb_bytes(app, &y).await.and_then(|b| ext_of(&b).map(|e| (b, e))).ok_or_else(|| "YouTube has no thumbnail for that video.".into());
    }
    let url = Url::parse(link).map_err(|_| "That isn't a valid link.".to_string())?;
    check(&url).await?;
    if let Some(post) = reddit_post_id(&url)
        && let Some(t) = reddit_thumbnail(&app.http, &post).await
        && let Some(found) = image(&t, Cookies::AgeGate, url.as_str()).await
    {
        return Ok(found);
    }
    let mut last_err = String::from("No thumbnail found on that page.");
    let modes: &[Cookies] = if cookie_file().is_some() { &[Cookies::AgeGate, Cookies::SignedIn] } else { &[Cookies::AgeGate] };
    for &mode in modes {
        let page = match curl(&url, MAX_PAGE, "text/html,application/xhtml+xml,application/xml;q=0.9,image/*;q=0.8,*/*;q=0.7", mode, None).await {
            Ok(p) => p,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        // The link may be the image itself.
        if page.content_type.starts_with("image/") {
            if let Some(e) = ext_of(&page.body) {
                return Ok((page.body, e));
            }
        }
        let html = String::from_utf8_lossy(&page.body);
        for cand in image_candidates(&html, &page.url).into_iter().take(4) {
            if let Some(found) = image(&cand, mode, page.url.as_str()).await {
                return Ok(found);
            }
        }
    }
    if let Some(t) = ytdlp_thumbnail(&url).await {
        for mode in [Cookies::AgeGate, Cookies::SignedIn] {
            if let Some(found) = image(&t, mode, url.as_str()).await {
                return Ok(found);
            }
        }
    }
    Err(last_err)
}

/// After a video is posted (or its link changes): use the source link's
/// thumbnail unless the uploader already picked one. YouTube links are left
/// to the YouTube poster the thumbnail route already makes.
pub async fn apply_if_missing(app: &App, media_id: i64) -> bool {
    let Some(row) = app.db.opt("SELECT media_kind, source_url, custom_thumb_path, youtube_video_id, deleted_at FROM media_items WHERE id=$1", &[media_id.into()]).await else { return false };
    if row.s("media_kind").as_deref() != Some("video") || row.s("custom_thumb_path").is_some() || row.s("youtube_video_id").is_some() || !row["deleted_at"].is_null() {
        return false;
    }
    let Some(link) = row.s("source_url").filter(|s| !s.trim().is_empty()) else { return false };
    let t0 = std::time::Instant::now();
    match fetch(app, &link).await {
        Ok((bytes, ext)) => {
            // The uploader may have set one while this ran.
            if app.db.opt("SELECT custom_thumb_path FROM media_items WHERE id=$1", &[media_id.into()]).await.and_then(|r| r.s("custom_thumb_path")).is_some() {
                return false;
            }
            let ok = crate::serve::set_custom_thumb(app, media_id, Some(&bytes), ext).await.is_ok();
            app.telemetry.record("source_thumbnail", Some("video"), Some(if ok { "success" } else { "error" }), Some(t0.elapsed().as_millis() as i64), Some(serde_json::json!({ "media_id": media_id })));
            ok
        }
        Err(e) => {
            println!("[nyxframe] source thumbnail for {media_id}: {e}");
            app.telemetry.record("source_thumbnail", Some("video"), Some("error"), Some(t0.elapsed().as_millis() as i64), Some(serde_json::json!({ "media_id": media_id, "error": e })));
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_addresses() {
        for ip in ["127.0.0.1", "10.0.0.5", "192.168.1.87", "172.20.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:127.0.0.1"] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "142.250.72.14", "2606:4700::1111"] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn finds_page_images() {
        let base = Url::parse("https://example.com/videos/123").unwrap();
        let html = r#"<html><head>
            <meta name="twitter:image" content="/tw.jpg">
            <meta content="https://cdn.example.com/og.jpg?a=1&amp;b=2" property="og:image" />
            <script type="application/ld+json">{"thumbnailUrl": ["https:\/\/cdn.example.com\/ld.jpg"]}</script>
            </head><body><video poster='poster.png'></video></body></html>"#;
        let c: Vec<String> = image_candidates(html, &base).into_iter().map(|u| u.to_string()).collect();
        assert_eq!(c, ["https://cdn.example.com/og.jpg?a=1&b=2", "https://example.com/tw.jpg", "https://cdn.example.com/ld.jpg", "https://example.com/videos/poster.png"]);
        assert!(image_candidates("<p>nothing</p>", &base).is_empty());
    }

    #[test]
    fn reddit_links_give_the_post_id() {
        let id = |u: &str| reddit_post_id(&Url::parse(u).unwrap());
        assert_eq!(id("https://www.reddit.com/r/videos/comments/1abcde/some_title/"), Some("1abcde".into()));
        assert_eq!(id("https://old.reddit.com/r/x/comments/AbC12/"), Some("abc12".into()));
        assert_eq!(id("https://redd.it/1xyz9"), Some("1xyz9".into()));
        assert_eq!(id("https://www.reddit.com/r/videos/"), None);
        assert_eq!(id("https://notreddit.com/r/x/comments/1abcde/"), None);
    }

    #[test]
    fn reddit_picture_prefers_the_full_preview() {
        let d = serde_json::json!({
            "thumbnail": "https://b.thumbs.redditmedia.com/small.jpg",
            "preview": { "images": [{ "source": { "url": "https://preview.redd.it/big.jpg?width=1920&amp;s=abc" } }] },
        });
        assert_eq!(reddit_pick(&d).unwrap().as_str(), "https://preview.redd.it/big.jpg?width=1920&s=abc");
        let gallery = serde_json::json!({
            "thumbnail": "self",
            "gallery_data": { "items": [{ "media_id": "m2" }] },
            "media_metadata": { "m1": { "s": { "u": "https://preview.redd.it/one.jpg" } }, "m2": { "s": { "u": "https://preview.redd.it/two.jpg" } } },
        });
        assert_eq!(reddit_pick(&gallery).unwrap().as_str(), "https://preview.redd.it/two.jpg");
        assert!(reddit_pick(&serde_json::json!({ "thumbnail": "nsfw" })).is_none());
    }
}
