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
/// Not locked, not behind the adult blur, has a picture, and not in the
/// middle of a re-encode (those wait in "Current Re-Encodes" and can't play,
/// so they aren't featured).
fn showable(m: &Value) -> bool {
    m["locked"].as_bool() != Some(true) && m["reencoding"].as_bool() != Some(true) && m["requires_adult_blur"].as_bool() != Some(true) && m["thumb_url"].as_str().is_some_and(|t| !t.is_empty())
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

// ---- Quality menu ---------------------------------------------------------------------------------

/// One choice in a fixed quality menu (Settings, before a video's own list loads).
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct QualityChoice {
    /// The URL key: "auto", "original", "720p"...
    pub key: String,
    pub label: String,
}

/// The Nyx Origin ladder as a menu: the untouched original, then the three
/// rungs the server makes (720p, 360p, 144p). `with_auto` adds "Auto" first.
#[uniffi::export]
pub fn quality_choices(with_auto: bool) -> Vec<QualityChoice> {
    let mut out = Vec::new();
    if with_auto {
        out.push(("auto", "Auto"));
    }
    out.extend([("original", nyxframe_player::m3u8::ORIGIN_NAME), ("720p", "720p"), ("360p", "360p"), ("144p", "144p")]);
    out.into_iter().map(|(k, l)| QualityChoice { key: k.into(), label: l.into() }).collect()
}

/// Is `option` the saved choice? Saves from before the ladder change map
/// onto it: nothing / "high" / 1080p / 1440p are the original, 480p is 360p.
#[uniffi::export]
pub fn quality_choice_selected(option: String, saved: String) -> bool {
    let saved = match saved.trim().to_lowercase().as_str() {
        "" | "high" | "original" | "1080p" | "1440p" | "2160p" => "original".to_string(),
        "480p" | "low" => "360p".to_string(),
        "medium" => "720p".to_string(),
        s => s.to_string(),
    };
    option == saved
}

// ---- Trending: creators in rings -------------------------------------------------------------------

/// The chart's top creators (`/api/leaderboard` bytes) as ringed creators:
/// the ring is each one's pull (views + 3 per like) next to the leader's.
#[uniffi::export]
pub fn chart_creators(leaders_json: Vec<u8>, base_url: String, limit: u32) -> Vec<FeaturedCreator> {
    let v: Value = serde_json::from_slice(&leaders_json).unwrap_or_default();
    let rows: Vec<&Value> = v["creators"].as_array().into_iter().flatten().filter(|c| c["username"].as_str().is_some_and(|u| !u.is_empty())).take(limit.clamp(1, 25) as usize).collect();
    let score = |c: &Value| c["total_views"].as_f64().unwrap_or(0.0).max(0.0) + c["total_likes"].as_f64().unwrap_or(0.0).max(0.0) * 3.0;
    let top = rows.iter().map(|c| score(c)).fold(1.0f64, f64::max);
    rows.into_iter()
        .map(|c| {
            let views = c["total_views"].as_i64().unwrap_or(0);
            let likes = c["total_likes"].as_i64().unwrap_or(0);
            let username = c["username"].as_str().unwrap_or_default().to_string();
            FeaturedCreator {
                name: creator_of(c).unwrap_or_else(|| username.clone()),
                avatar_url: abs(&base_url, c["user_avatar_url"].as_str()),
                cover_url: None,
                posts: c["post_count"].as_u64().unwrap_or(0) as u32,
                views,
                ring: (score(c) / top).clamp(0.15, 1.0),
                line: format!("{} views · {} likes", compact_count(views), compact_count(likes)),
                username,
            }
        })
        .collect()
}

// ---- Channels: the guide ----------------------------------------------------------------------------

/// "12 min", "1 h 5 min", "under a minute".
fn span(seconds: f64) -> String {
    let m = (seconds.max(0.0) / 60.0).round() as i64;
    match m {
        0 => "under a minute".into(),
        1..=59 => format!("{m} min"),
        _ if m % 60 == 0 => format!("{} h", m / 60),
        _ => format!("{} h {} min", m / 60, m % 60),
    }
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct GuideSlot {
    pub id: i64,
    pub title: String,
    pub creator: String,
    pub thumb_url: String,
    /// "Up next", "In 12 min".
    pub when: String,
}

/// One channel laid out as a TV guide entry.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChannelGuide {
    /// "CH 03".
    pub number: String,
    /// How far into the current video (0...1).
    pub progress: f64,
    /// "12 min left".
    pub left: String,
    pub upcoming: Vec<GuideSlot>,
}

/// The guide line for `channel`, the `index`th (from 0) in the list.
#[uniffi::export]
pub fn channel_guide(channel: crate::watching::ChannelNow, index: u32) -> ChannelGuide {
    let c = &channel.current;
    let progress = if c.duration > 0.0 { (c.offset / c.duration).clamp(0.0, 1.0) } else { 0.0 };
    let left = format!("{} left", span(c.duration - c.offset));
    let upcoming = channel
        .next
        .iter()
        .take(4)
        .enumerate()
        .map(|(i, s)| GuideSlot {
            id: s.id,
            title: s.title.clone(),
            creator: s.creator.clone(),
            thumb_url: s.thumb_url.clone(),
            when: if i == 0 && s.starts_in < 90.0 { "Up next".into() } else { format!("In {}", span(s.starts_in)) },
        })
        .collect();
    ChannelGuide { number: format!("CH {:02}", index + 1), progress, left, upcoming }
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
    fn a_video_being_re_encoded_is_not_featured() {
        let mut v: Value = serde_json::from_slice(&home()).unwrap();
        let mut busy = m(10, "eve", 50_000, "video");
        busy["reencoding"] = json!(true);
        v["shelves"].as_array_mut().unwrap().push(json!({"key": "reencodes", "title": "Current Re-Encodes", "media": [busy]}));
        let j = serde_json::to_vec(&v).unwrap();
        assert!(!tonight_marquee(j.clone(), "https://nyx".into(), 12).iter().any(|p| p.id == 10));
        assert!(!featured_creators(j, "https://nyx".into(), 12).iter().any(|c| c.username == "eve"));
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

    #[test]
    fn quality_menu_is_the_ladder() {
        let keys: Vec<String> = quality_choices(true).into_iter().map(|q| q.key).collect();
        assert_eq!(keys, ["auto", "original", "720p", "360p", "144p"]);
        assert_eq!(quality_choices(false)[0].label, "Nyx Origin");
        assert!(quality_choice_selected("original".into(), "".into()));
        assert!(quality_choice_selected("original".into(), "1080p".into()));
        assert!(quality_choice_selected("360p".into(), "480p".into()));
        assert!(quality_choice_selected("720p".into(), "720p".into()));
        assert!(!quality_choice_selected("720p".into(), "original".into()));
    }

    #[test]
    fn chart_creators_ring_by_pull() {
        let j = serde_json::to_vec(&json!({"creators": [
            {"username": "a", "display_name": "A", "total_views": 1000, "total_likes": 100, "post_count": 4, "user_avatar_url": "/api/users/1/avatar"},
            {"username": "b", "display_name": "", "total_views": 100, "total_likes": 0, "post_count": 1},
            {"username": "", "total_views": 5}
        ]})).unwrap();
        let c = chart_creators(j, "https://nyx".into(), 10);
        assert_eq!(c.len(), 2);
        assert_eq!(c[0].ring, 1.0);
        assert_eq!(c[0].avatar_url.as_deref(), Some("https://nyx/api/users/1/avatar"));
        assert_eq!(c[0].line, "1K views · 100 likes");
        assert_eq!(c[1].name, "b");
        assert!((c[1].ring - 0.15).abs() < 1e-9);
    }

    #[test]
    fn guide_reads_like_a_tv_guide() {
        use crate::watching::{ChannelNow, ChannelSlot};
        let slot = |id, starts_in| ChannelSlot { id, title: format!("V{id}"), creator: "c".into(), thumb_url: "t".into(), duration: 600.0, offset: 0.0, starts_in };
        let mut cur = slot(1, 0.0);
        cur.offset = 150.0;
        let g = channel_guide(ChannelNow { slug: "x".into(), title: "X".into(), current: cur, next: vec![slot(2, 45.0), slot(3, 645.0), slot(4, 4500.0)], videos: 9 }, 2);
        assert_eq!(g.number, "CH 03");
        assert!((g.progress - 0.25).abs() < 1e-9);
        assert_eq!(g.left, "8 min left");
        assert_eq!(g.upcoming.iter().map(|u| u.when.as_str()).collect::<Vec<_>>(), ["Up next", "In 11 min", "In 1 h 15 min"]);
        assert_eq!(span(3600.0), "1 h");
        assert_eq!(span(20.0), "under a minute");
    }
}
