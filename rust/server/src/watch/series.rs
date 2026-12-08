//! Series & episodes. The order keeper (`tidy.rs`) already finds series
//! (each playlist/channel import, and "Part 2" / "S1E3" / "2/5" titles of
//! one uploader); [`sync`] keeps them as `series` rows so videos get an
//! episode list, "Next episode" and binge mode. A creator can rename their
//! series (it then stays as they left it).

use crate::app::{App, AppRef, uid};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

static LAST: Mutex<u64> = Mutex::new(0);

/// Saves what the order keeper found (only when it changed since last time).
pub(crate) async fn sync(app: &AppRef, groups: &[crate::tidy::Group]) {
    if !app.db.table_exists("series").await {
        return;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for g in groups {
        (&g.key, &g.title, &g.ids).hash(&mut h);
    }
    let sum = h.finish();
    if *LAST.lock().unwrap_or_else(|e| e.into_inner()) == sum {
        return;
    }
    let db = &app.db;
    let mut kept = 0usize;
    for g in groups.iter().filter(|g| g.ids.len() >= 2 && g.user_id > 0) {
        let title = crate::util::cut(if g.title.trim().is_empty() { "Series" } else { g.title.trim() }, 120);
        let Some(row) = db
            .opt(
                "INSERT INTO series (user_id, title, source, auto_key) VALUES ($1, $2, 'auto', $3) \
                 ON CONFLICT (user_id, auto_key) WHERE auto_key IS NOT NULL DO UPDATE SET title = CASE WHEN series.source='manual' THEN series.title ELSE EXCLUDED.title END, updated_at=now() \
                 RETURNING id, source",
                &[g.user_id.into(), title.into(), g.key.clone().into()],
            )
            .await
        else {
            continue;
        };
        let sid = row.i("id").unwrap_or(0);
        let ids = P::IntArray(g.ids.clone());
        let _ = db
            .transaction(&[
                ("DELETE FROM series_items WHERE media_id = ANY($1) AND series_id <> $2", vec![ids.clone(), sid.into()]),
                ("DELETE FROM series_items WHERE series_id = $2 AND NOT (media_id = ANY($1))", vec![ids.clone(), sid.into()]),
                (
                    "INSERT INTO series_items (series_id, media_id, season, episode) SELECT $2, o.id, 1, o.ord FROM unnest($1::bigint[]) WITH ORDINALITY AS o(id, ord) \
                     ON CONFLICT (series_id, media_id) DO UPDATE SET episode = EXCLUDED.episode",
                    vec![ids, sid.into()],
                ),
            ])
            .await;
        kept += 1;
    }
    let _ = db.exec("DELETE FROM series s WHERE s.source='auto' AND (SELECT COUNT(*) FROM series_items i WHERE i.series_id=s.id) < 2", &[]).await;
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = sum;
    println!("[nyxframe] series: {kept} kept in step with the order keeper");
}

/// The series a video is in: `{ id, title, episode, count, prev, next }`
/// (ids of the neighbouring episodes), or null.
pub async fn for_media(app: &App, media: i64) -> Value {
    let rows = app
        .db
        .all(
            "SELECT s.id, s.title, i.media_id, i.season, i.episode, (SELECT COUNT(*) FROM series_items c WHERE c.series_id=s.id) AS n FROM series_items me \
             JOIN series s ON s.id=me.series_id JOIN series_items i ON i.series_id=s.id JOIN media_items m ON m.id=i.media_id AND m.deleted_at IS NULL \
             WHERE me.media_id=$1 ORDER BY i.season, i.episode",
            &[media.into()],
        )
        .await;
    let Some(pos) = rows.iter().position(|r| r.i("media_id") == Some(media)) else { return Value::Null };
    let r = &rows[pos];
    json!({
        "id": r.i("id"), "title": r.s("title"), "episode": pos + 1, "count": rows.len(),
        "prev": pos.checked_sub(1).and_then(|p| rows.get(p)).and_then(|x| x.i("media_id")),
        "next": rows.get(pos + 1).and_then(|x| x.i("media_id")),
    })
}

/// Series + its episodes as cards for the viewer.
pub async fn detail(req: &Req, sid: i64, viewer: Option<i64>) -> Option<(Value, Vec<Value>)> {
    let s = req.app.db.opt("SELECT s.id, s.title, s.user_id, s.source, u.username, u.display_name FROM series s JOIN users u ON u.id=s.user_id WHERE s.id=$1", &[sid.into()]).await?;
    let ids: Vec<i64> = req.app.db.all("SELECT media_id FROM series_items WHERE series_id=$1 ORDER BY season, episode", &[sid.into()]).await.iter().filter_map(|r| r.i("media_id")).collect();
    let list = ids.clone();
    let mut rows = crate::media::fetch_feed_unfiltered(req, viewer, move |q| Some(format!("m.id = ANY({})", q.bind(P::IntArray(list)))), "m.id", 500, 0).await.unwrap_or_default();
    rows.sort_by_key(|r| ids.iter().position(|i| Some(*i) == r.i("id")).unwrap_or(usize::MAX));
    if rows.is_empty() {
        return None;
    }
    Some((s, rows))
}

/// GET /api/series/{series_id}.
pub async fn api(req: Req) -> R<Reply> {
    let sid = req.pi("series_id").ok_or_else(|| Reply::err(404, "No such series."))?;
    let viewer = req.viewer().await;
    let (s, rows) = detail(&req, sid, viewer).await.ok_or_else(|| Reply::err(404, "No such series."))?;
    Ok(Reply::ok(json!({ "series": s, "media": rows })))
}

/// GET /api/media/{media_id}/series.
pub async fn of_media(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    let viewer = req.viewer().await;
    let item = crate::media::fetch_by_id(&req, id, viewer).await;
    crate::media::ensure_visible(&req, item.as_ref(), viewer).await?;
    Ok(Reply::ok(json!({ "series": for_media(&req.app, id).await })))
}

/// PATCH /api/series/{series_id} `{ title }` (its creator).
pub async fn rename(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let sid = req.pi("series_id").ok_or_else(|| Reply::err(404, "No such series."))?;
    let title = crate::util::cut(req.js("title").unwrap_or_default().trim(), 120);
    if title.is_empty() {
        return Err(Reply::err(400, "Give the series a title."));
    }
    let n = req.app.db.exec("UPDATE series SET title=$3, source='manual', updated_at=now() WHERE id=$1 AND user_id=$2", &[sid.into(), uid(&user).into(), title.into()]).await.unwrap_or(0);
    if n == 0 {
        return Err(Reply::err(404, "No such series of yours."));
    }
    Ok(Reply::ok(json!({ "saved": true })))
}
