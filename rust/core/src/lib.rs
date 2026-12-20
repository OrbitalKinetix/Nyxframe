//! Nyxframe app core for the iOS and Apple TV apps (Swift module
//! `NyxframeCore`): HTTP client + session token, the feed/detail models, and
//! the calls the immersive feed makes. Swift keeps the SwiftUI views and
//! provides storage (Keychain) through `PlatformStore`.

uniffi::setup_scaffolding!();

mod admin;
mod agecheck;
mod community;
mod edit;
mod signin;
mod sync;
mod social;
mod forms;
mod nocturne;
mod offline;
mod links;
mod widget;
mod tv;
mod music;
mod watching;
mod tv_browse;
mod tv_prism;
mod shower;
mod player;
mod playlists;
mod uploads;
pub use uploads::*;
mod transport;
pub use transport::{FormFile, ProbeReply};
pub use nocturne::*;
pub use offline::*;
pub use links::*;
pub use music::*;
pub use watching::*;
pub use social::*;
pub use tv_browse::*;
pub use tv::*;
pub use signin::*;
pub use sync::*;

use serde::Deserialize;
use serde_json::{Value, json};
use std::future::Future;
use std::sync::{Arc, LazyLock, RwLock};
use std::time::Duration;

pub(crate) static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("nyxframe-core").enable_all().build().expect("tokio runtime"));

pub(crate) async fn on_rt<F, T>(f: F) -> T
where
    F: Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    RT.spawn(f).await.expect("core task panicked")
}

#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

// ---- errors / storage ----------------------------------------------------------------------------
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("{message}")]
    Network { message: String },
    #[error("{message}")]
    Server { status_code: u16, message: String },
    #[error("Please sign in again.")]
    Unauthorized,
    #[error("Couldn't read the server's response.")]
    Decoding { message: String },
}

/// Text for an error banner.
#[uniffi::export]
pub fn core_error_message(error: &CoreError) -> String {
    error.to_string()
}

/// Swift provides where things live: the session token in the Keychain.
#[uniffi::export(with_foreign)]
pub trait PlatformStore: Send + Sync {
    fn load_token(&self) -> Option<String>;
    fn save_token(&self, token: Option<String>);
    /// Other small secrets kept the same way (saved accounts: sync.rs).
    fn load_value(&self, key: String) -> Option<String>;
    fn save_value(&self, key: String, value: Option<String>);
}

// ---- models ----------------------------------------------------------------------------------------
fn de_list<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Array(a) => a.into_iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => vec![],
    })
}

fn de_i64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).unwrap_or(0),
        Value::String(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    })
}

/// One post as the feed shows it. `hls_url` / `poster_url` are derived
/// here so views never build URLs.
#[derive(uniffi::Record, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct FeedItem {
    #[serde(deserialize_with = "de_i64")]
    pub id: i64,
    pub title: Option<String>,
    pub description: Option<String>,
    pub media_kind: Option<String>,
    pub url: Option<String>,
    pub thumb_url: Option<String>,
    pub preview_url: Option<String>,
    pub download_url: Option<String>,
    #[serde(deserialize_with = "de_i64")]
    pub user_id: i64,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub user_avatar_url: Option<String>,
    #[serde(deserialize_with = "de_i64")]
    pub like_count: i64,
    #[serde(deserialize_with = "de_i64")]
    pub comment_count: i64,
    #[serde(deserialize_with = "de_i64")]
    pub views: i64,
    pub liked_by_me: bool,
    pub bookmarked_by_me: bool,
    pub is_adult: bool,
    pub locked: bool,
    pub direct_play: bool,
    #[serde(deserialize_with = "de_list")]
    pub tags: Vec<String>,
    pub category_name: Option<String>,
    pub created_at: Option<String>,
    #[serde(skip)]
    pub hls_url: Option<String>,
    #[serde(skip)]
    pub poster_url: Option<String>,
    #[serde(skip)]
    pub is_video: bool,
}

impl FeedItem {
    fn finish(mut self) -> Self {
        self.is_video = self.media_kind.as_deref() == Some("video");
        if self.is_video && !self.locked {
            if let Some(u) = &self.url {
                // Same origin + access token as the file URL.
                let (base, qs) = u.split_once('?').map(|(b, q)| (b, format!("?{q}"))).unwrap_or((u.as_str(), String::new()));
                self.hls_url = Some(format!("{}/hls/master.m3u8{qs}", base.trim_end_matches("/file")));
            }
        }
        self.poster_url = self.thumb_url.as_ref().map(|t| t.replacen("w=640", "w=1080", 1)).or_else(|| self.preview_url.clone());
        self
    }
}

#[derive(uniffi::Record, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct CommentItem {
    #[serde(deserialize_with = "de_i64")]
    pub id: i64,
    pub body: String,
    pub username: Option<String>,
    pub display_name: Option<String>,
    pub created_at: Option<String>,
}

#[derive(uniffi::Record, Clone, Debug, Default)]
pub struct MediaDetail {
    pub item: FeedItem,
    pub comments: Vec<CommentItem>,
    pub similar: Vec<FeedItem>,
}

#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq)]
pub enum FeedKind {
    /// Everything, newest first.
    Latest,
    /// Personal ranking (signed in), else latest.
    ForYou,
    Following,
    Trending,
    Videos,
}

// ---- client -------------------------------------------------------------------------------------------
pub(crate) struct Inner {
    pub(crate) store: Arc<dyn PlatformStore>,
    pub(crate) http: reqwest::Client,
    pub(crate) base: RwLock<String>,
    pub(crate) token: RwLock<Option<String>>,
    pub(crate) cache: transport::Cache,
    /// Viewer profile id sent as `X-Nyx-Profile` (watching.rs).
    pub(crate) profile: RwLock<Option<String>>,
}

#[derive(uniffi::Object)]
pub struct NyxCore {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Deserialize)]
struct MediaList {
    #[serde(default)]
    media: Vec<FeedItem>,
}

impl Inner {
    async fn send(&self, method: reqwest::Method, path: &str, body: Option<Value>) -> Result<Value, CoreError> {
        let (path, query) = match path.split_once('?') {
            Some((p, q)) => (p.to_string(), q.split('&').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), urlencoding::decode(v).map(|c| c.into_owned()).unwrap_or_default())).collect()),
            None => (path.to_string(), std::collections::HashMap::new()),
        };
        let payload = body.map(|b| b.to_string().into_bytes());
        let bytes = transport_send(self, method.as_str(), &path, &query, payload).await?;
        Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn media(&self, path: &str) -> Result<Vec<FeedItem>, CoreError> {
        let v = self.send(reqwest::Method::GET, path, None).await?;
        let list: MediaList = serde_json::from_value(v).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
        Ok(list.media.into_iter().map(FeedItem::finish).collect())
    }
}

async fn transport_send(i: &Inner, method: &str, path: &str, query: &std::collections::HashMap<String, String>, json: Option<Vec<u8>>) -> Result<Vec<u8>, CoreError> {
    i.exchange_json(method, path, query, json).await
}

pub(crate) fn item_of(v: &Value) -> Result<FeedItem, CoreError> {
    serde_json::from_value::<FeedItem>(v.clone()).map(FeedItem::finish).map_err(|e| CoreError::Decoding { message: e.to_string() })
}

#[uniffi::export]
impl NyxCore {
    #[uniffi::constructor]
    pub fn new(base_url: String, store: Arc<dyn PlatformStore>) -> Arc<Self> {
        let token = store.load_token();
        // connect_timeout: a dead network fails in seconds, not after the
        // whole request timeout (an Apple TV waking on a stale link sat 25 s).
        // tcp_keepalive: idle pooled connections are checked instead of
        // being found dead on the next request. read_timeout: a reply or
        // download that stops sending fails after 60 s of silence instead
        // of hanging forever (the party event stream pings every 20 s).
        let http = reqwest::Client::builder()
            .pool_idle_timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(10))
            .tcp_keepalive(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("http client");
        Arc::new(Self { inner: Arc::new(Inner { store, http, base: RwLock::new(base_url), token: RwLock::new(token), cache: transport::Cache::new(), profile: RwLock::new(None) }) })
    }

    /// The backend origin (it can rotate; the app passes the current one).
    pub fn set_base_url(&self, url: String) {
        *self.inner.base.write().unwrap_or_else(|e| e.into_inner()) = url;
    }

    /// Re-read the token after the app signs in or out elsewhere.
    pub fn reload_token(&self) {
        *self.inner.token.write().unwrap_or_else(|e| e.into_inner()) = self.inner.store.load_token();
    }

    pub fn is_signed_in(&self) -> bool {
        self.inner.token.read().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub async fn feed(&self, kind: FeedKind, offset: u32, limit: u32) -> Result<Vec<FeedItem>, CoreError> {
        let i = self.inner.clone();
        let signed_in = self.is_signed_in();
        on_rt(async move {
            let page = format!("limit={limit}&offset={offset}");
            let path = match kind {
                FeedKind::ForYou if signed_in => format!("/api/feed/for-you?{page}"),
                FeedKind::Following if signed_in => format!("/api/feed/following?{page}"),
                FeedKind::Trending => format!("/api/media/trending?days=30&limit={limit}"),
                FeedKind::Videos => format!("/api/media?media_kind=video&sort=new&{page}"),
                _ => format!("/api/media?sort=new&{page}"),
            };
            i.media(&path).await
        })
        .await
    }

    /// Explore grid: search text and/or tag query, sorted.
    pub async fn explore(&self, query: String, sort: String, offset: u32, limit: u32) -> Result<Vec<FeedItem>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let q = urlencoding::encode(query.trim()).into_owned();
            i.media(&format!("/api/media?q={q}&sort={}&limit={limit}&offset={offset}", urlencoding::encode(&sort))).await
        })
        .await
    }

    pub async fn detail(&self, id: i64) -> Result<MediaDetail, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::GET, &format!("/api/media/{id}"), None).await?;
            let item = item_of(&v["media"])?;
            let comments = serde_json::from_value::<Vec<CommentItem>>(v["comments"].clone()).unwrap_or_default();
            let similar = serde_json::from_value::<Vec<FeedItem>>(v["similar"].clone()).unwrap_or_default().into_iter().map(FeedItem::finish).collect();
            Ok(MediaDetail { item, comments, similar })
        })
        .await
    }

    /// Like / unlike; returns the refreshed post.
    pub async fn set_liked(&self, id: i64, liked: bool) -> Result<FeedItem, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { item_of(&i.send(reqwest::Method::POST, &format!("/api/media/{id}/like"), Some(json!({ "liked": liked }))).await?["media"]) }).await
    }

    pub async fn set_bookmarked(&self, id: i64, bookmarked: bool) -> Result<FeedItem, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { item_of(&i.send(reqwest::Method::POST, &format!("/api/media/{id}/bookmark"), Some(json!({ "bookmarked": bookmarked }))).await?["media"]) }).await
    }

    pub async fn add_comment(&self, id: i64, body: String) -> Result<CommentItem, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, &format!("/api/media/{id}/comments"), Some(json!({ "body": body }))).await?;
            serde_json::from_value::<CommentItem>(v["comment"].clone()).map_err(|e| CoreError::Decoding { message: e.to_string() })
        })
        .await
    }

    /// Resume point; saved every few seconds while a video plays.
    pub async fn save_progress(&self, id: i64, position_seconds: f64, duration_seconds: f64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            i.send(reqwest::Method::POST, &format!("/api/media/{id}/watch-progress"), Some(json!({ "position_seconds": position_seconds, "duration_seconds": duration_seconds }))).await?;
            Ok(())
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn derives_urls() {
        let v = serde_json::json!({ "id": "7", "media_kind": "video", "url": "https://g/api/media/7/file?access=ab", "thumb_url": "https://g/api/media/7/thumb.webp?w=640&access=ab", "tags": {} });
        let i = super::item_of(&v).unwrap();
        assert_eq!(i.id, 7);
        assert!(i.is_video);
        assert_eq!(i.hls_url.as_deref(), Some("https://g/api/media/7/hls/master.m3u8?access=ab"));
        assert_eq!(i.poster_url.as_deref(), Some("https://g/api/media/7/thumb.webp?w=1080&access=ab"));
        assert!(i.tags.is_empty());
    }
}
