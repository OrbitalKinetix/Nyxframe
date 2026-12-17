//! Apple TV redesign (2026-12-08): Browse ("Atlas": categories and their
//! subcategories), Home ("Tonight"), Watch ("Projector" moods), Trending
//! ("The Chart" with movement since your last look) and Library ("Your
//! Shelf"). Requests, filters, ordering and wording are decided here; the
//! SwiftUI screens only lay them out.

use crate::watching::LengthFilter;
use crate::{CoreError, NyxCore, on_rt};
use serde_json::Value;
use std::collections::HashMap;

fn abs(base: &str, p: Option<&str>) -> Option<String> {
    p.map(|p| if p.starts_with('/') { format!("{}{p}", base.trim_end_matches('/')) } else { p.to_string() })
}

// ---- Atlas (Browse) -----------------------------------------------------------------------------

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct AtlasSubcategory {
    pub id: i64,
    pub name: String,
    pub count: i64,
    pub cover_url: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct AtlasCategory {
    pub id: i64,
    pub name: String,
    /// "image", "video" or "mixed".
    pub kind: String,
    pub count: i64,
    pub cover_url: Option<String>,
    pub subcategories: Vec<AtlasSubcategory>,
}

/// How the category rail is ordered.
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq)]
pub enum AtlasOrder {
    /// A to Z, in letter groups (the rail's index jumps between them).
    Alphabetical,
    /// Biggest first.
    Popular,
}

/// A group of the rail: a letter ("A", "#") or "Biggest".
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct AtlasSection {
    pub title: String,
    pub categories: Vec<AtlasCategory>,
}

/// The rail's groups for an order.
#[uniffi::export]
pub fn atlas_sections(categories: Vec<AtlasCategory>, order: AtlasOrder) -> Vec<AtlasSection> {
    match order {
        AtlasOrder::Popular => {
            let mut c = categories;
            c.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            vec![AtlasSection { title: "Biggest".into(), categories: c }]
        }
        AtlasOrder::Alphabetical => {
            let mut c = categories;
            c.sort_by_key(|a| a.name.to_lowercase());
            let mut out: Vec<AtlasSection> = Vec::new();
            for cat in c {
                let letter = cat.name.chars().find(|ch| !ch.is_whitespace()).filter(|ch| ch.is_alphabetic()).map(|ch| ch.to_uppercase().collect::<String>()).unwrap_or_else(|| "#".into());
                match out.last_mut() {
                    Some(s) if s.title == letter => s.categories.push(cat),
                    _ => out.push(AtlasSection { title: letter, categories: vec![cat] }),
                }
            }
            out
        }
    }
}

/// Everything Browse asks the server for.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct BrowseFilter {
    pub category_id: Option<i64>,
    pub subcategory_id: Option<i64>,
    /// None (everything), "image" or "video".
    pub kind: Option<String>,
    pub length: LengthFilter,
    /// "show", "hide" or "only".
    pub adult: String,
    pub sort: String,
    pub hide_watched: bool,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct BrowseOption {
    pub key: String,
    pub label: String,
}

#[uniffi::export]
pub fn browse_sorts() -> Vec<BrowseOption> {
    [("new", "Newest"), ("trending", "Trending"), ("popular", "Most liked"), ("views", "Most viewed"), ("downloads", "Most downloaded"), ("old", "Oldest")]
        .into_iter()
        .map(|(k, l)| BrowseOption { key: k.into(), label: l.into() })
        .collect()
}

#[uniffi::export]
pub fn browse_lengths() -> Vec<LengthFilter> {
    vec![LengthFilter::Any, LengthFilter::Short, LengthFilter::Medium, LengthFilter::Long, LengthFilter::Feature]
}

#[uniffi::export]
pub fn length_label(length: LengthFilter) -> String {
    match length {
        LengthFilter::Any => "Any length",
        LengthFilter::Short => "Under 1 min",
        LengthFilter::Medium => "1-5 min",
        LengthFilter::Long => "5-20 min",
        LengthFilter::Feature => "20 min+",
    }
    .into()
}

#[uniffi::export]
pub fn adult_label(mode: String) -> String {
    match mode.as_str() {
        "hide" => "18+ hidden",
        "only" => "Only 18+",
        _ => "18+ shown",
    }
    .into()
}

/// The results heading: "Most viewed in Gaming › Markiplier", "Latest uploads".
#[uniffi::export]
pub fn browse_heading(filter: BrowseFilter, category: Option<String>, subcategory: Option<String>) -> String {
    let sort = browse_sorts().into_iter().find(|s| s.key == filter.sort).map(|s| s.label).unwrap_or_else(|| "Newest".into());
    let what = match filter.kind.as_deref() {
        Some("video") => " videos",
        Some("image") => " images",
        _ => "",
    };
    let place = match (category, subcategory) {
        (Some(c), Some(s)) => format!(" in {c} › {s}"),
        (Some(c), None) => format!(" in {c}"),
        _ => String::new(),
    };
    if sort == "Newest" && place.is_empty() && what.is_empty() {
        return "Latest uploads".into();
    }
    format!("{sort}{what}{place}")
}

fn browse_query(f: &BrowseFilter, offset: u32, limit: u32) -> HashMap<String, String> {
    let mut q = HashMap::new();
    q.insert("sort".into(), if f.sort.is_empty() { "new".into() } else { f.sort.clone() });
    q.insert("limit".into(), limit.min(96).to_string());
    q.insert("offset".into(), offset.to_string());
    if let Some(c) = f.category_id {
        q.insert("category_id".into(), c.to_string());
    }
    if let Some(s) = f.subcategory_id {
        q.insert("subcategory_id".into(), s.to_string());
    }
    let length = match f.length {
        LengthFilter::Any => None,
        LengthFilter::Short => Some("short"),
        LengthFilter::Medium => Some("medium"),
        LengthFilter::Long => Some("long"),
        LengthFilter::Feature => Some("xl"),
    };
    // A length only means something for videos.
    let kind = if length.is_some() { Some("video".to_string()) } else { f.kind.clone() };
    if let Some(k) = kind.filter(|k| k == "image" || k == "video") {
        q.insert("media_kind".into(), k);
    }
    if let Some(l) = length {
        q.insert("length".into(), l.into());
    }
    if f.adult == "hide" || f.adult == "only" {
        q.insert("adult".into(), f.adult.clone());
    }
    if f.hide_watched {
        q.insert("unwatched".into(), "1".into());
    }
    q
}

// ---- Tonight (Home) -----------------------------------------------------------------------------

/// Home's opening line, from the time of day and what's waiting.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct TonightLine {
    pub title: String,
    pub subtitle: String,
}

#[uniffi::export]
pub fn tonight_line(hour: u32, name: Option<String>, resume_count: u32, queue_count: u32, premieres_today: u32) -> TonightLine {
    let part = match hour {
        5..=11 => "Good morning",
        12..=16 => "Good afternoon",
        17..=21 => "Good evening",
        _ => "Up late",
    };
    let title = match name.filter(|n| !n.trim().is_empty()) {
        Some(n) => format!("{part}, {}", n.trim()),
        None => part.to_string(),
    };
    let mut bits: Vec<String> = Vec::new();
    if resume_count > 0 {
        bits.push(format!("{resume_count} to finish"));
    }
    if queue_count > 0 {
        bits.push(format!("{queue_count} in your queue"));
    }
    if premieres_today > 0 {
        bits.push(format!("{premieres_today} premiere{} today", if premieres_today == 1 { "" } else { "s" }));
    }
    let subtitle = if bits.is_empty() {
        if hour >= 22 || hour < 5 { "The sky is clear. Here's what's out tonight.".into() } else { "Here's what's new on Nyxframe.".into() }
    } else {
        format!("{}.", join_and(&bits))
    };
    TonightLine { title, subtitle }
}

fn join_and(bits: &[String]) -> String {
    match bits.len() {
        0 => String::new(),
        1 => bits[0].clone(),
        n => format!("{} and {}", bits[..n - 1].join(", "), bits[n - 1]),
    }
}

/// "in 2 h 14 min", "in 5 min", "starting now", "live".
#[uniffi::export]
pub fn countdown_text(seconds: f64) -> String {
    if seconds <= -1.0 {
        return "Live now".into();
    }
    if seconds < 60.0 {
        return "Starting now".into();
    }
    let m = (seconds / 60.0).round() as i64;
    let (d, h, mm) = (m / 1440, (m % 1440) / 60, m % 60);
    if d > 0 {
        format!("in {d} d {h} h")
    } else if h > 0 {
        format!("in {h} h {mm} min")
    } else {
        format!("in {mm} min")
    }
}

/// A premiere on Home (from `/api/tv/home`'s `premieres`).
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct TonightPremiere {
    pub id: i64,
    pub title: String,
    pub creator: String,
    pub thumb_url: Option<String>,
    pub at: f64,
}

/// The premieres in a Home answer (the bytes `tv_home` returned).
#[uniffi::export]
pub fn tonight_premieres(home_json: Vec<u8>, base_url: String) -> Vec<TonightPremiere> {
    let v: Value = serde_json::from_slice(&home_json).unwrap_or_default();
    v["premieres"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| {
            Some(TonightPremiere {
                id: p["id"].as_i64()?,
                title: p["title"].as_str().unwrap_or("Untitled").into(),
                creator: p["display_name"].as_str().or(p["username"].as_str()).unwrap_or("").into(),
                thumb_url: abs(&base_url, p["thumb_url"].as_str()),
                at: p["at"].as_f64()?,
            })
        })
        .collect()
}

// ---- Projector (Watch) --------------------------------------------------------------------------

/// A Watch mood: which videos the Up Next row holds.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ProjectorMood {
    pub key: String,
    pub title: String,
    pub subtitle: String,
    pub symbol: String,
    pub sort: String,
    pub length: LengthFilter,
}

#[uniffi::export]
pub fn projector_moods() -> Vec<ProjectorMood> {
    let m = |k: &str, t: &str, s: &str, sym: &str, sort: &str, l| ProjectorMood { key: k.into(), title: t.into(), subtitle: s.into(), symbol: sym.into(), sort: sort.into(), length: l };
    vec![
        m("fresh", "Fresh", "Just uploaded", "sparkles", "new", LengthFilter::Any),
        m("quick", "Quick bites", "Under a minute", "bolt.fill", "trending", LengthFilter::Short),
        m("break", "Coffee break", "1 to 5 minutes", "cup.and.saucer.fill", "trending", LengthFilter::Medium),
        m("episode", "One episode", "5 to 20 minutes", "tv.fill", "views", LengthFilter::Long),
        m("feature", "Feature night", "20 minutes and up", "film.stack.fill", "views", LengthFilter::Feature),
        m("crowd", "Crowd favourites", "Most watched", "flame.fill", "views", LengthFilter::Any),
    ]
}

// ---- The Chart (Trending) -----------------------------------------------------------------------

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq)]
pub enum ChartDirection {
    New,
    Up,
    Down,
    Same,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChartMove {
    pub id: i64,
    pub rank: u32,
    pub direction: ChartDirection,
    /// "NEW", "▲ 3", "▼ 2", "–" (empty when there's no earlier chart).
    pub label: String,
}

/// Where each post moved since the chart the viewer saw last time
/// (`previous`: post ids best first, empty on a first look).
#[uniffi::export]
pub fn chart_moves(previous: Vec<i64>, current: Vec<i64>) -> Vec<ChartMove> {
    current
        .iter()
        .enumerate()
        .map(|(i, id)| {
            let rank = i as u32 + 1;
            let (direction, label) = if previous.is_empty() {
                (ChartDirection::Same, String::new())
            } else {
                match previous.iter().position(|p| p == id) {
                    None => (ChartDirection::New, "NEW".into()),
                    Some(j) if j > i => (ChartDirection::Up, format!("▲ {}", j - i)),
                    Some(j) if j < i => (ChartDirection::Down, format!("▼ {}", i - j)),
                    _ => (ChartDirection::Same, "–".into()),
                }
            };
            ChartMove { id: *id, rank, direction, label }
        })
        .collect()
}

/// What to compare the chart with, and what to keep for next time.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChartSnapshot {
    /// The earlier chart (ids best first; empty on a first look).
    pub baseline: Vec<i64>,
    /// The text to store on the device until the next look.
    pub store: String,
}

/// Movement is "since your last look" but at least six hours back, so
/// opening Trending twice in a row doesn't wipe the arrows. `stored` is the
/// text kept from last time ("<unix seconds>|1,2,3").
#[uniffi::export]
pub fn chart_snapshot(stored: String, current: Vec<i64>, now: f64) -> ChartSnapshot {
    let (at, ids) = stored.split_once('|').unwrap_or(("0", ""));
    let at: f64 = at.parse().unwrap_or(0.0);
    let baseline: Vec<i64> = ids.split(',').filter_map(|x| x.parse().ok()).collect();
    let fresh = || format!("{}|{}", now.round() as i64, current.iter().map(i64::to_string).collect::<Vec<_>>().join(","));
    if baseline.is_empty() {
        return ChartSnapshot { baseline, store: fresh() };
    }
    if now - at >= 6.0 * 3600.0 {
        ChartSnapshot { baseline, store: fresh() }
    } else {
        ChartSnapshot { baseline, store: stored }
    }
}

/// The chart's windows (the server knows these three).
#[uniffi::export]
pub fn chart_windows() -> Vec<BrowseOption> {
    [("1", "Today"), ("7", "This week"), ("30", "This month")].into_iter().map(|(k, l)| BrowseOption { key: k.into(), label: l.into() }).collect()
}

// ---- Your Shelf (Library) -----------------------------------------------------------------------

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShelfSection {
    Resume,
    Queue,
    Notes,
    Liked,
    Following,
    Collections,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ShelfEntry {
    pub section: ShelfSection,
    pub title: String,
    pub symbol: String,
    /// What the empty state says.
    pub empty: String,
    pub needs_sign_in: bool,
}

#[uniffi::export]
pub fn shelf_sections() -> Vec<ShelfEntry> {
    let e = |s, t: &str, sym: &str, empty: &str, sign| ShelfEntry { section: s, title: t.into(), symbol: sym.into(), empty: empty.into(), needs_sign_in: sign };
    vec![
        e(ShelfSection::Resume, "Continue watching", "play.circle.fill", "Videos you start show up here, ready to pick up where you stopped.", true),
        e(ShelfSection::Queue, "Your queue", "list.bullet.rectangle.fill", "Hold Select on a video and choose Add to queue.", true),
        e(ShelfSection::Notes, "Notes", "note.text", "Notes you leave at a moment in a video (on iPhone or the website) collect here.", true),
        e(ShelfSection::Liked, "Liked", "heart.fill", "Everything you like while browsing collects here.", true),
        e(ShelfSection::Following, "Following", "person.2.fill", "Follow creators to build a feed of their latest uploads.", true),
        e(ShelfSection::Collections, "Collections", "square.stack.fill", "Your collections and public ones appear here.", false),
    ]
}

/// A note in Library > Notes.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ShelfNote {
    pub id: i64,
    pub media_id: i64,
    pub title: String,
    pub at: f64,
    pub label: String,
    pub thumb_url: String,
}

// ---- calls --------------------------------------------------------------------------------------

#[uniffi::export]
impl NyxCore {
    /// The category tree for Browse (cached by the server for 10 minutes).
    pub async fn tv_atlas(&self) -> Result<Vec<AtlasCategory>, CoreError> {
        let bytes = self.request_cached("/api/tv/atlas".into(), HashMap::new(), 300.0).await?;
        let base = self.inner.base.read().unwrap_or_else(|e| e.into_inner()).clone();
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
        Ok(v["categories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some(AtlasCategory {
                    id: c["id"].as_i64()?,
                    name: c["name"].as_str()?.to_string(),
                    kind: c["kind"].as_str().unwrap_or("mixed").into(),
                    count: c["count"].as_i64().unwrap_or(0),
                    cover_url: abs(&base, c["cover"].as_str()),
                    subcategories: c["subcategories"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|s| Some(AtlasSubcategory { id: s["id"].as_i64()?, name: s["name"].as_str()?.to_string(), count: s["count"].as_i64().unwrap_or(0), cover_url: abs(&base, s["cover"].as_str()) }))
                        .collect(),
                })
            })
            .collect())
    }

    /// One page of Browse results as the server's JSON (`{media: [...]}`):
    /// the views decode the posts with their own model.
    pub async fn tv_browse_page(&self, filter: BrowseFilter, offset: u32, limit: u32) -> Result<Vec<u8>, CoreError> {
        self.request_cached("/api/media".into(), browse_query(&filter, offset, limit), 30.0).await
    }

    /// Trending for a window as the server's JSON (`{media: [...]}`).
    pub async fn tv_chart(&self, days: String, limit: u32) -> Result<Vec<u8>, CoreError> {
        let mut q = HashMap::new();
        q.insert("days".to_string(), if ["1", "7", "30"].contains(&days.as_str()) { days } else { "7".into() });
        q.insert("limit".to_string(), limit.clamp(1, 50).to_string());
        self.request_cached("/api/media/trending".into(), q, 30.0).await
    }

    /// One page of a Library section as the server's JSON (`{media: [...]}`);
    /// Notes and Collections have their own calls (empty here).
    pub async fn tv_shelf_page(&self, section: ShelfSection, offset: u32, limit: u32) -> Result<Vec<u8>, CoreError> {
        let path = match section {
            ShelfSection::Resume => "/api/me/continue-watching",
            ShelfSection::Queue => "/api/me/queue",
            ShelfSection::Liked => "/api/me/likes",
            ShelfSection::Following => "/api/feed/following",
            ShelfSection::Notes | ShelfSection::Collections => return Ok(br#"{"media":[]}"#.to_vec()),
        };
        let i = self.inner.clone();
        on_rt(async move {
            let mut q = HashMap::new();
            q.insert("limit".to_string(), limit.clamp(1, 96).to_string());
            if !matches!(section, ShelfSection::Queue | ShelfSection::Resume) {
                q.insert("offset".to_string(), offset.to_string());
            } else if offset > 0 {
                // Both are one short list: nothing past the first page.
                return Ok(br#"{"media":[]}"#.to_vec());
            }
            i.exchange_json("GET", path, &q, None).await
        })
        .await
    }

    /// Collections as the server's JSON (`{collections: [...]}`): the
    /// viewer's own (`mine`) or everyone's public ones.
    pub async fn tv_collections(&self, mine: bool) -> Result<Vec<u8>, CoreError> {
        let mut q = HashMap::new();
        q.insert("mine".to_string(), mine.to_string());
        if mine {
            let i = self.inner.clone();
            return on_rt(async move { i.exchange_json("GET", "/api/collections", &q, None).await }).await;
        }
        self.request_cached("/api/collections".into(), q, 60.0).await
    }

    /// Top creators for a chart window ("1", "7", "30") as the server's
    /// JSON (`{creators: [...]}`).
    pub async fn tv_leaders(&self, days: String) -> Result<Vec<u8>, CoreError> {
        let mut q = HashMap::new();
        q.insert("window".to_string(), if days == "30" { "30d".into() } else { "7d".into() });
        self.request_cached("/api/leaderboard".into(), q, 120.0).await
    }

    /// The Watch screen's reel for a mood: videos only, ready to preview.
    pub async fn projector_reel(&self, mood_key: String, offset: u32, limit: u32) -> Result<Vec<crate::FeedItem>, CoreError> {
        let mood = projector_moods().into_iter().find(|m| m.key == mood_key).unwrap_or_else(|| projector_moods().remove(0));
        let f = BrowseFilter { category_id: None, subcategory_id: None, kind: Some("video".into()), length: mood.length, adult: "hide".into(), sort: mood.sort, hide_watched: false };
        let q = browse_query(&f, offset, limit);
        let i = self.inner.clone();
        on_rt(async move {
            let qs: Vec<String> = q.iter().map(|(k, v)| format!("{k}={}", urlencoding::encode(v))).collect();
            let items = i.media(&format!("/api/media?{}", qs.join("&"))).await?;
            Ok(items.into_iter().filter(|x| !x.locked && x.is_video).collect())
        })
        .await
    }

    /// Library > Notes (newest first).
    pub async fn shelf_notes(&self) -> Result<Vec<ShelfNote>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = i.base.read().unwrap_or_else(|e| e.into_inner()).clone();
            let bytes = i.exchange_json("GET", "/api/me/notes", &HashMap::new(), None).await?;
            let v: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            Ok(v["notes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| {
                    let media_id = n["media_id"].as_i64()?;
                    Some(ShelfNote {
                        id: n["id"].as_i64()?,
                        media_id,
                        title: n["title"].as_str().unwrap_or("Untitled").into(),
                        at: n["at_seconds"].as_f64().unwrap_or(0.0),
                        label: n["label"].as_str().unwrap_or("").into(),
                        thumb_url: format!("{}/api/media/{media_id}/thumb.webp?w=640", base.trim_end_matches('/')),
                    })
                })
                .collect())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cat(id: i64, name: &str, count: i64) -> AtlasCategory {
        AtlasCategory { id, name: name.into(), kind: "mixed".into(), count, cover_url: None, subcategories: vec![] }
    }

    #[test]
    fn rail_groups_by_letter_or_size() {
        let cats = vec![cat(1, "mario", 5), cat(2, "Marvel", 50), cat(3, "Anime", 9), cat(4, "8-bit", 2)];
        let a = atlas_sections(cats.clone(), AtlasOrder::Alphabetical);
        assert_eq!(a.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), vec!["#", "A", "M"]);
        assert_eq!(a[2].categories.iter().map(|c| c.id).collect::<Vec<_>>(), vec![1, 2]);
        let p = atlas_sections(cats, AtlasOrder::Popular);
        assert_eq!(p[0].categories[0].id, 2);
    }

    #[test]
    fn browse_query_and_heading() {
        let f = BrowseFilter { category_id: Some(3), subcategory_id: Some(9), kind: None, length: LengthFilter::Long, adult: "show".into(), sort: "views".into(), hide_watched: true };
        let q = browse_query(&f, 60, 500);
        assert_eq!(q["media_kind"], "video");
        assert_eq!(q["length"], "long");
        assert_eq!(q["limit"], "96");
        assert_eq!(q["unwatched"], "1");
        assert!(!q.contains_key("adult"));
        assert_eq!(browse_heading(f, Some("Gaming".into()), Some("Markiplier".into())), "Most viewed in Gaming › Markiplier");
        let plain = BrowseFilter { category_id: None, subcategory_id: None, kind: None, length: LengthFilter::Any, adult: "show".into(), sort: "new".into(), hide_watched: false };
        assert_eq!(browse_heading(plain, None, None), "Latest uploads");
    }

    #[test]
    fn tonight_and_countdown() {
        let t = tonight_line(20, Some("Nyx".into()), 2, 1, 0);
        assert_eq!(t.title, "Good evening, Nyx");
        assert_eq!(t.subtitle, "2 to finish and 1 in your queue.");
        assert_eq!(tonight_line(2, None, 0, 0, 0).title, "Up late");
        assert_eq!(countdown_text(8040.0), "in 2 h 14 min");
        assert_eq!(countdown_text(30.0), "Starting now");
        assert_eq!(countdown_text(-5.0), "Live now");
        assert_eq!(countdown_text(90000.0), "in 1 d 1 h");
    }

    #[test]
    fn chart_movement() {
        let m = chart_moves(vec![10, 20, 30], vec![30, 10, 40]);
        assert_eq!(m[0].label, "▲ 2");
        assert_eq!(m[1].label, "▼ 1");
        assert_eq!(m[2].direction, ChartDirection::New);
        assert!(chart_moves(vec![], vec![1])[0].label.is_empty());
    }

    #[test]
    fn snapshot_keeps_six_hours() {
        let first = chart_snapshot(String::new(), vec![1, 2], 1000.0);
        assert!(first.baseline.is_empty());
        assert_eq!(first.store, "1000|1,2");
        let soon = chart_snapshot(first.store.clone(), vec![2, 1], 2000.0);
        assert_eq!(soon.baseline, vec![1, 2]);
        assert_eq!(soon.store, "1000|1,2");
        let later = chart_snapshot(first.store, vec![2, 1], 1000.0 + 7.0 * 3600.0);
        assert_eq!(later.store, format!("{}|2,1", 1000 + 7 * 3600));
    }

    #[test]
    fn premieres_from_home() {
        let home = br#"{"premieres":[{"id":5,"title":"Big one","username":"a","at":100.0,"thumb_url":"/api/media/5/thumb.webp?w=640"}]}"#.to_vec();
        let p = tonight_premieres(home, "https://g".into());
        assert_eq!(p[0].thumb_url.as_deref(), Some("https://g/api/media/5/thumb.webp?w=640"));
    }
}
