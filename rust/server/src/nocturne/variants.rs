//! Variant stacks ("look-alikes"): pictures that are the same artwork —
//! alternate versions, re-sizes, re-uploads — found from the perceptual
//! hashes the server already stores (`image_phash` / `image_dhash`).
//!
//! Limits were tuned on the site's 3.2k pictures (2026-11-16): with both
//! hashes this close and the same shape, matches are alternates of one
//! piece; past them unrelated pictures start to match (the hashes are
//! 8x8, so mostly-white pictures collide).

use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::pages::{Head, signed_in, title_of};
use crate::util::tobool;
use maud::html;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const MAX_PHASH: u32 = 3;
pub const MAX_DHASH: u32 = 4;
pub const MAX_TOTAL: u32 = 5;
/// Width/height ratios may differ by this much (fraction).
pub const MAX_SHAPE_DIFF: f64 = 0.03;
/// Largest stack (a bigger chain means the hashes are being fooled).
pub const MAX_GROUP: usize = 16;
const INDEX_TTL: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone)]
pub struct Pic {
    pub id: i64,
    pub phash: u64,
    pub dhash: u64,
    pub w: i64,
    pub h: i64,
}

/// Whether two pictures are the same artwork.
pub fn alike(a: &Pic, b: &Pic) -> bool {
    let (p, d) = ((a.phash ^ b.phash).count_ones(), (a.dhash ^ b.dhash).count_ones());
    if p > MAX_PHASH || d > MAX_DHASH || p + d > MAX_TOTAL || a.w <= 0 || a.h <= 0 || b.w <= 0 || b.h <= 0 {
        return false;
    }
    let (ra, rb) = (a.w as f64 / a.h as f64, b.w as f64 / b.h as f64);
    (ra - rb).abs() / ra.max(rb) <= MAX_SHAPE_DIFF
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Groups of 2+ look-alikes (ids, biggest picture first).
pub fn group(pics: &[Pic]) -> Vec<Vec<i64>> {
    let n = pics.len();
    let mut parent: Vec<usize> = (0..n).collect();
    let mut size = vec![1usize; n];
    // Sorting by phash puts most matches near each other, but any bit can
    // differ, so compare all pairs (3k pictures = ~5M cheap xor+popcount).
    for i in 0..n {
        for j in (i + 1)..n {
            if alike(&pics[i], &pics[j]) {
                let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                if a != b && size[a] + size[b] <= MAX_GROUP {
                    let (big, small) = if size[a] >= size[b] { (a, b) } else { (b, a) };
                    parent[small] = big;
                    size[big] += size[small];
                }
            }
        }
    }
    let mut by_root: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let r = find(&mut parent, i);
        by_root.entry(r).or_default().push(i);
    }
    let mut out: Vec<Vec<i64>> = by_root
        .into_values()
        .filter(|g| g.len() > 1)
        .map(|mut g| {
            g.sort_by(|&a, &b| (pics[b].w * pics[b].h).cmp(&(pics[a].w * pics[a].h)).then(pics[a].id.cmp(&pics[b].id)));
            g.into_iter().map(|i| pics[i].id).collect()
        })
        .collect();
    out.sort_by_key(|g| g[0]);
    out
}

struct Index {
    at: Instant,
    /// post id -> its group (index into `groups`).
    of: HashMap<i64, usize>,
    groups: Vec<Vec<i64>>,
}

static INDEX: LazyLock<Mutex<Option<Arc<Index>>>> = LazyLock::new(Default::default);

fn hex64(v: Option<String>) -> Option<u64> {
    u64::from_str_radix(v?.trim(), 16).ok()
}

async fn index(app: &crate::app::App) -> Arc<Index> {
    if let Some(ix) = INDEX.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|ix| ix.at.elapsed() < INDEX_TTL) {
        return ix.clone();
    }
    let rows = app.db.all("SELECT id, image_phash, image_dhash, image_width, image_height FROM media_items WHERE deleted_at IS NULL AND media_kind='image' AND image_phash IS NOT NULL AND image_dhash IS NOT NULL", &[]).await;
    let pics: Vec<Pic> = rows.iter().filter_map(|r| Some(Pic { id: r.i("id")?, phash: hex64(r.s("image_phash"))?, dhash: hex64(r.s("image_dhash"))?, w: r.i("image_width").unwrap_or(0), h: r.i("image_height").unwrap_or(0) })).collect();
    let groups = tokio::task::spawn_blocking(move || group(&pics)).await.unwrap_or_default();
    let of = groups.iter().enumerate().flat_map(|(g, ids)| ids.iter().map(move |id| (*id, g))).collect();
    let ix = Arc::new(Index { at: Instant::now(), of, groups });
    *INDEX.lock().unwrap_or_else(|e| e.into_inner()) = Some(ix.clone());
    ix
}

/// Drops the index (a picture was uploaded, edited or deleted).
pub fn forget() {
    *INDEX.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The other members of `id`'s stack that `viewer` may see, as media rows.
pub async fn for_post(req: &Req, id: i64, viewer: Option<i64>, adult: bool) -> Vec<Value> {
    let ix = index(&req.app).await;
    let Some(&g) = ix.of.get(&id) else { return Vec::new() };
    let others: Vec<i64> = ix.groups[g].iter().copied().filter(|x| *x != id).collect();
    if others.is_empty() {
        return Vec::new();
    }
    let (_, vtext) = crate::media::viewer_keys(viewer);
    let mut q = crate::db::Sql::new();
    let vt = q.bind(vtext);
    let ids = q.bind(crate::db::P::IntArray(others.clone()));
    let sql = format!(
        "{} {} WHERE m.id = ANY({ids}) AND m.deleted_at IS NULL AND (m.visibility='public' OR m.user_id::text={vt}) AND (m.publish_at IS NULL OR m.publish_at <= now() OR m.user_id::text={vt})",
        crate::media::select_cols(&vt),
        crate::media::FROM_JOINS
    );
    let mut rows = req.app.db.all(&sql, &q.params).await;
    crate::media::finish_rows(req, &mut rows, adult).await;
    // Keep the stack's order (biggest first).
    rows.sort_by_key(|r| others.iter().position(|x| Some(*x) == r.i("id")).unwrap_or(usize::MAX));
    rows
}

/// GET /api/media/:id/variants -> `{ variants: [...] }`
pub async fn api(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let viewer = req.viewer().await;
    let item = crate::media::fetch_by_id(&req, id, viewer).await;
    crate::media::ensure_visible(&req, item.as_ref(), viewer).await?;
    let adult = req.app.viewer_adult_allowed(viewer).await;
    let rows = for_post(&req, id, viewer, adult).await;
    Ok(Reply::ok(json!({ "variants": rows })))
}

/// The signed-in creator's stacks (their own posts only).
async fn my_groups(req: &Req, me: i64) -> Vec<Vec<Value>> {
    let ix = index(&req.app).await;
    let mut q = crate::db::Sql::new();
    let vt = q.bind(me.to_string());
    let all_ids: Vec<i64> = ix.groups.iter().flatten().copied().collect();
    if all_ids.is_empty() {
        return Vec::new();
    }
    let ids = q.bind(crate::db::P::IntArray(all_ids));
    let sql = format!("{} {} WHERE m.id = ANY({ids}) AND m.deleted_at IS NULL AND m.user_id::text={vt}", crate::media::select_cols(&vt), crate::media::FROM_JOINS);
    let mut rows = req.app.db.all(&sql, &q.params).await;
    crate::media::finish_rows(req, &mut rows, true).await;
    let by_id: HashMap<i64, Value> = rows.into_iter().filter_map(|r| Some((r.i("id")?, r))).collect();
    ix.groups.iter().map(|g| g.iter().filter_map(|id| by_id.get(id).cloned()).collect::<Vec<_>>()).filter(|g| g.len() > 1).collect()
}

/// GET /api/me/look-alikes -> `{ groups: [[media...]] }`
pub async fn mine(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let groups = my_groups(&req, crate::app::uid(&user)).await;
    Ok(Reply::ok(json!({ "groups": groups })))
}

fn mb(n: i64) -> String {
    if n >= 1 << 20 { format!("{:.1} MB", n as f64 / (1 << 20) as f64) } else { format!("{} KB", (n / 1024).max(1)) }
}

/// GET /studio/look-alikes — the creator's stacks, to tidy up.
pub async fn page(req: Req) -> R<Reply> {
    let Some(user) = signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/studio/look-alikes")) };
    let groups = my_groups(&req, crate::app::uid(&user)).await;
    let extra: usize = groups.iter().map(|g| g.len() - 1).sum();
    let body = html! {
        main.page.lookalikes-page {
            div.const-head {
                div {
                    span.kicker { "Studio · Tidy up" }
                    h1 { "Look-alikes" }
                    p.dim { (groups.len()) " stacks · " (extra) " extra copies. Pictures here look like the same artwork (alternate versions, re-sizes or re-uploads). The biggest is first. Nothing is changed unless you delete something." }
                }
                a.btn href="/studio" { "Back to Studio" }
            }
            @if groups.is_empty() { p.empty { "No look-alikes among your pictures." } }
            @for g in &groups {
                div.stack {
                    @for (i, m) in g.iter().enumerate() {
                        @let id = m.i("id").unwrap_or(0);
                        div.stack-item {
                            a href=(format!("/media/{id}")) { img src=(m.s("thumb_url").unwrap_or_default()) alt="" loading="lazy"; }
                            b { (title_of(m)) }
                            span.dim { (m.i("image_width").unwrap_or(0)) "×" (m.i("image_height").unwrap_or(0)) " · " (mb(m.i("file_size").unwrap_or(0))) " · " (crate::pages::compact(m.i("views").unwrap_or(0))) " views" }
                            @if i == 0 { span.pill { "Largest" } }
                            @else { button.btn.sm data-delete-lookalike=(id) { "Delete" } }
                            @if tobool(m.get("is_adult")) { span.pill.bad { "18+" } }
                        }
                    }
                }
            }
        }
    };
    Ok(crate::pages::layout_with(&req, Some(&user), "/studio", Head::t("Look-alikes"), Some(crate::pages::assets::nocturne_boot()), body))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pic(id: i64, p: u64, d: u64, w: i64, h: i64) -> Pic {
        Pic { id, phash: p, dhash: d, w, h }
    }

    #[test]
    fn close_hashes_and_same_shape_match() {
        let a = pic(1, 0b1111, 0b1010, 1920, 1080);
        assert!(alike(&a, &pic(2, 0b1110, 0b1010, 3840, 2160)));
        assert!(!alike(&a, &pic(3, 0b1110, 0b1010, 1000, 1000)), "different shape");
        assert!(!alike(&a, &pic(4, 0b0000_0000, 0b1010, 1920, 1080)), "phash 4 apart");
        assert!(!alike(&a, &pic(5, 0b1100, 0b0101, 1920, 1080)), "total 6");
    }

    #[test]
    fn groups_chain_and_put_the_biggest_first() {
        let pics = vec![pic(10, 0, 0, 800, 600), pic(11, 1, 0, 1600, 1200), pic(12, 3, 0, 400, 300), pic(13, u64::MAX, 0, 800, 600)];
        assert_eq!(group(&pics), vec![vec![11, 10, 12]]);
    }

    #[test]
    fn groups_are_capped() {
        let pics: Vec<Pic> = (0..40).map(|i| pic(i, 0, 0, 100, 100)).collect();
        assert!(group(&pics).iter().all(|g| g.len() <= MAX_GROUP));
    }
}
