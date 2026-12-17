//! Upload extras: saved upload details (drafts), sending a file from a phone
//! to the account signed in on a computer (handoff), and trim / rotate
//! applied while a video or picture is being processed.

use crate::app::uid;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use crate::media_files::{self as mf, file_size};
use serde_json::{Value, json};

// ---- drafts -------------------------------------------------------------------------------------------

const MAX_DRAFTS: i64 = 50;

/// GET /api/upload/drafts: your saved upload details, newest first.
pub async fn drafts(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let rows = req
        .app
        .db
        .all("SELECT id, name, fields, updated_at FROM upload_drafts WHERE user_id=$1 ORDER BY updated_at DESC LIMIT 50", &[uid(&user).into()])
        .await;
    Ok(Reply::ok(json!({ "drafts": rows })))
}

/// POST /api/upload/drafts {name, fields, id?}: save (or overwrite) a set of details.
pub async fn save_draft(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    req.app.rate_check(&format!("upload-drafts:{u}"), 120, 3600).await?;
    let name = nyxframe_forms::clean_title(&req.js("name").unwrap_or_default());
    let name = if name.is_empty() { "Draft".to_string() } else { crate::util::cut(&name, 80) };
    let fields = req.json.get("fields").cloned().filter(Value::is_object).ok_or_else(|| Reply::err(400, "fields must be an object."))?;
    if fields.to_string().len() > 32 * 1024 {
        return Err(Reply::err(413, "Those details are too long to save."));
    }
    if let Some(id) = req.json.get("id").and_then(Value::as_i64) {
        let n = req
            .app
            .db
            .exec("UPDATE upload_drafts SET name=$3, fields=$4, updated_at=now() WHERE id=$1 AND user_id=$2", &[id.into(), u.into(), name.as_str().into(), P::Json(fields)])
            .await
            .unwrap_or(0);
        return if n > 0 { Ok(Reply::ok(json!({ "id": id }))) } else { Err(Reply::err(404, "Draft not found.")) };
    }
    let count = req.app.db.opt("SELECT COUNT(*) AS n FROM upload_drafts WHERE user_id=$1", &[u.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if count >= MAX_DRAFTS {
        return Err(Reply::err(409, "You have 50 saved drafts. Delete one first."));
    }
    let row = req
        .app
        .db
        .opt("INSERT INTO upload_drafts (user_id, name, fields) VALUES ($1, $2, $3) RETURNING id", &[u.into(), name.as_str().into(), P::Json(fields)])
        .await
        .ok_or_else(|| Reply::err(500, "Couldn't save the draft."))?;
    Ok(Reply::json(201, json!({ "id": row.i("id") })))
}

/// DELETE /api/upload/drafts/{draft_id}
pub async fn delete_draft(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id: i64 = req.p("draft_id").parse().map_err(|_| Reply::err(404, "Draft not found."))?;
    let n = req.app.db.exec("DELETE FROM upload_drafts WHERE id=$1 AND user_id=$2", &[id.into(), uid(&user).into()]).await.unwrap_or(0);
    if n == 0 {
        return Err(Reply::err(404, "Draft not found."));
    }
    Ok(Reply::ok(json!({ "deleted": true })))
}

// ---- phone handoff ------------------------------------------------------------------------------------

const HANDOFF_TTL: i64 = 1800;

fn handoff_key(app: &crate::app::App) -> String {
    format!("{}#upload-handoff", app.secret())
}

/// The user a handoff token stands for: only on the upload endpoints, and
/// only while it lasts (30 minutes). It can't be used as a session.
pub async fn handoff_user(req: &Req) -> Option<i64> {
    if !req.path.starts_with("/api/media/upload/") {
        return None;
    }
    let token = req.header("x-upload-handoff")?;
    let v = crate::auth::verify_token(&handoff_key(&req.app), token.trim())?;
    v.get("handoff").and_then(Value::as_i64)
}

/// POST /api/upload/handoff: a link (and QR code) that lets a phone send
/// files to this account for 30 minutes without signing in on it.
pub async fn handoff(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    req.app.rate_check(&format!("upload-handoff:{u}"), 20, 3600).await?;
    let token = crate::auth::issue_token(&handoff_key(&req.app), json!({ "handoff": u }), HANDOFF_TTL);
    let url = format!("{}/upload/phone#{}", req.origin().trim_end_matches('/'), token);
    let qr = qr_svg(&url).unwrap_or_default();
    Ok(Reply::ok(json!({ "url": url, "qr_svg": qr, "expires_in": HANDOFF_TTL })))
}

/// A plain SVG QR code (dark squares on white, 4-module quiet zone).
pub fn qr_svg(text: &str) -> Option<String> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let w = code.width();
    let colors = code.to_colors();
    let mut path = String::new();
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            path.push_str(&format!("M{} {}h1v1h-1z", i % w + 4, i / w + 4));
        }
    }
    let n = w + 8;
    Some(format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {n} {n}" shape-rendering="crispEdges"><rect width="{n}" height="{n}" fill="#fff"/><path fill="#000" d="{path}"/></svg>"##))
}

// ---- trim / rotate ------------------------------------------------------------------------------------

/// The trim/rotate the uploader asked for: (start s, end s, clockwise degrees).
pub fn edits(form: &crate::upload::Form) -> (Option<f64>, Option<f64>, i32) {
    let num = |k: &str| form.get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|n| n.is_finite() && *n >= 0.0);
    let start = num("trim_start").filter(|s| *s > 0.0);
    let end = num("trim_end").filter(|e| *e > start.unwrap_or(0.0));
    let rotate = form.get("rotate").and_then(|r| r.trim().parse::<i32>().ok()).map(|r| r.rem_euclid(360)).filter(|r| matches!(r, 90 | 180 | 270)).unwrap_or(0);
    (start, end, rotate)
}

/// A video cut to [start, end] and/or turned, without re-encoding (cuts land
/// on the nearest keyframe; turning sets the display rotation). The new file
/// replaces `path`; None when nothing was asked or ffmpeg failed.
pub async fn edit_video(app: &crate::app::App, path: &str, mime: &str, start: Option<f64>, end: Option<f64>, rotate: i32) -> Option<(String, u64)> {
    if start.is_none() && end.is_none() && rotate == 0 {
        return None;
    }
    let container = match mime {
        "video/mp4" | "video/x-m4v" => "mp4",
        "video/quicktime" => "mov",
        "video/webm" => "webm",
        "video/x-matroska" => "matroska",
        _ => return None,
    };
    let out = format!("{path}.edit");
    let mut c = mf::ffmpeg_cmd(15);
    c.args(["-y", "-hide_banner", "-loglevel", "error"]);
    if let Some(s) = start {
        c.args(["-ss", &format!("{s:.3}")]);
    }
    if let Some(e) = end {
        c.args(["-to", &format!("{e:.3}")]);
    }
    if rotate != 0 {
        // display_rotation turns counter-clockwise.
        c.args(["-display_rotation:v:0", &(-rotate).to_string()]);
    }
    c.arg("-i").arg(path).args(["-map", "0:v:0", "-map", "0:a?", "-c", "copy", "-avoid_negative_ts", "make_zero"]);
    if container != "webm" && container != "matroska" {
        c.args(["-movflags", "+faststart"]);
    }
    c.args(["-f", container]).arg(&out);
    let _ = app;
    if mf::run_ok(c).await && file_size(&out) > 0 {
        let _ = tokio::fs::remove_file(path).await;
        let size = file_size(&out);
        Some((out, size))
    } else {
        let _ = tokio::fs::remove_file(&out).await;
        None
    }
}

/// A picture turned clockwise (re-saved in its own format). Blocking.
pub fn rotate_image(path: &str, rotate: i32) -> Option<u64> {
    if rotate == 0 {
        return None;
    }
    let fmt = image::ImageFormat::from_path(path).ok().or_else(|| image::guess_format(&std::fs::read(path).ok()?).ok())?;
    if fmt == image::ImageFormat::Gif {
        return None; // animated: leave it
    }
    let img = image::open(path).ok()?;
    let img = match rotate {
        90 => img.rotate90(),
        180 => img.rotate180(),
        _ => img.rotate270(),
    };
    let tmp = format!("{path}.rot");
    let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp).ok()?);
    let ok = if fmt == image::ImageFormat::Jpeg {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut f, 92).encode_image(&img).is_ok()
    } else {
        img.write_to(&mut f, fmt).is_ok()
    };
    drop(f);
    if !ok || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return None;
    }
    std::fs::metadata(path).ok().map(|m| m.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_fields() {
        let f: crate::upload::Form = [("trim_start", "2.5"), ("trim_end", "1"), ("rotate", "-90")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(edits(&f), (Some(2.5), None, 270), "end before start is dropped; -90 is 270");
        let f: crate::upload::Form = [("rotate", "45")].iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        assert_eq!(edits(&f), (None, None, 0));
    }

    #[test]
    fn qr_is_svg() {
        let s = qr_svg("https://example.com/upload/phone#abc").unwrap();
        assert!(s.starts_with("<svg") && s.contains("<path"));
    }
}

// ---- watching now ---------------------------------------------------------------------------------------

/// POST /api/media/{media_id}/presence {playing}: "I'm watching" (every 30 s
/// while playing); answers how many are watching right now (seen in the
/// last 75 s). Viewers are counted by account, or by a hash of address and
/// browser for visitors; nothing else is kept, and rows go after 5 minutes.
pub async fn presence(req: Req) -> R<Reply> {
    let id: i64 = req.p("media_id").parse().map_err(|_| Reply::err(404, "Media not found."))?;
    let viewer = req.viewer().await;
    let key = match viewer {
        Some(u) => format!("u{u}"),
        None => {
            let ua = req.header("user-agent").unwrap_or("");
            crate::auth::hmac_hex(req.app.secret(), &format!("presence:{}:{ua}", req.client_ip))[..24].to_string()
        }
    };
    req.app.rate_check(&format!("presence:{key}"), 20, 60).await?;
    if req.json.get("playing").and_then(Value::as_bool) != Some(false) {
        let _ = req
            .app
            .db
            .exec(
                "INSERT INTO media_presence (media_id, viewer) SELECT $1, $2 WHERE EXISTS (SELECT 1 FROM media_items WHERE id=$1 AND deleted_at IS NULL) \
                 ON CONFLICT (media_id, viewer) DO UPDATE SET seen_at=now()",
                &[id.into(), key.as_str().into()],
            )
            .await;
    } else {
        let _ = req.app.db.exec("DELETE FROM media_presence WHERE media_id=$1 AND viewer=$2", &[id.into(), key.as_str().into()]).await;
    }
    // Now and then: drop old rows.
    if rand::random_range(0..50) == 0 {
        let _ = req.app.db.exec("DELETE FROM media_presence WHERE seen_at < now() - interval '5 minutes'", &[]).await;
    }
    let n = req
        .app
        .db
        .opt("SELECT COUNT(*) AS n FROM media_presence WHERE media_id=$1 AND seen_at > now() - interval '75 seconds'", &[id.into()])
        .await
        .and_then(|r| r.i("n"))
        .unwrap_or(0);
    Ok(Reply::ok(json!({ "watching": n })))
}
