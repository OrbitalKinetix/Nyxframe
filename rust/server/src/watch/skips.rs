//! Skip intro / recap / credits, found by matching audio fingerprints
//! ([`super::audio`]) between related videos:
//!
//! * **Intro**: the same 8–180 s of audio near the start of two episodes.
//! * **Credits**: the same 10–300 s of audio at the end of two episodes.
//! * **Recap**: the start of an episode replaying part of the previous one.
//!
//! Related = the episodes next to it in its series ([`super::series`]), or
//! else the same uploader's videos posted closest to it. A video is
//! checked once, right after its fingerprint is made (a few ms of work:
//! exact-hash votes pick the alignment, then the run is measured with a
//! small bit-error allowance).

use crate::app::App;
use crate::db::{J, P};
use serde_json::{Value, json};
use std::collections::HashMap;

const HZ: f64 = super::audio::FP_HZ;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run {
    pub a_start: usize,
    pub a_end: usize,
    pub b_start: usize,
    pub b_end: usize,
}

impl Run {
    pub fn len(&self) -> usize {
        self.a_end - self.a_start
    }
}

fn close(a: u16, b: u16) -> bool {
    (a ^ b).count_ones() <= 3
}

/// The longest stretch where `a[a_range]` and `b[b_range]` hold the same
/// audio (frame indices into the full arrays), at least `min_len` frames.
pub fn best_run(a: &[u16], a_range: std::ops::Range<usize>, b: &[u16], b_range: std::ops::Range<usize>, min_len: usize) -> Option<Run> {
    let a_range = a_range.start.min(a.len())..a_range.end.min(a.len());
    let b_range = b_range.start.min(b.len())..b_range.end.min(b.len());
    let mut index: HashMap<u16, Vec<usize>> = HashMap::new();
    for ib in b_range.clone() {
        if b[ib] != 0 {
            let e = index.entry(b[ib]).or_default();
            if e.len() < 24 {
                e.push(ib);
            }
        }
    }
    let mut votes: HashMap<isize, u32> = HashMap::new();
    for ia in a_range.clone() {
        if a[ia] == 0 {
            continue;
        }
        if let Some(list) = index.get(&a[ia]) {
            for &ib in list {
                *votes.entry(ib as isize - ia as isize).or_default() += 1;
            }
        }
    }
    let mut offsets: Vec<(isize, u32)> = votes.into_iter().filter(|(_, n)| *n >= 8).collect();
    offsets.sort_by(|x, y| y.1.cmp(&x.1));
    let mut best: Option<Run> = None;
    for (off, _) in offsets.into_iter().take(4) {
        let (mut start, mut last_good, mut good, mut bad_streak) = (None::<usize>, 0usize, 0usize, 0usize);
        let consider = |s: usize, lg: usize, good: usize, best: &mut Option<Run>| {
            let span = lg + 1 - s;
            if span >= min_len && good * 2 >= span && best.is_none_or(|b| span > b.len()) {
                let bs = (s as isize + off) as usize;
                *best = Some(Run { a_start: s, a_end: lg + 1, b_start: bs, b_end: bs + span });
            }
        };
        for ia in a_range.clone() {
            let ib = ia as isize + off;
            if ib < b_range.start as isize || ib >= b_range.end as isize {
                continue;
            }
            let (x, y) = (a[ia], b[ib as usize]);
            let is_good = x != 0 && y != 0 && close(x, y);
            let neutral = x == 0 && y == 0;
            if is_good {
                if start.is_none() {
                    start = Some(ia);
                    good = 0;
                }
                good += 1;
                last_good = ia;
                bad_streak = 0;
            } else if !neutral && start.is_some() {
                bad_streak += 1;
                if bad_streak > 5 {
                    consider(start.unwrap(), last_good, good, &mut best);
                    start = None;
                    bad_streak = 0;
                }
            }
        }
        if let Some(s) = start {
            consider(s, last_good, good, &mut best);
        }
    }
    best
}

fn secs(frames: usize) -> f64 {
    (frames as f64 / HZ * 10.0).round() / 10.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub kind: &'static str,
    /// Seconds in the first video.
    pub start: f64,
    pub end: f64,
    /// The same part in the second video (intro / credits only).
    pub other: Option<(f64, f64)>,
}

/// Intro and credits shared by two videos' fingerprints.
pub fn shared_parts(a: &[u16], b: &[u16]) -> Vec<Found> {
    let mut out = Vec::new();
    let f = |s: f64| (s * HZ) as usize;
    // Intro: inside the first 5 minutes (and the first 40%) of both.
    let head = |v: &[u16]| f(300.0).min(v.len() * 2 / 5);
    let intro_run = best_run(a, 0..head(a), b, 0..head(b), f(8.0));
    // The whole opening matches: the same video posted twice, not an intro.
    if intro_run.is_some_and(|r| r.len() * 10 >= head(a).min(head(b)) * 9) {
        return out;
    }
    if let Some(r) = intro_run {
        if r.len() <= f(180.0) {
            out.push(Found { kind: "intro", start: secs(r.a_start), end: secs(r.a_end), other: Some((secs(r.b_start), secs(r.b_end))) });
        }
    }
    // Credits: inside the last 5 minutes of both, running to within a minute of the end.
    let tail = |v: &[u16]| v.len().saturating_sub(f(300.0)).max(v.len() * 3 / 5);
    if let Some(r) = best_run(a, tail(a)..a.len(), b, tail(b)..b.len(), f(10.0)) {
        if r.len() <= f(300.0) && r.a_end + f(60.0) >= a.len() && r.b_end + f(60.0) >= b.len() {
            out.push(Found { kind: "credits", start: secs(r.a_start), end: secs(r.a_end), other: Some((secs(r.b_start), secs(r.b_end))) });
        }
    }
    out
}

/// A recap at the start of `ep` of anything in `prev` (outside `ep`'s intro).
pub fn recap(ep: &[u16], prev: &[u16], intro: Option<(f64, f64)>) -> Option<Found> {
    let f = |s: f64| (s * HZ) as usize;
    let from = intro.map(|(_, e)| f(e)).unwrap_or(0);
    let r = best_run(ep, from..f(240.0).min(ep.len() / 2), prev, 0..prev.len().saturating_sub(prev.len() / 10), f(8.0))?;
    (r.len() <= f(180.0)).then(|| Found { kind: "recap", start: secs(r.a_start), end: secs(r.a_end), other: None })
}

async fn fp_of(app: &App, id: i64) -> Option<Vec<u16>> {
    let b = app.db.bytes("SELECT fp FROM media_audio WHERE media_id=$1 AND status='done' AND fp IS NOT NULL", &[id.into()]).await.ok().flatten()?;
    Some(super::audio::fp_from(&b))
}

async fn save(app: &App, id: i64, f: &Found, with: i64) {
    // Keep the longer one when two siblings disagree.
    let _ = app
        .db
        .exec(
            "INSERT INTO media_skips (media_id, kind, start_s, end_s, matched_with) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (media_id, kind) DO UPDATE SET \
             start_s=EXCLUDED.start_s, end_s=EXCLUDED.end_s, matched_with=EXCLUDED.matched_with, created_at=now() WHERE (EXCLUDED.end_s - EXCLUDED.start_s) > (media_skips.end_s - media_skips.start_s)",
            &[id.into(), f.kind.into(), f.start.into(), f.end.into(), with.into()],
        )
        .await;
}

/// The videos to compare `id` with, closest first, and the previous episode.
async fn siblings(app: &App, id: i64) -> (Vec<i64>, Option<i64>) {
    let in_series = app
        .db
        .all(
            "SELECT o.media_id, (o.season * 100000 + o.episode) - (s.season * 100000 + s.episode) AS d FROM series_items s JOIN series_items o ON o.series_id=s.series_id AND o.media_id<>s.media_id \
             JOIN media_audio a ON a.media_id=o.media_id AND a.status='done' WHERE s.media_id=$1 ORDER BY abs((o.season * 100000 + o.episode) - (s.season * 100000 + s.episode)) LIMIT 4",
            &[id.into()],
        )
        .await;
    if !in_series.is_empty() {
        let prev = in_series.iter().filter(|r| r.i("d").is_some_and(|d| d < 0)).max_by_key(|r| r.i("d").unwrap_or(i64::MIN)).and_then(|r| r.i("media_id"));
        return (in_series.iter().filter_map(|r| r.i("media_id")).collect(), prev);
    }
    let near = app
        .db
        .all(
            "SELECT o.id FROM media_items m JOIN media_items o ON o.user_id=m.user_id AND o.id<>m.id AND o.media_kind='video' AND o.deleted_at IS NULL \
             JOIN media_audio a ON a.media_id=o.id AND a.status='done' WHERE m.id=$1 AND abs(extract(epoch FROM o.created_at - m.created_at)) < 60 * 86400 \
             ORDER BY abs(extract(epoch FROM o.created_at - m.created_at)) LIMIT 3",
            &[id.into()],
        )
        .await;
    (near.iter().filter_map(|r| r.i("id")).collect(), None)
}

/// Compares a freshly fingerprinted video with its siblings (and gives
/// them what they share with it).
pub async fn check(app: &App, id: i64) {
    if !app.db.table_exists("media_skips").await {
        return;
    }
    let Some(me) = fp_of(app, id).await else { return };
    let (sibs, prev) = siblings(app, id).await;
    let mut intro: Option<(f64, f64)> = None;
    for s in sibs {
        let Some(other) = fp_of(app, s).await else { continue };
        let (me2, other2) = (me.clone(), other.clone());
        let found = tokio::task::spawn_blocking(move || shared_parts(&me2, &other2)).await.unwrap_or_default();
        for f in found {
            if f.kind == "intro" {
                intro = Some((f.start, f.end));
            }
            save(app, id, &f, s).await;
            if let Some((a, b)) = f.other {
                save(app, s, &Found { kind: f.kind, start: a, end: b, other: None }, id).await;
            }
        }
        if Some(s) == prev {
            let (me2, other2) = (me.clone(), other);
            if let Some(r) = tokio::task::spawn_blocking(move || recap(&me2, &other2, intro)).await.ok().flatten() {
                save(app, id, &r, s).await;
            }
        }
    }
    let _ = app.db.exec("UPDATE media_audio SET skips_checked_at=now() WHERE media_id=$1", &[id.into()]).await;
}

/// Playback extras: `[{ kind, start, end }]` by start time.
pub async fn load(app: &App, id: i64) -> Value {
    let rows = app.db.all("SELECT kind, start_s, end_s FROM media_skips WHERE media_id=$1 ORDER BY start_s", &[id.into()]).await;
    Value::Array(rows.iter().map(|r| json!({ "kind": r.s("kind"), "start": r.f("start_s"), "end": r.f("end_s") })).collect())
}

/// Batch for the order of ids (unused ids absent): series pages.
pub async fn kinds_for(app: &App, ids: &[i64]) -> HashMap<i64, Vec<String>> {
    let mut out: HashMap<i64, Vec<String>> = HashMap::new();
    for r in app.db.all("SELECT media_id, kind FROM media_skips WHERE media_id = ANY($1)", &[P::IntArray(ids.to_vec())]).await {
        if let (Some(m), Some(k)) = (r.i("media_id"), r.s("kind")) {
            out.entry(m).or_default().push(k);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pseudo-random "audio" frames (xorshift), never 0.
    fn noise(seed: u64, n: usize) -> Vec<u16> {
        let mut x = seed.max(1);
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                ((x & 0xffff) as u16).max(1)
            })
            .collect()
    }

    #[test]
    fn finds_a_shared_intro_at_different_offsets() {
        let intro = noise(7, 150); // 30 s
        let mut a = noise(1, 50); // 10 s cold open
        a.extend(&intro);
        a.extend(noise(2, 3000));
        let mut b = noise(3, 100); // 20 s cold open
        // The second copy has a few flipped bits (a re-encode).
        b.extend(intro.iter().enumerate().map(|(i, h)| if i % 7 == 0 { h ^ 0b101 } else { *h }));
        b.extend(noise(4, 2800));
        let found = shared_parts(&a, &b);
        let i = found.iter().find(|f| f.kind == "intro").expect("intro");
        assert!((i.start - 10.0).abs() <= 0.4 && (i.end - 40.0).abs() <= 0.4, "{i:?}");
        let (os, oe) = i.other.unwrap();
        assert!((os - 20.0).abs() <= 0.4 && (oe - 50.0).abs() <= 0.4, "{i:?}");
        assert!(!found.iter().any(|f| f.kind == "credits"));
    }

    #[test]
    fn finds_credits_and_ignores_unrelated() {
        let credits = noise(9, 300); // 60 s
        let mut a = noise(11, 2000);
        a.extend(&credits);
        let mut b = noise(12, 2400);
        b.extend(&credits);
        let found = shared_parts(&a, &b);
        let c = found.iter().find(|f| f.kind == "credits").expect("credits");
        assert!((c.start - 400.0).abs() <= 0.4 && (c.end - 460.0).abs() <= 0.4, "{c:?}");
        assert!(shared_parts(&noise(21, 3000), &noise(22, 3000)).is_empty());
    }

    #[test]
    fn whole_duplicates_are_not_intros() {
        let v = noise(5, 3000);
        assert!(shared_parts(&v, &v).is_empty(), "the same video twice has no intro or credits");
    }

    #[test]
    fn finds_a_recap_of_the_previous_episode() {
        let prev = noise(31, 3000);
        let mut ep = noise(32, 25); // 5 s
        ep.extend_from_slice(&prev[1000..1100]); // 20 s of the last episode
        ep.extend(noise(33, 2500));
        let r = recap(&ep, &prev, None).expect("recap");
        assert!((r.start - 5.0).abs() <= 0.4 && (r.end - 25.0).abs() <= 0.4, "{r:?}");
    }
}
