//! Offline videos: save a video into the app to watch without a connection.
//!
//! Everything but the screens lives here: the queue, downloads that resume
//! where they stopped (HTTP Range), the on-disk index, a storage limit that
//! drops the longest-unwatched videos first, and revalidation (a post that
//! was deleted, made private or had downloads switched off since is
//! removed, so offline copies never outlive the owner's choice). Swift
//! shows `items()`, plays `local_path()` with AVPlayer and listens through
//! [`OfflineListener`].
//!
//! Files: `<dir>/<id>.mp4` (+ `.part` while downloading), `<dir>/<id>.jpg`
//! (poster), `<dir>/offline.json` (the index). The directory is the app's
//! Application Support (not Documents: offline copies stay inside the app).

use crate::{CoreError, Inner, NyxCore, RT};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use tokio::io::AsyncWriteExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum OfflineState {
    Queued,
    /// The server is still making the chosen quality; tried again shortly.
    Preparing,
    Downloading,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, uniffi::Record)]
pub struct OfflineItem {
    pub media_id: i64,
    pub title: String,
    pub creator: String,
    pub quality: String,
    pub state: OfflineState,
    /// 0...1 while downloading.
    pub progress: f64,
    pub bytes: u64,
    pub duration_seconds: f64,
    /// Unix seconds.
    pub saved_at: i64,
    pub last_played_at: i64,
    pub error: Option<String>,
    /// Absolute path of the poster (when downloaded).
    pub poster_path: Option<String>,
}

/// Swift's side: called on any change (progress at most every 1%).
#[uniffi::export(with_foreign)]
pub trait OfflineListener: Send + Sync {
    fn changed(&self, item: OfflineItem);
    fn removed(&self, media_id: i64);
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    items: Vec<OfflineItem>,
    #[serde(default)]
    limit_bytes: u64,
    #[serde(default)]
    default_quality: String,
    /// Smart downloads: delete a video once watched, then top up from Up next.
    #[serde(default)]
    smart: bool,
    /// Download only when the app says the conditions are right (Wi-Fi, charging).
    #[serde(default)]
    wifi_only: bool,
    /// Progress watched offline, sent when the server is reachable again:
    /// (media id, seconds, duration, when).
    #[serde(default)]
    pending_progress: Vec<(i64, f64, f64, i64)>,
}

#[derive(uniffi::Object)]
pub struct OfflineLibrary {
    core: Arc<Inner>,
    dir: PathBuf,
    index: Mutex<Index>,
    listener: RwLock<Option<Arc<dyn OfflineListener>>>,
    worker: AtomicBool,
    limit: AtomicU64,
    /// False while the app reports no Wi-Fi / not charging (with wifi_only on).
    conditions_ok: AtomicBool,
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// Qualities offered (the server's H.264 MP4 rungs; "original" = the file).
/// "720p-hevc" is the same picture in about 40% less space (HEVC; every Apple device since 2017 plays it).
/// Nyx Origin ladder (2026-12-20): 360p, 720p (and its HEVC twin) or the original.
pub const OFFLINE_QUALITIES: [&str; 4] = ["360p", "720p-hevc", "720p", "original"];

impl OfflineLibrary {
    fn video_path(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.mp4"))
    }
    fn part_path(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.mp4.part"))
    }
    fn poster_file(&self, id: i64) -> PathBuf {
        self.dir.join(format!("{id}.jpg"))
    }

    fn save_index(&self, ix: &Index) {
        let path = self.dir.join("offline.json");
        let tmp = self.dir.join("offline.json.tmp");
        if let Ok(b) = serde_json::to_vec(ix) {
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }

    /// Changes one item, saves the index and tells Swift.
    fn update(&self, id: i64, f: impl FnOnce(&mut OfflineItem)) -> Option<OfflineItem> {
        let item = {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            let it = ix.items.iter_mut().find(|i| i.media_id == id)?;
            f(it);
            let copy = it.clone();
            self.save_index(&ix);
            copy
        };
        if let Some(l) = self.listener.read().unwrap_or_else(|e| e.into_inner()).clone() {
            l.changed(item.clone());
        }
        Some(item)
    }

    fn notify_removed(&self, id: i64) {
        if let Some(l) = self.listener.read().unwrap_or_else(|e| e.into_inner()).clone() {
            l.removed(id);
        }
    }

    fn delete_files(&self, id: i64) {
        for p in [self.video_path(id), self.part_path(id), self.poster_file(id)] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Over the limit: drop Ready videos, longest unwatched first.
    fn enforce_limit(&self) {
        let limit = self.limit.load(Ordering::Relaxed);
        if limit == 0 {
            return;
        }
        let gone: Vec<i64> = {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            let mut total: u64 = ix.items.iter().map(|i| i.bytes).sum();
            let mut ready: Vec<(i64, i64, u64)> = ix.items.iter().filter(|i| i.state == OfflineState::Ready).map(|i| (i.last_played_at.max(i.saved_at), i.media_id, i.bytes)).collect();
            ready.sort();
            let mut gone = Vec::new();
            for (_, id, bytes) in ready {
                if total <= limit {
                    break;
                }
                total = total.saturating_sub(bytes);
                gone.push(id);
            }
            ix.items.retain(|i| !gone.contains(&i.media_id));
            self.save_index(&ix);
            gone
        };
        for id in gone {
            self.delete_files(id);
            self.notify_removed(id);
        }
    }

    /// Starts the download worker unless it is already running.
    fn kick(self: &Arc<Self>) {
        if !self.allowed_now() || self.worker.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        RT.spawn(async move {
            loop {
                let next = {
                    let ix = me.index.lock().unwrap_or_else(|e| e.into_inner());
                    ix.items.iter().find(|i| matches!(i.state, OfflineState::Queued | OfflineState::Downloading)).map(|i| (i.media_id, i.quality.clone()))
                };
                let Some((id, quality)) = next else { break };
                if !me.allowed_now() {
                    break;
                }
                match me.download(id, &quality).await {
                    Ok(true) => {
                        me.enforce_limit();
                    }
                    Ok(false) => {
                        // Still being encoded on the server: look again later.
                        me.update(id, |i| i.state = OfflineState::Preparing);
                    }
                    Err(e) => {
                        me.update(id, |i| {
                            i.state = OfflineState::Failed;
                            i.error = Some(e);
                        });
                    }
                }
            }
            me.worker.store(false, Ordering::SeqCst);
            // Preparing items: retry in 45 s.
            let waiting = me.index.lock().unwrap_or_else(|e| e.into_inner()).items.iter().any(|i| i.state == OfflineState::Preparing);
            if waiting {
                tokio::time::sleep(std::time::Duration::from_secs(45)).await;
                {
                    let mut ix = me.index.lock().unwrap_or_else(|e| e.into_inner());
                    for i in ix.items.iter_mut().filter(|i| i.state == OfflineState::Preparing) {
                        i.state = OfflineState::Queued;
                    }
                }
                me.kick();
            }
        });
    }

    /// The post's access key (private / unlisted links), from its detail.
    async fn access_key(&self, id: i64) -> Option<String> {
        let b = self.core.exchange_json("GET", &format!("/api/media/{id}"), &HashMap::new(), None).await.ok()?;
        let v: Value = serde_json::from_slice(&b).ok()?;
        v["media"]["url"].as_str()?.split("access=").nth(1).map(|a| a.split('&').next().unwrap_or("").to_string()).filter(|a| !a.is_empty())
    }

    /// One download. Ok(true) = done, Ok(false) = the quality isn't ready yet.
    async fn download(self: &Arc<Self>, id: i64, quality: &str) -> Result<bool, String> {
        let core = &self.core;
        // /download applies the owner's rules (private, downloads off, 18+);
        // the access key comes from the post's own file URL when it has one.
        let mut query = HashMap::new();
        if quality != "original" {
            query.insert("quality".to_string(), quality.to_string());
        }
        let detail: Value = core.exchange_json("GET", &format!("/api/media/{id}"), &HashMap::new(), None).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if let Some(a) = detail["media"]["url"].as_str().and_then(|u| u.split("access=").nth(1)).map(|a| a.split('&').next().unwrap_or("").to_string()).filter(|a| !a.is_empty()) {
            query.insert("access".to_string(), a);
        }
        let url = core.url(&format!("/api/media/{id}/download"), &query).map_err(|e| e.to_string())?;
        let part = self.part_path(id);
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        // The creator's "in the app only" rule is checked on this header.
        let mut req = core.http.get(&url).header("X-Nyx-Client", crate::sync::client_tag());
        if let Some(t) = core.bearer_for(&url) {
            req = req.bearer_auth(t);
        }
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let resp = req.send().await.map_err(|e| format!("Couldn't reach the server: {e}"))?;
        let status = resp.status().as_u16();
        if status == 403 {
            let why = resp.json::<Value>().await.ok().and_then(|v| v["detail"].as_str().map(str::to_string));
            return Err(why.unwrap_or_else(|| "This video can't be saved.".into()));
        }
        if status == 404 {
            return Err("This video isn't available any more.".into());
        }
        if !(status == 200 || status == 206) {
            return Err(format!("The server answered {status}."));
        }
        // Asked for a smaller quality but got the original (the MP4 is still
        // being made): wait for it unless the original is small anyway.
        let total_len = resp.content_length().unwrap_or(0) + if status == 206 { have } else { 0 };
        if quality != "original" && resp.headers().get("x-video-quality").is_none() && total_len > 300 * 1024 * 1024 {
            return Ok(false);
        }
        let mut f = if status == 206 && have > 0 {
            tokio::fs::OpenOptions::new().append(true).open(&part).await.map_err(|e| e.to_string())?
        } else {
            tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?
        };
        let mut done = if status == 206 { have } else { 0 };
        self.update(id, |i| {
            i.state = OfflineState::Downloading;
            i.error = None;
        });
        let mut last_pct = -1i64;
        let mut resp = resp;
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("The download stopped: {e}"))? {
            f.write_all(&chunk).await.map_err(|e| format!("Couldn't save: {e}"))?;
            done += chunk.len() as u64;
            let pct = if total_len > 0 { (done * 100 / total_len) as i64 } else { 0 };
            if pct != last_pct {
                last_pct = pct;
                self.update(id, |i| {
                    i.progress = if total_len > 0 { done as f64 / total_len as f64 } else { 0.0 };
                    i.bytes = done;
                });
            }
            // Removed while downloading.
            if !self.index.lock().unwrap_or_else(|e| e.into_inner()).items.iter().any(|i| i.media_id == id) {
                drop(f);
                let _ = std::fs::remove_file(&part);
                return Ok(true);
            }
        }
        f.flush().await.map_err(|e| e.to_string())?;
        drop(f);
        if total_len > 0 && done < total_len {
            return Err("The download was cut short; tap to try again.".into());
        }
        std::fs::rename(&part, self.video_path(id)).map_err(|e| e.to_string())?;
        // Poster for the offline list.
        let mut pq = HashMap::new();
        pq.insert("w".to_string(), "640".to_string());
        if let Some(a) = query.get("access") {
            pq.insert("access".to_string(), a.clone());
        }
        let poster = match core.exchange("GET", &format!("/api/media/{id}/thumb"), &pq, crate::transport::Payload::None, None).await {
            Ok(b) if !b.is_empty() => std::fs::write(self.poster_file(id), b).ok().map(|_| self.poster_file(id).to_string_lossy().into_owned()),
            _ => None,
        };
        self.update(id, |i| {
            i.state = OfflineState::Ready;
            i.progress = 1.0;
            i.bytes = done;
            i.poster_path = poster.clone();
            i.error = None;
        });
        Ok(true)
    }
}

#[uniffi::export]
impl OfflineLibrary {
    /// `directory`: where offline videos live (created if missing).
    #[uniffi::constructor]
    pub fn new(core: Arc<NyxCore>, directory: String) -> Arc<Self> {
        let dir = PathBuf::from(directory);
        let _ = std::fs::create_dir_all(&dir);
        let mut index: Index = std::fs::read(dir.join("offline.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // A Ready item whose file vanished (iOS cleared it, a restore): drop it.
        index.items.retain(|i| i.state != OfflineState::Ready || Path::new(&dir).join(format!("{}.mp4", i.media_id)).exists());
        let limit = index.limit_bytes;
        let me = Arc::new(Self { core: core.inner.clone(), dir, index: Mutex::new(index), listener: RwLock::new(None), worker: AtomicBool::new(false), limit: AtomicU64::new(limit), conditions_ok: AtomicBool::new(true) });
        me
    }

    pub fn set_listener(&self, listener: Option<Arc<dyn OfflineListener>>) {
        *self.listener.write().unwrap_or_else(|e| e.into_inner()) = listener;
    }

    /// Everything saved or on its way, newest first.
    pub fn items(&self) -> Vec<OfflineItem> {
        let mut v = self.index.lock().unwrap_or_else(|e| e.into_inner()).items.clone();
        v.sort_by(|a, b| b.saved_at.cmp(&a.saved_at));
        v
    }

    pub fn item(&self, media_id: i64) -> Option<OfflineItem> {
        self.index.lock().unwrap_or_else(|e| e.into_inner()).items.iter().find(|i| i.media_id == media_id).cloned()
    }

    /// The saved file to play (and marks it watched now), if ready.
    pub fn local_path(&self, media_id: i64) -> Option<String> {
        let path = self.video_path(media_id);
        let ready = self.item(media_id).is_some_and(|i| i.state == OfflineState::Ready) && path.exists();
        if !ready {
            return None;
        }
        self.update(media_id, |i| i.last_played_at = now());
        Some(path.to_string_lossy().into_owned())
    }

    /// Saves a video for offline viewing (or retries a failed one).
    pub fn save(self: Arc<Self>, media_id: i64, quality: String, title: String, creator: String, duration_seconds: f64) {
        let quality = if OFFLINE_QUALITIES.contains(&quality.as_str()) { quality } else { "720p".into() };
        {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            match ix.items.iter_mut().find(|i| i.media_id == media_id) {
                Some(i) if i.state == OfflineState::Ready => return,
                Some(i) => {
                    i.state = OfflineState::Queued;
                    i.error = None;
                    if i.quality != quality {
                        i.quality = quality.clone();
                        let _ = std::fs::remove_file(self.part_path(media_id));
                    }
                }
                None => ix.items.push(OfflineItem {
                    media_id,
                    title,
                    creator,
                    quality,
                    state: OfflineState::Queued,
                    progress: 0.0,
                    bytes: 0,
                    duration_seconds,
                    saved_at: now(),
                    last_played_at: 0,
                    error: None,
                    poster_path: None,
                }),
            }
            self.save_index(&ix);
        }
        if let Some(it) = self.item(media_id) {
            if let Some(l) = self.listener.read().unwrap_or_else(|e| e.into_inner()).clone() {
                l.changed(it);
            }
        }
        self.kick();
    }

    pub fn remove(&self, media_id: i64) {
        {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            ix.items.retain(|i| i.media_id != media_id);
            self.save_index(&ix);
        }
        self.delete_files(media_id);
        self.notify_removed(media_id);
    }

    /// Bytes on disk (finished videos + partial downloads).
    pub fn usage_bytes(&self) -> u64 {
        self.index.lock().unwrap_or_else(|e| e.into_inner()).items.iter().map(|i| i.bytes).sum()
    }

    /// The quality new saves use (720p until changed).
    pub fn default_quality(&self) -> String {
        let q = self.index.lock().unwrap_or_else(|e| e.into_inner()).default_quality.clone();
        if OFFLINE_QUALITIES.contains(&q.as_str()) { q } else { "720p".into() }
    }

    pub fn set_default_quality(&self, quality: String) {
        if OFFLINE_QUALITIES.contains(&quality.as_str()) {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            ix.default_quality = quality;
            self.save_index(&ix);
        }
    }

    pub fn limit_bytes(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// 0 = no limit. Over it, the longest-unwatched videos go first.
    pub fn set_limit_bytes(&self, bytes: u64) {
        self.limit.store(bytes, Ordering::Relaxed);
        {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            ix.limit_bytes = bytes;
            self.save_index(&ix);
        }
        self.enforce_limit();
    }

    /// After launch: carries on with unfinished downloads.
    pub fn resume(self: Arc<Self>) {
        {
            let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
            for i in ix.items.iter_mut().filter(|i| matches!(i.state, OfflineState::Downloading | OfflineState::Preparing)) {
                i.state = OfflineState::Queued;
            }
        }
        self.kick();
    }

    /// Removes saved videos the viewer may no longer watch (deleted, made
    /// private, downloads switched off). Returns how many went. Network
    /// trouble removes nothing.
    pub async fn revalidate(self: Arc<Self>) -> u32 {
        let me = self.clone();
        crate::on_rt(async move {
            let ids: Vec<i64> = me.index.lock().unwrap_or_else(|e| e.into_inner()).items.iter().filter(|i| i.state == OfflineState::Ready).map(|i| i.media_id).collect();
            let mut gone = 0;
            for id in ids {
                // A 1-byte ranged request to /download: the server answers
                // 403/404 when the owner's rules no longer let this viewer
                // save the video.
                let mut q = HashMap::new();
                if let Some(a) = me.access_key(id).await {
                    q.insert("access".to_string(), a);
                }
                let Ok(url) = me.core.url(&format!("/api/media/{id}/download"), &q) else { continue };
                let mut req = me.core.http.get(&url).header("Range", "bytes=0-0").header("X-Nyx-Client", crate::sync::client_tag());
                if let Some(t) = me.core.bearer_for(&url) {
                    req = req.bearer_auth(t);
                }
                if let Ok(resp) = req.send().await {
                    if matches!(resp.status().as_u16(), 403 | 404 | 410) {
                        me.remove(id);
                        gone += 1;
                    }
                }
            }
            gone
        })
        .await
    }

    /// Tells the account which videos this device keeps (Settings > Devices
    /// on any device) and deletes the ones another device asked to remove.
    /// Returns how many were removed. Network trouble changes nothing.
    pub async fn sync_with_account(self: Arc<Self>) -> u32 {
        let me = self.clone();
        crate::on_rt(async move {
            let list: Vec<crate::sync::DownloadReport> = me
                .index
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .items
                .iter()
                .filter(|i| i.state == OfflineState::Ready)
                .map(|i| crate::sync::DownloadReport { media_id: i.media_id, quality: i.quality.clone(), bytes: i.bytes as i64 })
                .collect();
            let body = serde_json::json!({ "items": list });
            let Ok(bytes) = me.core.exchange_json("PUT", "/api/me/downloads", &HashMap::new(), Some(body.to_string().into_bytes())).await else { return 0 };
            let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            let mut n = 0;
            for id in v["remove"].as_array().into_iter().flatten().filter_map(Value::as_i64) {
                me.remove(id);
                n += 1;
            }
            n
        })
        .await
    }
}

impl OfflineLibrary {
    fn allowed_now(&self) -> bool {
        let wifi_only = self.index.lock().unwrap_or_else(|e| e.into_inner()).wifi_only;
        !wifi_only || self.conditions_ok.load(Ordering::Relaxed)
    }

    fn with_index<T>(&self, f: impl FnOnce(&mut Index) -> T) -> T {
        let mut ix = self.index.lock().unwrap_or_else(|e| e.into_inner());
        let out = f(&mut ix);
        self.save_index(&ix);
        out
    }
}

#[uniffi::export]
impl OfflineLibrary {
    pub fn smart(&self) -> bool {
        self.index.lock().unwrap_or_else(|e| e.into_inner()).smart
    }

    /// Smart downloads: watched videos go, the next ones from Up next come.
    pub fn set_smart(&self, on: bool) {
        self.with_index(|ix| ix.smart = on);
    }

    pub fn wifi_only(&self) -> bool {
        self.index.lock().unwrap_or_else(|e| e.into_inner()).wifi_only
    }

    pub fn set_wifi_only(self: Arc<Self>, on: bool) {
        self.with_index(|ix| ix.wifi_only = on);
        self.kick();
    }

    /// The app reports Wi-Fi (and charging, when it wants that too); downloads wait while false.
    pub fn set_conditions_ok(self: Arc<Self>, ok: bool) {
        self.conditions_ok.store(ok, Ordering::Relaxed);
        if ok {
            self.kick();
        }
    }

    /// Where a saved video was left, kept until the server hears it.
    pub fn record_progress(&self, media_id: i64, position_seconds: f64, duration_seconds: f64) {
        self.with_index(|ix| {
            ix.pending_progress.retain(|p| p.0 != media_id);
            ix.pending_progress.push((media_id, position_seconds, duration_seconds, now()));
            if ix.pending_progress.len() > 500 {
                ix.pending_progress.remove(0);
            }
            if let Some(i) = ix.items.iter_mut().find(|i| i.media_id == media_id) {
                i.last_played_at = now();
            }
        });
    }

    /// Sends progress watched offline; returns how many went through.
    pub async fn flush_progress(self: Arc<Self>) -> u32 {
        let me = self.clone();
        crate::on_rt(async move {
            let list = me.index.lock().unwrap_or_else(|e| e.into_inner()).pending_progress.clone();
            let mut sent = Vec::new();
            for (id, pos, dur, _) in list {
                let body = serde_json::json!({ "position_seconds": pos, "duration_seconds": dur });
                match me.core.exchange_json("POST", &format!("/api/media/{id}/watch-progress"), &HashMap::new(), Some(body.to_string().into_bytes())).await {
                    Ok(_) => sent.push(id),
                    // Gone or no longer allowed: drop it too.
                    Err(CoreError::Server { status_code: 403 | 404 | 410, .. }) => sent.push(id),
                    Err(_) => break,
                }
            }
            let n = sent.len() as u32;
            me.with_index(|ix| ix.pending_progress.retain(|p| !sent.contains(&p.0)));
            n
        })
        .await
    }

    /// A saved video played to the end: with smart downloads on it's
    /// deleted and the next unsaved videos from Up next (up to 3) are saved.
    pub async fn finished_watching(self: Arc<Self>, media_id: i64) -> u32 {
        if !self.smart() {
            return 0;
        }
        self.remove(media_id);
        let me = self.clone();
        crate::on_rt(async move {
            let Ok(b) = me.core.exchange_json("GET", "/api/me/queue", &HashMap::new(), None).await else { return 0 };
            let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            let mut n = 0;
            for m in v["media"].as_array().into_iter().flatten() {
                if n >= 3 {
                    break;
                }
                let Some(id) = m["id"].as_i64() else { continue };
                if id == media_id || me.item(id).is_some() || m["media_kind"].as_str() != Some("video") {
                    continue;
                }
                let q = me.default_quality();
                me.clone().save(id, q, m["title"].as_str().unwrap_or("").into(), m["username"].as_str().unwrap_or("").into(), m["duration_seconds"].as_f64().unwrap_or(0.0));
                n += 1;
            }
            n
        })
        .await
    }

    /// Videos queued for this phone (from the TV or the website's "Save on my
    /// iPhone"): starts saving them and clears them from the queue.
    pub async fn pull_queue(self: Arc<Self>) -> u32 {
        let me = self.clone();
        crate::on_rt(async move {
            let Ok(b) = me.core.exchange_json("GET", "/api/me/offline-queue", &HashMap::new(), None).await else { return 0 };
            let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            let mut n = 0;
            for q in v["items"].as_array().into_iter().flatten() {
                let Some(id) = q["media_id"].as_i64() else { continue };
                if me.item(id).is_none() {
                    let detail: Value = me.core.exchange_json("GET", &format!("/api/media/{id}"), &HashMap::new(), None).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
                    let m = &detail["media"];
                    let quality = q["quality"].as_str().filter(|q| OFFLINE_QUALITIES.contains(q)).map(str::to_string).unwrap_or_else(|| me.default_quality());
                    me.clone().save(id, quality, m["title"].as_str().unwrap_or("").into(), m["username"].as_str().unwrap_or("").into(), m["duration_seconds"].as_f64().unwrap_or(0.0));
                    n += 1;
                }
                let _ = me.core.exchange_json("DELETE", &format!("/api/me/offline-queue/{id}"), &HashMap::new(), None).await;
            }
            n
        })
        .await
    }
}

/// Queue a video for this account's phone (the Apple TV's "Save on my iPhone").
#[uniffi::export]
impl NyxCore {
    pub async fn queue_for_phone(&self, media_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        crate::on_rt(async move { i.send(reqwest::Method::POST, "/api/me/offline-queue", Some(serde_json::json!({ "media_id": media_id }))).await.map(|_| ()) }).await
    }
}

/// The offline quality choices, best last.
#[uniffi::export]
pub fn offline_qualities() -> Vec<String> {
    OFFLINE_QUALITIES.iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoStore;
    impl crate::PlatformStore for NoStore {
        fn load_token(&self) -> Option<String> {
            None
        }
        fn save_token(&self, _token: Option<String>) {}
        fn load_value(&self, _: String) -> Option<String> {
            None
        }
        fn save_value(&self, _: String, _: Option<String>) {}
    }

    fn lib(dir: &Path) -> Arc<OfflineLibrary> {
        OfflineLibrary::new(NyxCore::new(String::new(), Arc::new(NoStore)), dir.to_string_lossy().into_owned())
    }

    #[test]
    fn index_round_trips_and_limit_drops_oldest() {
        let dir = std::env::temp_dir().join(format!("nyx-offline-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let l = lib(&dir);
        {
            let mut ix = l.index.lock().unwrap_or_else(|e| e.into_inner());
            for (id, played) in [(1, 100), (2, 300), (3, 200)] {
                std::fs::write(dir.join(format!("{id}.mp4")), vec![0u8; 10]).unwrap();
                ix.items.push(OfflineItem { media_id: id, title: format!("v{id}"), creator: String::new(), quality: "720p".into(), state: OfflineState::Ready, progress: 1.0, bytes: 100, duration_seconds: 1.0, saved_at: 1, last_played_at: played, error: None, poster_path: None });
            }
            l.save_index(&ix);
        }
        // Reloads from disk.
        let l = lib(&dir);
        assert_eq!(l.items().len(), 3);
        assert_eq!(l.usage_bytes(), 300);
        l.set_limit_bytes(200);
        let left: Vec<i64> = l.items().iter().map(|i| i.media_id).collect();
        assert!(!left.contains(&1) && left.contains(&2) && left.contains(&3), "{left:?}");
        assert!(!dir.join("1.mp4").exists());
        assert!(l.local_path(2).is_some());
        assert!(l.local_path(1).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
