//! Playlist imports for the apps' Upload → Playlists tab (the website's
//! `/upload/playlists`): follow a YouTube playlist and the server posts its
//! videos under their own titles, in the categories saved with it.

use crate::{CoreError, NyxCore, on_rt};
use reqwest::Method;
use serde_json::{Value, json};

fn s(v: &Value, k: &str) -> String {
    match v.get(k) {
        Some(Value::String(x)) => x.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}
fn int(v: &Value, k: &str) -> i64 {
    match v.get(k) {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Some(Value::String(x)) => x.trim().parse().unwrap_or(0),
        _ => 0,
    }
}
fn b(v: &Value, k: &str, d: bool) -> bool {
    match v.get(k) {
        Some(Value::Bool(x)) => *x,
        _ => d,
    }
}
fn opt_int(v: &Value, k: &str) -> Option<i64> {
    Some(int(v, k)).filter(|n| *n > 0)
}
fn names(v: &Value, k: &str) -> Vec<String> {
    v.get(k).and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

/// One followed playlist and how far its import is.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct PlaylistImport {
    pub id: i64,
    pub url: String,
    pub title: String,
    /// Main category first, then the extra ones.
    pub category_names: Vec<String>,
    pub subcategory_names: Vec<String>,
    pub tags: String,
    pub visibility: String,
    pub is_adult: bool,
    pub comments_enabled: bool,
    pub downloads_enabled: bool,
    pub enabled: bool,
    pub last_checked_at: Option<String>,
    pub last_error: Option<String>,
    pub done_count: i64,
    pub pending_count: i64,
    pub failed_count: i64,
    pub skipped_count: i64,
    /// "playlist" or "channel" (a channel's uploads).
    pub source_kind: String,
    /// How often it's checked for new videos (minutes).
    pub check_every_minutes: i64,
    pub next_check_at: Option<String>,
    /// Set when removed: it's kept under Saved playlists and can be restored.
    pub archived_at: Option<String>,
    pub min_seconds: Option<i64>,
    pub max_seconds: Option<i64>,
    pub skip_shorts: bool,
    pub include_words: Vec<String>,
    pub exclude_words: Vec<String>,
    pub title_remove: Vec<String>,
    pub add_to_collection: bool,
    pub collection_id: Option<i64>,
    pub notify_owner: bool,
}

/// One video of a playlist: posted, waiting, downloading, failed or skipped.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct PlaylistImportItem {
    pub video_id: String,
    pub title: String,
    /// done | pending | downloading | failed | skipped
    pub status: String,
    pub media_id: Option<i64>,
    pub error: Option<String>,
    /// Seconds, when YouTube listed it.
    pub duration: Option<f64>,
}

/// What a playlist's videos get. `category_names`: the main category first.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct PlaylistImportSettings {
    pub category_names: Vec<String>,
    pub subcategory_names: Vec<String>,
    pub tags: String,
    pub visibility: String,
    pub is_adult: bool,
    pub comments_enabled: bool,
    pub downloads_enabled: bool,
    /// 15, 30, 60, 180, 360, 720 or 1440.
    pub check_every_minutes: i64,
    pub min_seconds: Option<i64>,
    pub max_seconds: Option<i64>,
    pub skip_shorts: bool,
    pub include_words: Vec<String>,
    pub exclude_words: Vec<String>,
    /// Phrases taken out of every imported title.
    pub title_remove: Vec<String>,
    pub add_to_collection: bool,
    pub notify_owner: bool,
}

/// After adding a playlist: the saved row and how many videos it has.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct PlaylistImportAdded {
    pub playlist: Option<PlaylistImport>,
    pub videos: i64,
    /// How many were queued for download.
    pub queued: i64,
    /// It was a saved (removed) playlist, now restored.
    pub restored: bool,
}

pub(crate) fn parse_playlist(v: &Value) -> PlaylistImport {
    let opt = |k: &str| Some(s(v, k)).filter(|x| !x.is_empty());
    PlaylistImport {
        id: int(v, "id"),
        url: s(v, "url"),
        title: opt("title").unwrap_or_else(|| "YouTube playlist".into()),
        category_names: names(v, "category_names"),
        subcategory_names: names(v, "subcategory_names"),
        tags: s(v, "tags"),
        visibility: opt("visibility").unwrap_or_else(|| "public".into()),
        is_adult: b(v, "is_adult", false),
        comments_enabled: b(v, "comments_enabled", true),
        downloads_enabled: b(v, "downloads_enabled", true),
        enabled: b(v, "enabled", true),
        last_checked_at: opt("last_checked_at"),
        last_error: opt("last_error"),
        done_count: int(v, "done_count"),
        pending_count: int(v, "pending_count"),
        failed_count: int(v, "failed_count"),
        skipped_count: int(v, "skipped_count"),
        source_kind: opt("source_kind").unwrap_or_else(|| "playlist".into()),
        check_every_minutes: Some(int(v, "check_every_minutes")).filter(|n| *n > 0).unwrap_or(60),
        next_check_at: opt("next_check_at"),
        archived_at: opt("archived_at"),
        min_seconds: opt_int(v, "min_seconds"),
        max_seconds: opt_int(v, "max_seconds"),
        skip_shorts: b(v, "skip_shorts", false),
        include_words: names(v, "include_words"),
        exclude_words: names(v, "exclude_words"),
        title_remove: names(v, "title_remove"),
        add_to_collection: b(v, "add_to_collection", false),
        collection_id: opt_int(v, "collection_id"),
        notify_owner: b(v, "notify_owner", true),
    }
}

fn parse_item(v: &Value) -> PlaylistImportItem {
    let media_title = s(v, "media_title");
    let title = if media_title.is_empty() { s(v, "title") } else { media_title };
    PlaylistImportItem {
        video_id: s(v, "video_id"),
        title: if title.is_empty() { s(v, "video_id") } else { title },
        status: s(v, "status"),
        media_id: Some(int(v, "media_id")).filter(|m| *m > 0),
        error: Some(s(v, "error")).filter(|e| !e.is_empty()),
        duration: v.get("duration").and_then(Value::as_f64).filter(|d| *d > 0.0),
    }
}

fn settings_json(st: &PlaylistImportSettings) -> Value {
    json!({
        "category_names": st.category_names, "subcategory_names": st.subcategory_names, "tags": st.tags,
        "visibility": if st.visibility.is_empty() { "public" } else { st.visibility.as_str() },
        "is_adult": st.is_adult, "comments_enabled": st.comments_enabled, "downloads_enabled": st.downloads_enabled,
        "check_every_minutes": if st.check_every_minutes > 0 { st.check_every_minutes } else { 60 },
        "min_seconds": st.min_seconds, "max_seconds": st.max_seconds, "skip_shorts": st.skip_shorts,
        "include_words": st.include_words, "exclude_words": st.exclude_words, "title_remove": st.title_remove,
        "add_to_collection": st.add_to_collection, "notify_owner": st.notify_owner,
    })
}

/// A short status line for a playlist ("12 posted · 3 waiting · 1 failed").
#[uniffi::export]
pub fn playlist_import_summary(p: PlaylistImport) -> String {
    let parts: Vec<String> = [(p.done_count, "posted"), (p.pending_count, "waiting"), (p.failed_count, "failed"), (p.skipped_count, "skipped")]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, l)| format!("{n} {l}"))
        .collect();
    if parts.is_empty() { "No videos yet".into() } else { parts.join(" · ") }
}

#[uniffi::export]
impl NyxCore {
    /// The signed-in user's playlists.
    pub async fn playlist_imports(&self) -> Result<Vec<PlaylistImport>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(Method::GET, "/api/playlists", None).await?;
            Ok(v.get("playlists").and_then(Value::as_array).into_iter().flatten().map(parse_playlist).collect())
        })
        .await
    }

    /// Follow a playlist. `import_existing` false: only videos added later.
    /// The server reads the playlist first, so a bad link fails here.
    pub async fn add_playlist_import(&self, url: String, settings: PlaylistImportSettings, import_existing: bool) -> Result<PlaylistImportAdded, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut body = settings_json(&settings);
            body["url"] = json!(url.trim());
            body["import_existing"] = json!(import_existing);
            let v = i.send(Method::POST, "/api/playlists", Some(body)).await?;
            Ok(PlaylistImportAdded { playlist: v.get("playlist").filter(|p| p.is_object()).map(parse_playlist), videos: int(&v, "videos"), queued: int(&v, "queued"), restored: b(&v, "restored", false) })
        })
        .await
    }

    /// Change what new videos get.
    pub async fn update_playlist_import(&self, playlist_id: i64, settings: PlaylistImportSettings) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::PATCH, &format!("/api/playlists/{playlist_id}"), Some(settings_json(&settings))).await?;
            Ok(())
        })
        .await
    }

    /// Pause or resume.
    pub async fn set_playlist_import_enabled(&self, playlist_id: i64, enabled: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::PATCH, &format!("/api/playlists/{playlist_id}"), Some(json!({ "enabled": enabled }))).await?;
            Ok(())
        })
        .await
    }

    /// Bring back a saved (removed) playlist; it's checked again right away.
    pub async fn restore_playlist_import(&self, playlist_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::PATCH, &format!("/api/playlists/{playlist_id}"), Some(json!({ "archived": false }))).await?;
            Ok(())
        })
        .await
    }

    /// Delete a saved (removed) playlist for good.
    pub async fn delete_playlist_import_forever(&self, playlist_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::DELETE, &format!("/api/playlists/{playlist_id}?forever=1"), None).await?;
            Ok(())
        })
        .await
    }

    /// Check every active playlist now; returns how many.
    pub async fn check_all_playlist_imports(&self) -> Result<i64, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(int(&i.send(Method::POST, "/api/playlists/check-all", Some(json!({}))).await?, "playlists")) }).await
    }

    /// One video: "skip", "retry" or "front" (download it next).
    pub async fn playlist_import_item_action(&self, playlist_id: i64, video_id: String, action: String) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, &format!("/api/playlists/{playlist_id}/items/{}", urlencoding::encode(&video_id)), Some(json!({ "action": action }))).await?;
            Ok(())
        })
        .await
    }

    /// Stop following. It stays saved (archived) and can be restored; posts already made stay.
    pub async fn remove_playlist_import(&self, playlist_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::DELETE, &format!("/api/playlists/{playlist_id}"), None).await?;
            Ok(())
        })
        .await
    }

    /// List it again now; `retry_failed` also re-queues failed videos.
    pub async fn check_playlist_import(&self, playlist_id: i64, retry_failed: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(Method::POST, &format!("/api/playlists/{playlist_id}/check"), Some(json!({ "retry_failed": retry_failed }))).await?;
            Ok(())
        })
        .await
    }

    /// A playlist's videos (in progress first).
    pub async fn playlist_import_items(&self, playlist_id: i64) -> Result<Vec<PlaylistImportItem>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(Method::GET, &format!("/api/playlists/{playlist_id}/items"), None).await?;
            Ok(v.get("items").and_then(Value::as_array).into_iter().flatten().map(parse_item).collect())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_rows_and_summarizes() {
        let p = parse_playlist(&json!({ "id": 3, "url": "u", "title": "Mix", "category_names": ["Music", "Live"], "subcategory_names": [], "enabled": true, "done_count": 4, "pending_count": "2", "failed_count": 0 }));
        assert_eq!(p.id, 3);
        assert_eq!(p.category_names, ["Music", "Live"]);
        assert_eq!(p.pending_count, 2);
        assert!(p.comments_enabled && p.last_checked_at.is_none());
        assert_eq!(playlist_import_summary(p), "4 posted · 2 waiting");
        let it = parse_item(&json!({ "video_id": "abc", "status": "done", "media_id": 9, "media_title": "Posted title", "title": "YT title" }));
        assert_eq!((it.title.as_str(), it.media_id), ("Posted title", Some(9)));
        assert_eq!(playlist_import_summary(PlaylistImport::default()), "No videos yet");
        let p = parse_playlist(&json!({ "id": 1, "source_kind": "channel", "check_every_minutes": 180, "archived_at": "2026-11-12 10:00:00", "min_seconds": 0, "max_seconds": 3600, "include_words": ["Ep"], "notify_owner": false }));
        assert_eq!((p.source_kind.as_str(), p.check_every_minutes, p.min_seconds, p.max_seconds), ("channel", 180, None, Some(3600)));
        assert!(p.archived_at.is_some() && !p.notify_owner && p.include_words == ["Ep"]);
        assert_eq!(parse_playlist(&json!({})).check_every_minutes, 60);
        let j = settings_json(&PlaylistImportSettings { check_every_minutes: 0, title_remove: vec!["x".into()], ..Default::default() });
        assert_eq!((j["check_every_minutes"].as_i64(), j["title_remove"][0].as_str(), j["min_seconds"].is_null()), (Some(60), Some("x"), true));
    }
}
