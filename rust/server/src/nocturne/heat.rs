//! Replay heatmap: viewing sessions report which slices of a video they
//! played (`nyxframe_player::heat`); the totals come back with the
//! player's extras and are drawn above the seek bar.

use crate::app::App;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media::{ensure_visible, fetch_by_id};
use nyxframe_player::heat;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// A viewer's session reports for one video are merged at most this often
/// (a long watch sends in parts; a reload doesn't double count).
const REPORT_EVERY: Duration = Duration::from_secs(60);

static LAST_REPORT: LazyLock<Mutex<HashMap<(i64, String), Instant>>> = LazyLock::new(Default::default);

fn throttled(media: i64, key: &str) -> bool {
    let mut m = LAST_REPORT.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if m.len() > 20_000 {
        m.retain(|_, t| now.duration_since(*t) < REPORT_EVERY);
    }
    match m.get(&(media, key.to_string())) {
        Some(t) if now.duration_since(*t) < REPORT_EVERY => true,
        _ => {
            m.insert((media, key.to_string()), now);
            false
        }
    }
}

/// POST /api/media/:id/heat `{ bins: [100 small numbers], first }`: one
/// session's part (`first: false` for its later parts). Signed out is fine (keyed by IP like views).
pub async fn report(req: Req) -> R<Reply> {
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))?;
    let bins: Vec<i64> = req.json.get("bins").and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_i64().unwrap_or(0)).collect()).unwrap_or_default();
    let bins = heat::sanitize(&bins).ok_or_else(|| Reply::err(400, format!("bins must be {} numbers.", heat::BINS)))?;
    let viewer = req.viewer().await;
    let item = fetch_by_id(&req, id, viewer).await;
    ensure_visible(&req, item.as_ref(), viewer).await?;
    if item.as_ref().and_then(|i| i.s("media_kind")).as_deref() != Some("video") {
        return Err(Reply::err(400, "Only videos have a heatmap."));
    }
    // A long watch sends in parts; only the first part counts as a session.
    let first: i64 = if req.json.get("first").is_none_or(|v| v.as_bool() != Some(false)) { 1 } else { 0 };
    let key = super::viewer_key(&req, viewer);
    if throttled(id, &key) {
        return Ok(Reply::ok(json!({ "saved": false })));
    }
    req.app.rate_check(&format!("heat:{}", req.client_ip), 600, 3600).await?;
    req.app
        .db
        .exec(
            "INSERT INTO media_watch_heat (media_id, bins, sessions) VALUES ($1, $2, $3) \
             ON CONFLICT (media_id) DO UPDATE SET \
               bins = (SELECT array_agg(COALESCE(a, 0) + COALESCE(b, 0) ORDER BY i) FROM unnest(media_watch_heat.bins, EXCLUDED.bins) WITH ORDINALITY AS t(a, b, i)), \
               sessions = media_watch_heat.sessions + EXCLUDED.sessions, updated_at = now()",
            &[id.into(), crate::db::P::IntArray(bins), first.into()],
        )
        .await
        .map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "saved": true })))
}

/// `{ values: [100 x 0..1], peak, sessions }` once enough people watched,
/// else null.
pub async fn load(app: &App, id: i64) -> Value {
    let Some(row) = app.db.opt("SELECT bins, sessions FROM media_watch_heat WHERE media_id=$1", &[id.into()]).await else { return Value::Null };
    let totals: Vec<i64> = row["bins"].as_array().map(|a| a.iter().map(|v| v.as_i64().unwrap_or(0)).collect()).unwrap_or_default();
    let sessions = row.i("sessions").unwrap_or(0);
    match heat::normalize(&totals, sessions) {
        Some(values) => json!({ "values": values, "peak": heat::peak(&values), "sessions": sessions }),
        None => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn throttle_per_viewer_and_video() {
        assert!(!throttled(-1, "ip:a"));
        assert!(throttled(-1, "ip:a"));
        assert!(!throttled(-1, "ip:b"));
        assert!(!throttled(-2, "ip:a"));
    }
}
