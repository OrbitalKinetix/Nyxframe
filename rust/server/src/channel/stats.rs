//! Channel stats and the upload calendar, worked out nightly for channels
//! that show them (never while a page loads): views and likes on public
//! posts, hours watched (from the replay heatmap: each of its 100 bins is a
//! hundredth of the video watched once), the five most used tags, and posts
//! per day over the last year.

use crate::app::AppRef;
use crate::db::J;
use serde_json::{Value, json};

/// Recomputes the stats of every channel that shows them (a few at a time).
pub async fn sweep(app: AppRef) -> Option<Value> {
    if !super::ready() {
        return None;
    }
    let due = app
        .db
        .all(
            "SELECT u.id FROM users u LEFT JOIN channel_stats s ON s.user_id=u.id \
             WHERE (u.channel->>'show_stats' = 'true' OR u.channel->>'show_calendar' = 'true') \
               AND (s.computed_at IS NULL OR s.computed_at < now() - interval '20 hours') ORDER BY s.computed_at NULLS FIRST LIMIT 25",
            &[],
        )
        .await;
    let mut n = 0;
    for r in due {
        let Some(id) = r.i("id") else { continue };
        compute(&app, id).await;
        n += 1;
        // Spread the work: other queries go first.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    (n > 0).then(|| json!({ "channels": n }))
}

pub async fn compute(app: &AppRef, user: i64) {
    let p = [user.into()];
    let (totals, hours, tags, days) = tokio::join!(
        app.db.opt(
            "SELECT COALESCE(SUM(m.views), 0)::bigint AS views, (SELECT COUNT(*) FROM media_likes ml JOIN media_items mm ON mm.id=ml.media_id WHERE mm.user_id=$1 AND mm.deleted_at IS NULL AND mm.visibility='public')::bigint AS likes \
             FROM media_items m WHERE m.user_id=$1 AND m.deleted_at IS NULL AND m.visibility='public'",
            &p
        ),
        app.db.opt(
            "SELECT COALESCE(SUM((SELECT SUM(b) FROM unnest(h.bins) b) * m.duration_seconds / 100.0), 0) / 3600.0 AS hours \
             FROM media_watch_heat h JOIN media_items m ON m.id=h.media_id WHERE m.user_id=$1 AND m.deleted_at IS NULL AND m.duration_seconds > 0",
            &p
        ),
        app.db.all(
            "SELECT lower(trim(t)) AS tag, COUNT(*) AS n FROM media_items m, unnest(string_to_array(m.tags::text, ',')) t \
             WHERE m.user_id=$1 AND m.deleted_at IS NULL AND m.visibility='public' AND length(trim(t)) > 0 GROUP BY 1 ORDER BY n DESC LIMIT 5",
            &p
        ),
        app.db.all(
            "SELECT to_char(created_at::date, 'YYYY-MM-DD') AS d, COUNT(*) AS n FROM media_items WHERE user_id=$1 AND deleted_at IS NULL AND visibility='public' \
             AND created_at > now() - interval '371 days' GROUP BY 1",
            &p
        )
    );
    let views = totals.as_ref().and_then(|r| r.i("views")).unwrap_or(0);
    let likes = totals.as_ref().and_then(|r| r.i("likes")).unwrap_or(0);
    let hours = hours.and_then(|r| r.f("hours")).unwrap_or(0.0);
    let tags: Vec<Value> = tags.iter().map(|r| json!({ "tag": r.s("tag").unwrap_or_default().trim_matches(['"', '[', ']', ' ']), "n": r.i("n") })).collect();
    let cal: serde_json::Map<String, Value> = days.iter().filter_map(|r| Some((r.s("d")?, json!(r.i("n").unwrap_or(0))))).collect();
    let _ = app
        .db
        .exec(
            "INSERT INTO channel_stats (user_id, views, likes, watch_hours, top_tags, calendar, computed_at) VALUES ($1, $2, $3, $4, $5, $6, now()) \
             ON CONFLICT (user_id) DO UPDATE SET views=EXCLUDED.views, likes=EXCLUDED.likes, watch_hours=EXCLUDED.watch_hours, top_tags=EXCLUDED.top_tags, calendar=EXCLUDED.calendar, computed_at=now()",
            &[user.into(), views.into(), likes.into(), hours.into(), crate::db::P::Json(json!(tags)), crate::db::P::Json(Value::Object(cal))],
        )
        .await;
}

/// The stored stats (or nulls until the first nightly pass).
pub async fn read(app: &crate::app::App, user: i64) -> Value {
    match app.db.opt("SELECT views, likes, watch_hours, top_tags, calendar, computed_at FROM channel_stats WHERE user_id=$1", &[user.into()]).await {
        Some(r) => json!({
            "views": r.i("views"),
            "likes": r.i("likes"),
            "watch_hours": (r.f("watch_hours").unwrap_or(0.0) * 10.0).round() / 10.0,
            "top_tags": crate::util::json_list(r.get("top_tags")),
            "calendar": crate::util::json_obj(r.get("calendar")),
            "computed_at": r["computed_at"],
        }),
        None => json!({ "pending": true, "calendar": {} }),
    }
}
