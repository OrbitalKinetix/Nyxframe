//! Apple TV: sign in with a code, the QR code that carries it, Home in one
//! call, unread counts, the Top Shelf snapshot, what plays next, and the
//! Watch row's preview streams. Swift draws; the decisions are here.

use crate::{CoreError, FeedItem, NyxCore, item_of, on_rt};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

// ---- sign in with a code ------------------------------------------------------------------------
/// A code the TV shows (and the QR code's link) while it waits.
#[derive(uniffi::Record, Clone, Debug)]
pub struct DeviceLink {
    /// Secret: only this TV polls with it.
    pub device_code: String,
    /// "ABCD-2345": typed on the phone or computer.
    pub user_code: String,
    /// "https://…/link".
    pub verify_url: String,
    /// The same with the code filled in (what the QR code opens).
    pub verify_url_complete: String,
    pub expires_in_seconds: u32,
    pub interval_seconds: u32,
}

#[derive(uniffi::Enum, Clone, Debug, PartialEq)]
pub enum DeviceLinkStatus {
    /// Not approved yet: poll again after the interval.
    Pending,
    /// Polled too fast: wait a little longer.
    SlowDown,
    /// The code ran out (10 minutes): ask for a new one.
    Expired,
    /// Signed in; the core now holds (and has stored) the session.
    Approved { username: String },
}

/// A QR code as rows of dark (true) / light modules, `size` x `size`.
#[derive(uniffi::Record, Clone, Debug)]
pub struct QrCode {
    pub size: u32,
    pub modules: Vec<bool>,
}

/// The QR code for `text` (medium error correction, no quiet zone: the
/// view adds its own margin). None if the text is too long for a QR code.
#[uniffi::export]
pub fn qr_code(text: String) -> Option<QrCode> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let size = code.width() as u32;
    let modules = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Some(QrCode { size, modules })
}

// ---- unread -------------------------------------------------------------------------------------------
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct UnreadCounts {
    pub notifications: u32,
    pub messages: u32,
}

// ---- Top Shelf ------------------------------------------------------------------------------------------
#[derive(Serialize)]
struct ShelfItem {
    id: i64,
    title: String,
    /// The poster on the server (absolute, with its access token).
    image_url: String,
    /// 0...1 watched (Continue watching only).
    progress: Option<f64>,
    /// Opens the post.
    display_link: String,
    /// Starts playing it (where the viewer left off).
    play_link: String,
}

#[derive(Serialize)]
struct ShelfSection {
    title: String,
    items: Vec<ShelfItem>,
}

#[derive(Serialize)]
struct ShelfSnapshot {
    updated_at: i64,
    sections: Vec<ShelfSection>,
}

/// Posts per Top Shelf section (tvOS shows about five across).
const SHELF_PER_SECTION: usize = 10;
/// Poster width for the Top Shelf (16:9 items are ~400 pt wide at 2x).
const SHELF_IMAGE_WIDTH: &str = "800";

/// Seconds the "Up next" card counts down before the next video starts.
#[uniffi::export]
pub fn up_next_countdown_seconds() -> u32 {
    8
}

/// Seconds before the end at which "Up next" is offered.
#[uniffi::export]
pub fn up_next_offer_seconds(duration: f64) -> f64 {
    if duration <= 0.0 { 0.0 } else { (duration * 0.05).clamp(5.0, 20.0) }
}

/// What plays after a video.
#[derive(uniffi::Record, Clone, Debug)]
pub struct UpNext {
    pub id: i64,
    pub title: String,
    pub creator: String,
    pub poster_url: Option<String>,
    /// Several videos played on their own in a row: ask "Still watching?"
    /// instead of counting down.
    pub ask_still_watching: bool,
}

fn up_next_of(item: &FeedItem) -> UpNext {
    UpNext {
        id: item.id,
        title: item.title.clone().filter(|t| !t.trim().is_empty()).unwrap_or_else(|| "Untitled".into()),
        creator: item.display_name.clone().or(item.username.clone()).unwrap_or_default(),
        poster_url: item.poster_url.clone(),
        ask_still_watching: autoplay::should_ask(),
    }
}

/// Autoplay memory for this run of the app: what already played (so "Up
/// next" never bounces between two videos that are each other's closest
/// match) and how many videos started on their own in a row.
mod autoplay {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    /// Videos played this session that "Up next" won't offer again.
    const REMEMBER: usize = 40;
    /// Videos that may start on their own in a row before asking.
    pub const ASK_AFTER: u32 = 3;
    /// An autoplay chain older than this starts over.
    const CHAIN_SECONDS: u64 = 3 * 3600;

    struct State {
        played: VecDeque<i64>,
        run: u32,
        last_auto: u64,
    }
    static ST: Mutex<State> = Mutex::new(State { played: VecDeque::new(), run: 0, last_auto: 0 });

    fn now() -> u64 {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
    fn st() -> std::sync::MutexGuard<'static, State> {
        ST.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn played(id: i64) {
        let mut s = st();
        s.played.retain(|p| *p != id);
        s.played.push_back(id);
        while s.played.len() > REMEMBER {
            s.played.pop_front();
        }
    }
    pub fn seen(id: i64) -> bool {
        st().played.contains(&id)
    }
    pub fn should_ask() -> bool {
        let s = st();
        s.run >= ASK_AFTER && now().saturating_sub(s.last_auto) < CHAIN_SECONDS
    }
    /// `auto`: the countdown ran out; otherwise someone chose to play.
    pub fn started(auto: bool) {
        let mut s = st();
        let t = now();
        if !auto || t.saturating_sub(s.last_auto) >= CHAIN_SECONDS {
            s.run = 0;
        }
        if auto {
            s.run += 1;
            s.last_auto = t;
        }
    }
    #[cfg(test)]
    pub fn reset() {
        let mut s = st();
        s.played.clear();
        s.run = 0;
        s.last_auto = 0;
    }
}

/// The next video started: `automatically` when the "Up next" countdown ran
/// out, false when someone pressed Play Now or "Still watching? Continue".
#[uniffi::export]
pub fn up_next_started(automatically: bool) {
    autoplay::started(automatically);
}

/// The access query ("access=…") of a post's file URL, if any.
fn access_of(url: Option<&str>) -> String {
    url.and_then(|u| u.split_once('?')).map(|(_, q)| q.split('&').find(|kv| kv.starts_with("access=")).unwrap_or("").to_string()).unwrap_or_default()
}

/// The muted preview stream for the Watch row: the 480p rendition, the
/// one the website's hover previews use (so it is usually made already and
/// is light to stream), never the full-quality ladder.
#[uniffi::export]
pub fn preview_stream_url(item: FeedItem) -> Option<String> {
    if !item.is_video || item.locked {
        return None;
    }
    let url = item.url.as_deref()?;
    let base = url.split('?').next()?.strip_suffix("/file")?;
    let access = access_of(Some(url));
    Some(format!("{base}/hls/480p/playlist.m3u8{}", if access.is_empty() { String::new() } else { format!("?{access}") }))
}

/// How long the Watch row waits after focus settles before starting a
/// preview (skimming along the row starts none).
#[uniffi::export]
pub fn preview_settle_millis() -> u64 {
    450
}

#[uniffi::export]
impl NyxCore {
    /// Asks the server for a sign-in code for this TV.
    pub async fn device_link_start(&self, device_name: String) -> Result<DeviceLink, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, "/api/auth/device/start", Some(json!({ "device": device_name }))).await?;
            let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
            if s("device_code").is_empty() {
                return Err(CoreError::Decoding { message: "no device code".into() });
            }
            Ok(DeviceLink {
                device_code: s("device_code"),
                user_code: s("user_code"),
                verify_url: s("verify_url"),
                verify_url_complete: s("verify_url_complete"),
                expires_in_seconds: v["expires_in"].as_u64().unwrap_or(600) as u32,
                interval_seconds: v["interval"].as_u64().unwrap_or(2).max(1) as u32,
            })
        })
        .await
    }

    /// One poll. On approval the session token is stored (Keychain) and
    /// every cached response dropped, like a password sign-in.
    pub async fn device_link_poll(&self, device_code: String) -> Result<DeviceLinkStatus, CoreError> {
        let i = self.inner.clone();
        let v = on_rt(async move { i.send(reqwest::Method::POST, "/api/auth/device/poll", Some(json!({ "device_code": device_code }))).await }).await?;
        Ok(match v["status"].as_str().unwrap_or("pending") {
            "approved" => {
                let token = v["token"].as_str().filter(|t| !t.is_empty()).ok_or(CoreError::Decoding { message: "no token".into() })?;
                self.set_token(Some(token.to_string()));
                DeviceLinkStatus::Approved { username: v["user"]["username"].as_str().unwrap_or_default().to_string() }
            }
            "slow_down" => DeviceLinkStatus::SlowDown,
            "expired" => DeviceLinkStatus::Expired,
            _ => DeviceLinkStatus::Pending,
        })
    }

    /// Signs in the TV showing `code` as this account (iPhone: "Link a
    /// TV"). Returns the device's name.
    pub async fn device_link_approve(&self, code: String) -> Result<String, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, "/api/auth/device/approve", Some(json!({ "code": code }))).await?;
            Ok(v["device"].as_str().unwrap_or("TV").to_string())
        })
        .await
    }

    /// Home for the TV in one request: `{hero, shelves: [{key, title,
    /// media}]}` as JSON (the views decode the posts with their own model).
    /// Kept 30 s; the last good copy is served if the server can't be
    /// reached.
    pub async fn tv_home(&self) -> Result<Vec<u8>, CoreError> {
        self.request_cached("/api/tv/home".into(), HashMap::new(), 30.0).await
    }

    /// Unread notifications and messages (signed in), one small request.
    pub async fn unread_counts(&self) -> Result<UnreadCounts, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::GET, "/api/me/unread", None).await?;
            Ok(UnreadCounts { notifications: v["notifications"].as_u64().unwrap_or(0) as u32, messages: v["messages"].as_u64().unwrap_or(0) as u32 })
        })
        .await
    }

    /// The video that plays after `media_id`: the next video in the list it
    /// was opened from, else the first of its "more like this", else one
    /// trending now. Locked and image posts are skipped, and so is anything
    /// already played this session.
    pub async fn up_next(&self, media_id: i64, sibling_ids: Vec<i64>) -> Option<UpNext> {
        let i = self.inner.clone();
        autoplay::played(media_id);
        on_rt(async move {
            let after: Vec<i64> = sibling_ids.iter().skip_while(|id| **id != media_id).skip(1).filter(|id| !autoplay::seen(**id)).take(8).copied().collect();
            for id in after {
                if let Ok(v) = i.send(reqwest::Method::GET, &format!("/api/media/{id}"), None).await {
                    if let Ok(item) = item_of(&v["media"]) {
                        if item.is_video && !item.locked {
                            return Some(up_next_of(&item));
                        }
                    }
                }
            }
            // Never back to something this session already played (two videos
            // that are each other's closest match would bounce forever).
            let pick = |list: Vec<FeedItem>| list.into_iter().find(|f| f.is_video && !f.locked && f.id != media_id && !autoplay::seen(f.id));
            // "More like this" from the post itself.
            if let Ok(v) = i.send(reqwest::Method::GET, &format!("/api/media/{media_id}"), None).await {
                let list: Vec<FeedItem> = serde_json::from_value::<Vec<FeedItem>>(v["similar"].clone()).unwrap_or_default().into_iter().map(FeedItem::finish).collect();
                if let Some(f) = pick(list) {
                    return Some(up_next_of(&f));
                }
            }
            let trending = i.media("/api/media/trending?days=7&limit=20").await.unwrap_or_default();
            pick(trending).map(|f| up_next_of(&f))
        })
        .await
    }

    /// Writes the Top Shelf snapshot into `directory` (the App Group
    /// folder): `topshelf.json`. The Top Shelf extension (tvOS requires it
    /// to be its own small process) only reads it. Returns how many posts
    /// it holds.
    pub async fn refresh_top_shelf(&self, directory: String) -> Result<u32, CoreError> {
        let i = self.inner.clone();
        let signed_in = self.is_signed_in();
        on_rt(async move {
            let dir = Path::new(&directory);
            std::fs::create_dir_all(dir).map_err(|e| CoreError::Network { message: e.to_string() })?;
            let none = HashMap::new();
            let get = |path: String| {
                let i = i.clone();
                let none = none.clone();
                async move { i.exchange_json("GET", &path, &none, None).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default() }
            };
            let list = |v: Value| -> Vec<Value> { v["media"].as_array().cloned().unwrap_or_default() };
            let mut raw: Vec<(String, Vec<Value>, bool)> = Vec::new();
            if signed_in {
                raw.push(("Continue Watching".into(), list(get(format!("/api/me/continue-watching?limit={SHELF_PER_SECTION}")).await), true));
            }
            raw.push(("Trending on Nyxframe".into(), list(get(format!("/api/media/trending?days=7&limit={}", SHELF_PER_SECTION * 2)).await), false));
            raw.push(("New Videos".into(), list(get(format!("/api/media?media_kind=video&sort=new&limit={}", SHELF_PER_SECTION * 2)).await), false));
            let mut seen = std::collections::HashSet::new();
            let mut sections = Vec::new();
            let mut count = 0u32;
            for (title, rows, with_progress) in raw {
                let mut items = Vec::new();
                for m in &rows {
                    if items.len() >= SHELF_PER_SECTION {
                        break;
                    }
                    let id = m["id"].as_i64().or_else(|| m["id"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                    // Locked posts never reach the Home screen; trending
                    // images are fine, but a post shows once across sections.
                    if id <= 0 || m["locked"].as_bool() == Some(true) || m["is_adult"].as_bool() == Some(true) || !seen.insert(id) {
                        continue;
                    }
                    // The Home screen (not this app) loads the picture, so
                    // it gets the server URL (with the access token).
                    let Some(image_url) = m["thumb_url"].as_str().filter(|u| u.starts_with("http")).map(|u| if u.contains("w=640") { u.replacen("w=640", &format!("w={SHELF_IMAGE_WIDTH}"), 1) } else { u.to_string() }) else { continue };
                    let progress = with_progress
                        .then(|| {
                            let (p, d) = (m["watch_position_seconds"].as_f64()?, m["watch_duration_seconds"].as_f64()?);
                            (d > 0.0).then(|| (p / d).clamp(0.0, 1.0))
                        })
                        .flatten();
                    let is_video = m["media_kind"].as_str() == Some("video");
                    let resume = m["watch_position_seconds"].as_f64().filter(|_| with_progress).unwrap_or(0.0);
                    items.push(ShelfItem {
                        id,
                        title: m["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or("Untitled").to_string(),
                        image_url,
                        progress,
                        display_link: crate::links::app_link_for_media(id, None, None),
                        // A start time means "play now" to the TV app.
                        play_link: if is_video { crate::links::app_link_for_media(id, Some(resume.max(0.0)), None) } else { crate::links::app_link_for_media(id, None, None) },
                    });
                    count += 1;
                }
                if !items.is_empty() {
                    sections.push(ShelfSection { title, items });
                }
            }
            let snap = ShelfSnapshot { updated_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0), sections };
            let body = serde_json::to_vec(&snap).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
            let tmp = dir.join("topshelf.json.tmp");
            std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, dir.join("topshelf.json"))).map_err(|e| CoreError::Network { message: e.to_string() })?;
            Ok(count)
        })
        .await
    }

    /// The posts search by meaning finds (CLIP: "red car at night"), or
    /// an empty list when the site has it off.
    pub async fn search_by_meaning(&self, query: String, limit: u32) -> Vec<FeedItem> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = query.trim().to_string();
            if q.chars().count() < 3 {
                return Vec::new();
            }
            i.media(&format!("/api/search/meaning?q={}&limit={limit}", urlencoding::encode(&q))).await.unwrap_or_default()
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autoplay_remembers_and_asks() {
        autoplay::reset();
        autoplay::played(8069);
        autoplay::played(8066);
        assert!(autoplay::seen(8069) && autoplay::seen(8066) && !autoplay::seen(1));
        for _ in 0..autoplay::ASK_AFTER - 1 {
            up_next_started(true);
        }
        assert!(!autoplay::should_ask());
        up_next_started(true);
        assert!(autoplay::should_ask());
        up_next_started(false);
        assert!(!autoplay::should_ask());
        for id in 0..100 {
            autoplay::played(id);
        }
        assert!(!autoplay::seen(8069), "only the last 40 are remembered");
        autoplay::reset();
    }

    #[test]
    fn qr_codes_are_square() {
        let q = qr_code("https://nyxframe.example/link?code=BCDF2345".into()).unwrap();
        assert!(q.size >= 21);
        assert_eq!(q.modules.len() as u32, q.size * q.size);
        // Finder pattern: the top-left corner is dark.
        assert!(q.modules[0]);
    }

    #[test]
    fn up_next_timing() {
        assert_eq!(up_next_offer_seconds(0.0), 0.0);
        assert_eq!(up_next_offer_seconds(60.0), 5.0);
        assert_eq!(up_next_offer_seconds(3600.0), 20.0);
        assert!(up_next_countdown_seconds() > 3);
    }

    #[test]
    fn preview_uses_480p_with_the_access_token() {
        let mut item: FeedItem = serde_json::from_value(json!({
            "id": 5, "media_kind": "video", "url": "https://x.test/api/media/5/file?access=abc&x=1", "user_id": 1,
            "like_count": 0, "comment_count": 0, "views": 0, "liked_by_me": false, "bookmarked_by_me": false,
            "is_adult": false, "locked": false, "direct_play": false, "tags": []
        }))
        .unwrap();
        item.is_video = true;
        assert_eq!(preview_stream_url(item.clone()).as_deref(), Some("https://x.test/api/media/5/hls/480p/playlist.m3u8?access=abc"));
        item.locked = true;
        assert_eq!(preview_stream_url(item), None);
    }
}
