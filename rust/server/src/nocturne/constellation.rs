//! The constellation map: the site's tags drawn as a night sky. Each star is
//! a tag (bigger = more posts), lines join tags that are often used
//! together, and tags that keep company form coloured constellations.
//! The layout is worked out here (a force-directed placement, seeded so
//! the sky doesn't reshuffle on every visit) and drawn as SVG by the server.

use crate::http::{R, Reply, Req};
use crate::pages::{Head, assets, signed_in};
use maud::html;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Most stars on the map.
pub const MAX_STARS: usize = 90;
/// A tag needs this many posts to be a star.
pub const MIN_POSTS: usize = 3;
/// Lines kept per star (its strongest links).
const LINKS_PER_STAR: usize = 4;
/// Weakest link drawn (cosine of the two tags' post sets).
const MIN_LINK: f64 = 0.08;
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
/// Closest two stars may sit (fraction of the drawing's width).
const MIN_GAP: f64 = 0.04;

#[derive(Debug, Clone, PartialEq)]
pub struct Star {
    pub tag: String,
    pub count: usize,
    pub x: f64,
    pub y: f64,
    pub group: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sky {
    pub stars: Vec<Star>,
    pub links: Vec<(usize, usize, f64)>,
    pub groups: usize,
    pub posts: usize,
}

/// Builds the sky from each post's tag list.
pub fn build(posts: &[Vec<String>]) -> Sky {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for tags in posts {
        let mut seen: Vec<&str> = Vec::new();
        for t in tags {
            if !seen.contains(&t.as_str()) {
                seen.push(t);
                *counts.entry(t).or_default() += 1;
            }
        }
    }
    let mut top: Vec<(&str, usize)> = counts.into_iter().filter(|(_, c)| *c >= MIN_POSTS).collect();
    top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    top.truncate(MAX_STARS);
    let index: HashMap<&str, usize> = top.iter().enumerate().map(|(i, (t, _))| (*t, i)).collect();
    let n = top.len();
    let mut co = vec![vec![0usize; n]; n];
    for tags in posts {
        let mut ids: Vec<usize> = tags.iter().filter_map(|t| index.get(t.as_str()).copied()).collect();
        ids.sort_unstable();
        ids.dedup();
        for (k, &a) in ids.iter().enumerate() {
            for &b in &ids[k + 1..] {
                co[a][b] += 1;
                co[b][a] += 1;
            }
        }
    }
    // Strongest links per star.
    let weight = |a: usize, b: usize| co[a][b] as f64 / ((top[a].1 * top[b].1) as f64).sqrt();
    let mut links: Vec<(usize, usize, f64)> = Vec::new();
    for a in 0..n {
        let mut best: Vec<(usize, f64)> = (0..n).filter(|&b| b != a && co[a][b] > 0).map(|b| (b, weight(a, b))).filter(|(_, w)| *w >= MIN_LINK).collect();
        best.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap_or(std::cmp::Ordering::Equal).then(x.0.cmp(&y.0)));
        for (b, w) in best.into_iter().take(LINKS_PER_STAR) {
            let (lo, hi) = (a.min(b), a.max(b));
            if !links.iter().any(|l| l.0 == lo && l.1 == hi) {
                links.push((lo, hi, (w * 1000.0).round() / 1000.0));
            }
        }
    }
    links.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let groups = label_groups(n, &links);
    let pos = place(n, &links, &top.iter().map(|t| t.1).collect::<Vec<_>>());
    let distinct = {
        let mut g = groups.clone();
        g.sort_unstable();
        g.dedup();
        g
    };
    let stars = top
        .iter()
        .enumerate()
        .map(|(i, (t, c))| Star { tag: t.to_string(), count: *c, x: pos[i].0, y: pos[i].1, group: distinct.binary_search(&groups[i]).unwrap_or(0) })
        .collect();
    Sky { stars, links, groups: distinct.len(), posts: posts.len() }
}

/// Label propagation: each star joins the group most of its link weight
/// points to, a few rounds, in a fixed order (stable result).
fn label_groups(n: usize, links: &[(usize, usize, f64)]) -> Vec<usize> {
    let mut label: Vec<usize> = (0..n).collect();
    let mut adj: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for &(a, b, w) in links {
        adj[a].push((b, w));
        adj[b].push((a, w));
    }
    for _ in 0..12 {
        let mut changed = false;
        for i in 0..n {
            if adj[i].is_empty() {
                continue;
            }
            let mut score: HashMap<usize, f64> = HashMap::new();
            for &(j, w) in &adj[i] {
                *score.entry(label[j]).or_default() += w;
            }
            // Ties go to the smaller label (the more popular tag).
            let best = score.into_iter().max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal).then(b.0.cmp(&a.0))).map(|x| x.0).unwrap_or(label[i]);
            if best != label[i] {
                label[i] = best;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    label
}

/// Force-directed placement in a unit square (Fruchterman–Reingold):
/// links pull, everything repels a little, popular stars sit nearer the
/// middle. Starts from a golden-angle spiral, so it's the same every time.
fn place(n: usize, links: &[(usize, usize, f64)], counts: &[usize]) -> Vec<(f64, f64)> {
    if n == 0 {
        return Vec::new();
    }
    let golden = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    let mut p: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let r = 0.45 * ((i as f64 + 0.5) / n as f64).sqrt();
            let a = i as f64 * golden;
            (0.5 + r * a.cos(), 0.5 + r * a.sin())
        })
        .collect();
    let k = (1.0 / n as f64).sqrt() * 0.9;
    let max_count = counts.iter().copied().max().unwrap_or(1).max(1) as f64;
    let mut temp = 0.1;
    for _ in 0..300 {
        let mut d = vec![(0.0f64, 0.0f64); n];
        for i in 0..n {
            for j in (i + 1)..n {
                let (dx, dy) = (p[i].0 - p[j].0, p[i].1 - p[j].1);
                let dist = (dx * dx + dy * dy).sqrt().max(1e-4);
                let f = k * k / dist;
                let (ux, uy) = (dx / dist, dy / dist);
                d[i].0 += ux * f;
                d[i].1 += uy * f;
                d[j].0 -= ux * f;
                d[j].1 -= uy * f;
            }
        }
        for &(a, b, w) in links {
            let (dx, dy) = (p[a].0 - p[b].0, p[a].1 - p[b].1);
            let dist = (dx * dx + dy * dy).sqrt().max(1e-4);
            let f = dist * dist / k * (0.4 + w);
            let (ux, uy) = (dx / dist, dy / dist);
            d[a].0 -= ux * f;
            d[a].1 -= uy * f;
            d[b].0 += ux * f;
            d[b].1 += uy * f;
        }
        for i in 0..n {
            // Gravity: popular tags drift to the centre.
            let g = 0.6 + 2.0 * (counts[i] as f64 / max_count);
            d[i].0 -= (p[i].0 - 0.5) * g * k;
            d[i].1 -= (p[i].1 - 0.5) * g * k;
            let len = (d[i].0 * d[i].0 + d[i].1 * d[i].1).sqrt().max(1e-9);
            let step = len.min(temp);
            p[i].0 += d[i].0 / len * step;
            p[i].1 += d[i].1 / len * step;
        }
        temp = (temp * 0.985).max(0.002);
    }
    // Fit to the box with a margin.
    let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
    for &(x, y) in &p {
        x0 = x0.min(x);
        x1 = x1.max(x);
        y0 = y0.min(y);
        y1 = y1.max(y);
    }
    let (sx, sy) = ((x1 - x0).max(1e-6), (y1 - y0).max(1e-6));
    let mut out: Vec<(f64, f64)> = p.iter().map(|&(x, y)| (0.06 + 0.88 * (x - x0) / sx, 0.08 + 0.84 * (y - y0) / sy)).collect();
    separate(&mut out);
    out.into_iter().map(|(x, y)| (round3(x), round3(y))).collect()
}

/// Stars always used together land on the same spot; push every pair at
/// least [`MIN_GAP`] apart (measured on the drawing, which is 1000x620).
fn separate(p: &mut [(f64, f64)]) {
    const ASPECT: f64 = 0.62;
    for _ in 0..80 {
        let mut moved = false;
        for i in 0..p.len() {
            for j in (i + 1)..p.len() {
                let (dx, dy) = (p[j].0 - p[i].0, (p[j].1 - p[i].1) * ASPECT);
                let d = (dx * dx + dy * dy).sqrt();
                if d >= MIN_GAP {
                    continue;
                }
                moved = true;
                // Same spot: split along a fixed direction per pair.
                let (ux, uy) = if d < 1e-9 { let a = (i * 31 + j * 17) as f64; (a.cos(), a.sin()) } else { (dx / d, dy / d) };
                let push = (MIN_GAP - d) / 2.0 + 1e-4;
                p[i].0 -= ux * push;
                p[i].1 -= uy * push / ASPECT;
                p[j].0 += ux * push;
                p[j].1 += uy * push / ASPECT;
            }
        }
        for q in p.iter_mut() {
            q.0 = q.0.clamp(0.03, 0.97);
            q.1 = q.1.clamp(0.05, 0.95);
        }
        if !moved {
            break;
        }
    }
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Arc<Sky>)>>> = LazyLock::new(Default::default);

fn tags_of(v: Option<&Value>) -> Vec<String> {
    let list = match v {
        Some(Value::String(s)) => serde_json::from_str::<Vec<Value>>(s).unwrap_or_default(),
        Some(Value::Array(a)) => a.clone(),
        _ => Vec::new(),
    };
    list.iter().filter_map(|t| t.as_str()).map(|t| crate::util::cut(&t.trim().to_lowercase(), 32)).filter(|t| !t.is_empty()).collect()
}

/// The sky for everyone (or one person's channel), cached 30 minutes.
pub async fn sky(req: &Req, user: Option<&str>, adult: bool) -> Arc<Sky> {
    let key = format!("{}|{adult}", user.unwrap_or(""));
    if let Some((at, s)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        if at.elapsed() < CACHE_TTL {
            return s.clone();
        }
    }
    let adult_clause = if adult { "" } else { "AND m.is_adult = false" };
    let rows = match user {
        Some(u) => {
            req.app
                .db
                .all(&format!("SELECT m.tags FROM media_items m JOIN users u ON u.id = m.user_id WHERE lower(u.username) = lower($1) AND m.deleted_at IS NULL AND m.visibility='public' AND (m.publish_at IS NULL OR m.publish_at <= now()) AND m.tags IS NOT NULL {adult_clause}"), &[u.into()])
                .await
        }
        None => req.app.db.all(&format!("SELECT m.tags FROM media_items m WHERE m.deleted_at IS NULL AND m.visibility='public' AND (m.publish_at IS NULL OR m.publish_at <= now()) AND m.tags IS NOT NULL {adult_clause}"), &[]).await,
    };
    let posts: Vec<Vec<String>> = rows.iter().map(|r| tags_of(r.get("tags"))).filter(|t| !t.is_empty()).collect();
    let s = Arc::new(tokio::task::spawn_blocking(move || build(&posts)).await.unwrap_or(Sky { stars: vec![], links: vec![], groups: 0, posts: 0 }));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 200 {
        c.clear();
    }
    c.insert(key, (Instant::now(), s.clone()));
    s
}

fn sky_json(s: &Sky) -> Value {
    json!({
        "stars": s.stars.iter().map(|st| json!({ "tag": st.tag, "count": st.count, "x": st.x, "y": st.y, "group": st.group })).collect::<Vec<_>>(),
        "links": s.links.iter().map(|l| json!([l.0, l.1, l.2])).collect::<Vec<_>>(),
        "groups": s.groups, "posts": s.posts,
    })
}

/// GET /api/constellation?user=
pub async fn api(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let user = req.q("user").filter(|u| !u.trim().is_empty());
    let s = sky(&req, user.as_deref(), adult).await;
    Ok(Reply::ok(sky_json(&s)).header("Cache-Control", "private, max-age=300"))
}

/// Star radius in the 1000x620 drawing.
fn radius(count: usize, max: usize) -> f64 {
    round3(2.2 + 9.0 * ((count as f64).ln_1p() / (max.max(1) as f64).ln_1p()))
}

/// GET /constellation?user= — the map, drawn on the server.
pub async fn page(req: Req) -> R<Reply> {
    let user = signed_in(&req).await;
    let viewer = user.as_ref().map(crate::app::uid);
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let who = req.q("user").filter(|u| !u.trim().is_empty());
    let s = sky(&req, who.as_deref(), adult).await;
    let (w, h) = (1000.0, 620.0);
    let max = s.stars.iter().map(|x| x.count).max().unwrap_or(1);
    let hue = |g: usize| (g * 137 + 260) % 360;
    // Faint background stars (fixed pattern).
    let dust: Vec<(f64, f64, f64)> = (0..140u64)
        .map(|i| {
            let a = i.wrapping_mul(2654435761) % 1000;
            let b = i.wrapping_mul(40503).wrapping_add(17) % 620;
            (a as f64, b as f64, 0.3 + (i % 5) as f64 * 0.18)
        })
        .collect();
    let gallery_q = who.as_ref().map(|u| format!("&user={}", urlencoding::encode(u))).unwrap_or_default();
    let body = html! {
        main.page.constellation data-user=[who.clone()] {
            div.const-head {
                div {
                    span.kicker { "Nyxframe · Tag map" }
                    h1 { @if let Some(u) = &who { "@" (u) "'s sky" } @else { "The constellation map" } }
                    p.dim { (s.stars.len()) " tags as stars · " (s.links.len()) " links · " (s.groups) " constellations · from " (s.posts) " posts. Bigger stars have more posts; lines join tags used together." }
                }
                form.const-find role="search" { input #const-find type="search" placeholder="Find a star…" autocomplete="off" aria-label="Find a tag on the map"; }
            }
            @if s.stars.is_empty() {
                p.empty { "Not enough tagged posts to draw a sky yet." }
            } @else {
                div.const-wrap {
                    svg #const-svg viewBox=(format!("0 0 {w} {h}")) role="img" aria-label="Tag constellation map" {
                        defs {
                            radialGradient #const-glow { stop offset="0" stop-color="#fff" stop-opacity=".9" {} stop offset="1" stop-color="#fff" stop-opacity="0" {} }
                        }
                        g.const-dust { @for (x, y, r) in &dust { circle cx=(x) cy=(y) r=(r) {} } }
                        g.const-links {
                            @for (a, b, wt) in &s.links {
                                @let (sa, sb) = (&s.stars[*a], &s.stars[*b]);
                                line x1=(round3(sa.x * w)) y1=(round3(sa.y * h)) x2=(round3(sb.x * w)) y2=(round3(sb.y * h)) data-a=(a) data-b=(b) style=(format!("stroke:hsl({} 80% 72% / {:.2})", hue(sa.group), 0.12 + wt * 0.6)) {}
                            }
                        }
                        g.const-stars {
                            @for (i, st) in s.stars.iter().enumerate() {
                                @let (x, y, r) = (round3(st.x * w), round3(st.y * h), radius(st.count, max));
                                a.const-star href=(format!("/search?tags={}", urlencoding::encode(&st.tag))) data-i=(i) data-tag=(st.tag) data-count=(st.count) style=(format!("--c:hsl({} 90% 74%)", hue(st.group))) {
                                    circle.halo cx=(x) cy=(y) r=(round3(r * 2.6)) {}
                                    circle.hit cx=(x) cy=(y) r=(round3((r + 4.0).max(8.0))) {}
                                    circle.core cx=(x) cy=(y) r=(r) {}
                                    @if i < 40 || st.count * 4 >= max { text x=(x) y=(round3(y + r + 11.0)) { (st.tag) } }
                                    title { "#" (st.tag) " — " (st.count) " posts" }
                                }
                            }
                        }
                    }
                    aside.const-panel #const-panel hidden {
                        button.iconbtn.sm.const-close type="button" aria-label="Close" { "✕" }
                        span.kicker {}
                        h2 {}
                        p.dim.const-links-label {}
                        div.const-near {}
                        div.const-thumbs {}
                        div.const-actions {
                            a.btn.primary.const-open href="#" { "Open tag" }
                            a.btn.const-gallery href="#" data-gallery-extra=(gallery_q) { "Night Gallery" }
                        }
                    }
                }
            }
        }
    };
    let head = Head { title: "Constellation map".into(), description: Some("Every tag on Nyxframe as a star map.".into()), image: None };
    Ok(crate::pages::layout_with(&req, user.as_ref(), "", head, Some(assets::nocturne_boot()), body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn stars_need_three_posts_and_links_follow_co_use() {
        let mut posts = Vec::new();
        for _ in 0..5 {
            posts.push(post(&["night", "city"]));
        }
        for _ in 0..4 {
            posts.push(post(&["cat", "cute"]));
        }
        posts.push(post(&["rare"]));
        let s = build(&posts);
        let tags: Vec<&str> = s.stars.iter().map(|x| x.tag.as_str()).collect();
        assert_eq!(tags, vec!["city", "night", "cat", "cute"]);
        assert_eq!(s.links.len(), 2);
        // Two separate constellations.
        assert_eq!(s.groups, 2);
        assert_eq!(s.stars[0].group, s.stars[1].group);
        assert_ne!(s.stars[0].group, s.stars[2].group);
        for st in &s.stars {
            assert!((0.0..=1.0).contains(&st.x) && (0.0..=1.0).contains(&st.y));
        }
    }

    #[test]
    fn linked_stars_end_up_closer() {
        let mut posts = Vec::new();
        for i in 0..6 {
            posts.push(post(&["a", "b"]));
            posts.push(post(&["c", "d"]));
            posts.push(post(&["e", if i % 2 == 0 { "f" } else { "e" }]));
        }
        let s = build(&posts);
        let at = |t: &str| s.stars.iter().find(|x| x.tag == t).map(|x| (x.x, x.y)).unwrap();
        let d = |p: (f64, f64), q: (f64, f64)| ((p.0 - q.0).powi(2) + (p.1 - q.1).powi(2)).sqrt();
        assert!(d(at("a"), at("b")) < d(at("a"), at("c")));
        assert!(d(at("c"), at("d")) < d(at("b"), at("d")));
    }

    #[test]
    fn stars_never_overlap() {
        // Tags that always appear together pull onto one spot without the
        // separation pass.
        let posts: Vec<Vec<String>> = (0..30).map(|_| post(&["4k", "widescreen", "wallpaper"])).collect();
        let s = build(&posts);
        for (i, a) in s.stars.iter().enumerate() {
            for b in &s.stars[i + 1..] {
                let d = ((a.x - b.x).powi(2) + ((a.y - b.y) * 0.62).powi(2)).sqrt();
                assert!(d >= MIN_GAP * 0.95, "{} / {}: {d}", a.tag, b.tag);
            }
        }
    }

    #[test]
    fn same_input_same_sky() {
        let posts: Vec<Vec<String>> = (0..40).map(|i| post(&[["x", "y", "z", "w"][i % 4], ["p", "q"][i % 2]])).collect();
        assert_eq!(build(&posts), build(&posts));
    }

    #[test]
    fn tags_from_text_or_array() {
        assert_eq!(tags_of(Some(&json!("[\"Night\", \" City \"]"))), vec!["night", "city"]);
        assert_eq!(tags_of(Some(&json!(["a"]))), vec!["a"]);
        assert!(tags_of(None).is_empty());
    }
}
