//! Handoff: "Continue on…" sends the video you're watching, at the second
//! you're at, to another of your signed-in devices. A device with its sync
//! stream open gets it at once; one that isn't listening picks it up the
//! next time it asks (`GET /api/me/handoff`) within two minutes.

use crate::app::uid;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const KEEP: Duration = Duration::from_secs(120);

struct Pending {
    target: String,
    data: Value,
    at: Instant,
}

static PENDING: LazyLock<Mutex<HashMap<i64, Vec<Pending>>>> = LazyLock::new(Default::default);

/// POST /api/me/handoff `{ media_id, t, device }` (device = the id from
/// /api/me/sessions). Only to your own devices, only posts you can see.
pub async fn send(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if super::off("handoff") {
        return Err(Reply::err(503, "Handoff is switched off right now."));
    }
    req.app.rate_check(&format!("handoff:{id}"), 30, 600).await?;
    let media = req.ji("media_id").ok_or_else(|| Reply::err(400, "Which video?"))?;
    let t = req.json.get("t").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 86_400.0 * 2.0);
    crate::guard::post(&req, media, Some(id)).await?;
    let short = req.js("device").unwrap_or_default();
    if short.len() < 16 || !short.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Reply::err(400, "Pick a device."));
    }
    let target = req
        .app
        .db
        .opt("SELECT sid_hash FROM user_sessions WHERE user_id=$1 AND sid_hash LIKE $2 || '%' AND revoked_at IS NULL LIMIT 1", &[id.into(), short.as_str().into()])
        .await
        .and_then(|r| crate::db::J::s(&r, "sid_hash"))
        .ok_or_else(|| Reply::err(404, "That device is signed out."))?;
    let from = super::sessions::device_label(req.header("x-nyx-client"), req.header("user-agent").unwrap_or("")).0;
    let data = json!({ "media_id": media, "t": (t * 10.0).round() / 10.0, "from": from, "profile": crate::watch::profile_hint() });
    super::hub::emit_to(id, &target, "handoff", data.clone());
    let live = super::hub::online(id).contains(&target);
    {
        let mut m = PENDING.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 2000 {
            m.retain(|_, v| v.iter().any(|p| p.at.elapsed() < KEEP));
        }
        let list = m.entry(id).or_default();
        list.retain(|p| p.at.elapsed() < KEEP && p.target != target);
        list.push(Pending { target, data, at: Instant::now() });
    }
    Ok(Reply::ok(json!({ "sent": true, "live": live })))
}

/// GET /api/me/handoff: a video another device sent here (once), or `{}`.
pub async fn take(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let Some(me) = super::sessions::current(&req) else { return Ok(Reply::ok(json!({}))) };
    let mut m = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(list) = m.get_mut(&uid(&user)) else { return Ok(Reply::ok(json!({}))) };
    list.retain(|p| p.at.elapsed() < KEEP);
    let found = list.iter().position(|p| p.target == me).map(|i| list.remove(i));
    Ok(Reply::ok(found.map(|p| p.data).unwrap_or_else(|| json!({}))).header("Cache-Control", "private, no-store"))
}
