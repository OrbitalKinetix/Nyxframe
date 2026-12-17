//! Order keeper: a background pass that puts series back in order.
//!
//! Posts are listed by `created_at`, so a series only reads right if its
//! parts were posted in order. They often aren't: a playlist import that
//! fails on part 2, carries on with 3 and 4 and posts 2 on a later retry
//! leaves 2 after 4 everywhere (category pages, "Oldest", collections).
//!
//! Each pass finds series and, where they're out of order, hands their
//! existing post times back out in series order: the set of times stays
//! the same (a series doesn't jump up or down the "New" list), only which
//! part holds which time changes. Collections holding parts of a series get
//! the same treatment for their "added" times.
//!
//! Series are:
//! - each playlist / channel import (its order on YouTube; the direction is
//!   checked against episode numbers in the titles), and
//! - other posts by one person whose titles differ only by a part number
//!   ("Trip Part 1", "Trip Part 2", "S1E3", "2/5" ...), posted within a week
//!   of each other.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use crate::app::AppRef;
use crate::db::P;
use crate::db::J;

/// Title series are only tidied when every part went up within this span
/// (a "Part 2" posted months after "Part 1" stays where it is).
const SERIES_SPAN_MICROS: i64 = 7 * 24 * 3600 * 1_000_000;
/// The SQL that reads a timestamp as microseconds since the epoch, and back.
const TS: &str = "(extract(epoch FROM {c}) * 1000000)::bigint";
const FROM_TS: &str = "'epoch'::timestamp + ($2::bigint * interval '1 microsecond')";

fn ts(col: &str) -> String {
    TS.replace("{c}", col)
}

// ---- series numbers ----------------------------------------------------------------------------------

static MARKED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(part|pt|episode|eps?|chapter|chap|ch|volume|vol|day|week|round|session|act|stage|level|lesson|no)\.?\s*#?\s*(\d{1,4})\b").unwrap()
});
static SEASON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bs(\d{1,2})\s*[ .-]?\s*e(\d{1,3})\b").unwrap());
static OF: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[\[(]?\b(\d{1,3})\s*(?:/|of)\s*(\d{1,3})\b[\])]?").unwrap());
static HASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#\s*(\d{1,4})\b").unwrap());

/// A title's place in a series: its series name (lower-case words, to
/// group by) and its number. "Trip - Part 2" -> ("part trip", 2);
/// "Show S2E05: Finale" -> ("se show", 2005); "Clip (3/5)" -> ("of clip", 3).
pub fn series_part(title: &str) -> Option<(String, u32)> {
    let (range, kind, n) = if let Some(c) = SEASON.captures(title) {
        let s: u32 = c[1].parse().ok()?;
        let e: u32 = c[2].parse().ok()?;
        (c.get(0)?.range(), "se".to_string(), s * 1000 + e)
    } else if let Some(c) = MARKED.captures(title) {
        let word = c[1].to_lowercase();
        // One word per kind of marker, so "Ep 2" and "Episode 3" group.
        let kind = match word.as_str() {
            "pt" => "part",
            "ep" | "eps" => "episode",
            "ch" | "chap" => "chapter",
            "vol" => "volume",
            w => w,
        };
        (c.get(0)?.range(), kind.to_string(), c[2].parse().ok()?)
    } else if let Some(c) = OF.captures(title) {
        let (a, b): (u32, u32) = (c[1].parse().ok()?, c[2].parse().ok()?);
        if a == 0 || a > b || b > 500 {
            return None;
        }
        (c.get(0)?.range(), "of".to_string(), a)
    } else if let Some(c) = HASH.captures(title) {
        (c.get(0)?.range(), "#".to_string(), c[1].parse().ok()?)
    } else {
        return None;
    };
    let words = |t: &str| -> Vec<String> { t.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect() };
    // The series name is what comes before the number ("Show Ep. 3: A
    // Subtitle" -> "show"); a title that starts with it ("Part 2 - Trip")
    // uses what follows.
    let mut name = words(&title[..range.start]);
    if name.is_empty() {
        name = words(&title[range.end..]);
    }
    if name.is_empty() {
        return None;
    }
    Some((format!("{kind} {}", name.join(" ")), n))
}

/// Episode numbers in a playlist, in playlist order: true when they clearly
/// count down (a newest-first playlist), false when they count up, None
/// when the titles don't say.
pub fn counts_down(numbers: &[u32]) -> Option<bool> {
    let (mut up, mut down) = (0, 0);
    for w in numbers.windows(2) {
        match w[0].cmp(&w[1]) {
            std::cmp::Ordering::Less => up += 1,
            std::cmp::Ordering::Greater => down += 1,
            _ => {}
        }
    }
    let total = up + down;
    if total < 2 {
        return None;
    }
    if down * 10 >= total * 7 {
        Some(true)
    } else if up * 10 >= total * 7 {
        Some(false)
    } else {
        None
    }
}

/// `items` in the order they should read, each with its current time
/// (µs). Returns the ones whose time has to change: the same times, sorted,
/// handed out in that order (a tie is nudged 1 µs so the order holds).
pub fn reorder(items: &[(i64, i64)]) -> Vec<(i64, i64)> {
    if items.windows(2).all(|w| w[0].1 < w[1].1) {
        return vec![];
    }
    let mut times: Vec<i64> = items.iter().map(|i| i.1).collect();
    times.sort_unstable();
    let mut out = Vec::new();
    let mut prev = i64::MIN;
    for ((id, old), t) in items.iter().zip(times) {
        let t = t.max(prev.saturating_add(1));
        prev = t;
        if t != *old {
            out.push((*id, t));
        }
    }
    out
}

// ---- the pass ----------------------------------------------------------------------------------------

/// One series: a stable key (`import:<id>` or `title:<user>:<stem>`), a
/// display title and its post ids in reading order.
pub(crate) struct Group {
    pub key: String,
    pub title: String,
    pub user_id: i64,
    pub ids: Vec<i64>,
}

/// "Road Trip - Part 2" -> "Road Trip": the title before its part marker.
pub fn series_title(title: &str) -> String {
    let range = SEASON.find(title).or_else(|| MARKED.find(title)).or_else(|| OF.find(title)).or_else(|| HASH.find(title)).map(|m| m.range());
    let trim = |t: &str| t.trim_matches(|c: char| c.is_whitespace() || "-–—:|·,([".contains(c)).to_string();
    match range {
        Some(r) => {
            let before = trim(&title[..r.start]);
            if before.is_empty() { trim(&title[r.end..]) } else { before }
        }
        None => trim(title),
    }
}

/// The series on the site, each as post ids in reading order.
pub(crate) async fn series(app: &AppRef) -> (Vec<Group>, HashMap<i64, i64>) {
    let mut times: HashMap<i64, i64> = HashMap::new();
    let mut out: Vec<Group> = Vec::new();

    // Playlist and channel imports.
    let rows = app
        .db
        .all(
            &format!(
                "SELECT i.import_id, p.source_kind, p.user_id, p.title AS playlist_title, i.position, m.id, m.title, {} AS ts FROM playlist_import_items i \
                 JOIN playlist_imports p ON p.id = i.import_id JOIN media_items m ON m.id = i.media_id AND m.deleted_at IS NULL \
                 WHERE i.status = 'done' AND i.position IS NOT NULL ORDER BY i.import_id, i.position, m.created_at",
                ts("m.created_at")
            ),
            &[],
        )
        .await;
    let mut in_playlist = std::collections::HashSet::new();
    let mut by_import: Vec<(i64, bool, Vec<(i64, Option<u32>)>)> = Vec::new();
    // Per item of a channel import: its series stem and title ("Show A").
    let mut stems: HashMap<i64, (String, String)> = HashMap::new();
    let mut import_meta: HashMap<i64, (i64, String)> = HashMap::new();
    for r in &rows {
        let (imp, id) = (r.i("import_id").unwrap_or(0), r.i("id").unwrap_or(0));
        if !in_playlist.insert(id) {
            continue;
        }
        times.insert(id, r.i("ts").unwrap_or(0));
        import_meta.entry(imp).or_insert_with(|| (r.i("user_id").unwrap_or(0), r.s("playlist_title").or(r.s("title").map(|t| series_title(&t))).unwrap_or_default()));
        let part = r.s("title").and_then(|t| series_part(&t));
        if let Some((stem, _)) = &part {
            stems.insert(id, (stem.clone(), series_title(&r.s("title").unwrap_or_default())));
        }
        let n = part.map(|(_, n)| n);
        match by_import.last_mut() {
            Some((i, _, v)) if *i == imp => v.push((id, n)),
            _ => by_import.push((imp, r.s("source_kind").as_deref() == Some("channel"), vec![(id, n)])),
        }
    }
    for (imp, channel, mut items) in by_import {
        // A channel that uploads several shows: one series per show
        // ("Show A Ep 1..", "Show B Part 1.."), not one for the whole channel.
        if channel {
            let shows = split_shows(&items, &stems);
            if shows.len() >= 2 {
                let user_id = import_meta.get(&imp).map(|m| m.0).unwrap_or_default();
                for (stem, title, mut eps) in shows {
                    eps.sort_by_key(|e| e.1);
                    out.push(Group { key: format!("import:{imp}:{stem}"), title, user_id, ids: eps.into_iter().map(|e| e.0).collect() });
                }
                continue;
            }
        }
        let numbers: Vec<u32> = items.iter().filter_map(|i| i.1).collect();
        // A channel lists newest first; a playlist oldest first, unless
        // its episode numbers say otherwise.
        if counts_down(&numbers).unwrap_or(channel) {
            items.reverse();
        }
        if items.len() >= 2 {
            let (user_id, title) = import_meta.remove(&imp).unwrap_or_default();
            out.push(Group { key: format!("import:{imp}"), title, user_id, ids: items.into_iter().map(|i| i.0).collect() });
        }
    }

    // Title series outside playlists.
    let rows = app
        .db
        .all(
            &format!(
                "SELECT id, user_id, title, {} AS ts FROM media_items WHERE deleted_at IS NULL AND title ~* \
                 '(part|pt|ep|episode|chapter|chap|ch|vol|volume|day|week|round|session|act|stage|level|lesson|no)\\.?\\s*#?\\s*[0-9]|s[0-9]{{1,2}}\\s*[ .-]?\\s*e[0-9]|[0-9]\\s*(/|of)\\s*[0-9]|#\\s*[0-9]'",
                ts("created_at")
            ),
            &[],
        )
        .await;
    let mut groups: HashMap<(i64, String), Vec<(u32, i64, i64)>> = HashMap::new();
    let mut names: HashMap<i64, String> = HashMap::new();
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        if in_playlist.contains(&id) {
            continue;
        }
        let Some((stem, n)) = r.s("title").and_then(|t| series_part(&t)) else { continue };
        names.insert(id, series_title(&r.s("title").unwrap_or_default()));
        groups.entry((r.i("user_id").unwrap_or(0), stem)).or_default().push((n, id, r.i("ts").unwrap_or(0)));
    }
    for ((user_id, stem), mut g) in groups {
        if g.len() < 2 {
            continue;
        }
        g.sort_unstable();
        let distinct = g.windows(2).all(|w| w[0].0 != w[1].0);
        let (lo, hi) = (g.iter().map(|x| x.2).min().unwrap_or(0), g.iter().map(|x| x.2).max().unwrap_or(0));
        if !distinct || hi - lo > SERIES_SPAN_MICROS {
            continue;
        }
        for (_, id, t) in &g {
            times.insert(*id, *t);
        }
        let title = g.first().and_then(|x| names.get(&x.1)).cloned().unwrap_or_else(|| stem.clone());
        out.push(Group { key: format!("title:{user_id}:{stem}"), title, user_id, ids: g.into_iter().map(|x| x.1).collect() });
    }
    (out, times)
}

/// The shows in a channel import: stems with at least two numbered,
/// distinct parts. Fewer than two shows means the channel is one series.
fn split_shows(items: &[(i64, Option<u32>)], stems: &HashMap<i64, (String, String)>) -> Vec<(String, String, Vec<(i64, u32)>)> {
    let mut by: HashMap<String, (String, Vec<(i64, u32)>)> = HashMap::new();
    for (id, n) in items {
        if let (Some(n), Some((stem, title))) = (n, stems.get(id)) {
            by.entry(stem.clone()).or_insert_with(|| (title.clone(), vec![])).1.push((*id, *n));
        }
    }
    let mut shows: Vec<(String, String, Vec<(i64, u32)>)> = by
        .into_iter()
        .filter(|(_, (_, eps))| {
            let mut nums: Vec<u32> = eps.iter().map(|e| e.1).collect();
            nums.sort_unstable();
            nums.dedup();
            eps.len() >= 2 && nums.len() == eps.len()
        })
        .map(|(stem, (title, eps))| (stem, title, eps))
        .collect();
    shows.sort_by(|a, b| a.0.cmp(&b.0));
    shows
}

/// One pass: fixes the order of every series that's out of order.
pub async fn sweep(app: AppRef) -> Option<Value> {
    let (all, times) = series(&app).await;
    let mut posts = 0usize;
    let mut fixed_series = 0usize;
    let mut stmts: Vec<(String, Vec<P>)> = Vec::new();
    for s in all.iter().map(|g| &g.ids) {
        let items: Vec<(i64, i64)> = s.iter().map(|id| (*id, times.get(id).copied().unwrap_or(0))).collect();
        let changes = reorder(&items);
        if !changes.is_empty() {
            fixed_series += 1;
            posts += changes.len();
        }
        for (id, t) in changes {
            stmts.push((format!("UPDATE media_items SET created_at = {FROM_TS} WHERE id = $1"), vec![id.into(), t.into()]));
        }
    }

    // Collections: series parts inside one collection read in order too.
    let ids: Vec<i64> = all.iter().flat_map(|g| g.ids.iter()).copied().collect();
    let mut in_coll = 0usize;
    if !ids.is_empty() {
        let rows = app.db.all(&format!("SELECT collection_id, media_id, {} AS ts FROM media_collection_items WHERE media_id = ANY($1)", ts("added_at")), &[P::IntArray(ids)]).await;
        let mut by_coll: HashMap<i64, HashMap<i64, i64>> = HashMap::new();
        for r in rows {
            by_coll.entry(r.i("collection_id").unwrap_or(0)).or_default().insert(r.i("media_id").unwrap_or(0), r.i("ts").unwrap_or(0));
        }
        for (cid, members) in by_coll {
            for s in all.iter().map(|g| &g.ids) {
                let items: Vec<(i64, i64)> = s.iter().filter_map(|id| members.get(id).map(|t| (*id, *t))).collect();
                if items.len() < 2 {
                    continue;
                }
                for (id, t) in reorder(&items) {
                    in_coll += 1;
                    stmts.push((format!("UPDATE media_collection_items SET added_at = {FROM_TS} WHERE media_id = $1 AND collection_id = $3"), vec![id.into(), t.into(), cid.into()]));
                }
            }
        }
    }
    // Series pages and "Next episode" follow what was found.
    crate::watch::series::sync(&app, &all).await;
    if stmts.is_empty() {
        return None;
    }
    for chunk in stmts.chunks(200) {
        let refs: Vec<(&str, Vec<P>)> = chunk.iter().map(|(q, p)| (q.as_str(), p.clone())).collect();
        if let Err(e) = app.db.transaction(&refs).await {
            println!("[nyxframe] order keeper: {e}");
            return Some(json!({ "error": e }));
        }
    }
    // Listings are cached for a minute; show the new order now.
    app.db.clear_cached();
    println!("[nyxframe] order keeper: reordered {posts} posts in {fixed_series} series, {in_coll} collection entries");
    Some(json!({ "series": fixed_series, "posts": posts, "collection_items": in_coll }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_part_numbers() {
        assert_eq!(series_part("Road Trip - Part 2"), Some(("part road trip".into(), 2)));
        assert_eq!(series_part("Road Trip pt.3"), Some(("part road trip".into(), 3)));
        assert_eq!(series_part("PLEASE SLEEP WITH US - Ep 4 - Nekopara").map(|x| x.1), Some(4));
        assert_eq!(series_part("Show S2E05 finale"), Some(("se show".into(), 2005)));
        assert_eq!(series_part("Clip (3/5)"), Some(("of clip".into(), 3)));
        assert_eq!(series_part("Clip 3 of 5"), Some(("of clip".into(), 3)));
        assert_eq!(series_part("Speedrun #12"), Some(("# speedrun".into(), 12)));
        assert_eq!(series_part("Cooking with Sam Ep. 3: Spaghetti"), Some(("episode cooking with sam".into(), 3)));
        assert_eq!(series_part("Part 2 - Trip"), Some(("part trip".into(), 2)));
        assert_eq!(series_part("Ada Wong Scene (3D, Part 10)"), Some(("part ada wong scene 3d".into(), 10)));
        assert_eq!(series_part("Just a video"), None);
        assert_eq!(series_part("Part 2"), None);
        // "Ep 2" and "Episode 3" are the same series.
        assert_eq!(series_part("Saga Ep 2").unwrap().0, series_part("Saga Episode 3").unwrap().0);
    }

    #[test]
    fn direction_from_numbers() {
        assert_eq!(counts_down(&[1, 2, 3, 5, 4, 6]), Some(false));
        assert_eq!(counts_down(&[9, 8, 7, 6]), Some(true));
        assert_eq!(counts_down(&[3, 1, 4, 2]), None);
        assert_eq!(counts_down(&[1]), None);
    }

    #[test]
    fn reorder_keeps_the_times() {
        // Parts 1..5 where 4 and 5 went up before 3 finished.
        let items = [(1, 10), (2, 20), (3, 50), (4, 30), (5, 40)];
        assert_eq!(reorder(&items), vec![(3, 30), (4, 40), (5, 50)]);
        assert!(reorder(&[(1, 10), (2, 20)]).is_empty());
        // Ties get pulled apart.
        assert_eq!(reorder(&[(1, 10), (2, 10)]), vec![(2, 11)]);
    }

    #[test]
    fn channel_with_two_shows_splits() {
        let mut stems = HashMap::new();
        let items = vec![(1, Some(2)), (2, Some(1)), (3, Some(1)), (4, Some(2)), (5, None)];
        for (id, stem) in [(1, "show a"), (2, "show a"), (3, "show b"), (4, "show b")] {
            stems.insert(id, (stem.to_string(), stem.to_string()));
        }
        let shows = split_shows(&items, &stems);
        assert_eq!(shows.len(), 2);
        assert_eq!(shows[0].2.len(), 2);
        stems.remove(&3);
        stems.remove(&4);
        assert_eq!(split_shows(&items, &stems).len(), 1);
    }
}
