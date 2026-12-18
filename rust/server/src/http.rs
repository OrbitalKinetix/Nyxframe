//! Request/response plumbing (port of the server's contract). `Req` carries
//! what the Lua handlers got: query, path params, headers, cookies, JSON
//! body, multipart form/files and the client IP. `Reply` is (status, body,
//! headers). CORS, security headers and request stats run as middleware.

use crate::app::{App, AppRef};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, FromRequest, MatchedPath, RawPathParams, Request};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

/// Largest non-streaming request body (upload chunks, avatars, JSON). The
/// whole body is held in RAM, so this is the per-request memory ceiling. The
/// biggest legitimate one is an admin background track (30 MB) plus multipart
/// overhead; upload chunks are at most 16 MB and big files stream to disk.
pub const MAX_BODY: usize = 32 * 1024 * 1024;

pub struct FilePart {
    pub name: String,
    pub filename: String,
    pub content_type: String,
    pub data: Bytes,
}

pub struct Req {
    pub app: AppRef,
    pub method: Method,
    pub path: String,
    pub query: HashMap<String, String>,
    pub params: HashMap<String, String>,
    pub headers: HeaderMap,
    pub cookies: HashMap<String, String>,
    pub raw_body: Bytes,
    pub json: Value,
    pub form: HashMap<String, String>,
    pub files: Vec<FilePart>,
    pub client_ip: String,
}

pub fn url_decode(s: &str) -> String {
    urlencoding::decode(&s.replace('+', " ")).map(|c| c.into_owned()).unwrap_or_else(|_| s.to_string())
}

pub fn parse_query(qs: &str) -> HashMap<String, String> {
    qs.split('&')
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (!k.is_empty()).then(|| (url_decode(k), url_decode(v)))
        })
        .collect()
}

/// the server's `([%w_%-]+)=([^;]+)` cookie scan (values are not URL-decoded).
fn parse_cookies(h: Option<&str>) -> HashMap<String, String> {
    h.map(|h| {
        h.split(';')
            .filter_map(|p| p.trim().split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
            .filter(|(k, _)| !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .collect()
    })
    .unwrap_or_default()
}

fn ip_in_cidr(ip: &IpAddr, cidr: &str) -> bool {
    let Some((net, bits)) = cidr.split_once('/') else { return cidr.parse::<IpAddr>().ok().as_ref() == Some(ip) };
    let (Ok(net), Ok(bits)) = (net.parse::<IpAddr>(), bits.parse::<u32>()) else { return false };
    match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(n)) => {
            if bits == 0 {
                return true;
            }
            let mask = u32::MAX.checked_shl(32 - bits.min(32)).unwrap_or(0);
            (u32::from(*a) & mask) == (u32::from(n) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(n)) => {
            if bits == 0 {
                return true;
            }
            let mask = u128::MAX.checked_shl(128 - bits.min(128)).unwrap_or(0);
            (u128::from(*a) & mask) == (u128::from(n) & mask)
        }
        _ => false,
    }
}

/// Forwarding headers are honored only from a trusted proxy peer. Behind
/// Cloudflare, `CF-Connecting-IP` is the visitor (Cloudflare overwrites it);
/// otherwise the LAST X-Forwarded-For hop, the one our proxy appended. The
/// first hop is whatever the client sent, so it never counts.
pub fn client_ip(app: &App, headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
    let Some(peer) = peer else { return "unknown".into() };
    let ip = peer.ip().to_canonical();
    if app.settings.trusted_proxy_cidrs.iter().any(|c| ip_in_cidr(&ip, c)) {
        let valid = |v: &str| v.trim().parse::<std::net::IpAddr>().ok().map(|a| a.to_canonical().to_string());
        if let Some(x) = headers.get("cf-connecting-ip").and_then(|v| v.to_str().ok()).and_then(valid) {
            return x;
        }
        if let Some(x) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()).and_then(|v| v.rsplit(',').map(str::trim).find(|s| !s.is_empty())).and_then(valid) {
            return x;
        }
    }
    ip.to_string()
}

/// Minimal multipart/form-data parser (same shape as the server's).
pub fn parse_multipart(body: &Bytes, boundary: &str) -> (HashMap<String, String>, Vec<FilePart>) {
    let mut form = HashMap::new();
    let mut files = Vec::new();
    let delim = format!("--{boundary}");
    let d = delim.as_bytes();
    let find = |hay: &[u8], needle: &[u8], from: usize| -> Option<usize> {
        if needle.is_empty() || from >= hay.len() {
            return None;
        }
        hay[from..].windows(needle.len()).position(|w| w == needle).map(|p| p + from)
    };
    let mut pos = match find(body, d, 0) {
        Some(p) => p + d.len(),
        None => return (form, files),
    };
    loop {
        if body.get(pos..pos + 2) == Some(b"--") {
            break;
        }
        if body.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
        let Some(next) = find(body, d, pos) else { break };
        let part_end = if next >= 2 && &body[next - 2..next] == b"\r\n" { next - 2 } else { next };
        if let Some(h_end) = find(&body[..part_end], b"\r\n\r\n", pos) {
            let head = String::from_utf8_lossy(&body[pos..h_end]).to_string();
            let attr = |name: &str| -> Option<String> {
                let key = format!("{name}=\"");
                let i = head.find(&key)? + key.len();
                let j = head[i..].find('"')?;
                Some(head[i..i + j].to_string())
            };
            let ctype = head
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("content-type:"))
                .map(|l| l[13..].trim().to_string())
                .unwrap_or_default();
            if let Some(name) = attr("name") {
                let data = body.slice(h_end + 4..part_end);
                match attr("filename") {
                    Some(filename) => files.push(FilePart { name, filename, content_type: if ctype.is_empty() { "application/octet-stream".into() } else { ctype }, data }),
                    None => {
                        form.insert(name, String::from_utf8_lossy(&data).to_string());
                    }
                }
            }
        }
        pos = next + d.len();
    }
    (form, files)
}

pub fn boundary_of(ctype: &str) -> Option<String> {
    let i = ctype.find("boundary=")? + 9;
    let b = ctype[i..].split(';').next()?.trim().trim_matches('"');
    (!b.is_empty()).then(|| b.to_string())
}

impl<S: Send + Sync> FromRequest<S> for Req {
    type Rejection = Response;
    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (mut parts, body) = req.into_parts();
        let app = parts.extensions.get::<AppRef>().cloned().expect("app extension");
        let params: HashMap<String, String> = match <RawPathParams as axum::extract::FromRequestParts<S>>::from_request_parts(&mut parts, state).await {
            Ok(p) => p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            Err(_) => HashMap::new(),
        };
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
        // Only a body that is really over the limit is a 413. A body cut off
        // part way (dropped connection, proxy timeout) is a 408 so clients
        // retry it instead of giving up on the whole upload.
        let declared = parts.headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<usize>().ok());
        // Background-music uploads are whole audio files (one request).
        let limit = if parts.method == axum::http::Method::POST && parts.uri.path() == "/api/admin/background-music" { crate::music::UPLOAD_BODY } else { MAX_BODY };
        if declared.is_some_and(|n| n > limit) {
            return Err(Reply::err(413, "Request body too large").into_response());
        }
        let bodyless = matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS | Method::DELETE) && declared.is_none_or(|n| n == 0);
        let _big = if !bodyless && declared.is_none_or(|n| n > BIG_BODY) {
            let mb = declared.map_or(MAX_BODY, |n| n.min(limit)).div_ceil(BIG_BODY).clamp(1, BIG_BUDGET_MB as usize) as u32;
            match tokio::time::timeout(std::time::Duration::from_secs(60), BIG_BODIES.acquire_many(mb)).await {
                Ok(Ok(p)) => Some(p),
                _ => return Err(Reply::err(503, "The server is busy. Please try again.").header("Retry-After", "5").into_response()),
            }
        } else {
            None
        };
        let raw_body = axum::body::to_bytes(body, limit).await.map_err(|_| {
            if declared.is_none_or(|n| n > limit) {
                Reply::err(413, "Request body too large").into_response()
            } else {
                Reply::err(408, "The request was interrupted. Please try again.").into_response()
            }
        })?;
        let ctype = parts.headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mut json = json!({});
        let (mut form, mut files) = (HashMap::new(), Vec::new());
        if !raw_body.is_empty() {
            // By media type only: `text/plain; x=application/json` is a "simple"
            // type another site can send without a preflight.
            let essence = ctype.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
            if essence == "application/json" {
                json = serde_json::from_slice(&raw_body).unwrap_or_else(|_| json!({}));
            } else if essence == "multipart/form-data" {
                if let Some(b) = boundary_of(&ctype) {
                    (form, files) = parse_multipart(&raw_body, &b);
                }
            }
        }
        Ok(Req {
            client_ip: client_ip(&app, &parts.headers, peer),
            cookies: parse_cookies(parts.headers.get(header::COOKIE).and_then(|v| v.to_str().ok())),
            query: parse_query(parts.uri.query().unwrap_or("")),
            path: parts.uri.path().to_string(),
            method: parts.method,
            headers: parts.headers,
            params,
            raw_body,
            json,
            form,
            files,
            app,
        })
    }
}

impl Req {
    /// A Req for a streaming handler: everything but the body, which is returned as-is.
    pub async fn split(req: Request) -> (Req, Body) {
        let (mut parts, body) = req.into_parts();
        let app = parts.extensions.get::<AppRef>().cloned().expect("app extension");
        let params: HashMap<String, String> = match <RawPathParams as axum::extract::FromRequestParts<()>>::from_request_parts(&mut parts, &()).await {
            Ok(p) => p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            Err(_) => HashMap::new(),
        };
        let peer = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
        let r = Req {
            client_ip: client_ip(&app, &parts.headers, peer),
            cookies: parse_cookies(parts.headers.get(header::COOKIE).and_then(|v| v.to_str().ok())),
            query: parse_query(parts.uri.query().unwrap_or("")),
            path: parts.uri.path().to_string(),
            method: parts.method,
            headers: parts.headers,
            params,
            raw_body: Bytes::new(),
            json: json!({}),
            form: HashMap::new(),
            files: Vec::new(),
            app,
        };
        (r, body)
    }

    pub fn header(&self, k: &str) -> Option<&str> {
        self.headers.get(k).and_then(|v| v.to_str().ok())
    }
    pub fn q(&self, k: &str) -> Option<String> {
        self.query.get(k).cloned().filter(|v| !v.is_empty())
    }
    pub fn qi(&self, k: &str) -> Option<i64> {
        self.query.get(k).and_then(|v| v.trim().parse::<f64>().ok()).map(|f| f.floor() as i64)
    }
    pub fn p(&self, k: &str) -> String {
        self.params.get(k).cloned().unwrap_or_default()
    }
    /// Path param as a number (the server's tonumber(req.params.x)).
    pub fn pi(&self, k: &str) -> Option<i64> {
        self.params.get(k).and_then(|v| v.trim().parse::<f64>().ok()).filter(|f| f.is_finite()).map(|f| f.floor() as i64)
    }
    /// Body field as a string (numbers stringified), None for null/missing.
    pub fn js(&self, k: &str) -> Option<String> {
        match self.json.get(k)? {
            Value::Null => None,
            Value::String(s) => Some(s.clone()),
            other => Some(other.to_string()),
        }
    }
    pub fn jb(&self, k: &str) -> bool {
        self.json.get(k) == Some(&Value::Bool(true))
    }
    pub fn ji(&self, k: &str) -> Option<i64> {
        match self.json.get(k)? {
            Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.floor() as i64)),
            Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f.floor() as i64),
            _ => None,
        }
    }
    /// A body field that is present and not null.
    pub fn has(&self, k: &str) -> bool {
        self.json.get(k).is_some_and(|v| !v.is_null())
    }
    /// Form-encoded body (server-rendered <form method=post>).
    pub fn urlform(&self) -> HashMap<String, String> {
        parse_query(&String::from_utf8_lossy(&self.raw_body))
    }
    pub fn file(&self, name: &str) -> Option<&FilePart> {
        self.files.iter().find(|f| f.name == name)
    }
}

// ---- replies -------------------------------------------------------------------------------
pub enum Payload {
    Json(Value),
    Html(String),
    Bytes(Vec<u8>, String),
    /// Shared bytes (embedded assets): sent without copying.
    Static(Bytes, String),
    Stream(Body, String),
    Empty,
}

pub struct Reply {
    pub status: u16,
    pub payload: Payload,
    pub headers: Vec<(String, String)>,
}

impl Reply {
    pub fn json(status: u16, v: Value) -> Self {
        Self { status, payload: Payload::Json(v), headers: Vec::new() }
    }
    pub fn ok(v: Value) -> Self {
        Self::json(200, v)
    }
    pub fn err(status: u16, detail: impl Into<String>) -> Self {
        Self::json(status, json!({ "detail": detail.into() }))
    }
    pub fn html(body: String) -> Self {
        Self { status: 200, payload: Payload::Html(body), headers: Vec::new() }
    }
    pub fn bytes(status: u16, body: Vec<u8>, ctype: &str) -> Self {
        Self { status, payload: Payload::Bytes(body, ctype.to_string()), headers: Vec::new() }
    }
    pub fn text(status: u16, body: impl Into<String>, ctype: &str) -> Self {
        Self::bytes(status, body.into().into_bytes(), ctype)
    }
    pub fn stream(status: u16, body: Body, ctype: &str) -> Self {
        Self { status, payload: Payload::Stream(body, ctype.to_string()), headers: Vec::new() }
    }
    pub fn redirect(to: &str) -> Self {
        Self { status: 303, payload: Payload::Empty, headers: vec![("Location".into(), to.into())] }
    }
    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_string(), v.into()));
        self
    }
    pub fn cookie(self, v: String) -> Self {
        self.header("Set-Cookie", v)
    }
    pub fn status(mut self, s: u16) -> Self {
        self.status = s;
        self
    }
}

#[derive(Clone)]
struct ErrDetail(String);

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        let mut detail = None;
        let (body, ctype) = match self.payload {
            Payload::Json(v) => {
                let s = v.to_string();
                if self.status >= 400 {
                    detail = Some(crate::util::cut(&s, 500));
                }
                (Body::from(s), "application/json".to_string())
            }
            Payload::Html(h) => (Body::from(h), "text/html; charset=utf-8".to_string()),
            Payload::Bytes(b, c) => (Body::from(b), c),
            Payload::Static(b, c) => (Body::from(b), c),
            Payload::Stream(b, c) => (b, c),
            Payload::Empty => (Body::empty(), "application/json".to_string()),
        };
        let mut r = Response::new(body);
        *r.status_mut() = StatusCode::from_u16(self.status).unwrap_or(StatusCode::OK);
        r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_str(&ctype).unwrap_or(HeaderValue::from_static("application/octet-stream")));
        for (k, v) in self.headers {
            if let (Ok(k), Ok(v)) = (header::HeaderName::from_bytes(k.as_bytes()), HeaderValue::from_str(&v)) {
                if k == header::CONTENT_TYPE {
                    r.headers_mut().insert(k, v);
                } else {
                    r.headers_mut().append(k, v);
                }
            }
        }
        if let Some(d) = detail {
            r.extensions_mut().insert(ErrDetail(d));
        }
        r
    }
}

/// `?`-style early return for handlers: Err carries the Reply.
pub type R<T> = Result<T, Reply>;

// ---- compression ---------------------------------------------------------------------------------
/// Does the client take this content coding (and not with q=0)?
pub fn accepts(h: &HeaderMap, coding: &str) -> bool {
    h.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| {
        v.split(',').any(|p| {
            let mut it = p.trim().split(';');
            let name = it.next().unwrap_or("").trim();
            let q0 = it.any(|x| matches!(x.trim().replace(' ', "").as_str(), "q=0" | "q=0.0" | "q=0.00" | "q=0.000"));
            (name.eq_ignore_ascii_case(coding) || name == "*") && !q0
        })
    })
}

/// The coding a response gets: Brotli when the client takes it (smaller
/// than gzip at the same speed; Cloudflare asks the tunnel for it), else gzip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Coding {
    Br,
    Gzip,
}

impl Coding {
    pub fn pick(h: &HeaderMap) -> Option<Self> {
        if accepts(h, "br") {
            Some(Self::Br)
        } else if accepts(h, "gzip") {
            Some(Self::Gzip)
        } else {
            None
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Br => "br",
            Self::Gzip => "gzip",
        }
    }
}

/// Brotli-compresses `data` (quality 0-11, window 10-24 bits).
pub fn brotli(data: &[u8], quality: u32, lgwin: u32) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut out = Vec::with_capacity(data.len() / 3 + 64);
    {
        let mut w = brotli::CompressorWriter::new(&mut out, 16 * 1024, quality, lgwin);
        w.write_all(data).ok()?;
        w.flush().ok()?;
    }
    Some(out)
}

/// Gzips `data` at `level` (1-9).
pub fn gzip(data: &[u8], level: u32) -> Option<Vec<u8>> {
    use std::io::Write;
    let mut enc = flate2::write::GzEncoder::new(Vec::with_capacity(data.len() / 3 + 64), flate2::Compression::new(level));
    enc.write_all(data).ok()?;
    enc.finish().ok()
}

/// Text worth compressing (never video, images or ranges).
pub fn compressible(ctype: &str) -> bool {
    let t = ctype.split(';').next().unwrap_or("").trim();
    t.starts_with("text/") || matches!(t, "application/json" | "application/javascript" | "application/xml" | "application/rss+xml" | "application/atom+xml" | "application/manifest+json" | "application/wasm" | "image/svg+xml" | "application/vnd.apple.mpegurl" | "image/x-icon")
}

/// Compresses a whole (non-streamed) text response between 1 KB and 8 MB, so
/// pages, JSON and scripts cross the tunnel to Cloudflare at a fraction of
/// their size. Brotli runs at quality 4 (faster than gzip 5 and ~15% smaller);
/// embedded assets arrive already compressed at the top setting (see
/// pages::assets), so this never re-squeezes the WASM module per request.
/// Streams (files, video ranges) pass through untouched.
async fn compress_response(resp: Response, coding: Coding) -> Response {
    use axum::body::HttpBody as _;
    let status = resp.status();
    let h = resp.headers();
    let eligible = status == StatusCode::OK
        && !h.contains_key(header::CONTENT_ENCODING)
        && !h.contains_key(header::CONTENT_RANGE)
        && h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(compressible);
    let size = resp.body().size_hint().exact();
    if !eligible || !size.is_some_and(|n| (1024..=8 * 1024 * 1024).contains(&n)) {
        return resp;
    }
    let (mut parts, body) = resp.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 8 * 1024 * 1024 + 1).await else {
        return Response::from_parts(parts, Body::empty());
    };
    let squeeze = move |b: Bytes| -> Option<Vec<u8>> {
        match coding {
            Coding::Br => brotli(&b, 4, 20),
            Coding::Gzip => gzip(&b, 5),
        }
    };
    let packed = if bytes.len() > 256 * 1024 {
        let b = bytes.clone();
        tokio::task::spawn_blocking(move || squeeze(b)).await.ok().flatten()
    } else {
        squeeze(bytes.clone())
    };
    match packed.filter(|p| p.len() < bytes.len()) {
        Some(p) => {
            parts.headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static(coding.name()));
            parts.headers.remove(header::CONTENT_LENGTH);
            parts.headers.append(header::VARY, HeaderValue::from_static("Accept-Encoding"));
            // A strong ETag names the uncompressed bytes.
            if let Some(tag) = parts.headers.get(header::ETAG).and_then(|v| v.to_str().ok()).filter(|t| t.starts_with('"')).map(|t| format!("W/{t}")) {
                if let Ok(v) = HeaderValue::from_str(&tag) {
                    parts.headers.insert(header::ETAG, v);
                }
            }
            Response::from_parts(parts, Body::from(p))
        }
        None => Response::from_parts(parts, Body::from(bytes)),
    }
}

// ---- middleware --------------------------------------------------------------------------------
fn origin_allowed(app: &App, origin: &str) -> bool {
    credentialed_origin(app, origin) || tunnel_origin(app, origin)
}

/// Origins listed in GALLERY_CORS_ALLOWED_ORIGINS: they may make signed-in
/// (credentialed) requests.
fn credentialed_origin(app: &App, origin: &str) -> bool {
    !origin.is_empty() && app.cors_origins.iter().any(|o| o == origin)
}

/// Free tunnel hosts (trycloudflare, ngrok, ...): anyone can get one, so they
/// may read public data cross-origin but never with the viewer's cookie and
/// never count as this site for the CSRF guard.
fn tunnel_origin(app: &App, origin: &str) -> bool {
    !origin.is_empty() && app.tunnel_origin.as_ref().is_some_and(|r| r.is_match(origin))
}

/// The host part of an `Origin` (`https://a.b:8443` -> `a.b:8443`).
fn origin_host(origin: &str) -> Option<&str> {
    let rest = origin.split_once("://")?.1;
    Some(rest.split('/').next().unwrap_or(rest)).filter(|h| !h.is_empty())
}

/// Cross-site request forgery guard. The session cookie is SameSite=None
/// (embeds and the allowed CORS origins need it), so a page on any other
/// site could make the browser post here with it. A write that signs in
/// by that cookie (no `Authorization` header: the apps send a bearer
/// token, which another site can't set without a preflight) must come from
/// this site or an allowed origin. Clients that send neither `Origin` nor
/// `Sec-Fetch-Site` aren't browsers and pass.
fn cross_site_write(app: &App, headers: &HeaderMap, method: &Method) -> bool {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) || headers.contains_key(header::AUTHORIZATION) {
        return false;
    }
    let has_session = headers.get_all(header::COOKIE).iter().filter_map(|v| v.to_str().ok()).any(|c| {
        c.split(';').filter_map(|p| p.trim().split_once('=')).any(|(k, v)| k.trim() == crate::app::SESSION_COOKIE && !v.trim().is_empty())
    });
    if !has_session {
        return false;
    }
    let get = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).map(str::trim).filter(|v| !v.is_empty());
    match get("origin") {
        Some(origin) => {
            if credentialed_origin(app, origin) {
                return false;
            }
            let own = get("x-forwarded-host").or(get("host")).map(|h| h.split(',').next().unwrap_or(h).trim());
            !(origin_host(origin).is_some_and(|h| own.is_some_and(|o| o.eq_ignore_ascii_case(h))))
        }
        None => get("sec-fetch-site").is_some_and(|s| !matches!(s, "same-origin" | "none")),
    }
}

/// Requests whose whole body is held in RAM and may be large (over 1 MB, or
/// of unknown size) first reserve their size in MB from this budget, so a
/// burst of big bodies can't run the server out of memory: 384 MB in flight
/// at most (24 upload chunks of 16 MB; an unsized body counts as 32 MB).
static BIG_BODIES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(BIG_BUDGET_MB as usize);
const BIG_BUDGET_MB: u32 = 384;
const BIG_BODY: usize = 1024 * 1024;


/// axum's "{param}" route syntax back to the server's ":param" (stats keys).
fn lua_pattern(p: &str) -> String {
    let mut out = String::with_capacity(p.len());
    let mut in_param = false;
    for c in p.chars() {
        match c {
            '{' => {
                in_param = true;
                out.push(':');
            }
            '}' if in_param => in_param = false,
            c => out.push(c),
        }
    }
    out
}

pub async fn middleware(axum::extract::State(app): axum::extract::State<AppRef>, mut req: Request, next: Next) -> Response {
    let start = Instant::now();
    app.count_request();
    req.extensions_mut().insert(app.clone());
    let origin = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let is_ws = req.headers().get(header::UPGRADE).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let coding = Coding::pick(req.headers());

    // Who is changing something (for the sync stream, after the reply).
    let writer = if matches!(method, Method::GET | Method::HEAD | Method::OPTIONS) { None } else { crate::sync::hub::writer(&app, req.headers()) };
    let mut resp = if method == Method::OPTIONS {
        Response::builder().status(204).body(Body::empty()).unwrap()
    } else if cross_site_write(&app, req.headers(), &method) {
        app.telemetry.count("csrf_blocked", 1);
        Reply::err(403, "This request came from another site and was blocked.").into_response()
    } else {
        // The viewer's profile (watch/profiles.rs) for everything this request does.
        // A device pinned to a kids profile stays on it (sync/sessions.rs).
        let profile = crate::sync::sessions::locked_profile(req.headers()).unwrap_or_else(|| crate::watch::hint_from(req.headers()));
        crate::db::REQ_DB.scope(std::cell::Cell::new((0, 0)), crate::watch::PROFILE_HINT.scope(profile, async move {
            let r = next.run(req).await;
            (r, crate::db::REQ_DB.with(|c| c.get()))
        }))
        .await
        .pipe_timing(start)
    };
    if let Some(c) = coding.filter(|_| method != Method::HEAD && !is_ws) {
        resp = compress_response(resp, c).await;
    }
    let h = resp.headers_mut();
    h.insert("Strict-Transport-Security", HeaderValue::from_static("max-age=31536000; includeSubDomains; preload"));
    h.insert("X-Content-Type-Options", HeaderValue::from_static("nosniff"));
    // Embeds (/embed/:id) set their own frame-ancestors policy instead.
    let frame_policy = h.get("Content-Security-Policy").and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("frame-ancestors"));
    if !h.contains_key("X-Frame-Options") && !frame_policy {
        h.insert("X-Frame-Options", HeaderValue::from_static("DENY"));
    }
    h.insert("Referrer-Policy", HeaderValue::from_static("strict-origin-when-cross-origin"));
    if origin_allowed(&app, &origin) {
        h.insert("Access-Control-Allow-Origin", HeaderValue::from_str(&origin).unwrap_or(HeaderValue::from_static("null")));
        if credentialed_origin(&app, &origin) {
            h.insert("Access-Control-Allow-Credentials", HeaderValue::from_static("true"));
        }
        h.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    h.insert("Access-Control-Allow-Methods", HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE, OPTIONS"));
    h.insert("Access-Control-Allow-Headers", HeaderValue::from_static("Authorization, Content-Type, X-Nyx-Profile, X-Nyx-Client"));
    h.insert(header::SERVER, HeaderValue::from_static("Nyxframe-Rust"));
    if method == Method::OPTIONS || is_ws {
        return resp;
    }
    let status = resp.status().as_u16();
    if !matches!(method, Method::GET | Method::HEAD) {
        if let (Some(u), true) = (writer, status < 400) {
            crate::sync::hub::after_write(u, &path);
        }
        app.db.clear_cached();
        if status < 400 && changes_pages(&path) {
            crate::pages::mark_pages_stale();
        }
    }
    if let Some(ErrDetail(d)) = resp.extensions().get::<ErrDetail>() {
        println!("[error-detail] {method} {path} -> {status}: {d}");
    }
    let pattern = resp.extensions().get::<Pattern>().map(|p| lua_pattern(&p.0)).unwrap_or_else(|| path.clone());
    if let Some(m) = resp.extensions().get::<SlowMark>().copied() {
        log_slow(method.as_str(), &pattern, &path, status, m);
    }
    app.telemetry.record_request(method.as_str(), &pattern, status, start.elapsed().as_secs_f64() * 1000.0);
    resp
}

/// Time to the response head (before the body streams), the database share
/// of it and the query count, as a Server-Timing header (DevTools > Network >
/// Timing shows it) plus the slow-request log Admin > Speed reads.
trait PipeTiming {
    fn pipe_timing(self, start: Instant) -> Response;
}

impl PipeTiming for (Response, (u64, u32)) {
    fn pipe_timing(self, start: Instant) -> Response {
        let (mut r, (db_us, queries)) = self;
        let total = start.elapsed().as_secs_f64() * 1000.0;
        let db = db_us as f64 / 1000.0;
        let cache = r.headers_mut().remove("x-nyx-cache").and_then(|h| h.to_str().ok().map(str::to_string));
        let mut v = format!("app;dur={total:.1}, db;dur={db:.1};desc=\"{queries} queries\"");
        if let Some(c) = cache {
            v.push_str(&format!(", cache;desc={c}"));
        }
        if let Ok(h) = HeaderValue::from_str(&v) {
            r.headers_mut().insert("Server-Timing", h);
        }
        if total >= SLOW_MS {
            r.extensions_mut().insert(SlowMark { total, db, queries });
        }
        r
    }
}

/// Writes that can change what a signed-out page shows. Players post
/// heartbeats, views, heat and progress every few seconds; those (and
/// diagnostics, parties, push, sign-in) leave cached pages alone.
fn changes_pages(path: &str) -> bool {
    const QUIET: &[&str] = &["/viewing", "/view", "/heat", "/watch-progress", "/diagnostics/", "/read", "/read-all"];
    const QUIET_PREFIX: &[&str] = &["/api/parties", "/api/background-music/", "/api/me/music", "/api/push/", "/api/auth/", "/api/media/upload/chunk", "/api/media/upload/init", "/api/media/upload/diagnostics", "/api/notifications", "/api/messages", "/api/threads", "/api/me/2fa", "/api/media/analyze", "/api/search/visual", "/api/media/source-thumbnail", "/api/websub/", "/api/playlists/preview", "/api/media/upload/"];
    !QUIET.iter().any(|q| path.ends_with(q) || (q.ends_with('/') && path.contains(q))) && !QUIET_PREFIX.iter().any(|p| path.starts_with(p))
}

/// Requests whose head took longer than this land in the slow log.
const SLOW_MS: f64 = 250.0;

#[derive(Clone, Copy)]
struct SlowMark {
    total: f64,
    db: f64,
    queries: u32,
}

#[derive(Clone, serde::Serialize)]
pub struct SlowRequest {
    pub at: String,
    pub method: String,
    pub route: String,
    pub path: String,
    pub status: u16,
    pub ms: f64,
    pub db_ms: f64,
    pub queries: u32,
}

static SLOW_LOG: std::sync::LazyLock<std::sync::Mutex<std::collections::VecDeque<SlowRequest>>> = std::sync::LazyLock::new(Default::default);

/// The newest slow requests first (at most 100 are kept).
pub fn slow_requests() -> Vec<SlowRequest> {
    SLOW_LOG.lock().unwrap_or_else(|e| e.into_inner()).iter().rev().cloned().collect()
}

pub fn clear_slow_requests() {
    SLOW_LOG.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn log_slow(method: &str, route: &str, path: &str, status: u16, m: SlowMark) {
    // Long polls / event streams are slow on purpose.
    if route.ends_with("/events") || path.contains("/hls/") {
        return;
    }
    let mut l = SLOW_LOG.lock().unwrap_or_else(|e| e.into_inner());
    if l.len() >= 100 {
        l.pop_front();
    }
    l.push_back(SlowRequest {
        at: chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        method: method.to_string(),
        route: route.to_string(),
        path: crate::util::cut(path, 200),
        status,
        ms: (m.total * 10.0).round() / 10.0,
        db_ms: (m.db * 10.0).round() / 10.0,
        queries: m.queries,
    });
}

#[derive(Clone)]
pub struct Pattern(pub String);

/// route_layer: runs after routing, so the matched pattern is known.
pub async fn tag_pattern(req: Request, next: Next) -> Response {
    let pat = req.extensions().get::<MatchedPath>().map(|m| m.as_str().to_string());
    let mut resp = next.run(req).await;
    if let Some(p) = pat {
        resp.extensions_mut().insert(Pattern(p));
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn multipart() {
        let body = Bytes::from_static(b"--XX\r\nContent-Disposition: form-data; name=\"title\"\r\n\r\nHello\r\n--XX\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n\x89PNG\r\n--XX--\r\n");
        let (f, files) = parse_multipart(&body, "XX");
        assert_eq!(f["title"], "Hello");
        assert_eq!(files[0].filename, "a.png");
        assert_eq!(&files[0].data[..], b"\x89PNG");
    }
    #[test]
    fn cidr() {
        let ip: IpAddr = "172.18.0.5".parse().unwrap();
        assert!(ip_in_cidr(&ip, "172.16.0.0/12"));
        assert!(!ip_in_cidr(&ip, "10.0.0.0/8"));
        assert!(ip_in_cidr(&"::1".parse().unwrap(), "::1/128"));
    }
    #[test]
    fn pattern() {
        assert_eq!(lua_pattern("/api/media/{media_id}/hls/{quality}/{segment}"), "/api/media/:media_id/hls/:quality/:segment");
    }
}
