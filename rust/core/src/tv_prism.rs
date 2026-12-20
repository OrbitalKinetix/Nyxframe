//! Apple TV "Prism" redesign (2026-12-20): what Home's slanted marquee and
//! the featured-creator ring row show. Both are picked here from the bytes
//! `tv_home` already returned (no extra request), so the SwiftUI screens only
//! lay the answers out.

use serde_json::Value;
use std::collections::{HashMap, HashSet};

fn abs(base: &str, p: Option<&str>) -> Option<String> {
    p.filter(|p| !p.is_empty()).map(|p| if p.starts_with('/') { format!("{}{p}", base.trim_end_matches('/')) } else { p.to_string() })
}

/// 1234 -> "1.2K", 2_500_000 -> "2.5M" (the apps' compact count).
#[uniffi::export]
pub fn compact_count(n: i64) -> String {
    let a = n.unsigned_abs() as f64;
    let (v, s) = if a >= 1e9 {
        (a / 1e9, "B")
    } else if a >= 1e6 {
        (a / 1e6, "M")
    } else if a >= 1e3 {
        (a / 1e3, "K")
    } else {
        return n.to_string();
    };
    let sign = if n < 0 { "-" } else { "" };
    let t = format!("{v:.1}");
    format!("{sign}{}{s}", t.trim_end_matches(".0"))
}

/// One panel of Home's slanted marquee.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct MarqueePanel {
    pub id: i64,
    pub title: String,
    pub description: Option<String>,
    /// Display name, else username.
    pub creator: String,
    pub username: Option<String>,
    pub avatar_url: Option<String>,
    pub thumb_url: String,
    /// "Category · 1.2K views".
    pub kicker: String,
    pub is_video: bool,
}

/// A creator in the "Featured creators" ring row.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct FeaturedCreator {
    pub username: String,
    pub name: String,
    pub avatar_url: Option<String>,
    /// Their most watched post's picture, behind the focused card.
    pub cover_url: Option<String>,
    pub posts: u32,
    pub views: i64,
    /// How much of the ring is lit (0.15...1): their pull on tonight's Home
    /// next to the busiest creator.
    pub ring: f64,
    /// "12 posts · 3.4K views".
    pub line: String,
}

/// Every post on Home once, hero first, then the shared shelves before the
/// personal ones (the marquee is a showcase, not "continue watching").
fn posts(v: &Value) -> Vec<&Value> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let shelves = v["shelves"].as_array().map(|a| a.as_slice()).unwrap_or_default();
    let personal = |s: &&Value| matches!(s["key"].as_str(), Some("resume" | "queue")) || s["key"].as_str().is_some_and(|k| k.starts_with("pinned-"));
    let shared = shelves.iter().filter(|s| !personal(s));
    let own = shelves.iter().filter(|s| personal(s));
    for m in std::iter::once(&v["hero"]).chain(shared.chain(own).flat_map(|s| s["media"].as_array().into_iter().flatten())) {
        if let Some(id) = m["id"].as_i64() {
            if seen.insert(id) {
                out.push(m);
            }
        }
    }
    out
}

/// Safe to show big: unlocked, not blurred, with a picture.
fn showable(m: &Value) -> bool {
    m["locked"].as_bool() != Some(true) && m["requires_adult_blur"].as_bool() != Some(true) && m["thumb_url"].as_str().is_some_and(|t| !t.is_empty())
}

fn creator_of(m: &Value) -> Option<String> {
    m["display_name"].as_str().filter(|s| !s.trim().is_empty()).or(m["username"].as_str()).map(str::to_string)
}

/// Up to `count` marquee panels: one per creator first (videos before
/// stills), then filled from the rest.
#[uniffi::export]
pub fn tonight_marquee(home_json: Vec<u8>, base_url: String, count: u32) -> Vec<MarqueePanel> {
    let v: Value = serde_json::from_slice(&home_json).unwrap_or_default();
    let all: Vec<&Value> = posts(&v).into_iter().filter(|m| showable(m)).collect();
    let is_video = |m: &Value| m["media_kind"].as_str() == Some("video");
    let want = count.clamp(1, 12) as usize;
    let mut picked: Vec<&Value> = Vec::new();
    let mut creators = HashSet::new();
    // Hero stays first whatever it is.
    let (hero, rest): (Vec<&Value>, Vec<&Value>) = all.iter().partition(|m| m["id"] == v["hero"]["id"]);
    let mut ordered: Vec<&Value> = rest.iter().copied().filter(|m| is_video(m)).collect();
    ordered.extend(rest.iter().copied().filter(|m| !is_video(m)));
    for m in hero.iter().chain(ordered.iter()) {
        if picked.len() < want && creators.insert(m["username"].as_str().unwrap_or("").to_string()) {
            picked.push(m);
        }
    }
    for m in &ordered {
        if picked.len() >= want {
            break;
        }
        if !picked.iter().any(|p| p["id"] == m["id"]) {
            picked.push(m);
        }
    }
    picked
        .into_iter()
        .filter_map(|m| {
            let views = m["views"].as_i64().filter(|v| *v > 0).map(|v| format!("{} views", compact_count(v)));
            let kicker = [m["category_name"].as_str().map(str::to_string), views].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            Some(MarqueePanel {
                id: m["id"].as_i64()?,
                title: m["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or("Untitled").into(),
                description: m["description"].as_str().map(str::trim).filter(|d| !d.is_empty()).map(str::to_string),
                creator: creator_of(m).unwrap_or_else(|| "Nyxframe".into()),
                username: m["username"].as_str().map(str::to_string),
                avatar_url: abs(&base_url, m["user_avatar_url"].as_str()),
                thumb_url: abs(&base_url, m["thumb_url"].as_str())?,
                kicker,
                is_video: is_video(m),
            })
        })
        .collect()
}

/// The creators behind tonight's Home, busiest first (views, plus a nudge
/// per post so a new creator with several uploads still shows).
#[uniffi::export]
pub fn featured_creators(home_json: Vec<u8>, base_url: String, limit: u32) -> Vec<FeaturedCreator> {
    let v: Value = serde_json::from_slice(&home_json).unwrap_or_default();
    struct Acc<'a> {
        name: String,
        avatar: Option<&'a str>,
        cover: Option<(i64, &'a str)>,
        posts: u32,
        views: i64,
        first: usize,
    }
    let mut by: HashMap<String, Acc> = HashMap::new();
    for (i, m) in posts(&v).into_iter().enumerate() {
        // Only what this viewer may see counts: a creator known for locked
        // posts isn't featured to someone who can't open them.
        let Some(user) = m["username"].as_str().filter(|u| !u.is_empty() && showable(m)) else { continue };
        let views = m["views"].as_i64().unwrap_or(0).max(0);
        let a = by.entry(user.to_string()).or_insert_with(|| Acc { name: creator_of(m).unwrap_or_else(|| user.to_string()), avatar: None, cover: None, posts: 0, views: 0, first: i });
        a.posts += 1;
        a.views += views;
        if a.avatar.is_none() {
            a.avatar = m["user_avatar_url"].as_str().filter(|s| !s.is_empty());
        }
        if a.cover.is_none_or(|(best, _)| views > best) {
            a.cover = m["thumb_url"].as_str().map(|t| (views, t));
        }
    }
    let score = |a: &Acc| a.views as f64 + a.posts as f64 * 250.0;
    let mut list: Vec<(String, Acc)> = by.into_iter().collect();
    list.sort_by(|(_, a), (_, b)| score(b).total_cmp(&score(a)).then(a.first.cmp(&b.first)));
    list.truncate(limit.clamp(1, 24) as usize);
    let top = list.first().map(|(_, a)| score(a)).unwrap_or(1.0).max(1.0);
    list.into_iter()
        .map(|(username, a)| {
            let line = format!("{} post{} · {} views", a.posts, if a.posts == 1 { "" } else { "s" }, compact_count(a.views));
            FeaturedCreator {
                avatar_url: abs(&base_url, a.avatar),
                cover_url: abs(&base_url, a.cover.map(|(_, t)| t)),
                ring: (score(&a) / top).clamp(0.15, 1.0),
                name: a.name,
                posts: a.posts,
                views: a.views,
                line,
                username,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn m(id: i64, user: &str, views: i64, kind: &str) -> Value {
        json!({"id": id, "title": format!("Post {id}"), "username": user, "display_name": user.to_uppercase(), "views": views,
               "media_kind": kind, "thumb_url": format!("/t/{id}.webp"), "user_avatar_url": format!("https://x/api/users/{user}/avatar"), "category_name": "Shorts"})
    }

    fn home() -> Vec<u8> {
        let mut locked = m(9, "zed", 99_999, "video");
        locked["locked"] = json!(true);
        serde_json::to_vec(&json!({
            "hero": m(1, "ann", 1500, "video"),
            "shelves": [
                {"key": "resume", "title": "Continue", "media": [m(7, "me", 5, "video")]},
                {"key": "trending", "title": "Trending", "media": [m(1, "ann", 1500, "video"), m(2, "ann", 900, "video"), m(3, "bob", 40, "image"), m(4, "cat", 10, "video"), locked]},
                {"key": "new", "title": "New", "media": [m(5, "bob", 30, "video"), m(6, "dee", 0, "image")]}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn marquee_spreads_creators_and_skips_locked() {
        let p = tonight_marquee(home(), "https://nyx".into(), 5);
        let ids: Vec<i64> = p.iter().map(|x| x.id).collect();
        // Hero first, then one per creator, videos before stills.
        assert_eq!(ids, vec![1, 4, 5, 7, 6]);
        assert!(!ids.contains(&9));
        assert_eq!(p[0].thumb_url, "https://nyx/t/1.webp");
        assert_eq!(p[0].kicker, "Shorts · 1.5K views");
        assert_eq!(p[0].creator, "ANN");
        let two = tonight_marquee(home(), "https://nyx".into(), 2);
        assert_eq!(two.len(), 2);
        assert!(tonight_marquee(b"nope".to_vec(), "".into(), 5).is_empty());
    }

    #[test]
    fn creators_rank_and_ring() {
        let c = featured_creators(home(), "https://nyx".into(), 3);
        // zed's only post is locked: not featured.
        assert_eq!(c.iter().map(|x| x.username.as_str()).collect::<Vec<_>>(), vec!["ann", "bob", "cat"]);
        assert_eq!(c[0].ring, 1.0);
        assert!(c[2].ring >= 0.15 && c[2].ring < c[1].ring);
        assert_eq!(c[0].cover_url.as_deref(), Some("https://nyx/t/1.webp"));
        assert_eq!(c[0].line, "2 posts · 2.4K views");
        assert_eq!(c[0].posts, 2);
        assert_eq!(c[1].line, "2 posts · 70 views");
    }

    #[test]
    fn counts_are_compact() {
        assert_eq!(compact_count(999), "999");
        assert_eq!(compact_count(1000), "1K");
        assert_eq!(compact_count(1234), "1.2K");
        assert_eq!(compact_count(2_500_000), "2.5M");
        assert_eq!(compact_count(-1500), "-1.5K");
    }
}
