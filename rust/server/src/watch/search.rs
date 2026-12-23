//! Instant search: suggestions while typing (titles with typo tolerance
//! from a trigram index, tags from an in-memory count table, people), the
//! fallback for a search with no exact results, and the related-tag chips
//! of a results page (counted from the page's own rows: no extra SQL).

use crate::app::App;
use crate::db::{J, Sql};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

static TAGS: LazyLock<Mutex<(Option<Instant>, Vec<(String, i64)>)>> = LazyLock::new(Default::default);
const TAGS_TTL: Duration = Duration::from_secs(600);

/// Edit distance, early exit past `max`.
pub fn distance(a: &str, b: &str, max: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > max {
        return None;
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        let mut best = cur[0];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
            best = best.min(cur[j + 1]);
        }
        if best > max {
            return None;
        }
        prev = cur;
    }
    (prev[b.len()] <= max).then_some(prev[b.len()])
}

/// Tags that start with `q` or are a typo away from it, most used first.
pub fn match_tags(all: &[(String, i64)], q: &str, n: usize) -> Vec<(String, i64)> {
    let q = q.trim().trim_start_matches('#').to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let max = if q.chars().count() >= 8 { 2 } else if q.chars().count() >= 4 { 1 } else { 0 };
    let mut hits: Vec<(usize, &(String, i64))> = all
        .iter()
        .filter_map(|t| {
            if t.0.starts_with(&q) {
                Some((0, t))
            } else if max > 0 {
                let head: String = t.0.chars().take(q.chars().count() + max).collect();
                distance(&q, &t.0, max).or_else(|| distance(&q, &head, max).map(|d| d + 1)).map(|d| (d + 1, t))
            } else {
                None
            }
        })
        .collect();
    hits.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.1.cmp(&a.1.1)));
    hits.into_iter().take(n).map(|(_, t)| t.clone()).collect()
}

async fn tags(app: &App) -> Vec<(String, i64)> {
    {
        let t = TAGS.lock().unwrap_or_else(|e| e.into_inner());
        if t.0.is_some_and(|at| at.elapsed() < TAGS_TTL) {
            return t.1.clone();
        }
    }
    let rows = app
        .db
        .all(
            "SELECT lower(tag) AS tag, COUNT(*) AS n FROM media_items m CROSS JOIN LATERAL jsonb_array_elements_text(COALESCE(NULLIF(m.tags, '')::jsonb, '[]'::jsonb)) AS tag \
             WHERE m.deleted_at IS NULL AND m.visibility='public' AND m.is_adult=false GROUP BY lower(tag) HAVING COUNT(*) >= 2 ORDER BY n DESC LIMIT 5000",
            &[],
        )
        .await;
    let list: Vec<(String, i64)> = rows.iter().filter_map(|r| Some((r.s("tag")?, r.i("n")?))).collect();
    *TAGS.lock().unwrap_or_else(|e| e.into_inner()) = (Some(Instant::now()), list.clone());
    list
}

/// Visibility clauses for a viewer (public, published, adult rule, blocks, hidden/muted).
async fn visible(req: &Req, q: &mut Sql, viewer: Option<i64>) -> Vec<String> {
    let (vid, _) = crate::media::viewer_keys(viewer);
    let vi = q.bind(vid);
    let mut c = vec!["m.deleted_at IS NULL".to_string(), format!("(m.visibility='public' OR m.user_id={vi})"), format!("(m.publish_at IS NULL OR m.publish_at <= now() OR m.user_id={vi})")];
    c.extend(crate::squeeze::hide_sql("m.id"));
    if !req.app.viewer_adult_allowed(viewer).await {
        c.push("m.is_adult=false".into());
    }
    if viewer.is_some() {
        c.push(format!("m.user_id NOT IN (SELECT blocked_id FROM user_blocks WHERE blocker_id={vi} AND kind <> 'restrict')"));
    }
    c.extend(super::hide::clauses(&req.app, q, viewer).await);
    c
}

/// GET /api/search/suggest?q= -> `{ titles, tags, people }` (a few of each).
pub async fn suggest(req: Req) -> R<Reply> {
    let raw = crate::util::cut(req.q("q").unwrap_or_default().trim(), 60).to_lowercase();
    if raw.chars().count() < 2 {
        return Ok(Reply::ok(json!({ "titles": [], "tags": [], "people": [] })));
    }
    let viewer = req.viewer().await;
    let mut q = Sql::new();
    let mut c = visible(&req, &mut q, viewer).await;
    let t = q.bind(raw.as_str());
    let like = q.bind(crate::routes::browse::like_escape(&raw));
    c.push(format!("(lower(m.title) LIKE {like} OR {t} <% lower(m.title))"));
    let sql = format!(
        "SELECT m.id, COALESCE(NULLIF(m.title, ''), 'Untitled') AS title, m.media_kind FROM media_items m WHERE {} \
         ORDER BY (lower(m.title) LIKE {like}) DESC, word_similarity({t}, lower(m.title)) DESC, m.views DESC LIMIT 6",
        c.join(" AND ")
    );
    let people_like = format!("{}%", raw.replace(['%', '_'], ""));
    let people_p = [people_like.into()];
    let (titles, people, all_tags) = tokio::join!(
        req.app.db.all(&sql, &q.params),
        req.app.db.all("SELECT username, display_name, avatar_path IS NOT NULL AS has_avatar, id FROM users WHERE public_profile AND (lower(username) LIKE $1 OR lower(display_name) LIKE $1) ORDER BY username LIMIT 4", &people_p),
        tags(&req.app)
    );
    let titles: Vec<Value> = titles
        .into_iter()
        .map(|mut r| {
            let id = r.i("id").unwrap_or(0);
            r["thumb_url"] = json!(format!("/api/media/{id}/thumb.webp?w=320"));
            r
        })
        .collect();
    let tags: Vec<Value> = match_tags(&all_tags, &raw, 5).into_iter().map(|(t, n)| json!({ "tag": t, "count": n })).collect();
    Ok(Reply::ok(json!({ "titles": titles, "tags": tags, "people": people })).header("Cache-Control", "private, max-age=30"))
}

/// Posts whose titles are close to `q` (a search that found nothing exact).
pub async fn fuzzy(req: &Req, viewer: Option<i64>, q_text: &str, limit: i64) -> Vec<Value> {
    let raw = q_text.trim().to_lowercase();
    if raw.chars().count() < 3 {
        return Vec::new();
    }
    let mut q = Sql::new();
    let (_, vtext) = crate::media::viewer_keys(viewer);
    let vt = q.bind(vtext);
    let mut c = visible(req, &mut q, viewer).await;
    let t = q.bind(raw.as_str());
    c.push(format!("word_similarity({t}, lower(m.title)) >= 0.45"));
    let (l, o) = (q.bind(limit), q.bind(0i64));
    let sql = crate::media::paged_sql(&crate::media::select_cols(&vt), &c.join(" AND "), &format!("word_similarity({t}, lower(m.title)) DESC, m.views DESC"), &l, &o);
    let mut rows = req.app.db.all(&sql, &q.params).await;
    let adult = req.app.viewer_adult_allowed(viewer).await;
    crate::media::finish_rows(req, &mut rows, adult).await;
    rows
}

/// The most common tags on a page of results, without the ones searched.
pub fn related_tags(rows: &[Value], exclude: &[String], n: usize) -> Vec<(String, usize)> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for r in rows {
        for t in crate::util::json_list(r.get("tags")).as_array().into_iter().flatten().filter_map(Value::as_str) {
            let t = t.to_lowercase();
            if !exclude.iter().any(|e| e.eq_ignore_ascii_case(&t)) {
                *counts.entry(t).or_default() += 1;
            }
        }
    }
    let mut v: Vec<(String, usize)> = counts.into_iter().filter(|(_, c)| *c >= 2).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    v.truncate(n);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_distance() {
        assert_eq!(distance("minecrft", "minecraft", 2), Some(1));
        assert_eq!(distance("kitten", "sitting", 3), Some(3));
        assert_eq!(distance("abc", "xyzxyz", 2), None);
    }

    #[test]
    fn tags_by_prefix_and_typo() {
        let all = vec![("minecraft".to_string(), 50), ("minecart".to_string(), 3), ("music".to_string(), 80), ("sonic".to_string(), 9)];
        assert_eq!(match_tags(&all, "mine", 5).iter().map(|t| t.0.as_str()).collect::<Vec<_>>(), vec!["minecraft", "minecart"]);
        assert_eq!(match_tags(&all, "minecrft", 5)[0].0, "minecraft");
        assert_eq!(match_tags(&all, "#Sonc", 5)[0].0, "sonic");
        assert!(match_tags(&all, "zz", 5).is_empty());
    }

    #[test]
    fn related_tags_skip_the_searched_ones() {
        let rows = vec![json!({ "tags": ["a", "b", "c"] }), json!({ "tags": ["a", "b"] }), json!({ "tags": "[\"b\", \"d\"]" })];
        assert_eq!(related_tags(&rows, &["a".into()], 5), vec![("b".to_string(), 3)]);
    }
}
