//! Look templates: save your channel's look under a name, share it in the
//! template gallery, and put someone else's on your own channel in one tap.
//! A template holds only look choices (layout, shapes, colours, surface),
//! never a picture URL or anything personal, and goes through the same
//! validation as the settings form when applied.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Map, Value, json};

pub const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS look_templates (
  id BIGSERIAL PRIMARY KEY,
  user_id BIGINT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  look JSONB NOT NULL,
  is_public BOOLEAN NOT NULL DEFAULT false,
  uses BIGINT NOT NULL DEFAULT 0,
  created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS idx_look_templates_public ON look_templates (uses DESC) WHERE is_public;
CREATE INDEX IF NOT EXISTS idx_look_templates_user ON look_templates (user_id);
";

/// The settings a template carries (the channel look in forms/src/look.rs,
/// minus the backdrop picture).
pub const KEYS: &[&str] = &[
    "profile_layout",
    "profile_banner_style",
    "profile_card_style",
    "profile_stat_style",
    "profile_content_focus",
    "profile_hero_alignment",
    "profile_avatar_shape",
    "profile_media_shape",
    "profile_surface_style",
    "profile_social_layout",
    "profile_featured_panel",
    "profile_name_style",
    "profile_header_style",
    "profile_bg_color",
    "profile_surface_opacity",
    "profile_surface_blur",
];
const MAX_MINE: i64 = 20;

/// The look part of someone's settings.
pub fn snapshot(settings: &Value) -> Map<String, Value> {
    KEYS.iter().filter_map(|k| settings.get(*k).filter(|v| !v.is_null()).map(|v| ((*k).to_string(), v.clone()))).collect()
}

fn settings_of(user: &Value) -> Value {
    match &user["user_settings"] {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        v => v.clone(),
    }
}

/// GET /api/look-templates -> the gallery (most used public ones) and yours.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if !super::ready() {
        return Ok(Reply::ok(json!({ "gallery": [], "mine": [] })));
    }
    let me = [id.into()];
    let (gallery, mine) = tokio::join!(
        req.app.db.all(
            "SELECT t.id, t.name, t.look, t.uses, u.username FROM look_templates t JOIN users u ON u.id=t.user_id \
             WHERE t.is_public AND u.banned_at IS NULL ORDER BY t.uses DESC, t.id DESC LIMIT 60",
            &[]
        ),
        req.app.db.all("SELECT id, name, look, uses, is_public FROM look_templates WHERE user_id=$1 ORDER BY id DESC", &me)
    );
    Ok(Reply::ok(json!({ "gallery": gallery, "mine": mine })).header("Cache-Control", "private, max-age=30"))
}

/// POST /api/me/look-templates `{ name, public }`: saves your current look.
pub async fn save(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if !super::ready() || crate::upgrades::off("look_templates") {
        return Err(Reply::err(503, "Templates are switched off right now."));
    }
    req.app.rate_check(&format!("look-tpl:{id}"), 20, 3600).await?;
    let name = crate::util::cut(req.js("name").unwrap_or_default().trim(), 40);
    if name.is_empty() {
        return Err(Reply::err(400, "Give the template a name."));
    }
    let look = snapshot(&settings_of(&user));
    if look.is_empty() {
        return Err(Reply::err(400, "Your channel uses the default look: change something in Channel look first."));
    }
    let n = req.app.db.opt("SELECT COUNT(*) AS n FROM look_templates WHERE user_id=$1", &[id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if n >= MAX_MINE {
        return Err(Reply::err(400, format!("You can keep {MAX_MINE} templates; remove one first.")));
    }
    let row = req
        .app
        .db
        .opt(
            "INSERT INTO look_templates (user_id, name, look, is_public) VALUES ($1, $2, $3, $4) RETURNING id",
            &[id.into(), name.into(), crate::db::P::Json(Value::Object(look)), req.jb("public").into()],
        )
        .await
        .ok_or_else(|| Reply::err(500, "Couldn't save the template."))?;
    Ok(Reply::ok(json!({ "id": row.i("id") })))
}

/// POST /api/look-templates/{id}/apply: the template's look onto your channel.
pub async fn apply(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    req.app.rate_check(&format!("look-apply:{id}"), 60, 3600).await?;
    let tid = req.pi("template_id").unwrap_or(0);
    let row = req
        .app
        .db
        .opt("SELECT look, user_id FROM look_templates WHERE id=$1 AND (is_public OR user_id=$2)", &[tid.into(), id.into()])
        .await
        .ok_or_else(|| Reply::err(404, "No such template."))?;
    let look = crate::util::json_obj(row.get("look"));
    // Only the template's own keys, then the settings form's validation.
    let patch = snapshot(&look);
    let mut cleaned = crate::user_settings::clean_user_settings(&patch, &user["user_settings"]).map_err(|e| Reply::err(400, e))?;
    // Keys the template leaves out go back to the default look.
    if let Some(o) = cleaned.as_object_mut() {
        for k in KEYS {
            if !look.get(*k).is_some_and(|v| !v.is_null()) {
                o.remove(*k);
            }
        }
    }
    req.app.db.exec("UPDATE users SET user_settings=$1 WHERE id=$2", &[cleaned.to_string().into(), id.into()]).await.map_err(|e| Reply::err(500, e))?;
    if row.i("user_id") != Some(id) {
        let _ = req.app.db.exec("UPDATE look_templates SET uses=uses+1 WHERE id=$1", &[tid.into()]).await;
    }
    req.app.invalidate_user(id);
    crate::pages::mark_pages_stale();
    Ok(Reply::ok(json!({ "ok": true })))
}

/// DELETE /api/me/look-templates/{id}
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let tid = req.pi("template_id").unwrap_or(0);
    req.app.db.exec("DELETE FROM look_templates WHERE id=$1 AND user_id=$2", &[tid.into(), uid(&user).into()]).await.map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn snapshot_keeps_only_look_keys() {
        let s = serde_json::json!({ "profile_layout": "grid", "profile_backdrop_image_url": "https://x/y.png", "email_digest": true, "profile_bg_color": null });
        let m = super::snapshot(&s);
        assert_eq!(m.len(), 1);
        assert_eq!(m["profile_layout"], "grid");
    }
}
