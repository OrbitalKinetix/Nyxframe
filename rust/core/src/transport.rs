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
        let mut m = self.inflight.lock().unwrap();
        if m.len() > 200 {
            m.retain(|_, g| std::sync::Arc::strong_count(g) > 1);
        }
        m.entry(key.to_string()).or_default().clone()
    }
    fn get(&self, key: &str, ttl: Duration) -> Option<Vec<u8>> {
        let m = self.entries.lock().unwrap();
        m.get(key).filter(|(at, _)| at.elapsed() < ttl).map(|(_, b)| b.clone())
    }
    fn put(&self, key: String, body: Vec<u8>) {
        let mut m = self.entries.lock().unwrap();
        if m.len() > 400 {
            m.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(600));
        }
        if m.len() > 600 {
            m.clear();
        }
        m.insert(key, (Instant::now(), body));
    }
    pub(crate) fn clear(&self, prefix: &str) {
        self.entries.lock().unwrap().retain(|k, _| !k.starts_with(prefix));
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

impl Inner {
    pub(crate) fn url(&self, path: &str, query: &HashMap<String, String>) -> Result<String, CoreError> {
        let base = self.base.read().unwrap().trim_end_matches('/').to_string();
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
        let mut attempt = 0u32;
        loop {
            let url = self.url(path, query)?;
            let mut r = self.http.request(method.clone(), &url).header("Accept", "application/json");
            if let Some(t) = timeout {
                r = r.timeout(t);
            }
            if let Some(t) = self.token.read().unwrap().clone() {
                r = r.bearer_auth(t);
            }
            if let Some(p) = self.profile.read().unwrap().clone() {
                r = r.header("X-Nyx-Profile", p);
            }
            r = match &payload {
                Payload::None => r,
                Payload::Json(b) => r.header("Content-Type", "application/json").body(b.clone()),
                Payload::Form(fields, file) => r.multipart(Self::form(fields, file).await?),
            };
            match r.send().await {
                Ok(resp) => {
                    let status = resp.status().as_u16();
                    let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
                    let body = resp.bytes().await.map_err(|e| CoreError::Network { message: e.to_string() })?.to_vec();
                    if (200..300).contains(&status) {
                        return Ok(body);
                    }
                    if status == 503 && attempt < 2 {
                        if let Some(s) = retry_after {
                            attempt += 1;
                            tokio::time::sleep(Duration::from_secs_f64(s.clamp(0.0, 15.0))).await;
                            continue;
                        }
                    }
                    let idempotent = method == reqwest::Method::GET || method == reqwest::Method::HEAD;
                    if idempotent && retryable_status(status) && attempt < 2 {
                        attempt += 1;
                        tokio::time::sleep(Duration::from_millis(500 * attempt as u64)).await;
                        continue;
                    }
                    return Err(CoreError::Server { status_code: status, message: detail_message(&body, status) });
                }
                Err(e) if transient(&e) && attempt < 2 => {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(300 * attempt as u64)).await;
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
        *self.inner.token.write().unwrap() = token;
        self.inner.cache.clear("");
    }

    pub fn token(&self) -> Option<String> {
        self.inner.token.read().unwrap().clone()
    }

    pub fn base_url(&self) -> String {
        self.inner.base.read().unwrap().clone()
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
            let key = format!("{}|{}", i.url(&path, &query)?, i.token.read().unwrap().is_some());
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
            let base = i.base.read().unwrap().trim_end_matches('/').to_string();
            let mut attempt = 0u32;
            loop {
                let mut r = i.http.get(&url).timeout(Duration::from_secs_f64(timeout_seconds.clamp(1.0, 120.0)));
                if !base.is_empty() && url.starts_with(&base) {
                    if let Some(t) = i.token.read().unwrap().clone() {
                        r = r.bearer_auth(t);
                    }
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
            let base = i.base.read().unwrap().trim_end_matches('/').to_string();
            let mut r = i.http.get(&url).timeout(Duration::from_secs(30));
            if !base.is_empty() && url.starts_with(&base) {
                if let Some(t) = i.token.read().unwrap().clone() {
                    r = r.bearer_auth(t);
                }
            }
            let resp = r.send().await.map_err(|e| CoreError::Network { message: e.to_string() })?;
            let status = resp.status().as_u16();
            let retry_after = resp.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
            let final_url = resp.url().to_string();
            let _ = resp.bytes().await;
            Ok(ProbeReply { status, retry_after, final_url })
        })
        .await
    }

    /// Forget cached responses whose URL starts with `prefix` ("" = all).
    pub fn clear_cache(&self, prefix: String) {
        let full = if prefix.is_empty() { String::new() } else { format!("{}{prefix}", self.inner.base.read().unwrap().trim_end_matches('/')) };
        self.inner.cache.clear(&full);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_error_details() {
        assert_eq!(super::detail_message(br#"{"detail":"Nope."}"#, 400), "Nope.");
        assert_eq!(super::detail_message(br#"{"detail":[{"msg":"a"},{"msg":"b"}]}"#, 422), "a; b");
        assert_eq!(super::detail_message(b"<html>bad gateway</html>", 502), "Request failed (502).");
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
