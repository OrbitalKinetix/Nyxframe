//! yt-dlp upkeep (2026-12-08): the nightly channel, kept current, and the
//! site's own YouTube cookies, replaceable from Admin > YouTube.
//!
//! **Nightly updater.** The image installs yt-dlp with pip (plugins need a
//! pip install) at the newest nightly. Nightlies are published to PyPI as
//! pre-releases (`2026.12.7.232651.dev0` for GitHub's nightly tag
//! `2026.12.07.232651`). Every `CHECK_EVERY_SECS` the `ytdlp_update` job asks
//! GitHub's nightly-builds repo (PyPI's simple index as the fallback) for the
//! newest tag and, when it is newer than the installed one, pins exactly that
//! version: `pip install -U "yt-dlp[default]==<nightly>"` (no `--pre`, so the
//! dependencies stay on stable releases). A version that fails to install is
//! left alone for `RETRY_FAILED_SECS`. Status: `<uploads>/_ytdlp_status.json`.
//!
//! **Cookies.** Signed-in cookies (Netscape cookies.txt) let yt-dlp fetch
//! age-restricted and sign-in-only videos. The site's own file lives at
//! `<uploads>/_secrets/yt-cookies.txt` (0600, never served); until one is
//! saved the shared, read-only `GALLERY_YTDLP_COOKIES` file is used. The
//! admin pastes or uploads a new export (cookies.txt, or the JSON export of
//! browser cookie extensions, converted here), it is checked (YouTube sign-in
//! cookies present, not expired) and optionally tested against YouTube
//! before it replaces the old one. `cookie_check` tests the cookies in use
//! every 6 hours, and the importers report sign-in failures, so the tab
//! shows when YouTube has rotated (invalidated) them.

use crate::app::{AppRef, uid};
use crate::http::{R, Reply, Req};
use crate::routes::admin::audit;
use serde_json::{Value, json};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Duration;

const NIGHTLY_API: &str = "https://api.github.com/repos/yt-dlp/yt-dlp-nightly-builds/releases/latest";
const PYPI_SIMPLE: &str = "https://pypi.org/simple/yt-dlp/";
const PIP: &str = "/opt/ytdlp/bin/pip";
/// How often the newest nightly is looked up (GitHub allows 60 lookups an hour).
pub const CHECK_EVERY_SECS: u64 = 20 * 60;
/// A nightly that failed to install is tried again after this long.
const RETRY_FAILED_SECS: i64 = 2 * 3600;
/// Cookie exports bigger than this aren't cookie exports.
const MAX_COOKIE_BYTES: usize = 512 * 1024;
/// YouTube / Google cookies that make a request signed in.
const AUTH_COOKIES: &[&str] = &["SAPISID", "__Secure-1PAPISID", "__Secure-3PAPISID", "SID", "__Secure-1PSID", "__Secure-3PSID", "LOGIN_INFO", "SSID", "HSID", "APISID"];
/// yt-dlp's warning when YouTube has rotated the cookies.
const ROTATED: &str = "no longer valid";

static UPLOADS: OnceLock<String> = OnceLock::new();
static STATUS: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({})));
static COOKIE_STATE: LazyLock<Mutex<Value>> = LazyLock::new(|| Mutex::new(json!({})));
static UPDATING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How much a yt-dlp run may lean on the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Load {
    /// Imports, comments, thumbnails: only spare CPU and disk time (Linux
    /// SCHED_IDLE + the idle I/O class), so they never slow the site, the
    /// bots or anything else on the host.
    Background,
    /// Someone may be waiting (an admin search, a music pick): nice 15 and
    /// the lowest best-effort I/O level, but not starved like Background.
    Interactive,
}

/// The yt-dlp program (`GALLERY_YTDLP_BIN` to override).
pub fn bin() -> String {
    std::env::var("GALLERY_YTDLP_BIN").unwrap_or_else(|_| "yt-dlp".into())
}

/// yt-dlp, started light: every yt-dlp run in the server goes through here.
pub fn command(load: Load) -> tokio::process::Command {
    light(&bin(), load)
}

/// `program` (yt-dlp, or `timeout` wrapping it) with the priority of `load`;
/// everything it starts (the JS runtime for YouTube's challenges, ffmpeg for
/// merging) inherits it. MALLOC_ARENA_MAX=2 keeps Python and its download
/// threads to two malloc arenas instead of one per thread (less memory for
/// the same work); no .pyc writes.
pub fn light(program: &str, load: Load) -> tokio::process::Command {
    let mut c = tokio::process::Command::new(program);
    c.env("MALLOC_ARENA_MAX", "2").env("PYTHONDONTWRITEBYTECODE", "1");
    // The server's own Node first on PATH when the image's is too old (jsruntime.rs).
    crate::jsruntime::apply(&mut c);
    let background = load == Load::Background;
    // SAFETY: only async-signal-safe syscalls between fork and exec.
    unsafe {
        c.pre_exec(move || {
            lower_priority(background);
            Ok(())
        });
    }
    c
}

/// Runs in the child between fork and exec.
fn lower_priority(background: bool) {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_SHIFT: libc::c_int = 13;
    unsafe {
        if background {
            // Nice 19 first, in case SCHED_IDLE is refused.
            libc::setpriority(libc::PRIO_PROCESS, 0, 19);
            // Zeroed, not a literal: musl's sched_param (Alpine image) has
            // extra SCHED_SPORADIC fields that glibc's lacks. The raw system
            // call: musl's sched_setscheduler() is a stub that only returns
            // ENOSYS, so in the image nothing ran at SCHED_IDLE before
            // 2026-12-22 (the test passed on the glibc dev box).
            let mut param: libc::sched_param = std::mem::zeroed();
            param.sched_priority = 0;
            libc::syscall(libc::SYS_sched_setscheduler, 0, libc::SCHED_IDLE, &param as *const libc::sched_param);
            // Idle I/O class: the disk only when nobody else wants it.
            libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, 3 << IOPRIO_CLASS_SHIFT);
        } else {
            libc::setpriority(libc::PRIO_PROCESS, 0, 15);
            // Best effort, lowest level.
            libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, (2 << IOPRIO_CLASS_SHIFT) | 7);
        }
    }
}

/// Download speed cap for imports (`GALLERY_YTDLP_RATE`, yt-dlp's
/// --limit-rate syntax; "0" = no cap). 8 MB/s still saves a 1 GB video in
/// about two minutes, but spreads the writes so the drive isn't saturated.
pub fn download_rate() -> Option<String> {
    let v = std::env::var("GALLERY_YTDLP_RATE").unwrap_or_else(|_| "8M".into());
    let v = v.trim().to_string();
    (!v.is_empty() && v != "0").then_some(v)
}

fn now() -> i64 {
    crate::util::now()
}

/// Remember where the uploads live and load the saved status. Called once at start.
pub fn init(uploads_dir: &str) {
    let _ = UPLOADS.set(uploads_dir.trim_end_matches('/').to_string());
    if let Some(v) = std::fs::read(status_file()).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = v["ytdlp"].clone();
        *COOKIE_STATE.lock().unwrap_or_else(|e| e.into_inner()) = v["cookies"].clone();
    }
}

pub(crate) fn uploads() -> String {
    UPLOADS.get().cloned().unwrap_or_else(|| std::env::var("GALLERY_UPLOADS_DIR").unwrap_or_else(|_| "/data/image-gallery-uploads".into()))
}

fn status_file() -> String {
    format!("{}/_ytdlp_status.json", uploads())
}

fn save_status() {
    let doc = json!({
        "ytdlp": STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "cookies": COOKIE_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone(),
    });
    let path = status_file();
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, doc.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn set_status(f: impl FnOnce(&mut serde_json::Map<String, Value>)) {
    {
        let mut s = STATUS.lock().unwrap_or_else(|e| e.into_inner());
        if !s.is_object() {
            *s = json!({});
        }
        f(s.as_object_mut().unwrap());
    }
    save_status();
}

/// What `jsruntime::ensure` last found (shown with the yt-dlp status).
pub(crate) fn set_js_runtime(v: Value) {
    set_status(|s| {
        s.insert("js_runtime".into(), v);
    });
}

fn set_cookie_state(state: &str, message: &str) {
    {
        let mut c = COOKIE_STATE.lock().unwrap_or_else(|e| e.into_inner());
        *c = json!({ "state": state, "message": crate::util::cut(message, 300), "at": now() });
    }
    save_status();
}

// ---- versions ----------------------------------------------------------------------------------------

/// Numbers of a yt-dlp version or nightly tag, for comparing:
/// "2026.12.07.232651", "2026.12.7.232651.dev0" and "2026.12.06" all work.
pub fn version_key(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split('.').map_while(|p| p.parse::<u64>().ok()).collect()
}

/// True when `latest` is a later build than `installed`.
pub fn is_newer(latest: &str, installed: &str) -> bool {
    let (l, i) = (version_key(latest), version_key(installed));
    !l.is_empty() && l > i
}

/// PyPI's name for a GitHub nightly tag ("2026.12.07.232651" →
/// "2026.12.7.232651.dev0"); a plain release tag stays a release.
pub fn pypi_version(tag: &str) -> Option<String> {
    let k = version_key(tag);
    match k.len() {
        3 => Some(format!("{}.{}.{}", k[0], k[1], k[2])),
        4 => Some(format!("{}.{}.{}.{}.dev0", k[0], k[1], k[2], k[3])),
        _ => None,
    }
}

/// The newest version in PyPI's simple index (JSON form).
pub fn newest_in_index(index: &Value) -> Option<String> {
    index["versions"].as_array()?.iter().filter_map(Value::as_str).max_by(|a, b| version_key(a).cmp(&version_key(b))).map(str::to_string)
}

pub async fn installed_version() -> Option<String> {
    let mut c = tokio::process::Command::new("yt-dlp");
    c.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), c.output()).await.ok()?.ok()?;
    let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !v.is_empty()).then_some(v)
}

/// The newest nightly as a PyPI version.
async fn latest_nightly(app: &crate::app::App) -> Result<String, String> {
    let gh = app.http.get(NIGHTLY_API).header("User-Agent", "nyxframe-ytdlp-updater").header("Accept", "application/vnd.github+json").timeout(Duration::from_secs(20)).send().await;
    if let Ok(r) = gh {
        if r.status().is_success() {
            if let Some(v) = r.json::<Value>().await.ok().and_then(|d| d["tag_name"].as_str().and_then(pypi_version)) {
                return Ok(v);
            }
        }
    }
    let r = app.http.get(PYPI_SIMPLE).header("Accept", "application/vnd.pypi.simple.v1+json").timeout(Duration::from_secs(30)).send().await.map_err(|e| format!("Couldn't reach GitHub or PyPI: {e}"))?;
    let d: Value = r.json().await.map_err(|e| format!("PyPI's answer couldn't be read: {e}"))?;
    newest_in_index(&d).ok_or_else(|| "PyPI listed no yt-dlp versions.".into())
}

/// Check for a newer nightly and install it. `force` installs even when the
/// same version failed recently.
pub async fn update(app: &crate::app::App, force: bool) -> Value {
    let Ok(_guard) = UPDATING.try_lock() else { return status() };
    let installed = installed_version().await;
    set_status(|s| {
        s.insert("installed".into(), json!(installed));
        s.insert("checked_at".into(), json!(now()));
        s.insert("channel".into(), json!("nightly"));
    });
    let latest = match latest_nightly(app).await {
        Ok(v) => v,
        Err(e) => {
            set_status(|s| {
                s.insert("last_error".into(), json!(e));
            });
            return status();
        }
    };
    set_status(|s| {
        s.insert("latest".into(), json!(latest));
    });
    let current = installed.clone().unwrap_or_default();
    if !is_newer(&latest, &current) {
        set_status(|s| {
            s.insert("last_error".into(), Value::Null);
        });
        return status();
    }
    let recently_failed = {
        let s = STATUS.lock().unwrap_or_else(|e| e.into_inner());
        s["failed_version"].as_str() == Some(latest.as_str()) && s["failed_at"].as_i64().is_some_and(|t| now() - t < RETRY_FAILED_SECS)
    };
    if recently_failed && !force {
        return status();
    }
    if !std::path::Path::new(PIP).exists() {
        set_status(|s| {
            s.insert("last_error".into(), json!("yt-dlp isn't a pip install here, so it can't be updated."));
        });
        return status();
    }
    let pip_err = pip_install(&latest).await;
    let mut after = installed_version().await;
    let mut ok = after.as_deref().is_some_and(|a| !is_newer(&latest, a));
    let mut err = pip_err.unwrap_or_else(|| "The new version didn't take.".into());
    // A nightly can raise the JS runtime it needs: find or fetch one
    // (jsruntime.rs), and when none works go back to the version that did.
    if ok
        && let crate::jsruntime::Health::Broken(why) = crate::jsruntime::ensure(app).await
    {
        ok = false;
        err = format!("yt-dlp {latest} has no JS runtime it accepts ({why})");
        if let Some(prev) = installed.as_deref().and_then(pypi_version) {
            let back = pip_install(&prev).await;
            after = installed_version().await;
            crate::jsruntime::ensure(app).await;
            err = match back {
                None => format!("{err}; went back to {prev}."),
                Some(e) => format!("{err}; going back to {prev} failed too: {e}"),
            };
        }
    }
    set_status(|s| {
        s.insert("installed".into(), json!(after));
        if ok {
            s.insert("updated_at".into(), json!(now()));
            s.insert("previous".into(), json!(installed));
            s.insert("last_error".into(), Value::Null);
            s.remove("failed_version");
            s.remove("failed_at");
        } else {
            s.insert("last_error".into(), json!(crate::util::cut(&err, 300)));
            s.insert("failed_version".into(), json!(latest));
            s.insert("failed_at".into(), json!(now()));
        }
    });
    if ok {
        println!("[nyxframe] yt-dlp updated to nightly {} (was {})", after.clone().unwrap_or_default(), current);
        audit(app, None, "ytdlp_update", "system", None, Some(format!("{current} -> {}", after.unwrap_or_default()))).await;
    } else {
        println!("[nyxframe] yt-dlp nightly {latest} didn't install: {err}");
    }
    status()
}

pub fn status() -> Value {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// `pip install yt-dlp[default]==<version>` (+ the PO-token plugin):
/// None when pip succeeded, else its last error line.
async fn pip_install(version: &str) -> Option<String> {
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "10", PIP, "install", "--no-cache-dir", "-q", "-U", &format!("yt-dlp[default]=={version}"), "bgutil-ytdlp-pot-provider"]);
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(Duration::from_secs(600), c.output()).await {
        Ok(Ok(o)) if o.status.success() => None,
        Ok(Ok(o)) => Some(String::from_utf8_lossy(&o.stderr).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("pip failed").to_string()),
        Ok(Err(e)) => Some(format!("pip could not start: {e}")),
        Err(_) => Some("pip took over 10 minutes.".into()),
    }
}

/// Background job: keep yt-dlp on the newest nightly, with a JS runtime
/// it accepts.
pub async fn sweep(app: AppRef) -> Option<Value> {
    let before = status()["installed"].clone();
    let mut s = update(&app, false).await;
    if let crate::jsruntime::Health::Broken(why) = crate::jsruntime::ensure(&app).await {
        set_status(|st| {
            st.insert("last_error".into(), json!(crate::util::cut(&format!("YouTube downloads are paused: no JS runtime yt-dlp accepts ({why})."), 300)));
        });
        s = status();
    }
    (s["installed"] != before).then(|| json!({ "installed": s["installed"], "latest": s["latest"] }))
}

// ---- cookies -----------------------------------------------------------------------------------------

/// The site's own cookies file.
pub fn site_cookies_file() -> String {
    format!("{}/_secrets/yt-cookies.txt", uploads())
}

fn shared_cookies_file() -> Option<String> {
    std::env::var("GALLERY_YTDLP_COOKIES").ok().filter(|p| !p.trim().is_empty())
}

fn non_empty(p: &str) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.len() > 0)
}

/// The cookies yt-dlp should use: the site's own, else the shared file.
pub fn cookies_path() -> Option<String> {
    let own = site_cookies_file();
    if non_empty(&own) {
        return Some(own);
    }
    shared_cookies_file().filter(|p| non_empty(p))
}

pub fn has_cookies() -> bool {
    cookies_path().is_some()
}

/// A private copy of the cookies for one yt-dlp run (yt-dlp writes the jar
/// back when it exits). The caller deletes it.
pub async fn private_copy(tag: &str) -> Option<std::path::PathBuf> {
    let src = cookies_path()?;
    let copy = std::env::temp_dir().join(format!("nyx-{tag}-cookies-{}.txt", rand::random_range(100000..999999)));
    tokio::fs::copy(&src, &copy).await.ok().map(|_| copy)
}

/// What a cookie export holds.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CookieSummary {
    pub total: usize,
    pub youtube: usize,
    pub auth: Vec<String>,
    /// Earliest expiry (unix seconds) among the sign-in cookies; None = session cookies only.
    pub expires: Option<i64>,
    pub expired: Vec<String>,
}

fn youtube_domain(d: &str) -> bool {
    let d = d.trim_start_matches("#HttpOnly_").trim_start_matches('.').to_lowercase();
    d == "youtube.com" || d.ends_with(".youtube.com") || d == "google.com" || d.ends_with(".google.com")
}

/// Reads a Netscape cookies.txt.
pub fn summarize(text: &str, now_secs: i64) -> CookieSummary {
    let mut s = CookieSummary::default();
    for line in text.lines() {
        let l = line.trim_end_matches('\r');
        if l.trim().is_empty() || (l.starts_with('#') && !l.starts_with("#HttpOnly_")) {
            continue;
        }
        let f: Vec<&str> = l.split('\t').collect();
        if f.len() < 7 {
            continue;
        }
        s.total += 1;
        if !youtube_domain(f[0]) {
            continue;
        }
        s.youtube += 1;
        let name = f[5].trim();
        if AUTH_COOKIES.contains(&name) {
            if !s.auth.iter().any(|a| a == name) {
                s.auth.push(name.to_string());
            }
            let exp = f[4].trim().parse::<f64>().unwrap_or(0.0) as i64;
            if exp > 0 {
                if exp < now_secs {
                    s.expired.push(name.to_string());
                }
                s.expires = Some(s.expires.map_or(exp, |e| e.min(exp)));
            }
        }
    }
    s
}

/// A browser extension's JSON export (Cookie-Editor, EditThisCookie, …)
/// as cookies.txt; text that's already cookies.txt passes through.
pub fn to_netscape(input: &str) -> Result<String, String> {
    let t = input.trim().trim_start_matches('\u{feff}');
    if !t.starts_with('[') && !t.starts_with('{') {
        return Ok(format!("{}\n", t.replace("\r\n", "\n")));
    }
    let v: Value = serde_json::from_str(t).map_err(|_| "That looks like JSON but couldn't be read. Paste a cookies.txt export or the extension's JSON export.".to_string())?;
    let list = match &v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o.get("cookies").and_then(Value::as_array).cloned().unwrap_or_default(),
        _ => vec![],
    };
    if list.is_empty() {
        return Err("The JSON export has no cookies in it.".into());
    }
    let mut out = String::from("# Netscape HTTP Cookie File\n# Converted by Nyxframe from a JSON cookie export.\n");
    for c in &list {
        let (Some(domain), Some(name)) = (c["domain"].as_str(), c["name"].as_str()) else { continue };
        let value = c["value"].as_str().unwrap_or("");
        let host_only = c["hostOnly"].as_bool().unwrap_or(false);
        let dom = if host_only || domain.starts_with('.') { domain.to_string() } else { format!(".{domain}") };
        let dom = if c["httpOnly"].as_bool().unwrap_or(false) { format!("#HttpOnly_{dom}") } else { dom };
        let sub = if dom.trim_start_matches("#HttpOnly_").starts_with('.') { "TRUE" } else { "FALSE" };
        let secure = if c["secure"].as_bool().unwrap_or(false) { "TRUE" } else { "FALSE" };
        let exp = c["expirationDate"].as_f64().or_else(|| c["expires"].as_f64()).or_else(|| c["expiry"].as_f64()).unwrap_or(0.0).max(0.0) as i64;
        let path = c["path"].as_str().unwrap_or("/");
        out.push_str(&format!("{dom}\t{sub}\t{path}\t{secure}\t{exp}\t{name}\t{value}\n"));
    }
    Ok(out)
}

/// Why an export can't be used as the site's cookies, if it can't.
pub fn problem(s: &CookieSummary) -> Option<String> {
    if s.total == 0 {
        return Some("No cookies found. Export them as cookies.txt (Netscape format) or as the extension's JSON export.".into());
    }
    if s.youtube == 0 {
        return Some("None of these cookies are for youtube.com. Export them while on youtube.com.".into());
    }
    if s.auth.is_empty() {
        return Some("These YouTube cookies aren't signed in (no SID / SAPISID / LOGIN_INFO). Sign in to YouTube in the browser, then export again.".into());
    }
    if !s.expired.is_empty() && s.expired.len() == s.auth.len() {
        return Some(format!("The sign-in cookies have expired ({}). Export fresh ones.", s.expired.join(", ")));
    }
    None
}

fn summary_json(s: &CookieSummary) -> Value {
    json!({ "total": s.total, "youtube": s.youtube, "auth": s.auth, "expires": s.expires, "expired": s.expired })
}

/// Signs in to YouTube with the cookies at `path` (on a private copy):
/// Ok when YouTube accepted them.
pub async fn test_file(path: &str) -> Result<String, String> {
    let copy = std::env::temp_dir().join(format!("nyx-test-cookies-{}.txt", rand::random_range(100000..999999)));
    tokio::fs::copy(path, &copy).await.map_err(|e| format!("Couldn't read the cookies: {e}"))?;
    let mut c = tokio::process::Command::new("yt-dlp");
    crate::jsruntime::apply(&mut c);
    // Watch Later needs an account: signed out it fails, and rotated
    // cookies make yt-dlp warn that they are "no longer valid".
    c.args(["--cookies"]).arg(&copy).args(["--flat-playlist", "-I", "1", "--skip-download", "--print", "id", "--socket-timeout", "20", "https://www.youtube.com/playlist?list=WL"]);
    c.stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(90), c.output()).await;
    let _ = tokio::fs::remove_file(&copy).await;
    let out = out.map_err(|_| "YouTube didn't answer in 90 seconds.".to_string())?.map_err(|e| format!("yt-dlp could not start: {e}"))?;
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    if err.contains(ROTATED) {
        return Err("YouTube says these cookies are no longer valid (rotated). Export fresh ones from a private window, then close that window without signing out.".into());
    }
    if !out.status.success() {
        let line = err.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("yt-dlp failed").trim().trim_start_matches("ERROR: ");
        return Err(format!("YouTube didn't accept them: {}", crate::util::cut(line, 240)));
    }
    Ok("Signed in to YouTube.".into())
}

/// The importers call this when a signed-in try still needed an account.
pub fn cookie_trouble(error: &str) {
    let rotated = error.contains(ROTATED);
    let msg = if rotated { "YouTube rotated the cookies (no longer valid)." } else { "A signed-in download still asked for an account." };
    println!("[nyxframe] youtube cookies: {msg} {}", crate::util::cut(error, 200));
    set_cookie_state(if rotated { "invalid" } else { "suspect" }, &format!("{msg} {}", crate::util::cut(error, 200)));
}

/// …and this when a signed-in try worked.
pub fn cookie_worked() {
    let state = COOKIE_STATE.lock().unwrap_or_else(|e| e.into_inner())["state"].as_str().map(str::to_string);
    if state.as_deref() != Some("ok") {
        set_cookie_state("ok", "A signed-in download worked.");
    }
}

/// Background job: test the cookies in use every few hours.
pub async fn cookie_check(_app: AppRef) -> Option<Value> {
    let Some(path) = cookies_path() else {
        set_cookie_state("missing", "No YouTube cookies saved.");
        return None;
    };
    let r = test_file(&path).await;
    match &r {
        Ok(m) => set_cookie_state("ok", m),
        Err(e) => set_cookie_state("invalid", e),
    }
    Some(json!({ "ok": r.is_ok() }))
}

fn cookies_info() -> Value {
    let own = site_cookies_file();
    let (source, path) = if non_empty(&own) {
        ("site", Some(own))
    } else if let Some(p) = shared_cookies_file().filter(|p| non_empty(p)) {
        ("shared", Some(p))
    } else {
        ("none", None)
    };
    let summary = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| summary_json(&summarize(&t, now())));
    let modified = path.as_ref().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
    json!({
        "source": source,
        "updated_at": modified,
        "summary": summary,
        "check": COOKIE_STATE.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        "has_own": source == "site",
        "has_shared": shared_cookies_file().is_some_and(|p| non_empty(&p)),
    })
}

// ---- admin API ---------------------------------------------------------------------------------------

/// GET /api/admin/youtube
pub async fn admin_status(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    Ok(Reply::ok(json!({ "cookies": cookies_info(), "ytdlp": status(), "check_every_minutes": CHECK_EVERY_SECS / 60 })))
}

/// POST /api/admin/youtube/cookies {text, test, force}: replace the site's cookies.
pub async fn admin_save_cookies(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let raw = req.js("text").unwrap_or_default();
    if raw.trim().is_empty() {
        return Err(Reply::err(400, "Paste the cookies or choose the exported file."));
    }
    if raw.len() > MAX_COOKIE_BYTES {
        return Err(Reply::err(413, "That's too big to be a cookie export."));
    }
    let text = to_netscape(&raw).map_err(|e| Reply::err(400, e))?;
    let summary = summarize(&text, now());
    if let Some(p) = problem(&summary) {
        return Err(Reply::err(400, p));
    }
    let dir = format!("{}/_secrets", uploads());
    tokio::fs::create_dir_all(&dir).await.map_err(|e| Reply::err(500, format!("Couldn't save the cookies: {e}")))?;
    let tmp = format!("{dir}/yt-cookies.txt.new");
    write_private(&tmp, &text).await.map_err(|e| Reply::err(500, format!("Couldn't save the cookies: {e}")))?;
    let test = req.json["test"].as_bool().unwrap_or(true);
    let force = req.json["force"].as_bool().unwrap_or(false);
    let mut tested = None;
    if test {
        match test_file(&tmp).await {
            Ok(m) => tested = Some(m),
            Err(e) if !force => {
                let _ = tokio::fs::remove_file(&tmp).await;
                return Err(Reply::err(422, format!("{e} Nothing was changed. Save without testing to keep them anyway.")));
            }
            Err(e) => tested = Some(format!("Saved without passing the test: {e}")),
        }
    }
    tokio::fs::rename(&tmp, site_cookies_file()).await.map_err(|e| Reply::err(500, format!("Couldn't save the cookies: {e}")))?;
    match &tested {
        Some(m) if test && !m.starts_with("Saved without") => set_cookie_state("ok", m),
        Some(m) => set_cookie_state("suspect", m),
        None => set_cookie_state("untested", "Saved without a test."),
    }
    audit(&req.app, Some(uid(&owner)), "youtube_cookies_replace", "system", None, Some(format!("{} cookies, {} for YouTube, sign-in: {}", summary.total, summary.youtube, summary.auth.join(" ")))).await;
    Ok(Reply::ok(json!({ "cookies": cookies_info(), "message": tested.unwrap_or_else(|| "Saved.".into()) })))
}

async fn write_private(path: &str, text: &str) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut o = tokio::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    o.mode(0o600);
    let mut f = o.open(path).await?;
    f.write_all(text.as_bytes()).await?;
    f.sync_all().await
}

/// DELETE /api/admin/youtube/cookies: back to the shared file (or none).
pub async fn admin_remove_cookies(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let _ = tokio::fs::remove_file(site_cookies_file()).await;
    set_cookie_state("untested", "The site's own cookies were removed.");
    audit(&req.app, Some(uid(&owner)), "youtube_cookies_remove", "system", None, None).await;
    Ok(Reply::ok(json!({ "cookies": cookies_info() })))
}

/// POST /api/admin/youtube/cookies/test: test the cookies in use now.
pub async fn admin_test_cookies(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    req.app.rate_check("youtube_cookie_test", 30, 3600).await?;
    let Some(path) = cookies_path() else { return Err(Reply::err(400, "No cookies to test. Add some first.")) };
    let r = test_file(&path).await;
    match &r {
        Ok(m) => set_cookie_state("ok", m),
        Err(e) => set_cookie_state("invalid", e),
    }
    Ok(Reply::ok(json!({ "ok": r.is_ok(), "message": r.unwrap_or_else(|e| e), "cookies": cookies_info() })))
}

/// POST /api/admin/youtube/update: look for a newer nightly now.
pub async fn admin_update(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let s = update(&req.app, true).await;
    audit(&req.app, Some(uid(&owner)), "ytdlp_check", "system", None, s["installed"].as_str().map(str::to_string)).await;
    Ok(Reply::ok(json!({ "ytdlp": s })))
}

/// yt-dlp's error says the video needs a signed-in account (age check,
/// members only, private, "confirm you're not a bot"): worth one more try
/// with the site's cookies. Whole phrases only, so a word that merely
/// contains "age" ("page", "image", "message") doesn't count.
pub fn needs_account(err: &str) -> bool {
    let l = err.to_lowercase();
    const PHRASES: &[&str] = &[
        "sign in", "signin", "log in", "login", "age-restricted", "age restricted", "age-gated", "confirm your age",
        "inappropriate for some users", "members-only", "members only", "join this channel", "private video",
        "private playlist", "video is private", "playlist is private", "playlist does not exist", "not a bot",
    ];
    PHRASES.iter().any(|k| l.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_start_with_the_asked_priority() {
        // Field 41 of /proc/<pid>/stat is the scheduling policy (5 = SCHED_IDLE),
        // field 19 the nice value; `cut` inherits both from the launched shell.
        let read = |load| async move {
            let out = super::light("sh", load).args(["-c", "cut -d' ' -f19,41 /proc/self/stat"]).output().await.unwrap();
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert!(read(super::Load::Background).await.ends_with(" 5"));
        // Nice can only go up without privileges: a test run that is itself
        // niced past 15 (a capped build) stays at its own value.
        let own = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        assert_eq!(read(super::Load::Interactive).await, format!("{} 0", own.max(15)));
    }

    #[test]
    fn import_rate_cap_defaults_and_turns_off() {
        // Process-wide env: one test owns this variable.
        unsafe { std::env::remove_var("GALLERY_YTDLP_RATE") };
        assert_eq!(super::download_rate().as_deref(), Some("8M"));
        unsafe { std::env::set_var("GALLERY_YTDLP_RATE", "0") };
        assert_eq!(super::download_rate(), None);
        unsafe { std::env::set_var("GALLERY_YTDLP_RATE", " 4M ") };
        assert_eq!(super::download_rate().as_deref(), Some("4M"));
        unsafe { std::env::remove_var("GALLERY_YTDLP_RATE") };
    }

    #[test]
    fn versions_compare_across_spellings() {
        assert!(is_newer("2026.12.7.232651.dev0", "2026.12.06"));
        assert!(!is_newer("2026.12.7.232651.dev0", "2026.12.07.232651"));
        assert!(is_newer("2026.12.8.1.dev0", "2026.12.07.232651"));
        assert!(!is_newer("2026.12.06", "2026.12.07.1"));
        assert!(!is_newer("", "2026.12.06"));
        assert!(is_newer("2026.12.06", ""));
    }

    #[test]
    fn nightly_tags_map_to_pypi() {
        assert_eq!(pypi_version("2026.12.07.232651").as_deref(), Some("2026.12.7.232651.dev0"));
        assert_eq!(pypi_version("2026.12.06").as_deref(), Some("2026.12.6"));
        assert_eq!(pypi_version("nightly"), None);
        let idx = json!({ "versions": ["2026.12.3.232933.dev0", "2026.12.6", "2026.12.7.232651.dev0", "2026.12.6.3813.dev0"] });
        assert_eq!(newest_in_index(&idx).as_deref(), Some("2026.12.7.232651.dev0"));
    }

    const TXT: &str = "# Netscape HTTP Cookie File\n.youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tabc\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t1800000000\t__Secure-3PSID\tdef\n.youtube.com\tTRUE\t/\tFALSE\t0\tPREF\tf6=1\n.example.com\tTRUE\t/\tFALSE\t0\tx\ty\n";

    #[test]
    fn reads_cookies_txt() {
        let s = summarize(TXT, 1_700_000_000);
        assert_eq!((s.total, s.youtube), (4, 3));
        assert_eq!(s.auth, vec!["SAPISID", "__Secure-3PSID"]);
        assert_eq!(s.expires, Some(1_800_000_000));
        assert!(s.expired.is_empty());
        assert!(problem(&s).is_none());
        let later = summarize(TXT, 1_950_000_000);
        assert!(problem(&later).unwrap().contains("expired"));
    }

    #[test]
    fn refuses_signed_out_and_foreign_cookies() {
        assert!(problem(&summarize("", 0)).is_some());
        assert!(problem(&summarize(".example.com\tTRUE\t/\tFALSE\t0\tSID\ty\n", 0)).unwrap().contains("youtube.com"));
        assert!(problem(&summarize(".youtube.com\tTRUE\t/\tFALSE\t0\tPREF\ty\n", 0)).unwrap().contains("signed in"));
    }

    #[test]
    fn converts_json_exports() {
        let j = r#"[{"domain":".youtube.com","name":"SAPISID","value":"abc","path":"/","secure":true,"httpOnly":false,"hostOnly":false,"expirationDate":1900000000.5},
                    {"domain":"www.youtube.com","name":"VISITOR","value":"v","hostOnly":true}]"#;
        let t = to_netscape(j).unwrap();
        let s = summarize(&t, 1_700_000_000);
        assert_eq!((s.total, s.youtube, s.auth.len()), (2, 2, 1));
        assert!(t.contains(".youtube.com\tTRUE\t/\tTRUE\t1900000000\tSAPISID\tabc"));
        assert!(t.contains("www.youtube.com\tFALSE\t/\tFALSE\t0\tVISITOR\tv"));
        assert!(to_netscape("[]").is_err());
        assert_eq!(to_netscape("a\tb\r\n").unwrap(), "a\tb\n");
    }

    #[test]
    fn needs_account_matches_phrases_not_word_parts() {
        for yes in [
            "ERROR: [youtube] abc: Sign in to confirm your age. This video may be inappropriate for some users.",
            "ERROR: [youtube] abc: Sign in to confirm you're not a bot. Use --cookies-from-browser",
            "ERROR: [youtube] abc: Private video. Sign in if you've been granted access",
            "ERROR: [youtube] abc: This video is available to this channel's members only",
            "ERROR: [youtube:tab] PLx: The playlist does not exist.",
        ] {
            assert!(needs_account(yes), "{yes}");
        }
        for no in [
            "ERROR: Unable to download webpage: HTTP Error 404",
            "ERROR: unable to write to /data/image-gallery-uploads/x.mp4",
            "ERROR: [youtube] abc: Video unavailable. This content isn't available, page message",
            "ERROR: Postprocessing: Conversion failed!",
        ] {
            assert!(!needs_account(no), "{no}");
        }
    }
}
