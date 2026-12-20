//! Night Gallery: the site as an ambient picture frame. `/night-gallery`
//! plays pictures full screen, one after another, with a slow drift and a
//! clock — for a TV, a second monitor or a phone on the nightstand. Two
//! portrait pictures share a landscape screen side by side (a diptych).
//!
//! Any set works: a collection, a tag, someone's channel, a category, a
//! search, a colour, or everything.

use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::pages::{assets, title_of};
use crate::routes::browse::{MediaFilter, query_media};
use crate::util::tobool;
use maud::{DOCTYPE, html};
use serde_json::{Value, json};

/// Most pictures in one deck.
pub const DECK_MAX: usize = 240;
/// Pictures narrower than this (width / height) count as portrait.
const PORTRAIT: f64 = 0.8;
/// How far ahead to look for a partner for a portrait picture.
const PAIR_LOOKAHEAD: usize = 8;
const MOTIONS: &[&str] = &["zoom-in", "zoom-out", "drift-left", "drift-right", "drift-up"];

#[derive(Debug, Clone)]
pub struct Pic {
    pub w: i64,
    pub h: i64,
}

impl Pic {
    fn portrait(&self) -> bool {
        self.w > 0 && self.h > 0 && (self.w as f64 / self.h as f64) < PORTRAIT
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Slide {
    /// Indexes into the pictures (one, or two side by side).
    pub items: Vec<usize>,
    pub motion: &'static str,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Shuffles (unless `keep_order`) and lays the pictures out as slides.
/// On a landscape screen portrait pictures are paired.
pub fn arrange(pics: &[Pic], seed: u64, landscape: bool, keep_order: bool) -> Vec<Slide> {
    let mut rng = Rng(seed | 1);
    let mut order: Vec<usize> = (0..pics.len()).collect();
    if !keep_order {
        for i in (1..order.len()).rev() {
            let j = rng.below(i + 1);
            order.swap(i, j);
        }
    }
    let mut used = vec![false; pics.len()];
    let mut slides = Vec::new();
    let mut last_motion = usize::MAX;
    for k in 0..order.len() {
        let a = order[k];
        if used[a] {
            continue;
        }
        used[a] = true;
        let mut items = vec![a];
        if landscape && pics[a].portrait() {
            if let Some(&b) = order[k + 1..].iter().take(PAIR_LOOKAHEAD).find(|&&b| !used[b] && pics[b].portrait()) {
                used[b] = true;
                items.push(b);
            }
        }
        let mut m = rng.below(MOTIONS.len());
        if m == last_motion {
            m = (m + 1) % MOTIONS.len();
        }
        last_motion = m;
        // Side-by-side pairs only zoom (a drift would cut one of them off).
        let motion = if items.len() == 2 { if m % 2 == 0 { "zoom-in" } else { "zoom-out" } } else { MOTIONS[m] };
        slides.push(Slide { items, motion });
    }
    slides
}

/// The deck's source and a human title for it.
async fn source(req: &Req, viewer: Option<i64>, adult: bool) -> R<(String, Vec<Value>, bool)> {
    if let Some(cid) = req.qi("collection") {
        let c = req
            .app
            .db
            .opt("SELECT name, user_id, is_public, is_smart FROM media_collections WHERE id=$1", &[cid.into()])
            .await
            .filter(|c| tobool(c.get("is_public")) || c.i("user_id") == viewer)
            .ok_or_else(|| Reply::err(404, "Collection not found."))?;
        if tobool(c.get("is_smart")) {
            // Smart collections: the collection's own query.
            let mut sub = clone_req(req);
            sub.params.insert("collection_id".into(), cid.to_string());
            let d = crate::routes::collections::detail_json(&sub).await?;
            let rows = d["media"].as_array().cloned().unwrap_or_default();
            return Ok((c.s("name").unwrap_or_default(), rows, false));
        }
        let mut q = crate::db::Sql::new();
        let vt = q.bind(viewer.unwrap_or(0).to_string());
        let cb = q.bind(cid);
        let adult_clause = if adult { "" } else { "AND m.is_adult=false" };
        let sql = format!(
            "{} {} JOIN media_collection_items mci ON mci.media_id = m.id WHERE mci.collection_id={cb} AND m.deleted_at IS NULL AND m.media_kind='image' \
             AND (m.visibility='public' OR m.user_id::text={vt}) AND (m.publish_at IS NULL OR m.publish_at <= now()) {adult_clause} ORDER BY mci.added_at DESC LIMIT 600",
            crate::media::select_cols(&vt),
            crate::media::FROM_JOINS
        );
        let mut rows = req.app.db.all(&sql, &q.params).await;
        crate::media::finish_rows(req, &mut rows, adult).await;
        return Ok((c.s("name").unwrap_or_default(), rows, false));
    }
    let mut f = MediaFilter::from_query(req);
    f.media_kind = Some("image".into());
    if let Some(t) = req.q("tag") {
        f.tags = Some(t);
    }
    if let Some(u) = req.q("user") {
        f.uploader = crate::util::cut(u.trim(), 80);
    }
    if let Some(c) = req.qi("category") {
        f.category_id = Some(c);
    }
    let keep_order = req.q("order").as_deref() == Some("new");
    let filtered = f.tags.is_some() || !f.uploader.is_empty() || !f.q.is_empty() || f.color.is_some() || f.category_id.is_some() || f.subcategory_id.is_some();
    if !filtered && !keep_order {
        // Everything: a fresh random draw from the whole archive each visit.
        let mut q = crate::db::Sql::new();
        let vt = q.bind(viewer.unwrap_or(0).to_string());
        let adult_clause = if adult { "" } else { "AND m.is_adult=false" };
        let sql = format!(
            "{} {} WHERE m.id IN (SELECT id FROM media_items WHERE deleted_at IS NULL AND media_kind='image' AND visibility='public' AND (publish_at IS NULL OR publish_at <= now()) {} ORDER BY random() LIMIT {DECK_MAX}) {adult_clause}",
            crate::media::select_cols(&vt),
            crate::media::FROM_JOINS,
            if adult { "" } else { "AND is_adult=false" }
        );
        let mut rows = req.app.db.all(&sql, &q.params).await;
        crate::media::finish_rows(req, &mut rows, adult).await;
        return Ok(("Everything".into(), rows, false));
    }
    let title = if let Some(t) = &f.tags {
        format!("#{t}")
    } else if !f.uploader.is_empty() {
        format!("@{}", f.uploader)
    } else if !f.q.is_empty() {
        format!("“{}”", f.q)
    } else if let Some(c) = &f.color {
        format!("#{c}")
    } else if f.category_id.is_some() {
        "Category".into()
    } else {
        "Everything".into()
    };
    let (rows, _) = query_media(req, viewer, adult, &f, 600, 0).await.map_err(|e| Reply::err(500, e))?;
    Ok((title, rows, keep_order))
}

/// A copy of the request's read-only parts (for calling another handler).
fn clone_req(req: &Req) -> Req {
    Req {
        app: req.app.clone(),
        method: req.method.clone(),
        path: req.path.clone(),
        query: req.query.clone(),
        params: req.params.clone(),
        headers: req.headers.clone(),
        cookies: req.cookies.clone(),
        raw_body: Default::default(),
        json: json!({}),
        form: Default::default(),
        files: Vec::new(),
        client_ip: req.client_ip.clone(),
    }
}

/// Subcategories (or categories, "c<id>") where 10% or more of the posts are 18+.
const RISKY_GROUPS: &str = "SELECT coalesce(subcategory_id::text, 'c' || category_id) AS k FROM media_items WHERE deleted_at IS NULL GROUP BY 1 HAVING avg(is_adult::int) >= 0.10";

/// GET /api/night-gallery?collection=|tag=|user=|category=|q=|color=&landscape=1&seed=
pub async fn deck(req: Req) -> R<Reply> {
    let viewer = req.viewer().await;
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let (title, rows, keep_order) = source(&req, viewer, adult).await?;
    // Night Gallery runs unattended on a big screen: for anyone not cleared for
    // 18+, also leave out every subcategory (or category, without one) where
    // at least 10% of the posts are marked 18+, since unmarked pictures there
    // are the likeliest to be 18+ too.
    let risky: std::collections::HashSet<String> = if adult {
        Default::default()
    } else {
        req.app
            .db
            .cached(RISKY_GROUPS, std::time::Duration::from_secs(300))
            .await
            .iter()
            .filter_map(|r| r.s("k"))
            .collect()
    };
    let group = |r: &Value| r.i("subcategory_id").map(|s| s.to_string()).unwrap_or_else(|| format!("c{}", r.i("category_id").unwrap_or(0)));
    let rows: Vec<Value> = rows
        .into_iter()
        .filter(|r| r.s("media_kind").as_deref() == Some("image") && !tobool(r.get("locked")) && r.s("preview_url").is_some())
        .filter(|r| adult || (!tobool(r.get("is_adult")) && !risky.contains(&group(r))))
        .take(DECK_MAX)
        .collect();
    // Picture sizes (not in the shared media columns).
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.i("id")).collect();
    let dims: std::collections::HashMap<i64, (i64, i64)> = req
        .app
        .db
        .all("SELECT id, image_width, image_height FROM media_items WHERE id = ANY($1)", &[crate::db::P::IntArray(ids)])
        .await
        .iter()
        .filter_map(|r| Some((r.i("id")?, (r.i("image_width").unwrap_or(0), r.i("image_height").unwrap_or(0)))))
        .collect();
    let dim = |r: &Value| r.i("id").and_then(|id| dims.get(&id).copied()).unwrap_or((0, 0));
    let pics: Vec<Pic> = rows.iter().map(|r| {
        let (w, h) = dim(r);
        Pic { w, h }
    }).collect();
    let seed = req.qi("seed").map(|s| s as u64).unwrap_or_else(rand::random);
    let landscape = req.q("landscape").as_deref() != Some("0");
    let slides = arrange(&pics, seed, landscape, keep_order);
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.i("id"), "title": title_of(r), "who": r.s("display_name").or(r.s("username")), "username": r.s("username"),
                "src": r.s("preview_url").map(|p| crate::util::append_query(&p, "size", "detail")),
                "w": dim(r).0, "h": dim(r).1, "color": r.s("dominant_color"),
            })
        })
        .collect();
    let slides: Vec<Value> = slides.iter().map(|s| json!({ "items": s.items, "motion": s.motion })).collect();
    Ok(Reply::ok(json!({ "title": title, "items": items, "slides": slides, "seed": seed })).header("Cache-Control", "private, max-age=30"))
}

/// GET /night-gallery — the full-screen page (it reads the deck itself).
pub async fn page(req: Req) -> R<Reply> {
    let qs = req.query.iter().filter(|(k, _)| matches!(k.as_str(), "collection" | "tag" | "user" | "category" | "q" | "color" | "order" | "tags" | "uploader")).map(|(k, v)| format!("{}={}", urlencoding::encode(k), urlencoding::encode(v))).collect::<Vec<_>>().join("&");
    let back = req.header("referer").filter(|r| r.starts_with(&req.origin())).map(str::to_string).unwrap_or_else(|| "/".into());
    let body = html! {
        (DOCTYPE)
        html lang="en" data-theme="dark" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover";
                meta name="theme-color" content="#000000";
                title { "Night Gallery · Nyxframe" }
                link rel="icon" href=(assets::url("favicon.svg")) type="image/svg+xml";
                link rel="stylesheet" href=(assets::url("site.css"));
            }
            body.nightgallery data-query=(qs) data-back=(back) {
                div.ng-stage {}
                div.ng-caption { span.ng-kicker {} b.ng-title {} span.ng-who {} }
                div.ng-clock { b.ng-time {} span.ng-date {} span.ng-moon {} }
                div.ng-progress { i {} }
                div.ng-controls {
                    a.ng-btn href=(back) aria-label="Leave" title="Leave (Esc)" { "✕" }
                    button.ng-btn data-ng="prev" aria-label="Previous" title="Previous (←)" { "‹" }
                    button.ng-btn data-ng="play" aria-label="Pause" title="Pause (Space)" { "❚❚" }
                    button.ng-btn data-ng="next" aria-label="Next" title="Next (→)" { "›" }
                    button.ng-btn.ng-speed data-ng="speed" title="Seconds per picture" { "12s" }
                    button.ng-btn data-ng="clock" title="Clock (C)" { "◷" }
                    button.ng-btn data-ng="info" title="Captions (I)" { "ℹ" }
                    button.ng-btn data-ng="full" title="Full screen (F)" { "⛶" }
                }
                div.ng-empty hidden { p { "Nothing to show here yet." } a href=(back) { "Go back" } }
                (assets::web_boot())
            }
        }
    };
    Ok(Reply::html(body.into_string()).header("Cache-Control", "private, no-cache"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pics(shapes: &[(i64, i64)]) -> Vec<Pic> {
        shapes.iter().map(|(w, h)| Pic { w: *w, h: *h }).collect()
    }

    #[test]
    fn every_picture_shows_once() {
        let p = pics(&[(1920, 1080), (800, 1200), (1000, 1000), (700, 1400), (1200, 800), (600, 900)]);
        for landscape in [true, false] {
            let s = arrange(&p, 42, landscape, false);
            let mut seen: Vec<usize> = s.iter().flat_map(|x| x.items.clone()).collect();
            seen.sort();
            assert_eq!(seen, vec![0, 1, 2, 3, 4, 5]);
        }
    }

    #[test]
    fn portraits_pair_only_on_landscape_screens() {
        let p = pics(&[(800, 1200), (700, 1400), (600, 900)]);
        let wide = arrange(&p, 7, true, true);
        assert_eq!(wide[0].items, vec![0, 1]);
        assert_eq!(wide[1].items, vec![2]);
        assert!(wide[0].motion.starts_with("zoom"));
        let tall = arrange(&p, 7, false, true);
        assert!(tall.iter().all(|s| s.items.len() == 1));
    }

    #[test]
    fn same_seed_same_order_and_motions_vary() {
        let p = pics(&[(1920, 1080); 20]);
        assert_eq!(arrange(&p, 9, true, false), arrange(&p, 9, true, false));
        assert_ne!(arrange(&p, 9, true, false), arrange(&p, 10, true, false));
        let s = arrange(&p, 9, true, false);
        assert!(s.windows(2).all(|w| w[0].motion != w[1].motion));
    }
}
