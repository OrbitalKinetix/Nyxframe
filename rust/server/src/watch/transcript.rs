//! The interactive transcript (the auto captions' text, line by line, beside
//! the player: the current line follows playback, a click seeks, "find in
//! this video" marks every match on the seek bar) and English captions
//! translated from other languages, made only when someone asks.

use crate::app::App;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};

fn access_qs(req: &Req) -> String {
    req.q("access").map(|a| format!("?access={a}")).unwrap_or_default()
}

/// GET /api/media/{media_id}/transcript -> `{ language, label, segments: [{start, end, text}] }`.
pub async fn get(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    let (_, public) = crate::serve::hls_access(&req, id).await?;
    let row = req.app.db.opt("SELECT status, language, segments FROM media_transcripts WHERE media_id=$1", &[id.into()]).await;
    let (status, lang, segs) = match &row {
        Some(r) => (r.s("status").unwrap_or_default(), r.s("language"), r["segments"].clone()),
        None => ("none".into(), None, json!([])),
    };
    let label = lang.as_deref().map(nyxframe_ml::whisper::language_name);
    let cc = if public { "public, max-age=600" } else { "private, max-age=600" };
    Ok(Reply::ok(json!({ "status": status, "language": lang, "label": label, "segments": if segs.is_array() { segs } else { json!([]) } })).header("Cache-Control", cc))
}

/// Playback extras: whether English captions can be (or were) made.
pub async fn translation_info(app: &App, id: i64, item: &Value, qs: &str) -> Value {
    let Some(r) = app.db.opt("SELECT language, translation_status FROM media_transcripts WHERE media_id=$1 AND status='done'", &[id.into()]).await else { return Value::Null };
    let Some(lang) = r.s("language").filter(|l| l != "en") else { return Value::Null };
    let path = crate::extras::translated_vtt_path(app, id, item);
    let ready = crate::util::blocking(|| std::fs::metadata(&path).is_ok_and(|m| m.len() > 0));
    let status = if ready {
        "ready".to_string()
    } else if crate::localai::translation_queued(id) {
        "queued".to_string()
    } else {
        r.s("translation_status").filter(|s| s == "failed").unwrap_or_else(|| "available".into())
    };
    let mut v = json!({ "from": lang, "from_label": nyxframe_ml::whisper::language_name(&lang), "status": status, "label": "English (translated)" });
    if ready {
        v["vtt_url"] = json!(format!("/api/media/{id}/captions/translated.vtt{qs}"));
    }
    v
}

/// POST /api/media/{media_id}/captions/translate: queues the translation.
pub async fn request(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = super::media_id(&req)?;
    let (item, _) = crate::serve::hls_access(&req, id).await?;
    req.app.rate_check(&format!("translate:{}", crate::app::uid(&user)), 10, 3600).await?;
    let info = translation_info(&req.app, id, &item, &access_qs(&req)).await;
    match info.s("status").as_deref() {
        None => Err(Reply::err(400, "This video has no captions in another language yet.")),
        Some("ready") | Some("queued") => Ok(Reply::ok(info)),
        _ => {
            if !crate::localai::want_translation(id) {
                return Err(Reply::err(503, "Lots of translations are waiting. Try again in a while."));
            }
            let _ = req.app.db.exec("UPDATE media_transcripts SET translation_status='queued' WHERE media_id=$1", &[id.into()]).await;
            let mut v = info;
            v["status"] = json!("queued");
            Ok(Reply::ok(v))
        }
    }
}

/// GET /api/media/{media_id}/captions/translated.vtt.
pub async fn vtt(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    let (item, public) = crate::serve::hls_access(&req, id).await?;
    let path = crate::extras::translated_vtt_path(&req.app, id, &item);
    if !crate::util::blocking(|| std::fs::metadata(&path).is_ok()) {
        return Err(Reply::err(404, "No translated captions for this video yet."));
    }
    let cc = if public { "public, max-age=86400" } else { "private, max-age=86400" };
    crate::serve::file_reply(&req, &path, "text/vtt; charset=utf-8", &[("Cache-Control", cc.to_string())], false).await
}
