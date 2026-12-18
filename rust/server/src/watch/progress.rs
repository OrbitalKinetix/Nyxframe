//! Watch progress per profile, watched marks and the batch lookup that
//! paints progress bars on every card.
//!
//! A video counts as watched at 95% (or its last 10 s): its resume point is
//! dropped and a `media_watched` mark is kept, so cards show it finished
//! (dimmed) and "Hide watched" can leave it out.

use crate::app::App;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Map, Value, json};

/// Saves (or clears) a resume point; marks the video watched at the end.
/// With `at` (unix seconds, a position recorded on a device that was
/// offline) it only lands when nothing newer was saved since, and
/// never brings back a video finished after that moment. Newest wins.
pub async fn save_at(app: &App, user: i64, profile: i64, media: i64, pos: f64, dur: Option<f64>, at: Option<i64>) -> Value {
    let db = &app.db;
    if let Some(t) = at {
        let newer = db
            .opt(
                "SELECT 1 AS x FROM media_watch_progress WHERE user_id=$1 AND profile_id=$2 AND media_id=$3 AND updated_at > to_timestamp($4)::timestamp \
                 UNION ALL SELECT 1 FROM media_watched WHERE user_id=$1 AND profile_id=$2 AND media_id=$3 AND finished_at > to_timestamp($4)::timestamp LIMIT 1",
                &[user.into(), profile.into(), media.into(), (t as f64).into()],
            )
            .await;
        if newer.is_some() {
            return json!({ "saved": false, "stale": true });
        }
    }
    let finished = dur.is_some_and(|d| d > 0.0 && nyxframe_player::policy::finished(pos, d));
    if pos < 5.0 || finished {
        let _ = db.exec("DELETE FROM media_watch_progress WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &[user.into(), profile.into(), media.into()]).await;
        if finished {
            let _ = db
                .exec(
                    "INSERT INTO media_watched (user_id, profile_id, media_id) VALUES ($1, $2, $3) ON CONFLICT (user_id, profile_id, media_id) DO UPDATE SET finished_at=now()",
                    &[user.into(), profile.into(), media.into()],
                )
                .await;
        }
        return json!({ "saved": false, "cleared": true, "watched": finished });
    }
    let _ = db
        .exec(
            "INSERT INTO media_watch_progress (user_id, profile_id, media_id, position_seconds, duration_seconds, updated_at) VALUES ($1, $2, $3, $4, $5, now()) \
             ON CONFLICT (user_id, profile_id, media_id) DO UPDATE SET position_seconds=EXCLUDED.position_seconds, duration_seconds=EXCLUDED.duration_seconds, updated_at=now()",
            &[user.into(), profile.into(), media.into(), pos.into(), dur.into()],
        )
        .await;
    json!({ "saved": true })
}

/// (resume point, watched before) for the watch page.
pub async fn resume(app: &App, user: i64, profile: i64, media: i64) -> (f64, bool) {
    let p = [user.into(), profile.into(), media.into()];
    let (pos, watched) = tokio::join!(
        app.db.opt("SELECT position_seconds FROM media_watch_progress WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &p),
        app.db.opt("SELECT 1 AS x FROM media_watched WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &p)
    );
    (pos.and_then(|r| r.f("position_seconds")).unwrap_or(0.0), watched.is_some())
}

/// GET /api/me/progress?ids=1,2,3 -> `{ "1": 0.42, "2": 1 }` (1 = watched).
/// One query for a whole page of cards; ids nobody started are left out.
pub async fn batch(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let ids = super::ids_param(&req.q("ids").unwrap_or_default(), 120);
    if ids.is_empty() {
        return Ok(Reply::ok(json!({})));
    }
    let rows = req
        .app
        .db
        .all(
            "SELECT media_id, LEAST(position_seconds / NULLIF(duration_seconds, 0), 0.99)::float8 AS f FROM media_watch_progress WHERE user_id=$1 AND profile_id=$2 AND media_id = ANY($3) \
             UNION ALL SELECT media_id, 1.0::float8 AS f FROM media_watched WHERE user_id=$1 AND profile_id=$2 AND media_id = ANY($3)",
            &[uid.into(), prof.id.into(), P::IntArray(ids)],
        )
        .await;
    let mut out = Map::new();
    for r in rows {
        let (Some(id), Some(f)) = (r.i("media_id"), r.f("f")) else { continue };
        let k = id.to_string();
        // Watched wins over an old resume point.
        let cur = out.get(&k).and_then(Value::as_f64).unwrap_or(0.0);
        if f > cur {
            out.insert(k, json!((f * 100.0).round() / 100.0));
        }
    }
    Ok(Reply::ok(Value::Object(out)).header("Cache-Control", "private, no-store"))
}

/// POST /api/media/{media_id}/watched `{ undo? }`: mark watched / not watched by hand.
pub async fn mark(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let id = super::media_id(&req)?;
    let p = [uid.into(), prof.id.into(), id.into()];
    if req.jb("undo") {
        let _ = req.app.db.exec("DELETE FROM media_watched WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &p).await;
    } else {
        let _ = req.app.db.exec("INSERT INTO media_watched (user_id, profile_id, media_id) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING", &p).await;
        let _ = req.app.db.exec("DELETE FROM media_watch_progress WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &p).await;
    }
    Ok(Reply::ok(json!({ "watched": !req.jb("undo") })))
}

/// SQL clause: not watched by this profile (Browse "Hide watched").
pub fn unwatched_clause(q: &mut crate::db::Sql, user: i64, profile: i64) -> String {
    let (u, p) = (q.bind(user), q.bind(profile));
    format!("NOT EXISTS (SELECT 1 FROM media_watched w WHERE w.media_id=m.id AND w.user_id={u} AND w.profile_id={p})")
}

/// Video length filter values: (min, max) seconds.
pub fn length_range(v: &str) -> Option<(f64, f64)> {
    match v {
        "short" => Some((0.0, 60.0)),
        "medium" => Some((60.0, 300.0)),
        "long" => Some((300.0, 1200.0)),
        "xl" => Some((1200.0, 1e9)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lengths() {
        assert_eq!(super::length_range("short"), Some((0.0, 60.0)));
        assert!(super::length_range("nope").is_none());
    }
}
