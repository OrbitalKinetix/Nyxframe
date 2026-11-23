//! Links that open the app: `nyxframe://` (the website's "Open in app"
//! button, QR codes, shared invites) and the site's own https links when
//! they are handed to the app (Share sheet, pasted invite).
//!
//! Universal links need a paid Apple developer team (associated domains);
//! sideloaded installs can't have them, so the custom scheme is the way in.
//! Swift only forwards the URL (`.onOpenURL`) and shows the screen.

/// Where a link goes.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum DeepLink {
    /// A post; a clip when `start` / `end` are set (seconds).
    Media { id: i64, start: Option<f64>, end: Option<f64> },
    /// A watch party room code (6 characters).
    Party { code: String },
    User { username: String },
    Search { query: String },
    Collection { id: i64 },
}

fn query_param(q: &str, key: &str) -> Option<String> {
    q.split('&').filter_map(|kv| kv.split_once('=')).find(|(k, _)| *k == key).map(|(_, v)| urlencoding::decode(&v.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_default())
}

/// "1:05", "65", "1m5s", "1h2m3s" -> seconds.
fn seconds(t: &str) -> Option<f64> {
    nyxframe_player::clip::parse_time(t)
}

/// Parses a `nyxframe://...` or `https://<any host>/...` link. None for
/// anything that isn't a page the app can show.
#[uniffi::export]
pub fn parse_deep_link(url: String) -> Option<DeepLink> {
    let url = url.trim();
    let rest = if let Some(r) = url.strip_prefix("nyxframe://") {
        r.to_string()
    } else {
        let r = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
        // Drop the host: the app talks to its own server whatever the link says.
        r.split_once('/').map(|(_, p)| p.to_string()).unwrap_or_default()
    };
    let (path, query) = rest.split_once('?').map(|(p, q)| (p.to_string(), q.to_string())).unwrap_or((rest.clone(), String::new()));
    let path = path.split('#').next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["media", id, ..] | ["m", id, ..] | ["embed", id, ..] => {
            let id = id.parse::<i64>().ok().filter(|i| *i > 0)?;
            // /media/:id?party=CODE is an invite to a party on that video.
            if let Some(code) = query_param(&query, "party").and_then(|c| nyxframe_player::party::normalize_code(&c)) {
                return Some(DeepLink::Party { code });
            }
            let start = query_param(&query, "t").or_else(|| query_param(&query, "start")).and_then(|t| seconds(&t));
            let end = query_param(&query, "end").and_then(|t| seconds(&t)).filter(|e| start.is_none_or(|s| *e > s));
            Some(DeepLink::Media { id, start, end })
        }
        ["party", code] => nyxframe_player::party::normalize_code(code).map(|code| DeepLink::Party { code }),
        ["users", name] | ["u", name] => {
            let username = urlencoding::decode(name).map(|c| c.into_owned()).unwrap_or_default();
            (!username.is_empty()).then_some(DeepLink::User { username })
        }
        ["search"] => query_param(&query, "q").filter(|q| !q.trim().is_empty()).map(|query| DeepLink::Search { query }),
        ["collections", id] => id.parse::<i64>().ok().filter(|i| *i > 0).map(|id| DeepLink::Collection { id }),
        _ => None,
    }
}

/// The `nyxframe://` link for a post (optionally a clip), for "Open in app"
/// and sharing.
#[uniffi::export]
pub fn app_link_for_media(id: i64, start: Option<f64>, end: Option<f64>) -> String {
    let mut s = format!("nyxframe://media/{id}");
    if let Some(t) = start {
        s.push_str(&format!("?t={}", t.max(0.0).round() as i64));
        if let Some(e) = end {
            s.push_str(&format!("&end={}", e.max(0.0).round() as i64));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_app_and_site_links() {
        assert_eq!(parse_deep_link("nyxframe://media/42".into()), Some(DeepLink::Media { id: 42, start: None, end: None }));
        assert_eq!(parse_deep_link("https://gallery.example/media/42?t=1:05&end=1:20".into()), Some(DeepLink::Media { id: 42, start: Some(65.0), end: Some(80.0) }));
        assert_eq!(parse_deep_link("https://x.y/media/7?party=m2qqt8".into()), Some(DeepLink::Party { code: "M2QQT8".into() }));
        assert_eq!(parse_deep_link("nyxframe://party/M2QQT8".into()), Some(DeepLink::Party { code: "M2QQT8".into() }));
        assert_eq!(parse_deep_link("nyxframe://users/Voxelise".into()), Some(DeepLink::User { username: "Voxelise".into() }));
        assert_eq!(parse_deep_link("https://x.y/search?q=neon+city".into()), Some(DeepLink::Search { query: "neon city".into() }));
        assert_eq!(parse_deep_link("https://x.y/collections/3".into()), Some(DeepLink::Collection { id: 3 }));
        assert_eq!(parse_deep_link("https://x.y/settings".into()), None);
        assert_eq!(parse_deep_link("ftp://x/media/1".into()), None);
        assert_eq!(parse_deep_link("nyxframe://media/0".into()), None);
    }
    #[test]
    fn builds_app_links() {
        assert_eq!(app_link_for_media(5, None, None), "nyxframe://media/5");
        assert_eq!(app_link_for_media(5, Some(65.4), Some(80.0)), "nyxframe://media/5?t=65&end=80");
    }
}
