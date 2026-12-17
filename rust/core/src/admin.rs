//! Site-owner admin calls for the apps' admin screens (the website's
//! `/admin`): reports, flagged media, incidents, storage, audit log, site
//! settings and background music. Every call needs the site owner's session;
//! anyone else gets `CoreError::Server` 403.

use crate::{CoreError, NyxCore, on_rt};
use reqwest::Method;
use serde_json::{Value, json};

// ---- reading loosely typed rows ----------------------------------------------------------------
fn s(v: &Value, k: &str) -> String {
    os(v, k).unwrap_or_default()
}
fn os(v: &Value, k: &str) -> Option<String> {
    match v.get(k)? {
        Value::String(x) if !x.is_empty() => Some(x.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}
fn i(v: &Value, k: &str) -> i64 {
    oi(v, k).unwrap_or(0)
}
fn oi(v: &Value, k: &str) -> Option<i64> {
    match v.get(k)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(x) => x.trim().parse().ok(),
        _ => None,
    }
}
fn b(v: &Value, k: &str) -> bool {
    match v.get(k) {
        Some(Value::Bool(x)) => *x,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        Some(Value::String(x)) => matches!(x.as_str(), "1" | "true" | "t" | "yes"),
        _ => false,
    }
}
fn rows<'a>(v: &'a Value, k: &str) -> impl Iterator<Item = &'a Value> {
    v.get(k).and_then(Value::as_array).map(|a| a.as_slice()).unwrap_or(&[]).iter()
}
/// Display name, falling back to the username.
fn name(v: &Value, display: &str, user: &str) -> String {
    os(v, display).or_else(|| os(v, user)).unwrap_or_default()
}
/// Forget cached GETs under `prefix` after a change.
fn clear(i: &crate::Inner, prefix: &str) {
    let full = format!("{}{prefix}", i.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/'));
    i.cache.clear(&full);
}
fn page(offset: u32, limit: u32) -> String {
    format!("offset={offset}&limit={}", limit.clamp(1, 200))
}

// ---- records ---------------------------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct AdminReport {
    pub id: i64,
    pub media_id: i64,
    pub reason: String,
    pub details: String,
    /// open / reviewed / dismissed
    pub status: String,
    pub created_at: String,
    pub media_title: String,
    pub media_kind: String,
    pub media_deleted: bool,
    pub media_thumb_url: Option<String>,
    pub reporter: String,
    pub media_owner: String,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct FlaggedMedia {
    pub id: i64,
    pub title: String,
    pub media_kind: String,
    pub owner: String,
    pub created_at: String,
    pub thumb_url: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct AuditEntry {
    pub id: i64,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<i64>,
    pub detail: String,
    pub actor: String,
    pub created_at: String,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct StorageUser {
    pub user_id: i64,
    pub username: String,
    pub display_name: String,
    pub item_count: i64,
    pub total_bytes: i64,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct StorageReport {
    pub total_bytes: i64,
    pub total_items: i64,
    pub by_user: Vec<StorageUser>,
    pub cache_total_bytes: i64,
    pub cache_total_files: i64,
    /// Cache files older than a day whose post is gone.
    pub orphan_bytes: i64,
    pub orphan_count: i64,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct PurgeResult {
    pub removed: i64,
    pub freed_bytes: i64,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct SiteSettings {
    pub announcement_message: String,
    /// info / warning / critical
    pub announcement_level: String,
    pub announcement_active: bool,
    pub maintenance_mode: bool,
    pub maintenance_message: String,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct Incident {
    pub id: i64,
    pub title: String,
    pub description: String,
    /// minor / major / critical
    pub severity: String,
    pub started_at: String,
    pub resolved: bool,
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct MusicTrack {
    pub id: i64,
    pub title: String,
    pub original_filename: String,
    pub file_size: i64,
    pub url: String,
    pub uploaded_by: String,
    pub artist: String,
    pub duration_seconds: f64,
    /// Still being converted / levelled on the server.
    pub processing: bool,
}

/// One link import and where it is: queued, listing (a playlist),
/// downloading, converting, done or failed (`error` says why).
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct MusicImport {
    pub url: String,
    pub title: String,
    pub state: String,
    pub error: String,
}

impl MusicImport {
    fn busy(&self) -> bool {
        matches!(self.state.as_str(), "queued" | "listing" | "downloading" | "converting")
    }
}

#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct MusicLibrary {
    pub tracks: Vec<MusicTrack>,
    pub max_tracks: i64,
    /// Recent link imports, newest first.
    pub imports: Vec<MusicImport>,
    /// Something is still importing or converting: refresh in a few seconds.
    pub busy: bool,
}

// ---- parsing (pure, tested below) ------------------------------------------------------------------
fn parse_reports(v: &Value) -> Vec<AdminReport> {
    rows(v, "reports")
        .map(|r| AdminReport {
            id: i(r, "id"),
            media_id: i(r, "media_id"),
            reason: s(r, "reason"),
            details: s(r, "details"),
            status: s(r, "status"),
            created_at: s(r, "created_at"),
            media_title: os(r, "media_title").unwrap_or_else(|| "Untitled".into()),
            media_kind: s(r, "media_kind"),
            media_deleted: r.get("media_deleted_at").is_some_and(|d| !d.is_null()),
            media_thumb_url: os(r, "media_thumb_url"),
            reporter: name(r, "reporter_display_name", "reporter_username"),
            media_owner: name(r, "media_owner_display_name", "media_owner_username"),
        })
        .collect()
}

fn parse_flagged(v: &Value) -> Vec<FlaggedMedia> {
    rows(v, "media")
        .map(|r| FlaggedMedia {
            id: i(r, "id"),
            title: os(r, "title").unwrap_or_else(|| "Untitled".into()),
            media_kind: s(r, "media_kind"),
            owner: name(r, "owner_display_name", "owner_username"),
            created_at: s(r, "created_at"),
            thumb_url: os(r, "thumb_url"),
        })
        .collect()
}

fn parse_audit(v: &Value) -> Vec<AuditEntry> {
    rows(v, "entries")
        .map(|r| AuditEntry {
            id: i(r, "id"),
            action: s(r, "action"),
            target_type: s(r, "target_type"),
            target_id: oi(r, "target_id"),
            detail: s(r, "detail"),
            actor: os(r, "actor_display_name").or_else(|| os(r, "actor_username")).unwrap_or_else(|| "System".into()),
            created_at: s(r, "created_at"),
        })
        .collect()
}

fn parse_storage(v: &Value) -> StorageReport {
    StorageReport {
        total_bytes: i(v, "total_bytes"),
        total_items: i(v, "total_items"),
        by_user: rows(v, "by_user")
            .map(|u| StorageUser {
                user_id: i(u, "user_id"),
                username: s(u, "username"),
                display_name: name(u, "display_name", "username"),
                item_count: i(u, "item_count"),
                total_bytes: i(u, "total_bytes"),
            })
            .collect(),
        cache_total_bytes: i(v, "cache_total_bytes"),
        cache_total_files: i(v, "cache_total_files"),
        orphan_bytes: i(v, "orphan_bytes"),
        orphan_count: i(v, "orphan_count"),
    }
}

fn parse_settings(v: &Value) -> SiteSettings {
    SiteSettings {
        announcement_message: s(v, "announcement_message"),
        announcement_level: os(v, "announcement_level").unwrap_or_else(|| "info".into()),
        announcement_active: b(v, "announcement_active"),
        maintenance_mode: b(v, "maintenance_mode"),
        maintenance_message: s(v, "maintenance_message"),
    }
}

fn parse_incidents(v: &Value) -> Vec<Incident> {
    rows(v, "incidents")
        .map(|r| Incident {
            id: i(r, "id"),
            title: s(r, "title"),
            description: s(r, "description"),
            severity: os(r, "severity").unwrap_or_else(|| "minor".into()),
            started_at: s(r, "started_at"),
            resolved: b(r, "resolved") || r.get("resolved_at").is_some_and(|d| !d.is_null()),
        })
        .collect()
}

fn parse_music(v: &Value) -> MusicLibrary {
    MusicLibrary {
        tracks: rows(v, "tracks")
            .map(|r| MusicTrack {
                id: i(r, "id"),
                title: s(r, "title"),
                original_filename: s(r, "original_filename"),
                file_size: i(r, "file_size"),
                url: s(r, "url"),
                uploaded_by: s(r, "uploaded_by_username"),
                artist: s(r, "artist"),
                duration_seconds: r.get("duration_seconds").and_then(Value::as_f64).unwrap_or(0.0),
                processing: r.get("processing").and_then(Value::as_bool).unwrap_or(false),
            })
            .collect::<Vec<_>>(),
        max_tracks: oi(v, "max_tracks").unwrap_or(10),
        imports: rows(v, "imports").map(|r| MusicImport { url: s(r, "url"), title: s(r, "title"), state: s(r, "state"), error: s(r, "error") }).collect(),
        busy: false,
    }
    .with_busy()
}

impl MusicLibrary {
    fn with_busy(mut self) -> Self {
        self.busy = self.imports.iter().any(MusicImport::busy) || self.tracks.iter().any(|t| t.processing);
        self
    }
}

/// "1.4 GB" style sizes for the storage screen.
#[uniffi::export]
pub fn format_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = b;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{} B", b as i64) } else if v >= 100.0 { format!("{v:.0} {}", UNITS[u]) } else { format!("{v:.1} {}", UNITS[u]) }
}

// ---- calls -------------------------------------------------------------------------------------------
#[uniffi::export]
impl NyxCore {
    /// Reports, newest first. `status`: "open", "reviewed", "dismissed" or "" for all.
    pub async fn admin_reports(&self, status: String, offset: u32, limit: u32) -> Result<Vec<AdminReport>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let filter = if status.is_empty() { String::new() } else { format!("&status={}", urlencoding::encode(&status)) };
            Ok(parse_reports(&i.send(Method::GET, &format!("/api/admin/reports?{}{filter}", page(offset, limit)), None).await?))
        })
        .await
    }

    /// Mark a report "reviewed" or "dismissed"; `delete_media` also takes the post down.
    pub async fn admin_resolve_report(&self, report_id: i64, status: String, delete_media: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, &format!("/api/admin/reports/{report_id}/resolve"), Some(json!({ "status": status, "delete_media": delete_media }))).await?;
            clear(&i, "/api/media");
            Ok(())
        })
        .await
    }

    /// Posts the automatic check held for review.
    pub async fn admin_flagged_media(&self, offset: u32, limit: u32) -> Result<Vec<FlaggedMedia>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_flagged(&i.send(Method::GET, &format!("/api/admin/flagged-media?{}", page(offset, limit)), None).await?)) }).await
    }

    /// `decision`: "clear" (publish as normal) or "adult" (publish marked 18+).
    pub async fn admin_resolve_flagged(&self, media_id: i64, decision: String) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, &format!("/api/admin/flagged-media/{media_id}/resolve"), Some(json!({ "decision": decision }))).await?;
            clear(&i, "/api/media");
            Ok(())
        })
        .await
    }

    /// Moderation and admin actions, newest first.
    pub async fn admin_audit_log(&self, offset: u32, limit: u32) -> Result<Vec<AuditEntry>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_audit(&i.send(Method::GET, &format!("/api/admin/audit-log?{}", page(offset, limit)), None).await?)) }).await
    }

    /// Media totals, the biggest uploaders and cache usage (scans the caches; can take a few seconds).
    pub async fn admin_storage(&self) -> Result<StorageReport, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_storage(&i.send(Method::GET, "/api/admin/storage", None).await?)) }).await
    }

    /// Delete cache files of posts that no longer exist.
    pub async fn admin_purge_orphans(&self) -> Result<PurgeResult, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(Method::POST, "/api/admin/storage/purge-orphans", Some(json!({}))).await?;
            Ok(PurgeResult { removed: oi(&v, "removed").unwrap_or(0), freed_bytes: oi(&v, "freed_bytes").unwrap_or(0) })
        })
        .await
    }

    /// The announcement banner and maintenance mode as they are now.
    pub async fn site_settings(&self) -> Result<SiteSettings, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_settings(&i.send(Method::GET, "/api/site/announcement", None).await?)) }).await
    }

    pub async fn admin_update_site_settings(&self, settings: SiteSettings) -> Result<SiteSettings, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let body = json!({
                "announcement_message": settings.announcement_message,
                "announcement_level": settings.announcement_level,
                "announcement_active": settings.announcement_active,
                "maintenance_mode": settings.maintenance_mode,
                "maintenance_message": settings.maintenance_message,
            });
            let v = i.send(Method::PATCH, "/api/admin/site-settings", Some(body)).await?;
            clear(&i, "/api/site");
            Ok(parse_settings(v.get("settings").unwrap_or(&Value::Null)))
        })
        .await
    }

    /// The status page's incidents (last 20), open ones included.
    pub async fn incidents(&self) -> Result<Vec<Incident>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_incidents(&i.send(Method::GET, "/api/status", None).await?)) }).await
    }

    /// Open an incident on the status page; returns its id.
    pub async fn admin_create_incident(&self, title: String, description: String, severity: String) -> Result<i64, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(Method::POST, "/api/admin/incidents", Some(json!({ "title": title, "description": description, "severity": severity }))).await?;
            Ok(oi(&v, "id").unwrap_or(0))
        })
        .await
    }

    pub async fn admin_resolve_incident(&self, incident_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, &format!("/api/admin/incidents/{incident_id}/resolve"), Some(json!({}))).await?;
            Ok(())
        })
        .await
    }

    /// The site's background music tracks.
    pub async fn admin_music(&self) -> Result<MusicLibrary, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_music(&i.send(Method::GET, "/api/admin/background-music", None).await?)) }).await
    }

    pub async fn admin_delete_music(&self, track_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::DELETE, &format!("/api/admin/background-music/{track_id}"), None).await?;
            Ok(())
        })
        .await
    }

    /// Uploads an audio file (MP3, M4A, WAV, OGG, FLAC, WebM; up to 95 MB)
    /// from disk; it's streamed, never read whole. The server converts it
    /// in the background (`processing` until done).
    pub async fn admin_upload_music(&self, file_path: String, file_name: String, title: String) -> Result<(), CoreError> {
        let mime = match file_name.rsplit('.').next().map(str::to_ascii_lowercase).as_deref() {
            Some("mp3") => "audio/mpeg",
            Some("wav") => "audio/wav",
            Some("ogg") | Some("opus") => "audio/ogg",
            Some("flac") => "audio/flac",
            Some("webm") => "audio/webm",
            _ => "audio/mp4",
        };
        let mut fields = std::collections::HashMap::new();
        let t = title.trim();
        fields.insert("title".to_string(), if t.is_empty() { file_name.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or_else(|| file_name.clone()) } else { t.to_string() });
        let file = crate::FormFile { field_name: "file".into(), file_name, mime_type: mime.into(), path: Some(file_path), data: None };
        self.upload("/api/admin/background-music".into(), fields, file).await.map(|_| ())
    }

    /// Imports one link (a video, a song) or, for a playlist link, up to
    /// `count` random tracks from it. Anything up to 4 hours long.
    pub async fn admin_import_music(&self, url: String, count: u32) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, "/api/admin/background-music/import", Some(json!({ "url": url.trim(), "count": count.max(1) }))).await?;
            Ok(())
        })
        .await
    }

    /// Import up to `count` random tracks from a playlist link (YouTube etc.).
    /// The server downloads them in the background; refresh the list later.
    pub async fn admin_import_music_playlist(&self, url: String, count: u32) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, "/api/admin/background-music/import-playlist", Some(json!({ "url": url, "count": count.max(1) }))).await?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_and_flagged() {
        let v = json!({ "reports": [{ "id": 3, "media_id": "9", "reason": "spam", "details": null, "status": "open", "created_at": "2026-11-08T01:02:03",
            "media_title": null, "media_kind": "image", "media_deleted_at": "2026-11-08", "reporter_username": "amy", "reporter_display_name": "",
            "media_owner_username": "bo", "media_owner_display_name": "Bo B", "media_thumb_url": "https://x/t" }] });
        let r = &parse_reports(&v)[0];
        assert_eq!((r.id, r.media_id, r.media_title.as_str(), r.media_deleted), (3, 9, "Untitled", true));
        assert_eq!((r.reporter.as_str(), r.media_owner.as_str(), r.details.as_str()), ("amy", "Bo B", ""));
        let f = parse_flagged(&json!({ "media": [{ "id": 5, "title": "T", "owner_username": "z" }] }));
        assert_eq!((f[0].id, f[0].owner.as_str(), f[0].thumb_url.clone()), (5, "z", None));
        assert!(parse_reports(&json!({})).is_empty());
    }

    #[test]
    fn audit_storage_settings_incidents_music() {
        let a = parse_audit(&json!({ "entries": [{ "id": 1, "action": "ban", "target_type": "user", "target_id": null, "detail": "x" }] }));
        assert_eq!((a[0].actor.as_str(), a[0].target_id), ("System", None));
        let s = parse_storage(&json!({ "total_bytes": 10, "orphan_count": 2, "by_user": [{ "user_id": 1, "username": "u", "display_name": null, "item_count": "4", "total_bytes": 7 }] }));
        assert_eq!((s.total_bytes, s.orphan_count, s.by_user[0].display_name.as_str(), s.by_user[0].item_count), (10, 2, "u", 4));
        let st = parse_settings(&json!({ "announcement_active": true, "maintenance_mode": "false" }));
        assert_eq!((st.announcement_active, st.maintenance_mode, st.announcement_level.as_str()), (true, false, "info"));
        let inc = parse_incidents(&json!({ "incidents": [{ "id": 2, "title": "Down", "resolved_at": null }, { "id": 1, "resolved": true }] }));
        assert_eq!((inc[0].resolved, inc[1].resolved, inc[0].severity.as_str()), (false, true, "minor"));
        let m = parse_music(&json!({ "tracks": [{ "id": 4, "title": "Song", "file_size": 1000 }] }));
        assert_eq!((m.max_tracks, m.tracks[0].id), (10, 4));
        assert!(!m.busy && m.imports.is_empty());
        let m = parse_music(&json!({ "tracks": [], "imports": [{ "url": "https://y", "state": "failed", "error": "Video unavailable" }, { "url": "https://z", "state": "downloading" }] }));
        assert_eq!((m.imports.len(), m.imports[0].error.as_str(), m.busy), (2, "Video unavailable", true));
    }

    #[test]
    fn bytes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KB");
        assert_eq!(format_bytes(250 * 1024 * 1024), "250 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.0 GB");
    }
}
