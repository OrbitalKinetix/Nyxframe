//! The player engine for the apps: the same rules and parsers the website
//! player runs as WebAssembly (crate `nyxframe-player`), exposed to Swift.
//! The system player renders and streams; these decide where to resume,
//! when to save progress, which thumbnail to show while scrubbing and how
//! times read.

use crate::{CoreError, NyxCore, on_rt};
use nyxframe_player::{m3u8, policy, vtt};
use std::collections::HashMap;
use std::sync::Arc;

#[uniffi::export]
pub fn player_resume_position(saved: f64, duration: f64) -> f64 {
    policy::resume_position(saved, duration)
}

#[uniffi::export]
pub fn player_should_save(position: f64, last_saved: f64, playing: bool) -> bool {
    policy::should_save(position, last_saved, playing)
}

#[uniffi::export]
pub fn player_finished(position: f64, duration: f64) -> bool {
    policy::finished(position, duration)
}

#[uniffi::export]
pub fn player_format_time(seconds: f64) -> String {
    policy::format_time(seconds)
}

/// A rectangle of the sprite sheet.
#[derive(uniffi::Record, Clone, Debug)]
pub struct ThumbRect {
    pub url: String,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Scrub-preview thumbnails for one video.
#[derive(uniffi::Object)]
pub struct ScrubThumbnails {
    thumbs: Vec<vtt::Thumb>,
    base: String,
}

#[uniffi::export]
impl ScrubThumbnails {
    pub fn at(&self, seconds: f64) -> Option<ThumbRect> {
        vtt::thumb_at(&self.thumbs, seconds).map(|t| ThumbRect { url: m3u8::resolve(&self.base, &t.url), x: t.x, y: t.y, width: t.w, height: t.h })
    }

    /// The sheet image (one URL for every thumbnail).
    pub fn sheet_url(&self) -> Option<String> {
        self.thumbs.first().map(|t| m3u8::resolve(&self.base, &t.url))
    }
}

/// Where a video starts and what it offers.
#[derive(uniffi::Record, Clone, Debug)]
pub struct PlaybackPlan {
    /// Seconds to start at (0 = from the top), from the viewer's saved
    /// progress on the server and the resume rules.
    pub start_at: f64,
    /// Quality names from the master playlist ("Original", "1080p", ...).
    pub qualities: Vec<String>,
    /// Auto-generated captions playlist is available.
    pub has_captions: bool,
}

#[uniffi::export]
impl NyxCore {
    /// Resume point, qualities and captions for a video.
    pub async fn playback_plan(&self, media_id: i64, access_query: String) -> PlaybackPlan {
        let i = self.inner.clone();
        on_rt(async move {
            let none = HashMap::new();
            let progress = i.exchange_json("GET", &format!("/api/media/{media_id}/watch-progress"), &none, None).await.ok();
            let progress: serde_json::Value = progress.and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let saved = progress["position_seconds"].as_f64().unwrap_or(0.0);
            let duration = progress["duration_seconds"].as_f64().unwrap_or(0.0);
            let mut q = HashMap::new();
            if let Some(a) = access_query.strip_prefix("access=") {
                q.insert("access".to_string(), a.to_string());
            }
            let master = i.exchange_json("GET", &format!("/api/media/{media_id}/hls/master.m3u8"), &q, None).await.ok().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let extras: serde_json::Value = i.exchange_json("GET", &format!("/api/media/{media_id}/playback-extras"), &q, None).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            PlaybackPlan {
                start_at: policy::resume_position(saved, duration),
                qualities: m3u8::parse_master(&master).into_iter().map(|v| v.name).collect(),
                has_captions: extras["captions"]["status"].as_str() == Some("ready"),
            }
        })
        .await
    }

    /// The sprite thumbnails for scrubbing, when the server has made them.
    pub async fn scrub_thumbnails(&self, media_id: i64, access_query: String) -> Result<Option<Arc<ScrubThumbnails>>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut q = HashMap::new();
            if let Some(a) = access_query.strip_prefix("access=") {
                q.insert("access".to_string(), a.to_string());
            }
            let extras: serde_json::Value = serde_json::from_slice(&i.exchange_json("GET", &format!("/api/media/{media_id}/playback-extras"), &q, None).await?).unwrap_or_default();
            let Some(vtt_path) = extras["sprite"]["vtt_url"].as_str().filter(|_| extras["sprite"]["status"].as_str() == Some("ready")) else { return Ok(None) };
            let (path, query) = vtt_path.split_once('?').unwrap_or((vtt_path, ""));
            let mut vq = HashMap::new();
            for kv in query.split('&').filter(|s| !s.is_empty()) {
                if let Some((k, v)) = kv.split_once('=') {
                    vq.insert(k.to_string(), v.to_string());
                }
            }
            let text = String::from_utf8_lossy(&i.exchange_json("GET", path, &vq, None).await?).into_owned();
            let base = format!("{}{}", i.base.read().unwrap().trim_end_matches('/'), vtt_path);
            Ok(Some(Arc::new(ScrubThumbnails { thumbs: vtt::parse_sprites(&text), base })))
        })
        .await
    }
}
