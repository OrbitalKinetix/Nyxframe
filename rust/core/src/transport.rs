//! The apps' whole network layer: every API call the iOS and tvOS apps
//! make goes through these methods (Swift's `GalleryAPIClient` is a thin
//! typed wrapper over them). Handles the session token, retries, the
//! short-lived response cache, error bodies, streaming multipart uploads
//! and file downloads.

use crate::{CoreError, Inner, NyxCore, on_rt};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A file for a multipart form: either bytes in memory or a file on disk
/// (streamed, never read whole).
#[derive(uniffi::Record, Clone, Debug)]
pub struct FormFile {
    pub field_name: String,
    pub file_name: String,
    pub mime_type: String,
    pub path: Option<String>,
    pub data: Option<Vec<u8>>,
}

/// What a probe found: status, Retry-After (seconds) and the URL it ended
/// at after redirects.
#[derive(uniffi::Record, Clone, Debug)]
pub struct ProbeReply {
    pub status: u16,
    pub retry_after: Option<f64>,
    pub final_url: String,
    /// Show this instead of playing, and don't retry (423: the video is
    /// being re-encoded).
    pub message: Option<String>,
}

/// What a player shows for a playback URL's status when it isn't a
/// passing failure: 423 = the video is being re-encoded.
pub fn playback_status_message(status: u16) -> Option<String> {
    (status == nyxframe_player::REENCODING_STATUS).then(|| nyxframe_player::REENCODING_MSG.to_string())
}

pub(crate) struct Cache {
    entries: Mutex<HashMap<String, (Instant, Vec<u8>)>>,
    /// One lock per URL being fetched: identical GETs made at the same
    /// time (two views asking for the same list) share one request.
    inflight: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
}

/// How old a cached reply may be and still stand in when the network fails.
const STALE_MAX: Duration = Duration::from_secs(30 * 60);

impl Cache {
    pub(crate) fn new() -> Self {
        Cache { entries: Mutex::new(HashMap::new()), inflight: Mutex::new(HashMap::new()) }
    }
    fn gate(&self, key: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        let mut m = self.inflight.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 200 {
            m.retain(|_, g| std::sync::Arc::strong_count(g) > 1);
        }
        m.entry(key.to_string()).or_default().clone()
    }
    fn get(&self, key: &str, ttl: Duration) -> Option<Vec<u8>> {
        let m = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        m.get(key).filter(|(at, _)| at.elapsed() < ttl).map(|(_, b)| b.clone())
    }
    fn put(&self, key: String, body: Vec<u8>) {
        let mut m = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 400 {
            m.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        }
        if m.len() > 600 {
            m.clear();
        }
        m.insert(key, (Instant::now(), body));
    }
    pub(crate) fn clear(&self, prefix: &str) {
        self.entries.lock().unwrap_or_else(|e| e.into_inner()).retain(|k, _| !k.starts_with(prefix));
    }
}

/// `{"detail": "..."}` or FastAPI-style `{"detail": [{"msg": ...}]}`.
fn detail_message(body: &[u8], status: u16) -> String {
    let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
    match &v["detail"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(a) => a.iter().filter_map(|d| d["msg"].as_str()).collect::<Vec<_>>().join("; "),
        _ => match std::str::from_utf8(body) {
            Ok(t) if !t.trim().is_empty() && t.len() < 300 && !t.trim_start().starts_with('<') => t.trim().to_string(),
            _ => format!("Request failed ({status})."),
        },
    }
}

fn transient(e: &reqwest::Error) -> bool {
    e.is_connect() || e.is_timeout() || e.is_request()
}

/// Whether a failed send may be tried again. A request that changes
/// something (POST, PATCH, DELETE...) only when the connection never
/// opened: after a timeout the server may already have done it, and a
/// second send would post the comment, like or party action twice.
fn may_resend(e: &reqwest::Error, idempotent: bool) -> bool {
    if idempotent { transient(e) } else { e.is_connect() }
}

/// Retry wait: `base_ms * attempt`, plus up to 250 ms of jitter so many
/// apps (or many requests of one app) don't retry in lockstep.
fn backoff(base_ms: u64, attempt: u32) -> Duration {
    let jitter = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos() as u64 % 250).unwrap_or(0);
    Duration::from_millis(base_ms * attempt as u64 + jitter)
}

/// How long to wait before retrying a 429/503: the server's Retry-After
/// (capped at 15 s), else a short backoff.
fn retry_after_wait(retry_after: Option<f64>, attempt: u32) -> Duration {
    match retry_after {
        Some(s) if s.is_finite() => Duration::from_secs_f64(s.clamp(0.0, 15.0)),
        _ => backoff(1000, attempt),
    }
}

/// Replies that mean "the server (or Cloudflare in front of it) had a
/// moment": worth one more try for a request that changes nothing.
pub(crate) fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 502 | 504 | 520 | 521 | 522 | 523 | 524)
}

/// The network or the server failed (not "you can't do that"): a stale
/// cached copy is better than an error screen.
fn outage(e: &CoreError) -> bool {
    match e {
        CoreError::Network { .. } => true,
        CoreError::Server { status_code, .. } => *status_code >= 500 || *status_code == 408,
        _ => false,
    }
}

pub(crate) enum Payload {
    None,
    Json(Vec<u8>),
    Form(HashMap<String, String>, FormFile),
}

/// Is `url` on the backend `base` origin (not just a prefix of a longer host)?
pub(crate) fn same_origin(base: &str, url: &str) -> bool {
    let base = base.trim_end_matches('/');
    !base.is_empty() && url.strip_prefix(base).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#']))
}

/// A token may only travel encrypted: https, or plain http to this device
/// (local development). The core's HTTP client isn't covered by App
/// Transport Security, so this is the only check before a token leaves.
pub(crate) fn secure_origin(base: &str) -> bool {
    let b = base.trim().to_ascii_lowercase();
    if b.starts_with("https://") {
        return true;
    }
    let Some(rest) = b.strip_prefix("http://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host.starts_with('[') { host.split(']').next().map(|h| format!("{h}]")).unwrap_or_default() } else { host.split(':').next().unwrap_or("").to_string() };
    matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

impl Inner {
    /// The session token for a request to `url`: only to the backend's own
    /// origin, and only when that origin is encrypted (see `secure_origin`).
    pub(crate) fn bearer_for(&self, url: &str) -> Option<String> {
        let base = self.base.read().unwrap_or_else(|e| e.into_inner()).clone();
        if !same_origin(&base, url) || !secure_origin(&base) {
            return None;
        }
        self.token.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub(crate) fn url(&self, path: &str, query: &HashMap<String, String>) -> Result<String, CoreError> {
        let base = self.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/').to_string();
        if base.is_empty() {
            return Err(CoreError::Network { message: "No server is set up yet.".into() });
        }
        let mut url = format!("{base}{path}");
        if !query.is_empty() {
            let mut keys: Vec<&String> = query.keys().collect();
            keys.sort();
            let qs: Vec<String> = keys.iter().map(|k| format!("{}={}", urlencoding::encode(k), urlencoding::encode(&query[*k]))).collect();
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&qs.join("&"));
        }
        Ok(url)
    }

    async fn form(fields: &HashMap<String, String>, file: &FormFile) -> Result<reqwest::multipart::Form, CoreError> {
        let mut form = reqwest::multipart::Form::new();
        for (k, v) in fields {
            form = form.text(k.clone(), v.clone());
        }
        let part = match (&file.path, &file.data) {
            (Some(p), _) => {
                let f = tokio::fs::File::open(p).await.map_err(|e| CoreError::Network { message: format!("Couldn't read the file: {e}") })?;
                let len = f.metadata().await.map(|m| m.len()).unwrap_or(0);
                let body = reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::with_capacity(f, 256 * 1024));
                reqwest::multipart::Part::stream_with_length(body, len)
            }
            (None, Some(d)) => reqwest::multipart::Part::bytes(d.clone()),
            (None, None) => reqwest::multipart::Part::bytes(Vec::new()),
        };
        let part = part.file_name(file.file_name.clone()).mime_str(&file.mime_type).map_err(|e| CoreError::Network { message: e.to_string() })?;
        Ok(form.part(file.field_name.clone(), part))
    }

    /// One HTTP exchange with retries: transient network errors (twice, with
    /// backoff) and 503 + Retry-After (the server's "nothing happened, try
    /// again" answer). Returns the body of a 2xx reply.
    pub(crate) async fn exchange(&self, method: &str, path: &str, query: &HashMap<String, String>, payload: Payload, timeout: Option<Duration>) -> Result<Vec<u8>, CoreError> {
        let method = reqwest::Method::from_bytes(method.to_uppercase().as_bytes()).map_err(|_| CoreError::Network { message: "Bad request method.".into() })?;
        let idempotent = method == reqwest::Method::GET || method == reqwest::Method::HEAD;
        let mut attempt = 0u32;
        loop {
            let url = self.url(path, query)?;
            let mut r = self.http.request(method.clone(), &url).header("Accept", "application/json");
            if let Some(t) = timeout {
                r = r.timeout(t);
            }
            if let Some(t) = self.bearer_for(&url) {
                r = r.bearer_auth(t);
            }
            if let Some(p) = self.profile.read().unwrap_or_else(|e| e.into_inner()).clone() {
                r = r.header("X-Nyx-Profile", p);
            }
            r = r.header("X-Nyx-Client", crate::sync::client_tag());
            r = match &payload {
                Payload::None => r,
                Payload::Json(b) => r.header("Content-Type", "application/json").body(b.clone()),
                Payload::Form(fields, file) => r.multipart(Self::form(fields, file).await?),
            };
            match r.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
                    let body = match resp.bytes().await {
                        Ok(b) => b.to_vec(),
                        // The reply was cut off mid-body: a read is safe to ask again.
                        Err(_) if idempotent && attempt < 2 => {
                            attempt += 1;
                            tokio::time::sleep(backoff(300, attempt)).await;
                            continue;
                        }
                        Err(e) => return Err(CoreError::Network { message: e.to_string() }),
                    };
                    if (200..300).contains(&status) {
                        return Ok(body);
                    }
                    // "Nothing happened, try again": 503 with Retry-After for
                    // anything, 429 (rate limited) for reads.
                    if attempt < 2 && ((status == 503 && retry_after.is_some()) || (status == 429 && idempotent)) {
                        attempt += 1;
                        tokio::time::sleep(retry_after_wait(retry_after, attempt)).await;
                        continue;
                    }
                    if idempotent && retryable_status(status) && attempt < 2 {
                        attempt += 1;
                        tokio::time::sleep(backoff(500, attempt)).await;
                        continue;
                    }
                    return Err(CoreError::Server { status_code: status, message: detail_message(&body, status) });
                }
                Err(e) if may_resend(&e, idempotent) && attempt < 2 => {
                    attempt += 1;
                    tokio::time::sleep(backoff(300, attempt)).await;
                }
                Err(e) if e.is_timeout() => return Err(CoreError::Network { message: "The request timed out. Check your connection and try again.".into() }),
                Err(e) => return Err(CoreError::Network { message: e.to_string() }),
            }
        }
    }
}

impl Inner {
    pub(crate) async fn exchange_json(&self, method: &str, path: &str, query: &HashMap<String, String>, json: Option<Vec<u8>>) -> Result<Vec<u8>, CoreError> {
        self.exchange(method, path, query, json.map(Payload::Json).unwrap_or(Payload::None), Some(QUICK)).await
    }
}

const QUICK: Duration = Duration::from_secs(25);

#[uniffi::export]
impl NyxCore {
    /// Sign in / out: stores the session token (Keychain via PlatformStore).
    pub fn set_token(&self, token: Option<String>) {
        let token = token.filter(|t| !t.is_empty());
        self.inner.store.save_token(token.clone());
        *self.inner.token.write().unwrap_or_else(|e| e.into_inner()) = token;
        self.inner.cache.clear("");
    }

    pub fn token(&self) -> Option<String> {
        self.inner.token.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn base_url(&self) -> String {
        self.inner.base.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Any API call. `json_body` is already-encoded JSON. Returns the body.
    pub async fn request(&self, method: String, path: String, query: HashMap<String, String>, json_body: Option<Vec<u8>>) -> Result<Vec<u8>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let payload = json_body.map(Payload::Json).unwrap_or(Payload::None);
            let out = i.exchange(&method, &path, &query, payload, Some(QUICK)).await;
            if out.is_ok() && !method.eq_ignore_ascii_case("GET") {
                // A write can change any list; drop cached reads.
                i.cache.clear("");
            }
            out
        })
        .await
    }

    /// GET through the response cache (fresh for `ttl_seconds`).
    pub async fn request_cached(&self, path: String, query: HashMap<String, String>, ttl_seconds: f64) -> Result<Vec<u8>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let key = format!("{}|{}", i.url(&path, &query)?, i.token.read().unwrap_or_else(|e| e.into_inner()).is_some());
            let ttl = Duration::from_secs_f64(ttl_seconds.max(0.0));
            if let Some(hit) = i.cache.get(&key, ttl) {
                return Ok(hit);
            }
            // Wait for an identical request already on its way, then use
            // what it brought back.
            let gate = i.cache.gate(&key);
            let _held = gate.lock().await;
            if let Some(hit) = i.cache.get(&key, ttl.max(Duration::from_secs(2))) {
                return Ok(hit);
            }
            match i.exchange("GET", &path, &query, Payload::None, Some(QUICK)).await {
                Ok(body) => {
                    i.cache.put(key, body.clone());
                    Ok(body)
                }
                Err(e) if outage(&e) => i.cache.get(&key, STALE_MAX).ok_or(e),
                Err(e) => Err(e),
            }
        })
        .await
    }

    /// Multipart POST (uploads, avatar, visual search). No overall time
    /// limit: big videos take minutes.
    pub async fn upload(&self, path: String, fields: HashMap<String, String>, file: FormFile) -> Result<Vec<u8>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let out = i.exchange("POST", &path, &HashMap::new(), Payload::Form(fields, file), None).await;
            i.cache.clear("");
            out
        })
        .await
    }

    /// Downloads a response straight to a file (zips, exports, IPAs);
    /// returns the number of bytes written.
    pub async fn download_to_file(&self, method: String, path: String, json_body: Option<Vec<u8>>, destination: String) -> Result<u64, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let body = i.exchange(&method, &path, &HashMap::new(), json_body.map(Payload::Json).unwrap_or(Payload::None), None).await?;
            tokio::fs::write(&destination, &body).await.map_err(|e| CoreError::Network { message: format!("Couldn't save the file: {e}") })?;
            Ok(body.len() as u64)
        })
        .await
    }

    /// GET an absolute URL (images, playlists, the live-config file). The
    /// session token is sent only to the app's own server.
    pub async fn fetch_url(&self, url: String, timeout_seconds: f64) -> Result<Vec<u8>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut attempt = 0u32;
            loop {
                let mut r = i.http.get(&url).timeout(Duration::from_secs_f64(timeout_seconds.clamp(1.0, 120.0)));
                if let Some(t) = i.bearer_for(&url) {
                    r = r.bearer_auth(t);
                }
                match r.send().await {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        let body = resp.bytes().await.map_err(|e| CoreError::Network { message: e.to_string() })?.to_vec();
                        if (200..300).contains(&status) {
                            return Ok(body);
                        }
                        return Err(CoreError::Server { status_code: status, message: detail_message(&body, status) });
                    }
                    Err(e) if transient(&e) && attempt < 1 => {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(300)).await;
                    }
                    Err(e) => return Err(CoreError::Network { message: e.to_string() }),
                }
            }
        })
        .await
    }

    /// GET a URL and report its status without failing on non-2xx (used to
    /// wait out a video rendition that's still being encoded).
    pub async fn probe_url(&self, url: String) -> Result<ProbeReply, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut r = i.http.get(&url).timeout(Duration::from_secs(30));
            if let Some(t) = i.bearer_for(&url) {
                r = r.bearer_auth(t);
            }
            let resp = r.send().await.map_err(|e| CoreError::Network { message: e.to_string() })?;
            let status = resp.status().as_u16();
            let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
            let final_url = resp.url().to_string();
            let _ = resp.bytes().await;
            Ok(ProbeReply { status, retry_after, final_url, message: playback_status_message(status) })
        })
        .await
    }

    /// Forget cached responses whose URL starts with `prefix` ("" = all).
    pub fn clear_cache(&self, prefix: String) {
        let full = if prefix.is_empty() { String::new() } else { format!("{}{prefix}", self.inner.base.read().unwrap_or_else(|e| e.into_inner()).trim_end_matches('/')) };
        self.inner.cache.clear(&full);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_only_to_own_encrypted_origin() {
        use super::{same_origin, secure_origin};
        assert!(same_origin("https://g.example", "https://g.example/api/x"));
        assert!(same_origin("https://g.example/", "https://g.example?x=1"));
        assert!(!same_origin("https://g.example", "https://g.example.evil.test/api"));
        assert!(!same_origin("", "https://g.example/api"));
        assert!(secure_origin("https://g.example"));
        assert!(secure_origin("http://127.0.0.1:8789"));
        assert!(secure_origin("http://localhost:8789/"));
        assert!(secure_origin("http://[::1]:8789"));
        assert!(!secure_origin("http://192.168.1.67:8789"));
        assert!(!secure_origin("http://g.example"));
        assert!(!secure_origin("http://localhost.evil.test"));
    }
    #[test]
    fn a_locked_video_says_why() {
        assert_eq!(super::playback_status_message(423).as_deref(), Some(nyxframe_player::REENCODING_MSG));
        assert_eq!(super::playback_status_message(503), None);
        assert_eq!(super::playback_status_message(404), None);
    }

    #[test]
    fn reads_error_details() {
        assert_eq!(super::detail_message(br#"{"detail":"Nope."}"#, 400), "Nope.");
        assert_eq!(super::detail_message(br#"{"detail":[{"msg":"a"},{"msg":"b"}]}"#, 422), "a; b");
        assert_eq!(super::detail_message(b"<html>bad gateway</html>", 502), "Request failed (502).");
    }

    #[test]
    fn retry_waits_follow_retry_after_with_a_cap() {
        assert_eq!(super::retry_after_wait(Some(3.0), 1), std::time::Duration::from_secs(3));
        assert_eq!(super::retry_after_wait(Some(600.0), 1), std::time::Duration::from_secs(15));
        let w = super::retry_after_wait(None, 2);
        assert!(w >= std::time::Duration::from_millis(2000) && w < std::time::Duration::from_millis(2250));
        let b = super::backoff(300, 1);
        assert!(b >= std::time::Duration::from_millis(300) && b < std::time::Duration::from_millis(550));
    }

    #[test]
    fn retries_only_passing_failures() {
        assert!(super::retryable_status(524) && super::retryable_status(502) && super::retryable_status(408));
        assert!(!super::retryable_status(404) && !super::retryable_status(500) && !super::retryable_status(401));
    }

    #[test]
    fn stale_copy_only_for_outages() {
        use crate::CoreError;
        assert!(super::outage(&CoreError::Network { message: "x".into() }));
        assert!(super::outage(&CoreError::Server { status_code: 502, message: "x".into() }));
        assert!(!super::outage(&CoreError::Server { status_code: 404, message: "x".into() }));
        assert!(!super::outage(&CoreError::Unauthorized));
    }
}
