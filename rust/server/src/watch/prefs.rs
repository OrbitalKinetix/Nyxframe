//! Player choices remembered per creator: the speed, quality and captions
//! someone picks while watching a creator come back on that creator's
//! other videos (per profile). The player reads them from the playback
//! extras and writes them back (debounced) when they change.

use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

const QUALITIES: &[&str] = &["auto", "2160p", "1440p", "1080p", "720p", "480p", "360p", "240p", "original"];

pub async fn load(app: &crate::app::App, user: i64, profile: i64, creator: i64) -> Value {
    match app.db.opt("SELECT speed, quality, captions FROM creator_prefs WHERE user_id=$1 AND profile_id=$2 AND creator_id=$3", &[user.into(), profile.into(), creator.into()]).await {
        Some(r) => json!({ "speed": r.f("speed"), "quality": r.s("quality"), "captions": r.get("captions").filter(|v| !v.is_null()).map(|_| r.b("captions")) }),
        None => Value::Null,
    }
}

/// POST /api/me/creator-prefs/{creator_id} `{ speed?, quality?, captions? }`
/// (each field kept when left out; null clears it).
pub async fn save(req: Req) -> R<Reply> {
    let (_, uid, prof) = super::who(&req).await?;
    let cid = req.pi("creator_id").filter(|c| *c > 0).ok_or_else(|| Reply::err(404, "No such creator."))?;
    let j = &req.json;
    let speed = j.get("speed").and_then(Value::as_f64).filter(|s| nyxframe_player::policy::SPEEDS.iter().any(|x| (x - s).abs() < 1e-9));
    let quality = j.get("quality").and_then(Value::as_str).map(str::to_lowercase).filter(|q| QUALITIES.contains(&q.as_str()));
    let captions = j.get("captions").and_then(Value::as_bool);
    let keep = |k: &str| j.get(k).is_none();
    req.app
        .db
        .exec(
            "INSERT INTO creator_prefs (user_id, profile_id, creator_id, speed, quality, captions) SELECT $1, $2, $3, $4, $5, $6 WHERE EXISTS (SELECT 1 FROM users WHERE id=$3) \
             ON CONFLICT (user_id, profile_id, creator_id) DO UPDATE SET \
               speed = CASE WHEN $7 THEN creator_prefs.speed ELSE EXCLUDED.speed END, \
               quality = CASE WHEN $8 THEN creator_prefs.quality ELSE EXCLUDED.quality END, \
               captions = CASE WHEN $9 THEN creator_prefs.captions ELSE EXCLUDED.captions END, updated_at = now()",
            &[uid.into(), prof.id.into(), cid.into(), speed.into(), quality.into(), captions.into(), keep("speed").into(), keep("quality").into(), keep("captions").into()],
        )
        .await
        .map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "saved": true })))
}
