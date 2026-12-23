//! The player engine for the apps: the same rules and parsers the website
//! player runs as WebAssembly (crate `nyxframe-player`), exposed to Swift.
//! The system player renders and streams; these decide where to resume,
//! when to save progress, which thumbnail to show while scrubbing and how
//! times read.

use crate::{CoreError, NyxCore, on_rt};
use nyxframe_player::{chapters, endcards, m3u8, policy, text, vtt};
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

/// What to do about a stall (see `nyxframe_player::policy::stall_action`).
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayerStallAction {
    Wait,
    Reload,
    StepDown,
}

/// Called every couple of seconds while the player is stalled. `observed_bps`
/// / `needed_bps`: the access log's measured download speed and the current
/// quality's bitrate (0 = unknown); `since_switch`: seconds since the
/// quality changed or the video started; `reloads`: reloads already made
/// in this run of stalls.
#[uniffi::export]
pub fn player_stall_action(stalled_for: f64, stalls_last_minute: u32, observed_bps: f64, needed_bps: f64, since_switch: f64, reloads: u32, can_step_down: bool) -> PlayerStallAction {
    use policy::StallAction as A;
    let s = policy::StallState { stalled_for, stalls_last_minute, observed_bps, needed_bps, since_switch, reloads, can_step_down };
    match policy::stall_action(s) {
        A::Wait => PlayerStallAction::Wait,
        A::Reload => PlayerStallAction::Reload,
        A::StepDown => PlayerStallAction::StepDown,
    }
}

/// The next smaller quality among `available` ("1080p", "720p"...), or nil
/// at the bottom.
#[uniffi::export]
pub fn player_step_down_quality(current: String, available: Vec<String>) -> Option<String> {
    policy::step_down_quality(&current, &available)
}

/// Seconds between stall checks while the player waits.
#[uniffi::export]
pub fn player_stall_check_seconds() -> f64 {
    2.0
}

/// Speeds the speed menu offers, slowest first.
#[uniffi::export]
pub fn player_speeds() -> Vec<f64> {
    policy::SPEEDS.to_vec()
}

/// One speed step up (`dir` > 0) or down.
#[uniffi::export]
pub fn player_step_speed(current: f64, dir: i32) -> f64 {
    policy::step_speed(current, dir)
}

/// Speed while a finger is held on the picture.
#[uniffi::export]
pub fn player_hold_speed() -> f64 {
    policy::HOLD_SPEED
}

/// Length of one frame, from a measured or guessed frame rate.
#[uniffi::export]
pub fn player_frame_seconds(fps: f64) -> f64 {
    policy::frame_seconds(fps)
}

/// Frame rate from frames decoded over seconds played (0 when unknown).
#[uniffi::export]
pub fn player_estimate_fps(frames: f64, seconds: f64) -> f64 {
    policy::estimate_fps(frames, seconds)
}

/// A-B repeat: where to jump back to, once the playhead passed `b`.
#[uniffi::export]
pub fn player_ab_jump(position: f64, a: f64, b: f64) -> Option<f64> {
    policy::ab_jump(position, a, b)
}

/// Double-tap skip length: 10 s, growing with quick repeats.
#[uniffi::export]
pub fn player_skip_amount(repeats: u32) -> f64 {
    policy::skip_amount(repeats)
}

/// One chapter of a video.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct VideoChapter {
    pub start: f64,
    pub title: String,
}

fn to_engine(list: &[VideoChapter]) -> Vec<chapters::Chapter> {
    list.iter().map(|c| chapters::Chapter { start: c.start, title: c.title.clone() }).collect()
}

/// Chapters listed in a description (none unless at least two, from 0:00).
#[uniffi::export]
pub fn chapters_from_description(text: String) -> Vec<VideoChapter> {
    chapters::parse(&text).into_iter().map(|c| VideoChapter { start: c.start, title: c.title }).collect()
}

/// Drops chapters past the end of a video of `duration` seconds.
#[uniffi::export]
pub fn chapters_fit(chapters: Vec<VideoChapter>, duration: f64) -> Vec<VideoChapter> {
    chapters::fit(to_engine(&chapters), duration).into_iter().map(|c| VideoChapter { start: c.start, title: c.title }).collect()
}

/// Index of the chapter playing at `time`.
#[uniffi::export]
pub fn chapter_index_at(chapters: Vec<VideoChapter>, time: f64) -> Option<u32> {
    chapters::at(&to_engine(&chapters), time).map(|i| i as u32)
}

/// Where "next chapter" goes from `time`.
#[uniffi::export]
pub fn chapter_next_start(chapters: Vec<VideoChapter>, time: f64) -> Option<f64> {
    chapters::next_start(&to_engine(&chapters), time)
}

/// Where "previous chapter" goes from `time`.
#[uniffi::export]
pub fn chapter_previous_start(chapters: Vec<VideoChapter>, time: f64) -> Option<f64> {
    chapters::previous_start(&to_engine(&chapters), time)
}

/// One run of a description: plain text, a link or a timestamp.
#[derive(uniffi::Enum, Clone, Debug, PartialEq)]
pub enum TextPiece {
    Plain { text: String },
    Link { url: String, rest: String },
    Stamp { seconds: f64, text: String },
}

/// A description split into text, links and timestamps (the website's
/// rich text, so both show the same tappable times).
#[uniffi::export]
pub fn description_pieces(text: String) -> Vec<TextPiece> {
    text::pieces(&text)
        .into_iter()
        .map(|p| match p {
            text::Piece::Text(t) => TextPiece::Plain { text: t.to_string() },
            text::Piece::Link { url, rest } => TextPiece::Link { url: url.to_string(), rest: rest.to_string() },
            text::Piece::Stamp { seconds, word } => TextPiece::Stamp { seconds, text: word.to_string() },
        })
        .collect()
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

/// One rendition: its label ("Original", "1080p") and the key the
/// server's URLs use ("original", "1080p").
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PlaybackQuality {
    pub name: String,
    pub key: String,
}

/// The rendition key in a variant URI: ".../hls/<key>/playlist.m3u8".
fn quality_key(uri: &str) -> String {
    let path = uri.split('?').next().unwrap_or(uri);
    let mut parts = path.rsplit('/');
    parts.next();
    parts.next().unwrap_or("").to_string()
}

/// A master line as a menu entry: the original is always Nyx Origin, even
/// from a master cached while it was still named by its size ("1080p").
fn quality_of(v: &m3u8::Variant) -> PlaybackQuality {
    let key = quality_key(&v.uri);
    let name = if key == "original" { m3u8::ORIGIN_NAME.to_string() } else { v.name.clone() };
    PlaybackQuality { name, key }
}

/// Where a video starts and what it offers.
#[derive(uniffi::Record, Clone, Debug)]
pub struct PlaybackPlan {
    /// Seconds to start at (0 = from the top), from the viewer's saved
    /// progress on the server and the resume rules.
    pub start_at: f64,
    /// The renditions the master playlist offers, best first.
    pub qualities: Vec<PlaybackQuality>,
    /// Auto-generated captions playlist is available.
    pub has_captions: bool,
    /// Chapters (from the post's description, else the source video's).
    pub chapters: Vec<VideoChapter>,
    /// End cards imported from the YouTube source (`end_cards_visible`
    /// says which are up at a given time).
    pub end_cards: Vec<EndCard>,
}

/// One end card: a video / playlist / channel / link tile over the video's
/// last seconds. `left`/`top`/`width` are fractions of the picture,
/// `aspect` its width/height. `post_id` = the same video on Nyxframe (open
/// it there); else `url` (YouTube or the link).
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct EndCard {
    pub kind: String,
    pub title: String,
    pub subtitle: String,
    /// Absolute URL (site-relative thumbnails are made absolute).
    pub image_url: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub aspect: f64,
    pub start: f64,
    pub end: f64,
    pub url: String,
    pub post_id: Option<i64>,
}

fn to_shared(c: &EndCard) -> endcards::EndCard {
    endcards::EndCard { kind: c.kind.clone(), title: c.title.clone(), start: c.start, end: c.end, ..Default::default() }
}

/// Indexes of the cards showing at `t` (and, once `ended`, the ones that
/// were up at the end).
#[uniffi::export]
pub fn end_cards_visible(cards: Vec<EndCard>, t: f64, duration: f64, ended: bool) -> Vec<u32> {
    let shared: Vec<endcards::EndCard> = cards.iter().map(to_shared).collect();
    endcards::visible(&shared, t, duration, ended).into_iter().map(|i| i as u32).collect()
}

/// A short label for a card's button (Apple TV): "Watch: Title",
/// "Channel: Name", "Open: Shop".
#[uniffi::export]
pub fn end_card_label(card: EndCard) -> String {
    let verb = match (card.kind.as_str(), card.post_id.is_some()) {
        (_, true) | ("video", _) => "Watch",
        ("playlist", _) => "Playlist",
        ("channel", _) | ("subscribe", _) => "Channel",
        _ => "Open",
    };
    let t: String = card.title.chars().take(40).collect();
    if t.is_empty() { verb.to_string() } else { format!("{verb}: {t}") }
}

fn parse_end_cards(v: &serde_json::Value, base: &str) -> Vec<EndCard> {
    endcards::from_api(v)
        .into_iter()
        .map(|c| EndCard {
            image_url: if c.image.starts_with('/') { format!("{}{}", base.trim_end_matches('/'), c.image) } else { c.image.clone() },
            kind: c.kind,
            title: c.title,
            subtitle: c.subtitle,
            left: c.left,
            top: c.top,
            width: c.width,
            aspect: c.aspect,
            start: c.start,
            end: c.end,
            url: c.url,
            post_id: c.post_id,
        })
        .collect()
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
            let master = i.exchange_json("GET", &format!("/api/media/{media_id}/hls/master.m3u8"), &{
                // v=2: the ladder from the probed source (same URL as the website).
                let mut q = q.clone();
                q.insert("v".to_string(), "2".to_string());
                q
            }, None).await.ok().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let extras: serde_json::Value = i.exchange_json("GET", &format!("/api/media/{media_id}/playback-extras"), &q, None).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            PlaybackPlan {
                start_at: policy::resume_position(saved, duration),
                qualities: m3u8::parse_master(&master).into_iter().map(|v| quality_of(&v)).filter(|q| !q.key.is_empty()).collect(),
                has_captions: extras["captions"]["status"].as_str() == Some("ready"),
                chapters: extras["chapters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| Some(VideoChapter { start: c.get("start")?.as_f64()?, title: c.get("title")?.as_str()?.to_string() }))
                    .collect(),
                end_cards: parse_end_cards(&extras["end_cards"], &i.base.read().unwrap_or_else(|e| e.into_inner()).clone()),
            }
        })
        .await
    }

    /// The message to show instead of playing when the server has locked
    /// the video (being re-encoded: its master answers 423), else None.
    /// For a player that failed on the stored file, which has no probe.
    pub async fn playback_lock(&self, media_id: i64) -> Option<String> {
        let i = self.inner.clone();
        on_rt(async move {
            match i.exchange_json("GET", &format!("/api/media/{media_id}/hls/master.m3u8"), &HashMap::new(), None).await {
                Err(CoreError::Server { status_code, .. }) => crate::transport::playback_status_message(status_code),
                _ => None,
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
            let base = format!("{}{}", i.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/'), vtt_path);
            Ok(Some(Arc::new(ScrubThumbnails { thumbs: vtt::parse_sprites(&text), base })))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_is_always_nyx_origin() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=6000000,NAME=\"1080p\"\n/api/media/7/hls/original/playlist.m3u8?pv=2\n#EXT-X-STREAM-INF:BANDWIDTH=900000,NAME=\"360p\"\n/api/media/7/hls/360p/playlist.m3u8?pv=2\n";
        let q: Vec<PlaybackQuality> = m3u8::parse_master(master).iter().map(quality_of).collect();
        assert_eq!(q[0], PlaybackQuality { name: "Nyx Origin".into(), key: "original".into() });
        assert_eq!(q[1], PlaybackQuality { name: "360p".into(), key: "360p".into() });
    }

    #[test]
    fn keys_and_pieces() {
        assert_eq!(quality_key("/api/media/4459/hls/original/playlist.m3u8"), "original");
        assert_eq!(quality_key("/api/media/1/hls/480p/playlist.m3u8?access=x"), "480p");
        let c = chapters_from_description("0:00 A\n1:00 B".into());
        assert_eq!(c.len(), 2);
        assert_eq!(chapter_index_at(c.clone(), 70.0), Some(1));
        assert_eq!(chapter_next_start(c, 5.0), Some(60.0));
        assert!(matches!(description_pieces("at 1:00".into())[1], TextPiece::Stamp { seconds, .. } if seconds == 60.0));
        let cards = parse_end_cards(&serde_json::json!([{ "kind": "video", "title": "Next", "image": "/api/media/5/thumb", "left": 0.1, "top": 0.2, "width": 0.3, "aspect": 1.77, "start": 10.0, "end": 20.0, "url": "https://youtu.be/x", "post_id": 5 }]), "https://nyx.example/");
        assert_eq!((cards[0].image_url.as_str(), cards[0].post_id), ("https://nyx.example/api/media/5/thumb", Some(5)));
        assert_eq!(end_cards_visible(cards.clone(), 15.0, 20.0, false), vec![0]);
        assert_eq!(end_card_label(cards[0].clone()), "Watch: Next");
    }
}
