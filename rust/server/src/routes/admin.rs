//! Site-owner admin: stats, reports, bans, audit log, flagged media,
//! storage + orphan purge, tag usage/rename, site settings, incidents,
//! background music, telemetry and user management.

use crate::app::{is_site_owner, uid};
use crate::db::{J, P, Sql};
use crate::http::{R, Reply, Req};
use crate::media::{normalize_upload_tag, thumb_url_for};
use crate::util::{append_query, cut, tobool, truthy, vstr};
use serde_json::{Value, json};
use std::collections::HashSet;

pub async fn audit(app: &crate::app::App, actor: Option<i64>, action: &str, target_type: &str, target_id: Option<i64>, detail: Option<String>) {
    let detail = detail.map(|d| cut(&d, 500)).filter(|d| !d.is_empty());
    let _ = app
        .db
        .exec(
            "INSERT INTO moderation_audit_log (actor_id, action, target_type, target_id, detail) VALUES ($1, $2, $3, $4, $5)",
            &[actor.into(), cut(action, 60).into(), cut(target_type, 30).into(), target_id.into(), detail.into()],
        )
        .await;
}

fn page(req: &Req, default: i64, max: i64) -> (i64, i64) {
    (req.qi("limit").unwrap_or(default).clamp(1, max), req.qi("offset").unwrap_or(0).max(0))
}

pub async fn stats(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let db = &req.app.db;
    let n = |sql: &'static str| async move { db.opt(sql, &[]).await.unwrap_or_else(|| json!({})) };
    let media = n("SELECT COUNT(*) AS n, COALESCE(SUM(file_size), 0)::bigint AS bytes FROM media_items").await;
    Ok(Reply::ok(json!({ "stats": {
        "users": n("SELECT COUNT(*) AS n FROM users").await.i("n").unwrap_or(0),
        "categories": n("SELECT COUNT(*) AS n FROM categories").await.i("n").unwrap_or(0),
        "media": media.i("n").unwrap_or(0),
        "bytes": media.i("bytes").unwrap_or(0),
        "likes": n("SELECT COUNT(*) AS n FROM media_likes").await.i("n").unwrap_or(0),
    }})))
}

pub async fn list_reports(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let status = req.q("status").filter(|s| matches!(s.as_str(), "open" | "reviewed" | "dismissed"));
    let (limit, offset) = page(&req, 50, 200);
    let mut q = Sql::new();
    let filter = status.map(|s| format!("WHERE r.status={}", q.bind(s))).unwrap_or_default();
    let (l, o) = (q.bind(limit), q.bind(offset));
    let sql = format!(
        "SELECT r.id, r.media_id, r.user_id, r.reason, r.details, r.status, r.created_at, m.title AS media_title, m.media_kind, m.mime_type, m.deleted_at AS media_deleted_at, \
           m.user_id AS media_owner_id, ru.username AS reporter_username, ru.display_name AS reporter_display_name, mu.username AS media_owner_username, mu.display_name AS media_owner_display_name \
         FROM media_reports r JOIN media_items m ON m.id = r.media_id JOIN users ru ON ru.id = r.user_id JOIN users mu ON mu.id = m.user_id {filter} ORDER BY r.created_at DESC LIMIT {l} OFFSET {o}"
    );
    let origin = req.origin();
    let rows: Vec<Value> = req
        .app
        .db
        .all(&sql, &q.params)
        .await
        .into_iter()
        .map(|mut r| {
            if let Some(m) = r.i("media_id").filter(|m| *m > 0) {
                r["media_thumb_url"] = json!(append_query(&format!("{origin}/api/media/{m}/thumb"), "w", "640"));
            }
            r
        })
        .collect();
    Ok(Reply::ok(json!({ "reports": rows, "limit": limit, "offset": offset })))
}

pub async fn resolve_report(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let o = uid(&owner);
    let rid = req.pi("report_id").ok_or_else(|| Reply::err(404, "Report not found."))?;
    let st = req.js("status").unwrap_or_default();
    if st != "reviewed" && st != "dismissed" {
        return Err(Reply::err(400, "status must be reviewed or dismissed."));
    }
    let db = &req.app.db;
    let _ = db.exec("UPDATE media_reports SET status=$1 WHERE id=$2", &[st.as_str().into(), rid.into()]).await;
    let report = db.opt("SELECT * FROM media_reports WHERE id=$1", &[rid.into()]).await.ok_or_else(|| Reply::err(404, "Report not found."))?;
    let mid = report.i("media_id").unwrap_or(0);
    audit(&req.app, Some(o), &format!("report_{st}"), "report", Some(rid), Some(format!("media_id={mid}"))).await;
    let removed = truthy(req.json.get("delete_media"));
    if removed {
        let _ = db.exec("UPDATE media_items SET deleted_at=CURRENT_TIMESTAMP, visibility='private' WHERE id=$1 AND deleted_at IS NULL", &[mid.into()]).await;
        audit(&req.app, Some(o), "delete_media", "media", Some(mid), None).await;
    }
    // The reporter hears the outcome (talk/reports.rs).
    crate::talk::reports::resolved(&req.app, rid, &st, removed).await;
    Ok(Reply::ok(json!({ "report": report })))
}

async fn user_out(req: &Req, id: i64) -> R<Reply> {
    req.app.invalidate_user(id);
    let mut u = req.app.get_user(id).await.ok_or_else(|| Reply::err(404, "User not found."))?;
    u["site_owner"] = json!(is_site_owner(&u));
    Ok(Reply::ok(json!({ "user": u })))
}

pub async fn ban_user(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    if id == uid(&owner) {
        return Err(Reply::err(400, "You cannot ban your own account."));
    }
    let reason = Some(cut(req.js("reason").unwrap_or_default().trim(), 300)).filter(|r| !r.is_empty());
    let until = req.js("until");
    let _ = req
        .app
        .db
        .exec("UPDATE users SET banned_at=CURRENT_TIMESTAMP, banned_until=$1::text::timestamp, ban_reason=$2, banned_by=$3 WHERE id=$4", &[until.into(), reason.clone().into(), uid(&owner).into(), id.into()])
        .await;
    if req.app.get_user(id).await.is_none() {
        return Err(Reply::err(404, "User not found."));
    }
    audit(&req.app, Some(uid(&owner)), "ban", "user", Some(id), reason).await;
    user_out(&req, id).await
}

pub async fn unban_user(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    let _ = req.app.db.exec("UPDATE users SET banned_at=NULL, banned_until=NULL, ban_reason=NULL, banned_by=NULL WHERE id=$1", &[id.into()]).await;
    if req.app.get_user(id).await.is_none() {
        return Err(Reply::err(404, "User not found."));
    }
    audit(&req.app, Some(uid(&owner)), "unban", "user", Some(id), None).await;
    user_out(&req, id).await
}

/// Clears an age check's "under 18" flag (and its record), so the person
/// can verify again; their 18+ access stays off until they do.
pub async fn clear_age_check(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    if req.app.get_user(id).await.is_none() {
        return Err(Reply::err(404, "User not found."));
    }
    crate::agecheck::tables(&req.app).await;
    let _ = req.app.db.exec("DELETE FROM nyx_age_checks WHERE user_id=$1", &[id.into()]).await;
    req.app.invalidate_user(id);
    audit(&req.app, Some(uid(&owner)), "clear_age_check", "user", Some(id), None).await;
    user_out(&req, id).await
}

pub async fn audit_log(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let (limit, offset) = page(&req, 50, 200);
    let rows = req
        .app
        .db
        .all(
            "SELECT a.*, u.username AS actor_username, COALESCE(u.display_name, u.username) AS actor_display_name FROM moderation_audit_log a LEFT JOIN users u ON u.id = a.actor_id ORDER BY a.created_at DESC LIMIT $1 OFFSET $2",
            &[limit.into(), offset.into()],
        )
        .await;
    Ok(Reply::ok(json!({ "entries": rows })))
}

pub async fn flagged_media(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let (limit, offset) = page(&req, 50, 200);
    let origin = req.origin();
    let rows: Vec<Value> = req
        .app
        .db
        .all(
            "SELECT m.*, u.username AS owner_username, COALESCE(u.display_name, u.username) AS owner_display_name FROM media_items m JOIN users u ON u.id = m.user_id \
             WHERE m.moderation_status='pending_review' AND m.deleted_at IS NULL ORDER BY m.created_at DESC LIMIT $1 OFFSET $2",
            &[limit.into(), offset.into()],
        )
        .await
        .into_iter()
        .map(|mut r| {
            if let Some(t) = thumb_url_for(&origin, r.i("id").unwrap_or(0), &r.s("media_kind").unwrap_or_default(), &r["updated_at"]) {
                r["thumb_url"] = json!(t);
            }
            r
        })
        .collect();
    Ok(Reply::ok(json!({ "media": rows })))
}

pub async fn resolve_flagged(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("media_id").ok_or_else(|| Reply::err(404, "Flagged media not found."))?;
    let d = req.js("decision").unwrap_or_default();
    if d != "clear" && d != "adult" {
        return Err(Reply::err(400, "decision must be clear or adult."));
    }
    let db = &req.app.db;
    let _ = db.exec("UPDATE media_items SET moderation_status=$1, is_adult=$2, moderated_at=CURRENT_TIMESTAMP WHERE id=$3 AND moderation_status='pending_review'", &[d.as_str().into(), (d == "adult").into(), id.into()]).await;
    let item = db.opt("SELECT * FROM media_items WHERE id=$1", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Flagged media not found."))?;
    audit(&req.app, Some(uid(&owner)), &format!("flagged_media_{d}"), "media", Some(id), None).await;
    Ok(Reply::ok(json!({ "media": item })))
}

// ---- storage ----------------------------------------------------------------------------------------
struct Orphans {
    total_bytes: u64,
    total_files: u64,
    orphan_bytes: u64,
    files: Vec<(std::path::PathBuf, u64)>,
}

async fn walk_caches(req: &Req) -> Result<Orphans, Reply> {
    let ids: HashSet<String> = req.app.db.query("SELECT id FROM media_items WHERE deleted_at IS NULL", &[]).await.map_err(crate::media::query_failed)?.iter().filter_map(|r| r.i("id")).map(|i| i.to_string()).collect();
    let roots = crate::storage::roots();
    tokio::task::spawn_blocking(move || {
        let mut o = Orphans { total_bytes: 0, total_files: 0, orphan_bytes: 0, files: vec![] };
        let now = std::time::SystemTime::now();
        for (root, d) in roots.iter().flat_map(|r| ["_thumb_cache", "_video_cache", "_watermark_cache", "_original_cache"].map(|d| (r.clone(), d))) {
            let mut stack = vec![std::path::PathBuf::from(format!("{root}/{d}"))];
            while let Some(dir) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&dir) else { continue };
                for e in rd.flatten() {
                    let p = e.path();
                    let Ok(m) = e.metadata() else { continue };
                    if m.is_dir() {
                        stack.push(p);
                        continue;
                    }
                    o.total_bytes += m.len();
                    o.total_files += 1;
                    let name = e.file_name().to_string_lossy().to_string();
                    let id: String = name.chars().take_while(char::is_ascii_digit).collect();
                    let old = m.modified().ok().and_then(|t| now.duration_since(t).ok()).is_some_and(|a| a.as_secs() > 86400);
                    if (id.is_empty() || !ids.contains(&id)) && old {
                        o.orphan_bytes += m.len();
                        o.files.push((p, m.len()));
                    }
                }
            }
        }
        o
    })
    .await
    .map_err(|_| Reply::err(500, "Storage scan failed."))
}

pub async fn storage(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let db = &req.app.db;
    let totals = db.opt("SELECT COALESCE(SUM(file_size), 0)::bigint AS total_bytes, COUNT(*) AS total_items FROM media_items WHERE deleted_at IS NULL", &[]).await.unwrap_or_else(|| json!({}));
    let quota_gb: f64 = std::env::var("GALLERY_USER_QUOTA_GB").ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let default_quota = (quota_gb.max(0.0) * 1024.0 * 1024.0 * 1024.0) as u64;
    let by_user: Vec<Value> = db
        .all(
            "SELECT t.*, to_jsonb(u2) -> 'storage_quota_bytes' AS own_quota, u2.email, u2.email_verified_at FROM ( \
             SELECT m.user_id, u.username, COALESCE(u.display_name, u.username) AS display_name, COUNT(*) AS item_count, COALESCE(SUM(m.file_size), 0)::bigint AS total_bytes \
             FROM media_items m JOIN users u ON u.id = m.user_id WHERE m.deleted_at IS NULL GROUP BY m.user_id, u.id ORDER BY total_bytes DESC LIMIT 25 \
             ) t JOIN users u2 ON u2.id = t.user_id ORDER BY t.total_bytes DESC",
            &[],
        )
        .await
        .into_iter()
        .map(|mut r| {
            // Quota per account (upload.rs user_quota); null = no limit.
            let quota = if is_site_owner(&r) { None } else { crate::upload::quota_from(r["own_quota"].as_i64(), default_quota) };
            r["quota_bytes"] = json!(quota);
            if let Some(o) = r.as_object_mut() {
                for k in ["email", "email_verified_at", "own_quota"] {
                    o.remove(k);
                }
            }
            r
        })
        .collect();
    let o = walk_caches(&req).await?;
    let (large_bytes, large_root) = crate::storage::large();
    let drives: Vec<Value> = crate::storage::space()
        .into_iter()
        .enumerate()
        .map(|(i, (root, avail, total))| json!({ "index": i, "root": root, "available": avail, "total": total, "primary": i == 0, "large": large_root.as_deref() == Some(root.as_str()) }))
        .collect();
    let quarantine = tokio::task::spawn_blocking(crate::cleanup::quarantine_list).await.unwrap_or_default();
    let q_bytes: u64 = quarantine.iter().filter_map(|q| q["bytes"].as_u64()).sum();
    Ok(Reply::ok(json!({
        "total_bytes": totals.i("total_bytes").unwrap_or(0), "total_items": totals.i("total_items").unwrap_or(0), "by_user": by_user,
        "cache_total_bytes": o.total_bytes, "cache_total_files": o.total_files, "orphan_bytes": o.orphan_bytes, "orphan_count": o.files.len(),
        "drives": drives, "large_file_bytes": large_bytes, "hls": crate::jobs::hls_usage(),
        "user_quota_bytes": default_quota, "upload_reserve_bytes": crate::storage::upload_reserve(),
        "uploads_paused": !crate::storage::room_in(&crate::storage::space(), 1, crate::storage::upload_reserve()),
        "quarantine": quarantine.into_iter().take(300).collect::<Vec<_>>(), "quarantine_bytes": q_bytes,
    })))
}

pub async fn purge_orphans(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let o = walk_caches(&req).await?;
    let (mut removed, mut freed) = (0u64, 0u64);
    for (p, size) in o.files {
        if tokio::fs::remove_file(&p).await.is_ok() {
            removed += 1;
            freed += size;
        }
    }
    audit(&req.app, Some(uid(&owner)), "storage_purge_orphans", "storage", None, Some(format!("removed={removed} bytes={freed}"))).await;
    Ok(Reply::ok(json!({ "removed": removed, "freed_bytes": freed })))
}

/// The storage doctor's last report (cleanup.rs).
pub async fn cleanup_report(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    Ok(Reply::ok(json!({ "report": crate::cleanup::last(&req.app).await, "running": crate::cleanup::is_running() })))
}

/// Run the storage doctor now (`{"dry_run": true}` only reports).
pub async fn cleanup_run(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let dry = req.jb("dry_run");
    let Some(report) = crate::cleanup::run(&req.app, dry).await else { return Err(Reply::err(409, "A cleanup pass is already running.")) };
    if !dry {
        audit(&req.app, Some(uid(&owner)), "storage_doctor_run", "storage", None, Some(format!("fixed={} freed={}", report["fixed"], report["freed_bytes"]))).await;
    }
    Ok(Reply::ok(json!({ "report": report })))
}

// ---- tags / settings / incidents ------------------------------------------------------------------------
pub async fn tag_usage(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let tag = normalize_upload_tag(&crate::http::url_decode(&req.p("tag")), req.app.settings.max_tag_length);
    if tag.is_empty() {
        return Err(Reply::err(400, "Invalid tag."));
    }
    let row = req.app.db.one("SELECT COUNT(*) AS n FROM media_items WHERE deleted_at IS NULL AND tags IS NOT NULL AND tags::jsonb ? $1", &[tag.as_str().into()]).await.map_err(crate::media::query_failed)?;
    Ok(Reply::ok(json!({ "tag": tag, "count": row.and_then(|r| r.i("n")).unwrap_or(0) })))
}

pub async fn rename_tag(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let ml = req.app.settings.max_tag_length;
    let from = normalize_upload_tag(&req.js("from").unwrap_or_default(), ml);
    let to = normalize_upload_tag(&req.js("to").unwrap_or_default(), ml);
    if from.is_empty() {
        return Err(Reply::err(400, "`from` tag is required."));
    }
    if from == to {
        return Err(Reply::err(400, "`to` must differ from `from` (or be omitted to delete)."));
    }
    let drop = to.is_empty();
    let expr = if drop { "CASE WHEN elem = $1 THEN NULL ELSE elem END" } else { "CASE WHEN elem = $1 THEN $2 ELSE elem END" };
    let sql = format!(
        "UPDATE media_items SET tags = (SELECT COALESCE(to_jsonb(array_agg(DISTINCT elem)), '[]'::jsonb)::text FROM (SELECT {expr} AS elem FROM jsonb_array_elements_text(tags::jsonb) AS elem) sub WHERE elem IS NOT NULL), \
         updated_at = now() WHERE deleted_at IS NULL AND tags IS NOT NULL AND tags::jsonb ? $1 RETURNING id"
    );
    let params: Vec<P> = if drop { vec![from.as_str().into()] } else { vec![from.as_str().into(), to.as_str().into()] };
    let rows = req.app.db.query(&sql, &params).await.map_err(crate::media::query_failed)?;
    audit(&req.app, Some(uid(&owner)), if drop { "tag_delete" } else { "tag_rename" }, "media_items", None, Some(format!("from={from} to={} affected={}", if drop { "(deleted)" } else { &to }, rows.len()))).await;
    Ok(Reply::ok(json!({ "from": from, "to": if drop { Value::Null } else { json!(to) }, "affected": rows.len() })))
}

pub async fn update_site_settings(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let mut q = Sql::new();
    let mut sets = vec![];
    let mut touched = vec![];
    for k in ["announcement_message", "announcement_level", "announcement_active", "maintenance_mode", "maintenance_message"] {
        let Some(v) = req.json.get(k).filter(|v| !v.is_null()) else { continue };
        let ph = if matches!(k, "announcement_active" | "maintenance_mode") { q.bind(tobool(Some(v))) } else { q.bind(cut(&vstr(Some(v)).unwrap_or_default(), 500)) };
        sets.push(format!("{k}={ph}"));
        touched.push(k);
    }
    let db = &req.app.db;
    if !sets.is_empty() {
        sets.push(format!("updated_by={}", q.bind(uid(&owner))));
        let _ = db.exec(&format!("UPDATE site_settings SET {} WHERE id=1", sets.join(", ")), &q.params).await;
        audit(&req.app, Some(uid(&owner)), "site_settings_update", "site_settings", None, Some(touched.join(", "))).await;
    }
    let s = db.opt("SELECT * FROM site_settings WHERE id=1", &[]).await.unwrap_or_else(|| json!({}));
    Ok(Reply::ok(json!({ "settings": s })))
}

pub async fn create_incident(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let title = cut(req.js("title").unwrap_or_default().trim(), 200);
    if title.is_empty() {
        return Err(Reply::err(400, "Title is required."));
    }
    let desc = req.js("description").map(|d| cut(&d, 2000));
    let sev = req.js("severity").map(|s| s.to_lowercase()).filter(|s| matches!(s.as_str(), "minor" | "major" | "critical")).unwrap_or_else(|| "minor".into());
    let id = req
        .app
        .db
        .one("INSERT INTO status_incidents (title, description, severity, created_by) VALUES ($1, $2, $3, $4) RETURNING id", &[title.as_str().into(), desc.into(), sev.as_str().into(), uid(&owner).into()])
        .await
        .map_err(|e| Reply::err(500, format!("Could not create incident: {e}")))?
        .and_then(|r| r.i("id"))
        .unwrap_or(0);
    audit(&req.app, Some(uid(&owner)), "incident_create", "status_incidents", Some(id), Some(title.clone())).await;
    Ok(Reply::ok(json!({ "id": id, "title": title, "severity": sev })))
}

pub async fn resolve_incident(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("incident_id").ok_or_else(|| Reply::err(404, "Incident not found."))?;
    if req.app.db.opt("SELECT id FROM status_incidents WHERE id=$1", &[id.into()]).await.is_none() {
        return Err(Reply::err(404, "Incident not found."));
    }
    let _ = req.app.db.exec("UPDATE status_incidents SET resolved_at=now() WHERE id=$1", &[id.into()]).await;
    audit(&req.app, Some(uid(&owner)), "incident_resolve", "status_incidents", Some(id), None).await;
    Ok(Reply::ok(json!({ "id": id, "resolved": true })))
}

// ---- telemetry ------------------------------------------------------------------------------------------
pub async fn telemetry(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let snap = req.app.telemetry.snapshot();
    let recent = req.app.telemetry.recent_events(req.q("event_type").as_deref(), req.qi("limit").unwrap_or(50)).await;
    Ok(Reply::ok(json!({
        "request_stats": snap["request_stats"], "request_stats_since": snap["request_stats_since"], "jobs": snap["jobs"], "counters": snap["counters"],
        "transcode_active_slots": crate::video::active_slots(&req.app), "transcode_max_concurrent": crate::video::MAX_CONCURRENT, "recent_events": recent,
    })))
}

// ---- users -----------------------------------------------------------------------------------------------
const USER_COLS: &str = "u.id, u.username, u.display_name, u.email, u.email_verified_at, u.profile_color, u.avatar_path, u.avatar_file_id, u.created_at, u.last_seen_at, u.last_login_at, \
                         u.banned_at, u.banned_until, u.ban_reason, u.age_verified_at";

fn admin_row(req: &Req, mut r: Value) -> Value {
    for k in ["post_count", "comment_count", "like_count", "collection_count", "storage_bytes"] {
        r[k] = json!(r.i(k).unwrap_or(0));
    }
    r["site_owner"] = json!(is_site_owner(&r));
    r["banned"] = json!(!r["banned_at"].is_null());
    let has_avatar = !r["avatar_path"].is_null() || !r["avatar_file_id"].is_null();
    let id = r.i("id").unwrap_or(0);
    let o = r.as_object_mut().unwrap();
    o.remove("avatar_path");
    o.remove("avatar_file_id");
    if has_avatar {
        o.insert("avatar_url".into(), json!(format!("{}/api/users/{id}/avatar", req.origin())));
    }
    r
}

pub async fn list_users(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let q = cut(req.q("q").unwrap_or_default().trim(), 80);
    let order = match req.q("sort").as_deref().unwrap_or("newest") {
        "oldest" => "u.created_at ASC",
        "posts" => "post_count DESC, u.id DESC",
        "last_seen" => "u.last_seen_at DESC NULLS LAST",
        "name" => "lower(u.username) ASC",
        "storage" => "storage_bytes DESC, u.id DESC",
        _ => "u.created_at DESC",
    };
    let limit = req.qi("limit").unwrap_or(50).clamp(1, 100);
    let offset = req.qi("offset").unwrap_or(0).max(0);
    let mut s = Sql::new();
    let mut w = vec!["TRUE".to_string()];
    if !q.is_empty() {
        let mut like = String::from("%");
        for c in q.chars() {
            if "%_\\".contains(c) {
                like.push('\\');
            }
            like.push(c);
        }
        like.push('%');
        let p = s.bind(like);
        w.push(format!("(u.username ILIKE {p} OR u.display_name ILIKE {p} OR u.email ILIKE {p})"));
    }
    match req.q("filter").as_deref() {
        Some("banned") => w.push("u.banned_at IS NOT NULL".into()),
        Some("active") => w.push("u.banned_at IS NULL".into()),
        _ => {}
    }
    let (l, o) = (s.bind(limit + 1), s.bind(offset));
    let sql = format!(
        "SELECT {USER_COLS}, (SELECT count(*) FROM media_items m WHERE m.user_id = u.id AND m.deleted_at IS NULL) AS post_count, (SELECT count(*) FROM media_comments c WHERE c.user_id = u.id) AS comment_count, \
           (SELECT count(*) FROM media_likes l WHERE l.user_id = u.id) AS like_count, (SELECT count(*) FROM media_collections col WHERE col.user_id = u.id) AS collection_count, \
           (SELECT COALESCE(sum(m2.file_size), 0) FROM media_items m2 WHERE m2.user_id = u.id)::bigint AS storage_bytes \
         FROM users u WHERE {} ORDER BY {order} LIMIT {l} OFFSET {o}",
        w.join(" AND ")
    );
    let rows = req.app.db.query(&sql, &s.params).await.map_err(crate::media::query_failed)?;
    let has_more = rows.len() as i64 > limit;
    let users: Vec<Value> = rows.into_iter().take(limit as usize).map(|r| admin_row(&req, r)).collect();
    let total = req.app.db.opt("SELECT count(*) AS n FROM users", &[]).await.and_then(|r| r.i("n")).unwrap_or(0);
    Ok(Reply::ok(json!({ "users": users, "has_more": has_more, "total_users": total })))
}

async fn user_counts(req: &Req, id: i64) -> Value {
    let row = req
        .app
        .db
        .opt(
            "SELECT (SELECT count(*) FROM media_items WHERE user_id = $1) AS posts, (SELECT count(*) FROM media_items WHERE user_id = $1 AND media_kind = 'video') AS videos, \
               (SELECT count(*) FROM media_items WHERE user_id = $1 AND media_kind = 'image') AS images, (SELECT COALESCE(sum(file_size), 0) FROM media_items WHERE user_id = $1)::bigint AS storage_bytes, \
               (SELECT count(*) FROM media_comments WHERE user_id = $1) AS comments, \
               (SELECT count(*) FROM media_comments c JOIN media_items m ON m.id = c.media_id WHERE m.user_id = $1 AND c.user_id <> $1) AS comments_from_others, \
               (SELECT count(*) FROM media_likes WHERE user_id = $1) AS likes, (SELECT count(*) FROM media_bookmarks WHERE user_id = $1) AS bookmarks, \
               (SELECT count(*) FROM media_collections WHERE user_id = $1) AS collections, (SELECT count(*) FROM user_follows WHERE followed_id = $1) AS followers, \
               (SELECT count(*) FROM user_follows WHERE follower_id = $1) AS following, \
               (SELECT count(*) FROM user_messages WHERE sender_id = $1) + (SELECT count(*) FROM thread_messages WHERE sender_id = $1) + (SELECT count(*) FROM group_messages WHERE sender_id = $1) AS messages",
            &[id.into()],
        )
        .await
        .unwrap_or_else(|| json!({}));
    let mut out = serde_json::Map::new();
    if let Some(o) = row.as_object() {
        for (k, _) in o {
            out.insert(k.clone(), json!(row.i(k).unwrap_or(0)));
        }
    }
    Value::Object(out)
}

pub async fn user_summary(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    let row = req
        .app
        .db
        .opt(&format!("SELECT {USER_COLS}, 0 AS post_count, 0 AS comment_count, 0 AS like_count, 0 AS collection_count, 0 AS storage_bytes FROM users u WHERE u.id = $1"), &[id.into()])
        .await
        .ok_or_else(|| Reply::err(404, "User not found."))?;
    let mut user = admin_row(&req, row);
    let counts = user_counts(&req, id).await;
    for (k, c) in [("post_count", "posts"), ("comment_count", "comments"), ("like_count", "likes"), ("collection_count", "collections"), ("storage_bytes", "storage_bytes")] {
        user[k] = counts[c].clone();
    }
    user["can_delete"] = json!(!tobool(user.get("site_owner")) && id != uid(&owner));
    let storage = storage_of(&req.app, id).await;
    Ok(Reply::ok(json!({ "user": user, "counts": counts, "storage": storage })))
}

/// An account's room: what it uses, its own limit (null = follows the
/// default, 0 = none), the default, and the limit in force (null = none).
async fn storage_of(app: &crate::app::App, id: i64) -> Value {
    let full = app.get_user(id).await.unwrap_or_else(|| json!({ "id": id }));
    let own = crate::upload::own_quota(app, id).await;
    json!({
        "used_bytes": crate::upload::used_bytes(app, id).await,
        "own_quota_bytes": own,
        "default_quota_bytes": crate::upload::default_quota(),
        "quota_bytes": crate::upload::user_quota(app, &full).await,
        "site_owner": is_site_owner(&full),
    })
}

/// Sets one account's storage limit: `{"gb": null}` = follow the default
/// (GALLERY_USER_QUOTA_GB), `{"gb": 0}` = no limit, `{"gb": N}` = N GB.
pub async fn set_user_quota(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    if req.app.get_user(id).await.is_none() {
        return Err(Reply::err(404, "User not found."));
    }
    let gb = match req.json.get("gb") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())).filter(|g| g.is_finite() && *g >= 0.0 && *g <= 100_000.0).ok_or_else(|| Reply::err(400, "Enter a size in GB (0 = no limit)."))?),
    };
    let bytes = gb.map(|g| (g * 1024.0 * 1024.0 * 1024.0).round() as i64);
    req.app
        .db
        .exec("UPDATE users SET storage_quota_bytes = $1::bigint WHERE id = $2", &[bytes.into(), id.into()])
        .await
        .map_err(|_| Reply::err(500, "Couldn't save the limit: is scripts/pg_add_user_storage_quota.sql applied?"))?;
    let label = match gb {
        None => "default".to_string(),
        Some(g) if g == 0.0 => "no limit".to_string(),
        Some(g) => format!("{g} GB"),
    };
    audit(&req.app, Some(uid(&owner)), "storage_quota", "user", Some(id), Some(label)).await;
    req.app.invalidate_user(id);
    Ok(Reply::ok(json!({ "storage": storage_of(&req.app, id).await })))
}

async fn purge_user_files(app: crate::app::AppRef, rows: Vec<Value>, user_id: i64) {
    let up = app.settings.uploads_dir.clone();
    let mut roots: Vec<String> = crate::storage::roots();
    roots.extend(crate::media_files::hot_root());
    let mut removed = 0;
    let rm_prefix = |dir: String, prefix: String| {
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with(&prefix) {
                    let p = e.path();
                    let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
                }
            }
        }
    };
    for r in &rows {
        let id = r.i("id").unwrap_or(0);
        if let Some(sp) = r.s("storage_path").filter(|s| !s.starts_with("db://") && !s.contains("..")) {
            if app.db.opt("SELECT 1 AS x FROM media_items WHERE storage_path = $1 LIMIT 1", &[sp.as_str().into()]).await.is_none() {
                for root in &roots {
                    if std::fs::remove_file(format!("{root}/{sp}")).is_ok() {
                        removed += 1;
                    }
                }
            }
        }
        if let Some(ct) = r.s("custom_thumb_path").filter(|c| !c.contains("..")) {
            for root in &roots {
                let _ = std::fs::remove_file(format!("{root}/{ct}"));
            }
        }
        if id > 0 {
            let sh = crate::video::shard(id);
            let p = format!("{id}_");
            for d in ["_extras_cache", "_watermark_cache", "_thumb_cache"] {
                rm_prefix(format!("{up}/{d}"), p.clone());
            }
            for d in [format!("_thumb_cache/{sh}"), format!("_preview_cache/{sh}")] {
                rm_prefix(format!("{up}/{d}"), p.clone());
            }
            // Pooled caches can be on any drive.
            for d in ["_hls_cache".to_string(), "_video_cache".to_string(), format!("_original_cache/{sh}")] {
                for dir in crate::storage::dirs(&d) {
                    rm_prefix(dir, p.clone());
                }
            }
        }
        tokio::task::yield_now().await;
    }
    rm_prefix(format!("{up}/_preview_cache/avatars"), format!("{user_id}_"));
    println!("[nyxframe] deleted user {user_id}: removed {removed} stored files for {} posts", rows.len());
}

pub async fn delete_user(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let o = uid(&owner);
    let id = req.pi("user_id").ok_or_else(|| Reply::err(404, "User not found."))?;
    let target = req.app.get_user(id).await.ok_or_else(|| Reply::err(404, "User not found."))?;
    if id == o {
        return Err(Reply::err(400, "You can't delete your own account from here."));
    }
    if is_site_owner(&target) {
        return Err(Reply::err(400, "The site owner's account can't be deleted."));
    }
    if req.js("confirm_username") != target.s("username") {
        return Err(Reply::err(400, "Type the username exactly to confirm."));
    }
    let counts = user_counts(&req, id).await;
    let db = &req.app.db;
    let rows = db.all("SELECT id, storage_path, custom_thumb_path FROM media_items WHERE user_id = $1", &[id.into()]).await;
    let _ = db.exec("UPDATE status_incidents SET created_by = $1 WHERE created_by = $2", &[o.into(), id.into()]).await;
    for (tbl, members, key) in [("message_threads", "message_thread_members", "thread_id"), ("message_groups", "message_group_members", "group_id")] {
        let _ = db
            .exec(
                &format!(
                    "UPDATE {tbl} t SET created_by = (SELECT mm.user_id FROM {members} mm WHERE mm.{key} = t.id AND mm.user_id <> $1 ORDER BY mm.joined_at, mm.user_id LIMIT 1) \
                     WHERE t.created_by = $1 AND EXISTS (SELECT 1 FROM {members} mm2 WHERE mm2.{key} = t.id AND mm2.user_id <> $1)"
                ),
                &[id.into()],
            )
            .await;
    }
    db.exec("DELETE FROM users WHERE id = $1", &[id.into()]).await.map_err(|e| Reply::err(500, format!("Could not delete the user: {e}")))?;
    req.app.invalidate_user(id);
    let name = target.s("username").unwrap_or_default();
    let n = |k: &str| counts.i(k).unwrap_or(0);
    audit(&req.app, Some(o), "delete_user", "user", Some(id), Some(format!("@{name} permanently deleted: {} posts, {} comments, {} likes, {} collections", n("posts"), n("comments"), n("likes"), n("collections")))).await;
    tokio::spawn(purge_user_files(req.app.clone(), rows, id));
    Ok(Reply::ok(json!({ "deleted": true, "username": name, "removed": counts })))
}

// ---- speed (Admin > Speed) ------------------------------------------------------------------------
/// Where the server's time goes: the heaviest statements (measured in
/// process, see db::query_stats), requests slower than 250 ms, and
/// Postgres's own pg_stat_statements when the extension is loaded
/// (web-stack compose preloads it; scripts/pg_add_speed.sql creates it).
pub async fn speed(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let queries: Vec<Value> = crate::db::query_stats(40)
        .into_iter()
        .map(|(sql, q)| {
            json!({
                "sql": sql, "calls": q.calls, "rows": q.rows, "errors": q.errors,
                "total_ms": (q.total_us as f64 / 100.0).round() / 10.0,
                "mean_ms": if q.calls > 0 { (q.total_us as f64 / q.calls as f64 / 100.0).round() / 10.0 } else { 0.0 },
                "max_ms": (q.max_us as f64 / 100.0).round() / 10.0,
            })
        })
        .collect();
    let pg = req
        .app
        .db
        .query(
            "SELECT left(regexp_replace(query, '\\s+', ' ', 'g'), 600) AS sql, calls, round(total_exec_time::numeric, 1)::float8 AS total_ms, \
             round(mean_exec_time::numeric, 2)::float8 AS mean_ms, round(max_exec_time::numeric, 1)::float8 AS max_ms, rows, \
             shared_blks_read AS disk_blocks, shared_blks_hit AS cache_blocks \
             FROM pg_stat_statements WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
             ORDER BY total_exec_time DESC LIMIT 30",
            &[],
        )
        .await;
    let (pg_available, pg_rows) = match pg {
        Ok(rows) => (true, rows),
        Err(_) => (false, Vec::new()),
    };
    Ok(Reply::ok(json!({
        "queries": queries,
        "slow_requests": crate::http::slow_requests(),
        "pg_stat_statements": pg_rows,
        "pg_stat_statements_available": pg_available,
        "uptime_seconds": req.app.started.elapsed().as_secs(),
        "gpu": crate::gpu::status(),
    })))
}

/// Start the in-process counters (and pg_stat_statements, if loaded) over.
pub async fn speed_reset(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    crate::db::reset_query_stats();
    crate::http::clear_slow_requests();
    let _ = req.app.db.query("SELECT pg_stat_statements_reset()", &[]).await;
    audit(&req.app, Some(uid(&owner)), "speed_reset", "site", None, None).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

// ---- quarantine ---------------------------------------------------------------------------------
fn quarantine_target(req: &Req) -> Result<(usize, String), Reply> {
    let root = req.ji("root").filter(|r| *r >= 0).ok_or_else(|| Reply::err(400, "root is required"))? as usize;
    let path = req.js("path").filter(|p| !p.is_empty()).ok_or_else(|| Reply::err(400, "path is required"))?;
    Ok((root, path))
}

/// Puts a file the storage doctor quarantined back in place.
pub async fn quarantine_restore(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let (root, path) = quarantine_target(&req)?;
    let p2 = path.clone();
    let bytes = tokio::task::spawn_blocking(move || crate::cleanup::quarantine_restore(root, &p2)).await.map_err(|_| Reply::err(500, "Restore failed"))?.map_err(|e| Reply::err(409, e))?;
    audit(&req.app, Some(uid(&owner)), "quarantine_restore", "storage", None, Some(format!("{root}:{path}"))).await;
    Ok(Reply::ok(json!({ "restored": true, "bytes": bytes })))
}

/// Deletes a quarantined file now.
pub async fn quarantine_delete(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let (root, path) = quarantine_target(&req)?;
    let p2 = path.clone();
    let bytes = tokio::task::spawn_blocking(move || crate::cleanup::quarantine_delete(root, &p2)).await.map_err(|_| Reply::err(500, "Delete failed"))?.map_err(|e| Reply::err(409, e))?;
    audit(&req.app, Some(uid(&owner)), "quarantine_delete", "storage", None, Some(format!("{root}:{path}"))).await;
    Ok(Reply::ok(json!({ "deleted": true, "freed_bytes": bytes })))
}
