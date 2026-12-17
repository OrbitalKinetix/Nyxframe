//! nyx-baseup: keeps Nyxframe's runtime image on the newest Alpine release,
//! and with it a Node that yt-dlp accepts (2026-12-17).
//!
//! Runs from the host's crontab once a day. Each run:
//! 1. Reads the pinned release (`ARG ALPINE=` in rust/Dockerfile), the
//!    newest stable one (`alpine:latest`'s /etc/alpine-release) and
//!    whether the running image's Node is still accepted by yt-dlp.
//! 2. Rebuilds when a newer Alpine is out, when the image's Node is too old
//!    and a newer Alpine can fix it, weekly (security fixes, newest
//!    yt-dlp), or with `--force`. Only the runtime stage is rebuilt:
//!    `BINARY_FROM=<image>:latest` reuses the running binary, so no Rust
//!    compile (about two minutes).
//! 3. Tests the candidate (every check runs, all problems are reported):
//!    versions, yt-dlp's JS runtime, an x264/AAC/WebP encode, a VAAPI H.264
//!    encode on the real GPU, and a YouTube format listing.
//! 4. Swaps it in (`:previous` holds the old image for the rollback; the
//!    host's hourly docker-autoclean removes it later), waits for the site
//!    and the GPU worker, and rolls back by itself if either doesn't come up.
//! 5. Bumps the pin in rust/Dockerfile, adds a CHANGELOG line, commits and
//!    pushes (only when those files had no other edits; otherwise the edit
//!    is left for the next commit).
//!
//! A failed release is not tried again for a day. While the image's Node is
//! too old and no newer Alpine exists, the server uses its own Node
//! (server/src/jsruntime.rs), so nothing waits on this tool.
//!
//! Flags: `--force`, `--dry-run` (decide only), `--no-git`, `--verify [image]`
//! (run the checks on an image, default the running one; no swap).
//! Environment (defaults in brackets): NYX_REPO [~/Projects/Nyxframe],
//! NYX_STACK [~/Projects/web-stack], NYX_IMAGE [web-stack-nyxframe],
//! NYX_SERVICES [nyxframe nyxframe-gpu], NYX_CONTAINER [nyxframe],
//! NYX_HTTP [127.0.0.1:8788], NYX_STATE [~/.local/state/nyx-baseup].

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DAY: u64 = 86_400;
const WEEKLY: u64 = 7 * DAY;
/// A short public video with H.264 formats (YouTube's first upload).
const YT_TEST_VIDEO: &str = "jNQXAC9IVRw";
const RENDER_NODE: &str = "/dev/dri/renderD128";
/// Where the server keeps uploads (its own cookies are in `_secrets/`) and
/// the shared cookies file, inside its container.
const UPLOADS_DIR: &str = "/data/image-gallery-uploads";
const SHARED_COOKIES: &str = "/run/yt/cookies.txt";
/// The YouTube clients the server uses signed in (playlists.rs SIGNED_IN_CLIENTS).
const SIGNED_IN_CLIENTS: &str = "youtube:player_client=tv,web_safari,web";

struct Cfg {
    repo: PathBuf,
    stack: PathBuf,
    image: String,
    services: Vec<String>,
    container: String,
    http: String,
    state_dir: PathBuf,
    force: bool,
    dry_run: bool,
    git: bool,
}

fn env_or(k: &str, d: String) -> String {
    std::env::var(k).ok().filter(|v| !v.trim().is_empty()).unwrap_or(d)
}

impl Cfg {
    fn load() -> Cfg {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/root".into());
        let args: Vec<String> = std::env::args().skip(1).collect();
        Cfg {
            repo: env_or("NYX_REPO", format!("{home}/Projects/Nyxframe")).into(),
            stack: env_or("NYX_STACK", format!("{home}/Projects/web-stack")).into(),
            image: env_or("NYX_IMAGE", "web-stack-nyxframe".into()),
            services: env_or("NYX_SERVICES", "nyxframe nyxframe-gpu".into()).split_whitespace().map(String::from).collect(),
            container: env_or("NYX_CONTAINER", "nyxframe".into()),
            http: env_or("NYX_HTTP", "127.0.0.1:8788".into()),
            state_dir: env_or("NYX_STATE", format!("{home}/.local/state/nyx-baseup")).into(),
            force: args.iter().any(|a| a == "--force"),
            dry_run: args.iter().any(|a| a == "--dry-run"),
            git: !args.iter().any(|a| a == "--no-git"),
        }
    }
    fn dockerfile(&self) -> PathBuf {
        self.repo.join("rust/Dockerfile")
    }
}

// ---- small helpers ------------------------------------------------------------------------------------

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// "2026-12-17 21:04:05Z" (UTC).
fn stamp(t: u64) -> String {
    let (days, rem) = (t / DAY, t % DAY);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn log(msg: &str) {
    println!("[{}] {msg}", stamp(now()));
}

/// Runs a command: Ok(stdout + stderr) on success, else Err with its tail.
fn run(dir: Option<&Path>, prog: &str, args: &[&str]) -> Result<String, String> {
    let mut c = Command::new(prog);
    c.args(args);
    if let Some(d) = dir {
        c.current_dir(d);
    }
    let out = c.output().map_err(|e| format!("{prog} could not start: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() {
        Ok(text)
    } else {
        Err(format!("{prog} {} failed: {}", args.first().copied().unwrap_or(""), tail(&text, 12)))
    }
}

fn tail(s: &str, lines: usize) -> String {
    let v: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    v[v.len().saturating_sub(lines)..].join(" | ")
}

// ---- parsing (unit tested) ----------------------------------------------------------------------------

/// "3.21" from the Dockerfile's `ARG ALPINE=3.21`.
fn pinned_alpine(dockerfile: &str) -> Option<String> {
    dockerfile.lines().find_map(|l| l.trim().strip_prefix("ARG ALPINE=")).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The Dockerfile with the pin set to `to`.
fn set_pin(dockerfile: &str, to: &str) -> String {
    let mut out: Vec<String> = dockerfile.lines().map(|l| if l.trim().starts_with("ARG ALPINE=") { format!("ARG ALPINE={to}") } else { l.to_string() }).collect();
    if dockerfile.ends_with('\n') {
        out.push(String::new());
    }
    out.join("\n")
}

/// "3.25.1" → "3.25".
fn branch(release: &str) -> Option<String> {
    let mut it = release.trim().split('.');
    let (a, b) = (it.next()?.parse::<u32>().ok()?, it.next()?.parse::<u32>().ok()?);
    Some(format!("{a}.{b}"))
}

fn key(v: &str) -> Vec<u32> {
    v.split('.').map_while(|p| p.parse().ok()).collect()
}

fn newer(a: &str, b: &str) -> bool {
    !key(a).is_empty() && key(a) > key(b)
}

/// From yt-dlp -v's "JS runtimes:" line: Some(true) when one is usable,
/// Some(false) when none is ("node-20.15.1 (unsupported)", "none"), None
/// when the line is missing.
fn js_runtime_ok(verbose: &str) -> Option<bool> {
    let list = verbose.lines().find_map(|l| l.split_once("JS runtimes:").map(|(_, r)| r.trim()))?;
    if list.is_empty() || list.eq_ignore_ascii_case("none") {
        return Some(false);
    }
    Some(list.split(", ").any(|p| !p.trim().ends_with(')')))
}

/// CHANGELOG.md with `line` added under "## Unreleased" → "### Changed"
/// (the section is made when missing).
fn changelog_add(md: &str, line: &str) -> Option<String> {
    let start = md.find("\n## Unreleased")? + 1;
    let body_start = md[start..].find('\n').map(|i| start + i + 1)?;
    let end = md[body_start..].find("\n## ").map(|i| body_start + i + 1).unwrap_or(md.len());
    let section = &md[body_start..end];
    let entry = format!("- {line}\n");
    let new_section = if let Some(i) = section.find("### Changed\n") {
        let at = i + "### Changed\n".len();
        format!("{}{entry}{}", &section[..at], &section[at..])
    } else if let Some(i) = section.find("### Fixed") {
        format!("{}### Changed\n{entry}\n{}", &section[..i], &section[i..])
    } else {
        let trimmed = section.trim_end_matches('\n');
        let sep = if trimmed.is_empty() { "\n" } else { "\n\n" };
        format!("{trimmed}{sep}### Changed\n{entry}\n")
    };
    Some(format!("{}{new_section}{}", &md[..body_start], &md[end..]))
}

// ---- state --------------------------------------------------------------------------------------------

#[derive(Default)]
struct State {
    last_refresh: u64,
    failed_target: String,
    failed_at: u64,
}

impl State {
    fn load(dir: &Path) -> State {
        let mut s = State::default();
        for l in std::fs::read_to_string(dir.join("state")).unwrap_or_default().lines() {
            match l.split_once('=') {
                Some(("last_refresh", v)) => s.last_refresh = v.trim().parse().unwrap_or(0),
                Some(("failed_target", v)) => s.failed_target = v.trim().into(),
                Some(("failed_at", v)) => s.failed_at = v.trim().parse().unwrap_or(0),
                _ => {}
            }
        }
        s
    }
    fn save(&self, dir: &Path) {
        let tmp = dir.join("state.tmp");
        let body = format!("last_refresh={}\nfailed_target={}\nfailed_at={}\n", self.last_refresh, self.failed_target, self.failed_at);
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, dir.join("state"));
        }
    }
}

/// One run at a time; a lock older than 3 hours is from a crashed run.
struct Lock(PathBuf);
impl Lock {
    fn take(dir: &Path) -> Option<Lock> {
        let p = dir.join("lock");
        if let Ok(m) = std::fs::metadata(&p) {
            let age = m.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
            if age < Duration::from_secs(3 * 3600) {
                return None;
            }
            let _ = std::fs::remove_file(&p);
        }
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&p).ok()?;
        let _ = writeln!(f, "{}", std::process::id());
        Some(Lock(p))
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

// ---- docker -------------------------------------------------------------------------------------------

fn latest_alpine() -> Result<String, String> {
    run(None, "docker", &["pull", "-q", "alpine:latest"])?;
    let r = run(None, "docker", &["run", "--rm", "alpine:latest", "cat", "/etc/alpine-release"])?;
    branch(r.trim()).ok_or_else(|| format!("alpine:latest says it is {:?}", r.trim()))
}

/// Whether yt-dlp in the running container accepts the image's own JS
/// runtime (the server's own Node is only on yt-dlp's PATH, not here).
fn running_runtime_ok(cfg: &Cfg) -> Option<bool> {
    run(None, "docker", &["exec", &cfg.container, "sh", "-c", "yt-dlp -v 2>&1; true"]).ok().and_then(|o| js_runtime_ok(&o))
}

/// A shell script in a throwaway container of `image` (host network, the
/// GPU when there is one), with extra read-only `--mount`s.
fn in_image(image: &str, script: &str, mounts: &[String]) -> Result<String, String> {
    let mut args = vec!["run", "--rm", "--network", "host", "--entrypoint", "sh"];
    if Path::new(RENDER_NODE).exists() {
        args.extend(["--device", RENDER_NODE]);
    }
    for m in mounts {
        args.extend(["--mount", m.as_str()]);
    }
    args.extend([image, "-c", script]);
    run(None, "docker", &args)
}

/// Where the running container's `dest` comes from on the host.
fn mount_source(cfg: &Cfg, dest: &str) -> Option<String> {
    let tpl = format!("{{{{range .Mounts}}}}{{{{if eq .Destination \"{dest}\"}}}}{{{{.Source}}}}{{{{end}}}}{{{{end}}}}");
    run(None, "docker", &["inspect", "-f", &tpl, &cfg.container]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// The YouTube cookies the server uses, mounted read-only like the running
/// container has them: the site's own (in the uploads dir) or the shared file.
fn cookie_mounts(cfg: &Cfg) -> Vec<String> {
    [(UPLOADS_DIR, "/nyx-uploads"), (SHARED_COOKIES, "/nyx-shared-cookies.txt")]
        .iter()
        .filter_map(|(dest, at)| mount_source(cfg, dest).map(|src| format!("type=bind,src={src},dst={at},readonly")))
        .collect()
}

/// Every check on the candidate; the problems found (empty = good).
fn verify(cfg: &Cfg, candidate: &str, target: &str, image_ok: Option<bool>) -> Vec<String> {
    let mut problems = Vec::new();
    // Versions: everything the server runs starts.
    match in_image(candidate, "cat /etc/alpine-release && node --version && yt-dlp --version && python3 --version && ffmpeg -hide_banner -version | head -1 && test -x /usr/local/bin/nyxframe", &[]) {
        Ok(o) => {
            log(&format!("candidate: {}", tail(&o, 6)));
            if branch(o.lines().next().unwrap_or("")).as_deref() != Some(target) {
                problems.push(format!("candidate isn't Alpine {target}: {}", o.lines().next().unwrap_or("")));
            }
        }
        Err(e) => problems.push(format!("versions: {e}")),
    }
    // yt-dlp's JS runtime: never worse than the running image.
    match in_image(candidate, "yt-dlp -v 2>&1; true", &[]).map(|o| (js_runtime_ok(&o), o)) {
        Ok((Some(true), _)) => {}
        Ok((Some(false), o)) if image_ok != Some(true) => log(&format!("candidate's Node isn't accepted by yt-dlp either ({}); the server keeps using its own", tail(&o, 1))),
        Ok((_, o)) => problems.push(format!("yt-dlp doesn't accept the candidate's JS runtime: {}", o.lines().find(|l| l.contains("JS runtimes")).unwrap_or("no JS runtimes line"))),
        Err(e) => problems.push(format!("yt-dlp -v: {e}")),
    }
    // CPU encodes the server does (x264 + AAC, WebP stills).
    let cpu = "set -e; cd /tmp; ffmpeg -nostdin -hide_banner -v error -f lavfi -i testsrc2=s=320x240:r=30:d=1 -f lavfi -i sine=d=1 -c:v libx264 -preset veryfast -c:a aac -movflags +faststart -f mp4 -y t.mp4; \
               ffprobe -v error -show_entries stream=codec_name -of csv=p=0 t.mp4; ffmpeg -nostdin -v error -i t.mp4 -frames:v 1 -c:v libwebp -quality 80 -f webp -y t.webp; test -s t.webp";
    if let Err(e) = in_image(candidate, cpu, &[]) {
        problems.push(format!("CPU encode: {e}"));
    }
    // The GPU path (gpu.rs runs the same probe).
    if Path::new(RENDER_NODE).exists() {
        let gpu = format!("ffmpeg -nostdin -hide_banner -v error -vaapi_device {RENDER_NODE} -f lavfi -i testsrc2=s=320x240:r=30:d=1 -vf format=nv12,hwupload -c:v h264_vaapi -f null -");
        if let Err(e) = in_image(candidate, &gpu, &[]) {
            problems.push(format!("VAAPI encode: {e}"));
        }
    }
    // YouTube: real formats (not just storyboards), signed in like the
    // server (signed out, YouTube answers with a bot check). When the
    // running image fails the same check, the trouble is on YouTube's side.
    let mounts = cookie_mounts(cfg);
    let yt = format!(
        "for f in /nyx-uploads/_secrets/yt-cookies.txt /nyx-shared-cookies.txt; do [ -s \"$f\" ] && cp \"$f\" /tmp/c.txt && break; done; \
         if [ -s /tmp/c.txt ]; then set -- --cookies /tmp/c.txt --extractor-args {SIGNED_IN_CLIENTS}; fi; \
         yt-dlp --no-warnings --socket-timeout 20 \"$@\" -F -- {YT_TEST_VIDEO} 2>&1; true"
    );
    let has_video = |o: &str| o.contains("avc1");
    match in_image(candidate, &yt, &mounts) {
        Ok(o) if has_video(&o) => {}
        other => {
            let current = format!("{}:latest", cfg.image);
            if in_image(&current, &yt, &mounts).is_ok_and(|o| has_video(&o)) {
                problems.push(format!("YouTube lists no video formats with the candidate (it does with the running image): {}", other.map(|o| tail(&o, 3)).unwrap_or_else(|e| e)));
            } else {
                log("YouTube check failed with the running image too: not held against the candidate");
            }
        }
    }
    problems
}

/// The site answers and (when it runs) the GPU worker started.
fn healthy(cfg: &Cfg, since: u64, wait: Duration) -> Result<(), String> {
    let until = std::time::Instant::now() + wait;
    let mut last = String::from("not checked");
    while std::time::Instant::now() < until {
        std::thread::sleep(Duration::from_secs(5));
        let http = http_status(&cfg.http);
        let gpu_ok = !cfg.services.iter().any(|s| s.ends_with("-gpu")) || run(None, "docker", &["logs", "--since", &since.to_string(), &cfg.container]).is_ok_and(|o| o.contains("gpu: starting -> ok"));
        match http {
            Some(code) if (200..400).contains(&code) && gpu_ok => return Ok(()),
            Some(code) => last = format!("HTTP {code}, GPU worker {}", if gpu_ok { "ok" } else { "not ok yet" }),
            None => last = "the site doesn't answer".into(),
        }
    }
    Err(format!("not healthy after {}s: {last}", wait.as_secs()))
}

fn http_status(addr: &str) -> Option<u16> {
    let sock = addr.parse().ok()?;
    let mut s = std::net::TcpStream::connect_timeout(&sock, Duration::from_secs(5)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(15))).ok()?;
    s.write_all(b"GET / HTTP/1.0\r\nHost: 127.0.0.1\r\nUser-Agent: nyx-baseup\r\n\r\n").ok()?;
    let mut buf = [0u8; 64];
    let n = s.read(&mut buf).ok()?;
    String::from_utf8_lossy(&buf[..n]).split_whitespace().nth(1)?.parse().ok()
}

fn compose_up(cfg: &Cfg) -> Result<String, String> {
    let mut args = vec!["compose", "up", "-d", "--no-deps"];
    args.extend(cfg.services.iter().map(String::as_str));
    run(Some(&cfg.stack), "docker", &args)
}

// ---- git ----------------------------------------------------------------------------------------------

/// Pin + changelog in the repo; committed and pushed when those files had
/// no other edits and the repo is on main.
fn record_in_repo(cfg: &Cfg, from: &str, to: &str) -> Result<String, String> {
    let df_path = cfg.dockerfile();
    let cl_path = cfg.repo.join("CHANGELOG.md");
    let files = ["rust/Dockerfile", "CHANGELOG.md"];
    let clean = run(Some(&cfg.repo), "git", &["status", "--porcelain", "--", files[0], files[1]]).is_ok_and(|o| o.trim().is_empty());
    let df = std::fs::read_to_string(&df_path).map_err(|e| format!("{}: {e}", df_path.display()))?;
    std::fs::write(&df_path, set_pin(&df, to)).map_err(|e| format!("{}: {e}", df_path.display()))?;
    let line = format!("Server moved to Alpine {to} (from {from}): newer system libraries, ffmpeg and Node for YouTube imports.");
    if let Some(md) = std::fs::read_to_string(&cl_path).ok().and_then(|md| changelog_add(&md, &line)) {
        std::fs::write(&cl_path, md).map_err(|e| format!("{}: {e}", cl_path.display()))?;
    }
    if !cfg.git {
        return Ok("pin updated (--no-git: not committed)".into());
    }
    let on_main = run(Some(&cfg.repo), "git", &["rev-parse", "--abbrev-ref", "HEAD"]).is_ok_and(|b| b.trim() == "main");
    if !clean || !on_main {
        return Ok(format!("pin updated but not committed ({}): it goes in with the next commit", if on_main { "those files had other edits" } else { "repo isn't on main" }));
    }
    let msg = format!("Server image on Alpine {to} (nyx-baseup)\n\nnyx-baseup rebuilt the runtime stage on Alpine {to} (was {from}), tested it\n(yt-dlp JS runtime, CPU + VAAPI encodes, YouTube formats) and swapped it in.\n");
    run(Some(&cfg.repo), "git", &["commit", "-q", "-m", &msg, "--", files[0], files[1]])?;
    match run(Some(&cfg.repo), "git", &["push", "-q"]) {
        Ok(_) => Ok("committed and pushed".into()),
        Err(e) => Ok(format!("committed, push failed (goes out with the next push): {e}")),
    }
}

// ---- the run ------------------------------------------------------------------------------------------

fn main() {
    let cfg = Cfg::load();
    let _ = std::fs::create_dir_all(&cfg.state_dir);
    let Some(lock) = Lock::take(&cfg.state_dir) else {
        log("another run is going: skipped");
        return;
    };
    let args: Vec<String> = std::env::args().collect();
    let result = match args.iter().position(|a| a == "--verify") {
        // Checks only, on any image (no swap).
        Some(i) => {
            let image = args.get(i + 1).cloned().unwrap_or_else(|| format!("{}:latest", cfg.image));
            let image_ok = running_runtime_ok(&cfg);
            let target = in_image(&image, "cat /etc/alpine-release", &[]).ok().and_then(|o| branch(o.trim())).unwrap_or_default();
            let problems = verify(&cfg, &image, &target, image_ok);
            if problems.is_empty() {
                log(&format!("{image}: every check passed"));
                Ok(())
            } else {
                Err(problems)
            }
        }
        None => check_and_update(&cfg),
    };
    // Released before exit(), which skips destructors.
    drop(lock);
    if let Err(problems) = result {
        for p in &problems {
            log(&format!("PROBLEM: {p}"));
        }
        std::process::exit(1);
    }
}

fn check_and_update(cfg: &Cfg) -> Result<(), Vec<String>> {
    let one = |e: String| vec![e];
    let mut st = State::load(&cfg.state_dir);
    let df = std::fs::read_to_string(cfg.dockerfile()).map_err(|e| one(format!("{}: {e}", cfg.dockerfile().display())))?;
    let pinned = pinned_alpine(&df).ok_or_else(|| one("rust/Dockerfile has no `ARG ALPINE=` line".into()))?;
    let latest = latest_alpine().map_err(one)?;
    let image_ok = running_runtime_ok(cfg);
    let target = if newer(&latest, &pinned) { latest.clone() } else { pinned.clone() };
    log(&format!("Alpine pinned {pinned}, newest {latest}; yt-dlp accepts the image's Node: {}", image_ok.map_or("unknown (container down?)", |b| if b { "yes" } else { "NO" })));

    let mut reasons = Vec::new();
    if target != pinned {
        reasons.push(format!("Alpine {latest} is out"));
    }
    if image_ok == Some(false) {
        if target != pinned {
            reasons.push("the image's Node is too old for yt-dlp".into());
        } else {
            log("the image's Node is too old for yt-dlp and no newer Alpine is out yet: the server uses its own Node meanwhile");
        }
    }
    if now().saturating_sub(st.last_refresh) >= WEEKLY {
        reasons.push("weekly refresh (security fixes, newest yt-dlp)".into());
    }
    if cfg.force {
        reasons.push("--force".into());
    }
    if reasons.is_empty() {
        log("nothing to do");
        return Ok(());
    }
    if !cfg.force && st.failed_target == target && now().saturating_sub(st.failed_at) < DAY {
        log(&format!("Alpine {target} failed {} ago: next try after a day", stamp(st.failed_at)));
        return Ok(());
    }
    log(&format!("rebuilding on Alpine {target}: {}", reasons.join("; ")));
    if cfg.dry_run {
        log("--dry-run: stopping here");
        return Ok(());
    }

    let (latest_tag, candidate, previous) = (format!("{}:latest", cfg.image), format!("{}:candidate", cfg.image), format!("{}:previous", cfg.image));
    let ctx = cfg.repo.join("rust");
    // The base is pulled here, not with `build --pull`: that would also try
    // to pull BINARY_FROM (a local-only image) from Docker Hub and fail.
    let built = run(None, "docker", &["pull", "-q", &format!("alpine:{target}")]).and_then(|_| {
        run(
            None,
            "docker",
            &["build", "--build-arg", &format!("ALPINE={target}"), "--build-arg", &format!("BINARY_FROM={latest_tag}"), "-t", &candidate, &ctx.to_string_lossy()],
        )
    });
    let fail = |st: &mut State, problems: Vec<String>| -> Result<(), Vec<String>> {
        st.failed_target = target.clone();
        st.failed_at = now();
        st.save(&cfg.state_dir);
        let _ = run(None, "docker", &["rmi", &candidate]);
        Err(problems)
    };
    if let Err(e) = built {
        return fail(&mut st, vec![format!("build: {e}")]);
    }
    let problems = verify(cfg, &candidate, &target, image_ok);
    if !problems.is_empty() {
        return fail(&mut st, problems);
    }

    // Swap, watch, roll back when it doesn't come up.
    log("candidate passed; swapping it in");
    run(None, "docker", &["tag", &latest_tag, &previous]).map_err(one)?;
    run(None, "docker", &["tag", &candidate, &latest_tag]).map_err(one)?;
    let _ = run(None, "docker", &["rmi", &candidate]);
    let since = now();
    let up = compose_up(cfg).and_then(|_| healthy(cfg, since, Duration::from_secs(180)));
    if let Err(e) = up {
        let mut problems = vec![format!("after the swap: {e}")];
        let back = run(None, "docker", &["tag", &previous, &latest_tag]).and_then(|_| compose_up(cfg));
        let since = now();
        match back.and_then(|_| healthy(cfg, since, Duration::from_secs(180))) {
            Ok(()) => problems.push("rolled back to the previous image (healthy)".into()),
            Err(e) => problems.push(format!("ROLLBACK ALSO UNHEALTHY: {e}")),
        }
        st.failed_target = target.clone();
        st.failed_at = now();
        st.save(&cfg.state_dir);
        return Err(problems);
    }

    st.last_refresh = now();
    st.failed_target.clear();
    st.failed_at = 0;
    st.save(&cfg.state_dir);
    log(&format!("running on Alpine {target}"));
    if target != pinned {
        match record_in_repo(cfg, &pinned, &target) {
            Ok(m) => log(&format!("repo: {m}")),
            Err(e) => log(&format!("repo: couldn't update the pin: {e}")),
        }
    }
    // Throwaway build output (docker-autoclean takes :previous within the hour).
    let _ = run(None, "docker", &["image", "prune", "-f"]);
    let _ = run(None, "docker", &["builder", "prune", "-af"]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pins() {
        let df = "# x\nARG ALPINE=3.21\nARG BINARY_FROM=build\nFROM alpine:${ALPINE}\n";
        assert_eq!(pinned_alpine(df).as_deref(), Some("3.21"));
        let bumped = set_pin(df, "3.25");
        assert_eq!(pinned_alpine(&bumped).as_deref(), Some("3.25"));
        assert!(bumped.ends_with("FROM alpine:${ALPINE}\n") && bumped.contains("ARG BINARY_FROM=build"));
        assert_eq!(pinned_alpine("FROM alpine:3.21\n"), None);
    }

    #[test]
    fn versions() {
        assert_eq!(branch("3.25.1\n").as_deref(), Some("3.25"));
        assert_eq!(branch("edge"), None);
        assert!(newer("3.25", "3.21") && newer("3.100", "3.25") && newer("4.0", "3.25"));
        assert!(!newer("3.21", "3.21") && !newer("3.20", "3.21") && !newer("", "3.21"));
    }

    #[test]
    fn runtimes() {
        assert_eq!(js_runtime_ok("[debug] JS runtimes: node-20.15.1 (unsupported)"), Some(false));
        assert_eq!(js_runtime_ok("[debug] JS runtimes: node-22.23.5"), Some(true));
        assert_eq!(js_runtime_ok("[debug] JS runtimes: none"), Some(false));
        assert_eq!(js_runtime_ok("[debug] JS runtimes: node-21.0.0 (unsupported), deno-2.4.0"), Some(true));
        assert_eq!(js_runtime_ok("no line"), None);
    }

    #[test]
    fn changelog() {
        let md = "# Log\n\n## Unreleased\n\n### Added\n- a\n\n### Changed\n- b\n\n### Fixed\n- c\n\n## 1.0\n### Changed\n- old\n";
        let out = changelog_add(md, "new").unwrap();
        assert!(out.contains("### Changed\n- new\n- b\n"));
        assert!(out.ends_with("## 1.0\n### Changed\n- old\n"));
        let md = "# Log\n\n## Unreleased\n\n### Added\n- a\n\n### Fixed\n- c\n\n## 1.0\n- old\n";
        let out = changelog_add(md, "new").unwrap();
        assert!(out.contains("- a\n\n### Changed\n- new\n\n### Fixed\n- c\n"), "{out}");
        let md = "# Log\n\n## Unreleased\n\n## 1.0\n- old\n";
        let out = changelog_add(md, "new").unwrap();
        assert!(out.contains("## Unreleased\n\n### Changed\n- new\n\n## 1.0"), "{out}");
        assert!(changelog_add("# no section\n", "x").is_none());
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(stamp(1_797_542_645), "2026-12-17 21:24:05Z");
    }
}
