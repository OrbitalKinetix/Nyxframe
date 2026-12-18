//! Which device keeps which offline video. Each device reports its own list
//! (the iPhone app and the website's offline library); any device can see
//! them all and ask one to delete a copy, which it does the next time it
//! reports (at once when its sync stream is open).

use crate::app::uid;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_ITEMS: usize = 500;

/// PUT /api/me/downloads `{ items: [{ media_id, quality, bytes }] }`: this
/// device's whole list. Answers `{ remove: [media ids] }` it was asked to delete.
pub async fn report(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if super::off("device_downloads") {
        return Ok(Reply::ok(json!({ "remove": [] })));
    }
    let Some(me) = super::sessions::current(&req) else { return Ok(Reply::ok(json!({ "remove": [] }))) };
    req.app.rate_check(&format!("dl-report:{id}"), 120, 3600).await?;
    let items: Vec<(i64, String, i64)> = req
        .json
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_ITEMS)
        .filter_map(|v| Some((v.i("media_id")?, crate::util::cut(&v.s("quality").unwrap_or_default(), 24), v.i("bytes").unwrap_or(0).clamp(0, 1 << 40))))
        .collect();
    let db = &req.app.db;
    let wanted_gone = db.all("SELECT media_id FROM device_downloads WHERE sid_hash=$1 AND remove_requested", &[me.as_str().into()]).await;
    let ids: Vec<i64> = items.iter().map(|i| i.0).collect();
    let _ = db.exec("DELETE FROM device_downloads WHERE sid_hash=$1 AND NOT (media_id = ANY($2))", &[me.as_str().into(), P::IntArray(ids.clone())]).await;
    for (m, q, b) in &items {
        let _ = db
            .exec(
                "INSERT INTO device_downloads (sid_hash, user_id, media_id, quality, bytes) VALUES ($1, $2, $3, $4, $5) \
                 ON CONFLICT (sid_hash, media_id) DO UPDATE SET quality=EXCLUDED.quality, bytes=EXCLUDED.bytes, updated_at=now()",
                &[me.as_str().into(), id.into(), (*m).into(), q.as_str().into(), (*b).into()],
            )
            .await;
    }
    let remove: Vec<i64> = wanted_gone.iter().filter_map(|r| r.i("media_id")).filter(|m| ids.contains(m)).collect();
    Ok(Reply::ok(json!({ "remove": remove })))
}

/// GET /api/me/downloads -> `{ devices: [{ id, device, kind, current, total_bytes, items: [...] }] }`.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if super::off("device_downloads") {
        return Ok(Reply::ok(json!({ "devices": [] })));
    }
    let me = super::sessions::current(&req);
    let rows = req
        .app
        .db
        .all(
            "SELECT d.sid_hash, s.device, s.kind, d.media_id, d.quality, d.bytes, d.remove_requested, m.title \
             FROM device_downloads d JOIN user_sessions s ON s.sid_hash=d.sid_hash AND s.revoked_at IS NULL \
             LEFT JOIN media_items m ON m.id=d.media_id WHERE d.user_id=$1 ORDER BY s.last_seen_at DESC, d.updated_at DESC LIMIT 2000",
            &[id.into()],
        )
        .await;
    let mut by: BTreeMap<String, Value> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for r in &rows {
        let h = r.s("sid_hash").unwrap_or_default();
        let e = by.entry(h.clone()).or_insert_with(|| {
            order.push(h.clone());
            json!({ "id": &h[..h.len().min(16)], "device": r.s("device").unwrap_or_else(|| "A device".into()), "kind": r.s("kind"), "current": me.as_deref() == Some(h.as_str()), "total_bytes": 0, "items": [] })
        });
        let b = r.i("bytes").unwrap_or(0);
        e["total_bytes"] = json!(e.i("total_bytes").unwrap_or(0) + b);
        if let Some(a) = e["items"].as_array_mut() {
            a.push(json!({ "media_id": r.i("media_id"), "title": r.s("title").unwrap_or_else(|| "Removed post".into()), "quality": r.s("quality"), "bytes": b, "removing": r.b("remove_requested") }));
        }
    }
    let devices: Vec<Value> = order.iter().filter_map(|h| by.remove(h)).collect();
    Ok(Reply::ok(json!({ "devices": devices })).header("Cache-Control", "private, no-store"))
}

/// POST /api/me/downloads/remove `{ device, media_id? }` (no media_id = all).
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    let short = req.js("device").unwrap_or_default();
    if short.len() < 16 || !short.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Reply::err(400, "Pick a device."));
    }
    let media = req.ji("media_id");
    let rows = req
        .app
        .db
        .all(
            "UPDATE device_downloads SET remove_requested=true WHERE user_id=$1 AND sid_hash LIKE $2 || '%' AND ($3::bigint IS NULL OR media_id=$3) RETURNING sid_hash",
            &[id.into(), short.as_str().into(), media.into()],
        )
        .await;
    if let Some(h) = rows.first().and_then(|r| r.s("sid_hash")) {
        super::hub::emit_to(id, &h, "downloads", json!({ "remove": true }));
    }
    Ok(Reply::ok(json!({ "requested": rows.len() })))
}
