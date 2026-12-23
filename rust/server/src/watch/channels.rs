//! Nyx Channels: always-on channels, one per category plus "Everything",
//! scheduled like TV so everyone tuning in sees the same moment. A
//! channel's day is its public videos shuffled with a seed of (channel,
//! UTC day) and played back to back, looping; what's on now is plain
//! arithmetic on that list. Schedules are made once per channel per day and
//! kept in memory (a few KB each); nothing is encoded or stored.

use crate::app::App;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

const MIN_LEN: f64 = 20.0;
const MAX_LEN: f64 = 90.0 * 60.0;
const MAX_ITEMS: i64 = 1500;
const MIN_VIDEOS: i64 = 6;

pub struct Schedule {
    pub items: Vec<(i64, f64)>,
    /// Running start time of each item (seconds into the loop).
    pub starts: Vec<f64>,
    pub total: f64,
}

impl Schedule {
    pub fn new(items: Vec<(i64, f64)>) -> Self {
        let mut starts = Vec::with_capacity(items.len());
        let mut t = 0.0;
        for (_, d) in &items {
            starts.push(t);
            t += d;
        }
        Schedule { items, starts, total: t }
    }

    /// (index, seconds into it) at `secs` since the day began.
    pub fn at(&self, secs: f64) -> Option<(usize, f64)> {
        if self.items.is_empty() || self.total <= 0.0 {
            return None;
        }
        let t = secs.rem_euclid(self.total);
        let i = match self.starts.binary_search_by(|s| s.total_cmp(&t)) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        Some((i, t - self.starts[i]))
    }
}

/// Deterministic shuffle (xorshift seeded by channel + day).
pub fn shuffle<T>(v: &mut [T], seed: u64) {
    let mut x = seed | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

fn seed(slug: &str, day: i64) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (slug, day, "nyx-channels").hash(&mut h);
    h.finish()
}

static SCHEDULES: LazyLock<Mutex<HashMap<String, (i64, Arc<Schedule>)>>> = LazyLock::new(Default::default);

fn day_and_secs() -> (i64, f64) {
    let now = crate::nocturne::now_ms() / 1000.0;
    ((now / 86400.0).floor() as i64, now.rem_euclid(86400.0))
}

const ELIGIBLE: &str = "m.media_kind='video' AND m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false AND (m.publish_at IS NULL OR m.publish_at <= now()) \
     AND m.duration_seconds BETWEEN $1 AND $2";

/// A video started re-encoding: today's schedules that hold it are made
/// afresh without it (those channels' "now" moves once). When it's done it
/// comes back with the next day's schedules, rather than every channel
/// jumping again.
pub fn forget_schedules(id: i64) {
    SCHEDULES.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, (_, sched)| !sched.items.iter().any(|(i, _)| *i == id));
}

/// A video being re-encoded can't play, so it's off the channels meanwhile.
fn not_reencoding() -> String {
    crate::squeeze::hide_sql("m.id").map(|h| format!(" AND {h}")).unwrap_or_default()
}

/// Channels: (slug, title).
pub async fn list(app: &App) -> Vec<(String, String)> {
    let rows = app
        .db
        .cached(
            &format!(
                "SELECT c.id, c.name, COUNT(*) AS n FROM categories c JOIN {} cl ON cl.category_id=c.id JOIN media_items m ON m.id=cl.media_id \
                 WHERE m.media_kind='video' AND m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false AND m.duration_seconds BETWEEN {MIN_LEN} AND {MAX_LEN} \
                 GROUP BY c.id HAVING COUNT(*) >= {MIN_VIDEOS} ORDER BY n DESC LIMIT 24",
                crate::media::CATEGORY_LINKS
            ),
            std::time::Duration::from_secs(600),
        )
        .await;
    let mut out = vec![("all".to_string(), "Everything".to_string())];
    out.extend(rows.iter().filter_map(|r| Some((format!("cat-{}", r.i("id")?), r.s("name")?))));
    out
}

async fn schedule(app: &App, slug: &str) -> Option<Arc<Schedule>> {
    let (day, _) = day_and_secs();
    if let Some((d, s)) = SCHEDULES.lock().unwrap_or_else(|e| e.into_inner()).get(slug) {
        if *d == day {
            return Some(s.clone());
        }
    }
    let rows = if slug == "all" {
        app.db.all(&format!("SELECT m.id, m.duration_seconds FROM media_items m WHERE {ELIGIBLE}{} ORDER BY m.id DESC LIMIT {MAX_ITEMS}", not_reencoding()), &[MIN_LEN.into(), MAX_LEN.into()]).await
    } else {
        let cid: i64 = slug.strip_prefix("cat-")?.parse().ok()?;
        app.db
            .all(&format!("SELECT m.id, m.duration_seconds FROM media_items m WHERE {ELIGIBLE}{} AND {} ORDER BY m.id DESC LIMIT {MAX_ITEMS}", not_reencoding(), crate::media::in_category("$3")), &[MIN_LEN.into(), MAX_LEN.into(), cid.into()])
            .await
    };
    let mut items: Vec<(i64, f64)> = rows.iter().filter_map(|r| Some((r.i("id")?, r.f("duration_seconds")?))).collect();
    if (items.len() as i64) < MIN_VIDEOS.min(2) {
        return None;
    }
    items.sort_unstable_by_key(|i| i.0);
    shuffle(&mut items, seed(slug, day));
    let s = Arc::new(Schedule::new(items));
    let mut all = SCHEDULES.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, (d, _)| *d == day);
    all.insert(slug.to_string(), (day, s.clone()));
    Some(s)
}

/// What's on: `{ slug, title, current: {id, offset, duration, title, thumb_url}, next: [...] }`.
pub async fn now(app: &App, slug: &str, title: &str, next_n: usize) -> Option<Value> {
    let s = schedule(app, slug).await?;
    let (_, secs) = day_and_secs();
    let (i, offset) = s.at(secs)?;
    let ids: Vec<i64> = (0..=next_n).map(|k| s.items[(i + k) % s.items.len()].0).collect();
    let info: HashMap<i64, Value> = app
        .db
        .all("SELECT m.id, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title, u.username FROM media_items m JOIN users u ON u.id=m.user_id WHERE m.id = ANY($1)", &[P::IntArray(ids.clone())])
        .await
        .into_iter()
        .filter_map(|r| Some((r.i("id")?, r)))
        .collect();
    let card = |k: usize, off: f64| {
        let (id, dur) = s.items[(i + k) % s.items.len()];
        let r = info.get(&id);
        json!({
            "id": id, "duration": dur, "offset": (off * 10.0).round() / 10.0, "remaining": ((dur - off) * 10.0).round() / 10.0,
            "title": r.and_then(|r| r.s("title")), "username": r.and_then(|r| r.s("username")),
            "thumb_url": format!("/api/media/{id}/thumb.webp?w=640"), "url": format!("/media/{id}"),
        })
    };
    let mut until = s.items[i].1 - offset;
    let next: Vec<Value> = (1..=next_n)
        .map(|k| {
            let mut c = card(k, 0.0);
            c["starts_in"] = json!((until * 10.0).round() / 10.0);
            until += s.items[(i + k) % s.items.len()].1;
            c
        })
        .collect();
    Some(json!({ "slug": slug, "title": title, "current": card(0, offset), "next": next, "videos": s.items.len(), "server_now": crate::nocturne::now_ms() / 1000.0 }))
}

/// GET /api/channels -> every channel with what's on now.
pub async fn api_list(req: Req) -> R<Reply> {
    let chans = list(&req.app).await;
    let mut out = Vec::new();
    for (slug, title) in &chans {
        if let Some(v) = now(&req.app, slug, title, 1).await {
            out.push(v);
        }
    }
    Ok(Reply::ok(json!({ "channels": out })).header("Cache-Control", "public, max-age=10"))
}

/// GET /api/channels/{slug}.
pub async fn api_now(req: Req) -> R<Reply> {
    let slug = req.p("slug");
    let chans = list(&req.app).await;
    let (_, title) = chans.iter().find(|(s, _)| *s == slug).ok_or_else(|| Reply::err(404, "No such channel."))?;
    let v = now(&req.app, &slug, title, 4).await.ok_or_else(|| Reply::err(404, "This channel has nothing to play yet."))?;
    Ok(Reply::ok(v).header("Cache-Control", "public, max-age=5"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedule_lookup_loops() {
        let s = Schedule::new(vec![(1, 100.0), (2, 50.0), (3, 30.0)]);
        assert_eq!(s.total, 180.0);
        assert_eq!(s.at(0.0), Some((0, 0.0)));
        assert_eq!(s.at(120.0), Some((1, 20.0)));
        assert_eq!(s.at(150.0), Some((2, 0.0)));
        assert_eq!(s.at(185.0), Some((0, 5.0)));
        assert!(Schedule::new(vec![]).at(5.0).is_none());
    }

    #[test]
    fn shuffle_is_stable_per_seed() {
        let mut a: Vec<i32> = (0..50).collect();
        let mut b = a.clone();
        shuffle(&mut a, seed("cat-3", 20_000));
        shuffle(&mut b, seed("cat-3", 20_000));
        assert_eq!(a, b);
        let mut c: Vec<i32> = (0..50).collect();
        shuffle(&mut c, seed("cat-3", 20_001));
        assert_ne!(a, c);
        let mut sorted = a.clone();
        sorted.sort();
        assert_eq!(sorted, (0..50).collect::<Vec<_>>());
    }
}
