//! The private video downloader (`/downloader`): paste a link, see what it
//! is (title, thumbnail, likes, comments), download it to your device.
//! Separate from uploads and playlist imports: nothing is posted, and
//! finished files are deleted after a day.
//!
//! Only the accounts in `ALLOWED` (or `GALLERY_DOWNLOADER_USERS`, comma
//! separated user ids) see the page, the menu link or the API; everyone
//! else gets a 404, as if it didn't exist.
//!
//! Links yt-dlp knows (YouTube and its other sites) go through yt-dlp with
//! the site's own uploaded cookies; anything else is fetched as a plain
//! file over HTTP when it is a video or audio file. Every host is checked
//! to be on the public internet first (no requests into the LAN or this
//! machine), redirects included.

use crate::db::J;
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

/// Voxellic (8) and trueloneliness (137).
const ALLOWED: &[i64] = &[8, 137];
/// Biggest file one download may write.
const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Keep at least this much disk free (the file's size comes on top).
const MIN_FREE: u64 = 10 * 1024 * 1024 * 1024;
/// Finished files are deleted after this long.
const KEEP: Duration = Duration::from_secs(24 * 3600);
/// Downloads running at once (all users) and per user.
const MAX_RUNNING: usize = 2;
const MAX_RUNNING_PER_USER: usize = 2;
/// Comments shown with a link.
const MAX_COMMENTS: usize = 20;
const COMMENT_CHARS: usize = 400;
/// Probes are remembered this long (the download button uses them).
const PROBE_TTL: Duration = Duration::from_secs(3600);

pub fn allowed(user: &Value) -> bool {
    let Some(id) = user.i("id") else { return false };
    match std::env::var("GALLERY_DOWNLOADER_USERS") {
        Ok(v) if !v.trim().is_empty() => v.split(',').filter_map(|x| x.trim().parse::<i64>().ok()).any(|x| x == id),
        _ => ALLOWED.contains(&id),
    }
}

/// The signed-in user if they may use the downloader; otherwise a 404.
async fn gate(req: &Req) -> R<Value> {
    match req.current_user().await {
        Ok(u) if allowed(&u) => Ok(u),
        _ => Err(Reply::err(404, "Not found.")),
    }
}

// ---- links -----------------------------------------------------------------------------------------

/// A pasted link with the scheme added when it was left off.
pub fn normalize(input: &str) -> Option<reqwest::Url> {
    let t = input.trim();
    if t.is_empty() || t.len() > 2048 || t.chars().any(char::is_whitespace) {
        return None;
    }
    let with_scheme = if t.starts_with("http://") || t.starts_with("https://") { t.to_string() } else { format!("https://{t}") };
    let u = reqwest::Url::parse(&with_scheme).ok()?;
    let host = u.host_str()?;
    // A bare word isn't a link; "youtu.be/x" and "example.com/v.mp4" are.
    (matches!(u.scheme(), "http" | "https") && (host.contains('.') || host.parse::<IpAddr>().is_ok())).then_some(u)
}

/// Not on the public internet: this machine, the LAN, link-local, CGNAT,
/// multicast, documentation and reserved ranges.
pub fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_loopback() || v.is_private() || v.is_link_local() || v.is_unspecified() || v.is_broadcast() || v.is_multicast() || v.is_documentation()
                || o[0] == 0 || (o[0] == 100 && (64..128).contains(&o[1])) || o[0] >= 240 || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        }
        IpAddr::V6(v) => {
            let s = v.segments();
            if let Some(m) = v.to_ipv4_mapped() {
                return private_ip(IpAddr::V4(m));
            }
            v.is_loopback() || v.is_unspecified() || v.is_multicast() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || s[0] == 0x2001 && s[1] == 0x0db8
        }
    }
}

/// Every address the host resolves to is public.
async fn public_host(u: &reqwest::Url) -> Result<(), String> {
    checked_addr(u).await.map(|_| ())
}

/// The public address a link's host resolved to (checked), so the request
/// can be pinned to exactly that address: a second DNS answer pointing into
/// the LAN (DNS rebinding) never gets used.
async fn checked_addr(u: &reqwest::Url) -> Result<std::net::SocketAddr, String> {
    let host = u.host_str().ok_or("That link has no host.")?.trim_matches(['[', ']']).to_string();
    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".local") || host.ends_with(".internal") || host.ends_with(".lan") {
        return Err("Links into this network aren't allowed.".into());
    }
    let port = u.port_or_known_default().unwrap_or(443);
    let addrs: Vec<IpAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![ip],
        Err(_) => tokio::time::timeout(Duration::from_secs(8), tokio::net::lookup_host((host.as_str(), port)))
            .await
            .map_err(|_| "The site's address didn't resolve in time.".to_string())?
            .map_err(|_| "That site's address doesn't exist.".to_string())?
            .map(|a| a.ip())
            .collect(),
    };
    if addrs.is_empty() {
        return Err("That site's address doesn't exist.".into());
    }
    if addrs.iter().copied().any(private_ip) {
        return Err("Links into this network aren't allowed.".into());
    }
    Ok(std::net::SocketAddr::new(addrs[0], port))
}

fn is_youtube(u: &reqwest::Url) -> bool {
    let h = u.host_str().unwrap_or("").trim_start_matches("www.").trim_start_matches("m.").trim_start_matches("music.");
    matches!(h, "youtube.com" | "youtu.be" | "youtube-nocookie.com")
}

// ---- probe -----------------------------------------------------------------------------------------

#[derive(Clone)]
enum Source {
    /// yt-dlp knows the site.
    Ytdlp,
    /// A plain video/audio file.
    Direct { name: String, size: Option<u64> },
}

#[derive(Clone)]
struct Probe {
    user: i64,
    at: Instant,
    url: String,
    title: String,
    source: Source,
    /// What the page was shown (answered again for the same link).
    summary: Value,
    /// yt-dlp's full details: the download starts from them
    /// (`--load-info-json`), so it doesn't extract the video again.
    info: Option<Arc<Vec<u8>>>,
}

static PROBES: LazyLock<Mutex<HashMap<String, Probe>>> = LazyLock::new(Default::default);
/// The same link looked up again within this long is answered from memory.
const PROBE_REUSE: Duration = Duration::from_secs(600);
/// Lookups kept per user (each holds yt-dlp's details, ~0.5–1 MB).
const PROBES_PER_USER: usize = 6;
/// Each lookup runs yt-dlp plus a JavaScript runtime for YouTube's player
/// (~450 MB for a few seconds): at most two at once on the whole site.
static LOOKUP_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
/// The running lookup per user: a new link stops the previous one.
static LOOKUPS: LazyLock<Mutex<HashMap<i64, Arc<tokio::sync::Notify>>>> = LazyLock::new(Default::default);

/// Stops a process and everything it started (yt-dlp's JavaScript runtime
/// and ffmpeg run in its process group).
fn kill_group(pid: Option<u32>) {
    if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()).filter(|p| *p > 1) {
        // SAFETY: plain syscall; a negative pid names the process group.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
}
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn new_id(prefix: &str) -> String {
    format!("{prefix}{:x}{:04x}", crate::util::now(), NEXT_ID.fetch_add(1, Ordering::Relaxed) & 0xffff)
}

fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n).collect::<String>().trim_end()) }
}

fn ytdlp_error(stderr: &[u8]) -> String {
    let e = String::from_utf8_lossy(stderr);
    let line = e.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("yt-dlp failed").trim();
    line.trim_start_matches("ERROR:").trim().chars().take(300).collect()
}

/// The page's view of yt-dlp's details: title, picture, counts, the
/// heights on offer and the top comments (capped so they fit the page).
pub fn summarize(info: &Value) -> Value {
    let mut heights: Vec<i64> = info["formats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| f["vcodec"].as_str().is_some_and(|v| v != "none"))
        .filter_map(|f| f["height"].as_i64())
        .filter(|h| *h >= 144)
        .collect();
    heights.sort_unstable_by(|a, b| b.cmp(a));
    heights.dedup();
    // The usual steps only ("1080", "720"…), so odd sizes don't crowd the menu.
    let steps = [4320, 2160, 1440, 1080, 720, 480, 360, 240, 144];
    let offered: Vec<i64> = steps.iter().copied().filter(|s| heights.iter().any(|h| (*h as f64) >= *s as f64 * 0.9 && (*h as f64) <= *s as f64 * 1.1)).collect();
    let audio = info["formats"].as_array().into_iter().flatten().any(|f| f["acodec"].as_str().is_some_and(|a| a != "none"));
    let comments: Vec<Value> = info["comments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["parent"].as_str().is_none_or(|p| p == "root"))
        .take(MAX_COMMENTS)
        .map(|c| {
            json!({
                "author": cut(c["author"].as_str().unwrap_or("Someone"), 60),
                "text": cut(c["text"].as_str().unwrap_or(""), COMMENT_CHARS),
                "likes": c["like_count"].as_i64(),
                "when": c["_time_text"].as_str(),
                "pinned": c["is_pinned"].as_bool().unwrap_or(false),
            })
        })
        .collect();
    let thumb = info["thumbnail"].as_str().filter(|t| t.starts_with("https://")).map(str::to_string).or_else(|| {
        info["thumbnails"].as_array().and_then(|ts| ts.iter().rev().filter_map(|t| t["url"].as_str()).find(|u| u.starts_with("https://")).map(str::to_string))
    });
    json!({
        "kind": if heights.is_empty() { "audio" } else { "video" },
        "title": cut(info["title"].as_str().unwrap_or("Untitled"), 200),
        "uploader": info["uploader"].as_str().or(info["channel"].as_str()).map(|s| cut(s, 80)),
        "site": info["extractor_key"].as_str().or(info["extractor"].as_str()),
        "thumbnail": thumb,
        "duration": info["duration"].as_f64(),
        "views": info["view_count"].as_i64(),
        "likes": info["like_count"].as_i64(),
        "comment_count": info["comment_count"].as_i64(),
        "uploaded": info["upload_date"].as_str(),
        "live": info["is_live"].as_bool().unwrap_or(false),
        "heights": offered,
        "has_audio": audio,
        "comments": comments,
    })
}

async fn ytdlp_info(url: &str, stop: Arc<tokio::sync::Notify>) -> Result<(Value, Vec<u8>), String> {
    let _slot = tokio::select! {
        s = LOOKUP_SLOTS.acquire() => s.map_err(|_| "busy".to_string())?,
        _ = stop.notified() => return Err("superseded".into()),
    };
    let cookies = crate::ytdlp::private_copy("dl").await;
    let mut c = crate::ytdlp::command(crate::ytdlp::Load::Interactive);
    c.args(["-J", "--skip-download", "--no-playlist", "--no-warnings", "--ignore-no-formats-error", "--socket-timeout", "20", "--write-comments"]);
    // Top comments only, no replies, so the probe stays quick.
    c.args(["--extractor-args", &format!("youtube:max_comments={MAX_COMMENTS},{MAX_COMMENTS},0,0;comment_sort=top")]);
    if let Some(p) = &cookies {
        c.arg("--cookies").arg(p).args(["--extractor-args", crate::playlists::SIGNED_IN_CLIENTS]);
    }
    c.arg("--").arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true).process_group(0);
    let out = match c.spawn() {
        Ok(child) => {
            let pid = child.id();
            let r = tokio::select! {
                r = tokio::time::timeout(Duration::from_secs(90), child.wait_with_output()) => r.map_err(|_| "Looking up the link took too long.".to_string()),
                _ = stop.notified() => Err("superseded".to_string()),
            };
            if r.is_err() {
                kill_group(pid);
            }
            r
        }
        Err(e) => Ok(Err(e)),
    };
    if let Some(p) = cookies {
        let _ = tokio::fs::remove_file(p).await;
    }
    let out = out?.map_err(|e| format!("yt-dlp could not start: {e}"))?;
    if !out.status.success() {
        return Err(ytdlp_error(&out.stderr));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "yt-dlp gave an answer it couldn't read.".to_string())?;
    if v["_type"].as_str() == Some("playlist") {
        return Err("That's a playlist. Paste a link to one video.".into());
    }
    Ok((v, out.stdout))
}

fn client() -> reqwest::Client {
    static C: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) nyxframe-downloader")
            .build()
            .expect("downloader client")
    });
    C.clone()
}

/// GET with redirects followed by hand (each hop's host checked).
pub(crate) async fn get_public(url: &str, range: Option<&str>) -> Result<reqwest::Response, String> {
    let mut u = reqwest::Url::parse(url).map_err(|_| "That isn't a link.".to_string())?;
    for _ in 0..6 {
        let addr = checked_addr(&u).await?;
        // A domain name: pin the connection to the address just checked.
        let domain = u.host_str().filter(|h| h.trim_matches(['[', ']']).parse::<IpAddr>().is_err()).map(str::to_string);
        let pinned = match domain {
            Some(d) => Some(
                reqwest::Client::builder()
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(Duration::from_secs(15))
                    .read_timeout(Duration::from_secs(60))
                    .user_agent("Mozilla/5.0 (X11; Linux x86_64) nyxframe-downloader")
                    .resolve(&d, addr)
                    .build()
                    .map_err(|e| e.to_string())?,
            ),
            None => None,
        };
        let mut rq = pinned.unwrap_or_else(client).get(u.clone());
        if let Some(r) = range {
            rq = rq.header("Range", r);
        }
        let resp = rq.send().await.map_err(|e| format!("The site didn't answer: {}", e.without_url()))?;
        if resp.status().is_redirection() {
            let loc = resp.headers().get("location").and_then(|v| v.to_str().ok()).ok_or("The site sent a broken redirect.")?;
            u = u.join(loc).map_err(|_| "The site sent a broken redirect.".to_string())?;
            continue;
        }
        if !resp.status().is_success() {
            return Err(format!("The site answered {}.", resp.status().as_u16()));
        }
        return Ok(resp);
    }
    Err("Too many redirects.".into())
}

fn file_name_of(resp: &reqwest::Response) -> String {
    let from_header = resp.headers().get("content-disposition").and_then(|v| v.to_str().ok()).and_then(|d| {
        d.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename=")).map(|f| f.trim_matches('"').to_string())
    });
    let from_path = resp.url().path_segments().and_then(|mut s| s.next_back().map(str::to_string)).map(|s| urlencoding::decode(&s).map(|c| c.into_owned()).unwrap_or(s));
    safe_name(&from_header.or(from_path).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "download".into()))
}

/// A file name that is safe on every system.
pub fn safe_name(n: &str) -> String {
    let cleaned: String = n.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).collect();
    let t = cleaned.trim().trim_matches('.').to_string();
    let t = if t.is_empty() { "download".to_string() } else { t };
    // At most 150 characters, keeping the extension.
    match t.rsplit_once('.') {
        Some((stem, ext)) if ext.len() <= 6 && t.chars().count() > 150 => format!("{}.{ext}", stem.chars().take(140).collect::<String>()),
        _ => t.chars().take(150).collect(),
    }
}

async fn direct_probe(url: &str) -> Result<(String, Option<u64>, String), String> {
    let resp = get_public(url, Some("bytes=0-0")).await?;
    let ctype = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    let size = resp
        .headers()
        .get("content-range")
        .and_then(|v| v.to_str().ok())
        .and_then(|r| r.rsplit('/').next())
        .and_then(|n| n.parse::<u64>().ok())
        .or_else(|| resp.content_length().filter(|n| *n > 1));
    let name = file_name_of(&resp);
    let media_ext = ["mp4", "m4v", "mkv", "webm", "mov", "avi", "mp3", "m4a", "aac", "flac", "wav", "ogg", "opus"];
    let by_ext = name.rsplit_once('.').is_some_and(|(_, e)| media_ext.contains(&e.to_ascii_lowercase().as_str()));
    if !(ctype.starts_with("video/") || ctype.starts_with("audio/") || (ctype.starts_with("application/octet-stream") && by_ext)) {
        return Err("That link isn't a video, and yt-dlp doesn't know the site.".into());
    }
    Ok((name, size, ctype))
}

/// POST /api/downloader/probe {url}: what the link is.
pub async fn probe(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let raw = req.js("url").unwrap_or_default();
    let u = normalize(&raw).ok_or_else(|| Reply::err(400, "Paste a link (https://…)."))?;
    public_host(&u).await.map_err(|e| Reply::err(400, e))?;
    let url = u.to_string();
    let uid = user.i("id").unwrap_or(0);
    // The same link again (Enter, a retry, the page reopened): no new run.
    let again = PROBES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, p)| p.user == uid && p.url == url && p.at.elapsed() < PROBE_REUSE)
        .max_by_key(|(_, p)| p.at)
        .map(|(id, p)| (id.clone(), p.summary.clone()));
    if let Some((id, mut out)) = again {
        out["probe_id"] = json!(id);
        out["url"] = json!(url);
        return Ok(Reply::ok(out));
    }
    // A newer link from the same person stops this lookup (typing, pasting).
    let stop = Arc::new(tokio::sync::Notify::new());
    if let Some(old) = LOOKUPS.lock().unwrap_or_else(|e| e.into_inner()).insert(uid, stop.clone()) {
        old.notify_one();
    }
    let looked = ytdlp_info(&url, stop.clone()).await;
    {
        let mut g = LOOKUPS.lock().unwrap_or_else(|e| e.into_inner());
        if g.get(&uid).is_some_and(|s| Arc::ptr_eq(s, &stop)) {
            g.remove(&uid);
        }
    }
    let mut raw = None;
    let (summary, source, title) = match looked {
        Err(e) if e == "superseded" => return Err(Reply::err(409, "A newer link replaced this one.")),
        Ok((info, bytes)) => {
            let s = summarize(&info);
            let t = s.s("title").unwrap_or_default();
            drop(info);
            raw = Some(Arc::new(bytes));
            (s, Source::Ytdlp, t)
        }
        Err(e) if is_youtube(&u) => return Err(Reply::err(400, e)),
        Err(e) => match direct_probe(&url).await {
            Ok((name, size, ctype)) => {
                let s = json!({ "kind": if ctype.starts_with("audio/") { "audio" } else { "video" }, "title": name, "site": u.host_str(), "size": size, "heights": [], "comments": [], "direct": true });
                (s, Source::Direct { name: name.clone(), size }, name)
            }
            Err(d) => return Err(Reply::err(400, if e.contains("Unsupported URL") { d } else { e })),
        },
    };
    let id = new_id("p");
    {
        let mut g = PROBES.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|_, p| p.at.elapsed() < PROBE_TTL);
        // Only the newest few per user keep their details in memory.
        let mut mine: Vec<(String, Instant)> = g.iter().filter(|(_, p)| p.user == uid).map(|(k, p)| (k.clone(), p.at)).collect();
        mine.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
        for (k, _) in mine.into_iter().skip(PROBES_PER_USER - 1) {
            g.remove(&k);
        }
        g.insert(id.clone(), Probe { user: uid, at: Instant::now(), url: url.clone(), title, source, summary: summary.clone(), info: raw });
    }
    let mut out = summary;
    out["probe_id"] = json!(id);
    out["url"] = json!(url);
    Ok(Reply::ok(out))
}

// ---- jobs ------------------------------------------------------------------------------------------

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Job {
    id: String,
    user: i64,
    title: String,
    url: String,
    quality: String,
    /// queued, downloading, merging, done, failed, cancelled
    status: String,
    stage: String,
    percent: f64,
    speed: Option<String>,
    eta: Option<String>,
    /// File name in the job's folder when done.
    file: Option<String>,
    size: Option<u64>,
    error: Option<String>,
    created: i64,
    finished: Option<i64>,
    /// File name for a plain-file download (none: yt-dlp); kept so the job
    /// can start again after a restart.
    #[serde(default)]
    direct: Option<String>,
}

struct Running {
    job: Job,
    cancel: Arc<tokio::sync::Notify>,
}

static JOBS: LazyLock<Mutex<HashMap<String, Running>>> = LazyLock::new(Default::default);

fn root() -> String {
    format!("{}/_downloader", crate::ytdlp::uploads())
}

fn job_dir(user: i64, id: &str) -> PathBuf {
    Path::new(&root()).join(user.to_string()).join(id)
}

fn update(id: &str, f: impl FnOnce(&mut Job)) {
    if let Some(r) = JOBS.lock().unwrap_or_else(|e| e.into_inner()).get_mut(id) {
        f(&mut r.job);
    }
}

fn snapshot(id: &str) -> Option<Job> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get(id).map(|r| r.job.clone())
}

fn save(job: &Job) {
    let dir = job_dir(job.user, &job.id);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(b) = serde_json::to_vec(job) {
        let _ = std::fs::write(dir.join("job.json"), b);
    }
}

/// Jobs from disk (finished ones outlive a restart); downloads the restart
/// cut off start again from the link. Removes folders older than `KEEP`.
pub fn init() {
    let r = root();
    let Ok(users) = std::fs::read_dir(&r) else { return };
    let mut resume = Vec::new();
    let mut g = JOBS.lock().unwrap_or_else(|e| e.into_inner());
    for u in users.flatten() {
        for j in std::fs::read_dir(u.path()).into_iter().flatten().flatten() {
            let Ok(b) = std::fs::read(j.path().join("job.json")) else {
                let _ = std::fs::remove_dir_all(j.path());
                continue;
            };
            let Ok(mut job) = serde_json::from_slice::<Job>(&b) else { continue };
            if crate::util::now() - job.created > KEEP.as_secs() as i64 {
                let _ = std::fs::remove_dir_all(j.path());
                continue;
            }
            let cancel = Arc::new(tokio::sync::Notify::new());
            if !matches!(job.status.as_str(), "done" | "failed" | "cancelled") {
                clear_partial(&j.path());
                job.status = "queued".into();
                job.stage = "Starting again after a server restart".into();
                (job.percent, job.speed, job.eta) = (0.0, None, None);
                resume.push((job.clone(), cancel.clone()));
            }
            g.insert(job.id.clone(), Running { job, cancel });
        }
    }
    drop(g);
    for (job, cancel) in resume {
        println!("[nyxframe] downloader: starting {} again after the restart", job.id);
        let source = match job.direct.clone() {
            Some(name) => Source::Direct { name, size: None },
            None => Source::Ytdlp,
        };
        launch(job, source, None, cancel);
    }
}

/// Job: deletes downloads older than a day.
pub async fn sweep(_app: crate::app::AppRef) -> Option<Value> {
    let old: Vec<Job> = JOBS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|r| matches!(r.job.status.as_str(), "done" | "failed" | "cancelled") && crate::util::now() - r.job.created > KEEP.as_secs() as i64)
        .map(|r| r.job.clone())
        .collect();
    for j in &old {
        let _ = tokio::fs::remove_dir_all(job_dir(j.user, &j.id)).await;
        JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(&j.id);
    }
    (!old.is_empty()).then(|| json!({ "removed": old.len() }))
}

fn running(user: Option<i64>) -> usize {
    JOBS.lock()
        .unwrap_or_else(|e| e.into_inner())
        .values()
        .filter(|r| matches!(r.job.status.as_str(), "queued" | "downloading" | "merging") && user.is_none_or(|u| r.job.user == u))
        .count()
}

/// yt-dlp's format choice for a quality from the menu: the best stream at
/// or under the height, H.264 + AAC first so it plays everywhere.
pub fn format_args(quality: &str) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match quality {
        "audio" => s(&["-f", "ba[ext=m4a]/ba/b", "-S", "acodec:aac"]),
        q => match q.parse::<u32>() {
            Ok(h) if (144..=4320).contains(&h) => s(&["-f", "bv*+ba/b", "-S", &format!("res:{h},vcodec:h264,acodec:aac"), "--merge-output-format", "mp4/mkv"]),
            _ => s(&["-f", "bv*+ba/b", "-S", "res,vcodec:h264,acodec:aac", "--merge-output-format", "mp4/mkv"]),
        },
    }
}

/// One `nyxprog` progress line: (percent, speed, eta).
pub fn parse_progress(line: &str) -> Option<(f64, Option<String>, Option<String>)> {
    let rest = line.trim().strip_prefix("nyxprog ")?;
    let mut it = rest.split('|').map(str::trim);
    let pct = it.next()?.trim_end_matches('%').trim().parse::<f64>().ok()?;
    let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty() && *s != "NA" && !s.contains("Unknown")).map(str::to_string);
    Some((pct.clamp(0.0, 100.0), clean(it.next()), clean(it.next())))
}

/// Downloads with yt-dlp: from the lookup's saved details when there are
/// some (no second extraction: that's the expensive part, ~450 MB and a few
/// CPU-seconds of JavaScript for YouTube), else from the link. If the saved
/// details went stale (YouTube's links expire), once more from the link.
async fn run_ytdlp(id: &str, url: &str, quality: &str, dir: &Path, info: Option<Arc<Vec<u8>>>, cancel: Arc<tokio::sync::Notify>) -> Result<(String, u64), String> {
    if let Some(bytes) = info {
        let file = dir.join(".info.json");
        if tokio::fs::write(&file, bytes.as_slice()).await.is_ok() {
            let r = run_ytdlp_once(id, url, quality, dir, Some(&file), cancel.clone()).await;
            let _ = tokio::fs::remove_file(&file).await;
            match r {
                Err(e) if e != "cancelled" => {
                    println!("[nyxframe] downloader: saved details didn't work ({e}); fetching the link again");
                    clear_partial(dir);
                    update(id, |j| {
                        j.stage = "Starting".into();
                        j.percent = 0.0;
                    });
                }
                r => return r,
            }
        }
    }
    run_ytdlp_once(id, url, quality, dir, None, cancel).await
}

/// Removes everything but the job record from a job's folder.
fn clear_partial(dir: &Path) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten().filter(|e| e.file_name() != "job.json") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

async fn run_ytdlp_once(id: &str, url: &str, quality: &str, dir: &Path, info: Option<&Path>, cancel: Arc<tokio::sync::Notify>) -> Result<(String, u64), String> {
    let cookies = crate::ytdlp::private_copy("dl").await;
    // Spare CPU and disk time only (SCHED_IDLE + idle I/O): the site, the
    // bots and everything else come first; one fragment at a time and the
    // site's download rate cap keep it steady instead of bursting.
    let mut c = crate::ytdlp::command(crate::ytdlp::Load::Background);
    c.args(["--no-playlist", "--no-warnings", "--newline", "--no-part", "--retries", "5", "--fragment-retries", "10", "--concurrent-fragments", "1", "--socket-timeout", "30", "--progress-delta", "1"]);
    if let Some(rate) = crate::ytdlp::download_rate() {
        c.args(["--limit-rate", &rate]);
    }
    c.args(format_args(quality));
    c.arg("--max-filesize").arg(MAX_BYTES.to_string());
    if let Some(p) = &cookies {
        c.arg("--cookies").arg(p).args(["--extractor-args", crate::playlists::SIGNED_IN_CLIENTS]);
    }
    c.args(["--progress-template", "download:nyxprog %(progress._percent_str)s|%(progress._speed_str)s|%(progress._eta_str)s"])
        .args(["--windows-filenames", "--trim-filenames", "150", "-o"])
        .arg(format!("{}/%(title)s [%(id)s].%(ext)s", dir.display()))
        .args(["--print", "after_move:nyxpath=%(filepath)s"]);
    match info {
        Some(f) => c.arg("--load-info-json").arg(f),
        None => c.arg("--").arg(url),
    };
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true).process_group(0);
    let mut child = c.spawn().map_err(|e| format!("yt-dlp could not start: {e}"))?;
    let pid = child.id();
    let stdout = child.stdout.take().ok_or("no output")?;
    let mut stderr = child.stderr.take().ok_or("no output")?;
    let err_task = tokio::spawn(async move {
        let mut b = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut stderr, &mut b).await;
        b
    });
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    let mut path: Option<String> = None;
    let (mut part, mut last) = (1u32, 0f64);
    let id2 = id.to_string();
    let read = async {
        while let Ok(Some(l)) = lines.next_line().await {
            if let Some((pct, speed, eta)) = parse_progress(&l) {
                // A new stream (video, then audio) starts back near 0 %.
                if pct + 20.0 < last {
                    part += 1;
                }
                last = pct;
                let stage = match (quality, part) {
                    ("audio", _) => "Downloading audio",
                    (_, 0 | 1) => "Downloading",
                    _ => "Downloading audio",
                };
                update(&id2, |j| {
                    j.status = "downloading".into();
                    j.stage = stage.into();
                    j.percent = pct;
                    j.speed = speed;
                    j.eta = eta;
                });
            } else if l.contains("[Merger]") || l.contains("[VideoRemuxer]") || l.contains("[FixupM3u8]") {
                update(&id2, |j| {
                    j.status = "merging".into();
                    j.stage = "Putting video and audio together".into();
                    j.percent = 100.0;
                    j.speed = None;
                    j.eta = None;
                });
            } else if let Some(p) = l.trim().strip_prefix("nyxpath=") {
                path = Some(p.trim().to_string());
            }
        }
    };
    tokio::select! {
        _ = read => {}
        _ = cancel.notified() => {
            kill_group(pid);
            let _ = child.kill().await;
            if let Some(p) = &cookies { let _ = tokio::fs::remove_file(p).await; }
            return Err("cancelled".into());
        }
    }
    let status = tokio::time::timeout(Duration::from_secs(60), child.wait()).await.map_err(|_| "yt-dlp didn't finish".to_string())?.map_err(|e| e.to_string())?;
    if let Some(p) = &cookies {
        let _ = tokio::fs::remove_file(p).await;
    }
    let err = err_task.await.unwrap_or_default();
    if !status.success() {
        return Err(ytdlp_error(&err));
    }
    let path = path.filter(|p| Path::new(p).starts_with(dir)).ok_or_else(|| {
        if String::from_utf8_lossy(&err).contains("max-filesize") || String::from_utf8_lossy(&err).contains("larger than max") {
            "The video is larger than 8 GB.".to_string()
        } else {
            "yt-dlp finished without a file.".to_string()
        }
    })?;
    let size = std::fs::metadata(&path).map(|m| m.len()).map_err(|_| "The file is missing.".to_string())?;
    let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("bad file name")?;
    Ok((name, size))
}

async fn run_direct(id: &str, url: &str, name: &str, dir: &Path, cancel: Arc<tokio::sync::Notify>) -> Result<(String, u64), String> {
    let mut resp = get_public(url, None).await?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > MAX_BYTES) {
        return Err("The file is larger than 8 GB.".into());
    }
    let name = safe_name(name);
    let path = dir.join(&name);
    let mut f = tokio::fs::File::create(&path).await.map_err(|e| format!("can't write the file: {e}"))?;
    let (mut got, mut last, t0) = (0u64, Instant::now(), Instant::now());
    loop {
        let chunk = tokio::select! {
            c = resp.chunk() => c.map_err(|e| format!("The download broke off: {}", e.without_url()))?,
            _ = cancel.notified() => return Err("cancelled".into()),
        };
        let Some(chunk) = chunk else { break };
        got += chunk.len() as u64;
        if got > MAX_BYTES {
            return Err("The file is larger than 8 GB.".into());
        }
        f.write_all(&chunk).await.map_err(|e| format!("can't write the file: {e}"))?;
        if last.elapsed() > Duration::from_millis(700) {
            last = Instant::now();
            let rate = got as f64 / t0.elapsed().as_secs_f64().max(0.1);
            update(id, |j| {
                j.status = "downloading".into();
                j.stage = "Downloading".into();
                j.percent = total.map(|t| (got as f64 / t as f64 * 100.0).min(100.0)).unwrap_or(0.0);
                j.speed = Some(format!("{}/s", human(rate as u64)));
                j.eta = total.filter(|t| *t > got && rate > 0.0).map(|t| crate_clock(((t - got) as f64 / rate) as i64));
            });
        }
    }
    f.flush().await.map_err(|e| e.to_string())?;
    Ok((name, got))
}

fn crate_clock(secs: i64) -> String {
    if secs >= 3600 { format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60) } else { format!("{}:{:02}", secs / 60, secs % 60) }
}

pub fn human(n: u64) -> String {
    let f = n as f64;
    if f >= 1e9 { format!("{:.2} GB", f / 1e9) } else if f >= 1e6 { format!("{:.1} MB", f / 1e6) } else if f >= 1e3 { format!("{:.0} KB", f / 1e3) } else { format!("{n} B") }
}

/// POST /api/downloader/download {probe_id, quality}: starts a download.
pub async fn start(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let uid = user.i("id").unwrap_or(0);
    let pid = req.js("probe_id").unwrap_or_default();
    let probe = PROBES.lock().unwrap_or_else(|e| e.into_inner()).get(&pid).filter(|p| p.user == uid && p.at.elapsed() < PROBE_TTL).cloned();
    let probe = probe.ok_or_else(|| Reply::err(400, "Look the link up again first."))?;
    let quality = req.js("quality").filter(|q| q == "best" || q == "audio" || q.parse::<u32>().is_ok()).unwrap_or_else(|| "best".into());
    if running(Some(uid)) >= MAX_RUNNING_PER_USER || running(None) >= MAX_RUNNING {
        return Err(Reply::err(429, "Two downloads are already running. Wait for one to finish."));
    }
    let free = crate::storage::fs_space(&crate::ytdlp::uploads()).map(|(a, _)| a).unwrap_or(0);
    let need = match &probe.source {
        Source::Direct { size: Some(s), .. } => *s,
        _ => 0,
    };
    if free < MIN_FREE + need {
        return Err(Reply::err(507, "The server is low on disk space right now."));
    }
    let id = new_id("d");
    let job = Job {
        id: id.clone(),
        user: uid,
        title: probe.title.clone(),
        url: probe.url.clone(),
        quality: quality.clone(),
        status: "queued".into(),
        stage: "Starting".into(),
        percent: 0.0,
        speed: None,
        eta: None,
        file: None,
        size: None,
        error: None,
        created: crate::util::now(),
        finished: None,
        direct: match &probe.source {
            Source::Direct { name, .. } => Some(name.clone()),
            Source::Ytdlp => None,
        },
    };
    let dir = job_dir(uid, &id);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| Reply::err(500, format!("Can't make the download folder: {e}")))?;
    save(&job);
    let cancel = Arc::new(tokio::sync::Notify::new());
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).insert(id.clone(), Running { job: job.clone(), cancel: cancel.clone() });
    let reply = public_job(&job);
    launch(job, probe.source.clone(), probe.info.clone(), cancel);
    Ok(Reply::ok(json!({ "job": reply })))
}

/// Runs a job in the background and records how it ended.
fn launch(job: Job, source: Source, info: Option<Arc<Vec<u8>>>, cancel: Arc<tokio::sync::Notify>) {
    let (id, quality, dir) = (job.id.clone(), job.quality.clone(), job_dir(job.user, &job.id));
    tokio::spawn(async move {
        let _ = tokio::fs::create_dir_all(&dir).await;
        let r = match &source {
            Source::Ytdlp => run_ytdlp(&id, &job.url, &quality, &dir, info, cancel).await,
            Source::Direct { name, .. } => run_direct(&id, &job.url, name, &dir, cancel).await,
        };
        let cancelled = matches!(&r, Err(e) if e == "cancelled");
        update(&id, |j| {
            j.finished = Some(crate::util::now());
            j.speed = None;
            j.eta = None;
            match &r {
                Ok((name, size)) => {
                    j.status = "done".into();
                    j.stage = "Ready".into();
                    j.percent = 100.0;
                    j.file = Some(name.clone());
                    j.size = Some(*size);
                }
                Err(_) if cancelled => {
                    j.status = "cancelled".into();
                    j.stage = "Cancelled".into();
                }
                Err(e) => {
                    j.status = "failed".into();
                    j.stage = "Failed".into();
                    j.error = Some(e.clone());
                }
            }
        });
        if let Some(j) = snapshot(&id) {
            if j.status == "done" {
                save(&j);
                println!("[nyxframe] downloader: user {} saved {} ({})", j.user, j.file.as_deref().unwrap_or("?"), human(j.size.unwrap_or(0)));
            } else {
                // Nothing worth keeping: drop the partial file, keep the record.
                clear_partial(&dir);
                save(&j);
            }
        }
    });
}

fn public_job(j: &Job) -> Value {
    json!({
        "id": j.id, "title": j.title, "url": j.url, "quality": j.quality, "status": j.status, "stage": j.stage,
        "percent": (j.percent * 10.0).round() / 10.0, "speed": j.speed, "eta": j.eta, "size": j.size,
        "size_text": j.size.map(human), "error": j.error, "created": j.created, "finished": j.finished,
        "file_url": (j.status == "done").then(|| format!("/api/downloader/jobs/{}/file", j.id)),
        "expires": j.created + KEEP.as_secs() as i64,
    })
}

/// GET /api/downloader/jobs: this user's downloads, newest first.
pub async fn list(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let uid = user.i("id").unwrap_or(0);
    let mut v: Vec<Job> = JOBS.lock().unwrap_or_else(|e| e.into_inner()).values().filter(|r| r.job.user == uid).map(|r| r.job.clone()).collect();
    v.sort_by(|a, b| b.created.cmp(&a.created).then(b.id.cmp(&a.id)));
    Ok(Reply::ok(json!({ "jobs": v.iter().take(50).map(public_job).collect::<Vec<_>>(), "busy": running(Some(uid)) > 0 })))
}

fn own_job(req: &Req, uid: i64) -> R<Job> {
    let id = req.p("job_id");
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).get(&id).map(|r| r.job.clone()).filter(|j| j.user == uid).ok_or_else(|| Reply::err(404, "Not found."))
}

/// GET /api/downloader/jobs/{job_id}/file: the finished file, as a download.
pub async fn file(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let j = own_job(&req, user.i("id").unwrap_or(0))?;
    let name = j.file.clone().filter(|_| j.status == "done").ok_or_else(|| Reply::err(404, "Not ready yet."))?;
    let path = job_dir(j.user, &j.id).join(&name);
    let ctype = match name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mkv") => "video/x-matroska",
        Some("mov") => "video/quicktime",
        Some("m4a") => "audio/mp4",
        Some("mp3") => "audio/mpeg",
        Some("opus" | "ogg") => "audio/ogg",
        _ => "application/octet-stream",
    };
    let ascii: String = name.chars().map(|c| if c.is_ascii_graphic() || c == ' ' { if c == '"' { '\'' } else { c } } else { '_' }).collect();
    let disp = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{}", urlencoding::encode(&name));
    crate::serve::file_reply(&req, &path.to_string_lossy(), ctype, &[("Content-Disposition", disp), ("Cache-Control", "private, no-store".into())], true).await
}

/// POST /api/downloader/jobs/{job_id}/post: keeps the finished file as a
/// private post on the account (processed like any upload, in the background).
pub async fn save_as_post(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let me = user.i("id").unwrap_or(0);
    let j = own_job(&req, me)?;
    let name = j.file.clone().filter(|_| j.status == "done").ok_or_else(|| Reply::err(404, "Not ready yet."))?;
    req.app.rate_check(&format!("upload:{me}"), req.app.settings.upload_rate_limit_per_hour, 3600).await?;
    let src = job_dir(j.user, &j.id).join(&name);
    let size = tokio::fs::metadata(&src).await.map(|m| m.len()).map_err(|_| Reply::err(404, "The file is gone. Download it again."))?;
    crate::upload::room_check(&req.app, &user, size).await?;
    let dir = crate::serve::staging_dir(&req.app);
    let _ = tokio::fs::create_dir_all(&dir).await;
    let temp = format!("{dir}/_upload_direct_{}.part", crate::upload::rid());
    // A hard link when both are on one drive; a copy otherwise. The job keeps its own file.
    if tokio::fs::hard_link(&src, &temp).await.is_err() {
        tokio::fs::copy(&src, &temp).await.map_err(|_| Reply::err(507, "Couldn't copy the file for posting."))?;
    }
    let video = !name.ends_with(".m4a") && !name.ends_with(".mp3") && !name.ends_with(".opus");
    let mut form = crate::upload::Form::new();
    form.insert("title".into(), crate::util::cut(j.title.trim(), 200));
    form.insert("visibility".into(), "private".into());
    form.insert("category_name".into(), "Saved".into());
    form.insert("category_kind".into(), if video { "video".into() } else { "image".into() });
    form.insert("source_url".into(), j.url.clone());
    form.insert("notify".into(), "false".into());
    form.insert("auto_ai".into(), "false".into());
    let filename = crate::sniff::clean_filename(&name, "download");
    crate::upload::start_job(&req, &user, temp, size, &filename, form).await
}

/// DELETE /api/downloader/jobs/{job_id}: stops it if running and deletes it.
pub async fn remove(req: Req) -> R<Reply> {
    let user = gate(&req).await?;
    let j = own_job(&req, user.i("id").unwrap_or(0))?;
    let cancel = JOBS.lock().unwrap_or_else(|e| e.into_inner()).get(&j.id).map(|r| r.cancel.clone());
    if let Some(c) = cancel {
        c.notify_one();
    }
    if matches!(j.status.as_str(), "queued" | "downloading" | "merging") {
        // The task sees the cancel, cleans up and records it; then it goes.
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).remove(&j.id);
    let _ = tokio::fs::remove_dir_all(job_dir(j.user, &j.id)).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// The page shell (the browser module fills it in).
pub async fn page(req: Req) -> R<Reply> {
    let Some(user) = crate::pages::signed_in(&req).await else { return Ok(Reply::redirect("/login?next=/downloader")) };
    if !allowed(&user) {
        return Err(Reply::err(404, "Page not found."));
    }
    Ok(crate::pages::downloader_page(&req, &user))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_recognised_with_or_without_the_scheme() {
        assert_eq!(normalize("youtu.be/dQw4w9WgXcQ").unwrap().as_str(), "https://youtu.be/dQw4w9WgXcQ");
        assert!(normalize("https://www.youtube.com/watch?v=abc").is_some());
        assert!(normalize("http://example.com/a.mp4").is_some());
        for bad in ["", "hello", "ftp://x.com/a", "file:///etc/passwd", "javascript:alert(1)", "two words.com", "https://"] {
            assert!(normalize(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn private_addresses_are_refused() {
        for ip in ["127.0.0.1", "10.1.2.3", "192.168.1.67", "172.16.0.1", "169.254.1.1", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert!(private_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["142.250.80.46", "1.1.1.1", "2606:4700::1111"] {
            assert!(!private_ip(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn only_the_two_accounts_get_in() {
        // SAFETY (test): no other test reads this variable.
        unsafe { std::env::remove_var("GALLERY_DOWNLOADER_USERS") };
        assert!(allowed(&json!({ "id": 8 })) && allowed(&json!({ "id": 137 })));
        assert!(!allowed(&json!({ "id": 9 })) && !allowed(&json!({})));
    }

    #[test]
    fn summary_caps_comments_and_lists_usual_heights() {
        let comments: Vec<Value> = (0..40).map(|i| json!({ "author": "a", "text": "x".repeat(900), "like_count": i, "parent": if i % 2 == 0 { "root" } else { "abc" } })).collect();
        let info = json!({
            "title": "T", "like_count": 6637, "comment_count": 345, "thumbnail": "https://i.ytimg.com/x.jpg",
            "formats": [
                { "vcodec": "avc1", "acodec": "none", "height": 1080 }, { "vcodec": "vp9", "acodec": "none", "height": 1072 },
                { "vcodec": "avc1", "acodec": "none", "height": 720 }, { "vcodec": "none", "acodec": "mp4a", "height": null }
            ],
            "comments": comments,
        });
        let s = summarize(&info);
        assert_eq!(s["heights"], json!([1080, 720]));
        assert_eq!(s["likes"], 6637);
        let cs = s["comments"].as_array().unwrap();
        assert_eq!(cs.len(), MAX_COMMENTS, "replies skipped, top-level capped");
        assert!(cs[0]["text"].as_str().unwrap().chars().count() <= COMMENT_CHARS + 1);
    }

    #[test]
    fn formats_prefer_h264_under_the_height() {
        assert_eq!(format_args("720")[3], "res:720,vcodec:h264,acodec:aac");
        assert_eq!(format_args("audio")[1], "ba[ext=m4a]/ba/b");
        assert_eq!(format_args("nonsense")[3], "res,vcodec:h264,acodec:aac");
    }

    #[test]
    fn progress_and_names() {
        assert_eq!(parse_progress("nyxprog  45.3%|2.10MiB/s|00:12"), Some((45.3, Some("2.10MiB/s".into()), Some("00:12".into()))));
        assert_eq!(parse_progress("nyxprog 100.0%|NA|NA"), Some((100.0, None, None)));
        assert_eq!(parse_progress("[download] 10%"), None);
        assert_eq!(safe_name("a/b:c?.mp4"), "a_b_c_.mp4");
        assert_eq!(safe_name("..."), "download");
        let long = format!("{}.mp4", "x".repeat(300));
        assert!(safe_name(&long).ends_with(".mp4") && safe_name(&long).chars().count() <= 150);
    }
}
