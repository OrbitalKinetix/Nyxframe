//! yt-dlp's JavaScript runtime, kept working by itself (2026-12-17).
//!
//! yt-dlp solves YouTube's challenges (the "n" challenge, signatures) with
//! a JavaScript runtime, Node here, and from time to time raises the lowest
//! version it accepts. In December 2026 it began needing Node 22: the
//! image's Node 20 was reported "unsupported", YouTube handed back
//! storyboard images only, and every import failed with "Requested format
//! is not available".
//!
//! `ensure` runs at start, after every yt-dlp update and with every
//! `ytdlp_update` pass:
//! 1. `yt-dlp -v` on the image's own PATH. A supported runtime: use it,
//!    and drop the server's own Node if one was left from before.
//! 2. Otherwise the server's own Node: the newest LTS musl build from
//!    unofficial-builds.nodejs.org (checked against its SHASUMS256.txt),
//!    unpacked under `<uploads>/_tools/node/` (kept across container
//!    rebuilds) and put first on the PATH of every yt-dlp run. It is moved
//!    to a newer LTS once a day when one is out.
//! 3. Nothing works: `Health::Broken`. Playlist downloads pause (no tries
//!    are used up) and `ytdlp::update` goes back to the yt-dlp version that
//!    worked.
//!
//! The image's own Node is brought up by nyx-baseup (`rust/baseup`), which
//! moves the image to the newest Alpine release; once the image's Node is
//! supported again, step 1 removes the server's own copy.

use serde_json::{Value, json};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

const NODE_DIST: &str = "https://unofficial-builds.nodejs.org/download/release";
/// A newer LTS is looked for this often while the server's own Node is in use.
const REFRESH_SECS: i64 = 24 * 3600;
/// Bigger than any Node tarball (about 60 MB in 2026).
const MAX_TARBALL: usize = 300 * 1024 * 1024;
const DEFAULT_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

/// One runtime in yt-dlp's verbose header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runtime {
    pub name: String,
    pub version: String,
    pub supported: bool,
}

impl Runtime {
    fn label(&self) -> String {
        let v = if self.version.is_empty() { self.name.clone() } else { format!("{}-{}", self.name, self.version) };
        if self.supported { v } else { format!("{v} (unsupported)") }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// The image's own runtime works.
    Image(String),
    /// The server's own Node works (the image's is too old or missing).
    Managed(String),
    /// No runtime yt-dlp accepts.
    Broken(String),
}

struct State {
    /// `bin` directory of the server's own Node, first on yt-dlp's PATH.
    managed_bin: Option<String>,
    /// None until the first check finished.
    health: Option<Health>,
    /// When a newer LTS was last looked for.
    refreshed_at: i64,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State { managed_bin: None, health: None, refreshed_at: 0 }));
static CHECKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Puts the server's own Node (when in use) first on a yt-dlp run's PATH.
pub fn apply(c: &mut tokio::process::Command) {
    if let Some(bin) = state().managed_bin.clone() {
        c.env("PATH", format!("{bin}:{}", base_path()));
    }
}

/// True once a check found a working runtime: YouTube downloads would only
/// fail (and use up their tries) before that.
pub fn ready() -> bool {
    matches!(state().health, Some(Health::Image(_) | Health::Managed(_)))
}

fn base_path() -> String {
    std::env::var("PATH").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| DEFAULT_PATH.into())
}

// ---- parsing ------------------------------------------------------------------------------------------

/// The runtimes on yt-dlp -v's "[debug] JS runtimes: …" line ("none" →
/// empty). None when the line is missing.
pub fn parse_runtimes(verbose: &str) -> Option<Vec<Runtime>> {
    let list = verbose.lines().find_map(|l| l.split_once("JS runtimes:").map(|(_, r)| r.trim()))?;
    if list.is_empty() || list.eq_ignore_ascii_case("none") {
        return Some(vec![]);
    }
    Some(
        list.split(", ")
            .filter_map(|p| {
                let p = p.trim();
                // "node-20.15.1 (unsupported)": any note in brackets means unusable.
                let (p, supported) = match p.find(" (") {
                    Some(i) if p.ends_with(')') => (p[..i].trim(), false),
                    _ => (p, true),
                };
                let (name, version) = p.split_once('-').unwrap_or((p, ""));
                (!name.is_empty()).then(|| Runtime { name: name.into(), version: version.into(), supported })
            })
            .collect(),
    )
}

fn version_key(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split('.').map_while(|p| p.parse::<u64>().ok()).collect()
}

/// unofficial-builds' name for this machine's musl build.
fn platform() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("linux-x64-musl"),
        "aarch64" => Some("linux-arm64-musl"),
        _ => None,
    }
}

/// The newest LTS release in Node's index.json with a build for `platform`.
pub fn newest_lts(index: &Value, platform: &str) -> Option<String> {
    index
        .as_array()?
        .iter()
        .filter(|r| r["lts"].as_str().is_some_and(|s| !s.is_empty()))
        .filter(|r| r["files"].as_array().is_some_and(|f| f.iter().any(|x| x.as_str() == Some(platform))))
        .filter_map(|r| r["version"].as_str())
        .max_by(|a, b| version_key(a).cmp(&version_key(b)))
        .map(str::to_string)
}

/// The sha256 for `file` in a SHASUMS256.txt.
pub fn checksum_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        (name.trim() == file && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

// ---- checks -------------------------------------------------------------------------------------------

/// `yt-dlp -v` with `bin` (or nothing) in front of the image's PATH.
async fn probe(bin: Option<&str>) -> Result<Vec<Runtime>, String> {
    let mut c = crate::ytdlp::light(&crate::ytdlp::bin(), crate::ytdlp::Load::Interactive);
    let path = match bin {
        Some(b) => format!("{b}:{}", base_path()),
        None => base_path(),
    };
    c.env("PATH", path).arg("-v").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(90), c.output())
        .await
        .map_err(|_| "yt-dlp -v took over 90 seconds".to_string())?
        .map_err(|e| format!("yt-dlp could not start: {e}"))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    parse_runtimes(&text).ok_or_else(|| "yt-dlp -v didn't list its JS runtimes".into())
}

fn describe(rts: &[Runtime]) -> String {
    if rts.is_empty() { "none".into() } else { rts.iter().map(Runtime::label).collect::<Vec<_>>().join(", ") }
}

fn usable(rts: &[Runtime]) -> Option<&Runtime> {
    rts.iter().find(|r| r.supported)
}

// ---- the server's own Node ----------------------------------------------------------------------------

fn tools_dir() -> String {
    format!("{}/_tools/node", crate::ytdlp::uploads())
}

/// The installed copy named in `<tools>/current`: (dir name, bin dir).
fn installed_copy() -> Option<(String, String)> {
    let dir = tools_dir();
    let name = std::fs::read_to_string(format!("{dir}/current")).ok()?.trim().to_string();
    let bin = format!("{dir}/{name}/bin");
    (!name.is_empty() && !name.contains('/') && std::path::Path::new(&format!("{bin}/node")).is_file()).then_some((name, bin))
}

/// "node-v26.15.0-linux-x64-musl" → "v26.15.0".
fn copy_version(name: &str) -> &str {
    name.trim_start_matches("node-").split('-').next().unwrap_or("")
}

async fn latest_lts(app: &crate::app::App, platform: &str) -> Result<String, String> {
    let r = app.http.get(format!("{NODE_DIST}/index.json")).timeout(Duration::from_secs(30)).send().await.map_err(|e| format!("Node's release list couldn't be reached: {e}"))?;
    let d: Value = r.json().await.map_err(|e| format!("Node's release list couldn't be read: {e}"))?;
    newest_lts(&d, platform).ok_or_else(|| format!("Node lists no LTS build for {platform}"))
}

/// Downloads, checks and unpacks one Node release; returns its dir name.
async fn install(app: &crate::app::App, version: &str, platform: &str) -> Result<String, String> {
    use sha2::Digest;
    use tokio::io::AsyncWriteExt;
    let name = format!("node-{version}-{platform}");
    let file = format!("{name}.tar.gz");
    let dir = tools_dir();
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("{dir}: {e}"))?;
    let sums = app.http.get(format!("{NODE_DIST}/{version}/SHASUMS256.txt")).timeout(Duration::from_secs(30)).send().await.map_err(|e| format!("SHASUMS256.txt: {e}"))?;
    let sums = sums.text().await.map_err(|e| format!("SHASUMS256.txt: {e}"))?;
    let want = checksum_for(&sums, &file).ok_or_else(|| format!("{file} isn't in Node's checksums"))?;

    let tarball = format!("{dir}/.{file}.part");
    let mut resp = app.http.get(format!("{NODE_DIST}/{version}/{file}")).timeout(Duration::from_secs(900)).send().await.map_err(|e| format!("{file}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{file}: HTTP {}", resp.status()));
    }
    let mut out = tokio::fs::File::create(&tarball).await.map_err(|e| format!("{tarball}: {e}"))?;
    let mut hash = sha2::Sha256::new();
    let mut size = 0usize;
    while let Some(chunk) = resp.chunk().await.map_err(|e| format!("{file}: {e}"))? {
        size += chunk.len();
        if size > MAX_TARBALL {
            let _ = tokio::fs::remove_file(&tarball).await;
            return Err(format!("{file} is over {} MB", MAX_TARBALL >> 20));
        }
        hash.update(&chunk);
        out.write_all(&chunk).await.map_err(|e| format!("{tarball}: {e}"))?;
    }
    out.flush().await.map_err(|e| format!("{tarball}: {e}"))?;
    drop(out);
    if hex::encode(hash.finalize()) != want {
        let _ = tokio::fs::remove_file(&tarball).await;
        return Err(format!("{file} doesn't match its checksum"));
    }

    let staging = format!("{dir}/.staging-{name}");
    let target = format!("{dir}/{name}");
    let (tb, st, nm, tg) = (tarball.clone(), staging.clone(), name.clone(), target.clone());
    let unpacked = tokio::task::spawn_blocking(move || -> Result<(), String> {
        let _ = std::fs::remove_dir_all(&st);
        std::fs::create_dir_all(&st).map_err(|e| e.to_string())?;
        let f = std::fs::File::open(&tb).map_err(|e| e.to_string())?;
        let mut a = tar::Archive::new(flate2::read::GzDecoder::new(f));
        a.set_preserve_permissions(true);
        a.unpack(&st).map_err(|e| format!("unpacking: {e}"))?;
        let _ = std::fs::remove_dir_all(&tg);
        std::fs::rename(format!("{st}/{nm}"), &tg).map_err(|e| format!("moving into place: {e}"))?;
        let _ = std::fs::remove_dir_all(&st);
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r);
    let _ = tokio::fs::remove_file(&tarball).await;
    unpacked?;

    let mut c = tokio::process::Command::new(format!("{target}/bin/node"));
    c.arg("--version").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), c.output()).await.map_err(|_| "node --version hung".to_string())?.map_err(|e| format!("node won't start: {e}"))?;
    let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if got != version {
        let _ = tokio::fs::remove_dir_all(&target).await;
        return Err(format!("node --version said {got:?}, expected {version}"));
    }
    Ok(name)
}

/// Makes `name` the copy in use and removes every other one.
fn switch_to(name: &str) {
    let dir = tools_dir();
    let tmp = format!("{dir}/current.tmp");
    if std::fs::write(&tmp, name).is_ok() {
        let _ = std::fs::rename(&tmp, format!("{dir}/current"));
    }
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if n.starts_with("node-") && n != name {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// Installs `version` and keeps it only when yt-dlp accepts it.
async fn install_checked(app: &crate::app::App, version: &str, platform: &str) -> Result<(String, String, Runtime), String> {
    let name = install(app, version, platform).await?;
    let bin = format!("{}/{name}/bin", tools_dir());
    let rts = probe(Some(&bin)).await?;
    match usable(&rts) {
        Some(r) => Ok((name, bin, r.clone())),
        None => {
            let _ = tokio::fs::remove_dir_all(format!("{}/{name}", tools_dir())).await;
            Err(format!("yt-dlp doesn't accept Node {version} either ({})", describe(&rts)))
        }
    }
}

// ---- the check ----------------------------------------------------------------------------------------

fn record(h: Health, image: &str, managed: Option<String>) -> Health {
    {
        let mut s = state();
        s.health = Some(h.clone());
        s.managed_bin = managed;
    }
    let (state_name, detail) = match &h {
        Health::Image(r) => ("image", r.clone()),
        Health::Managed(r) => ("managed", r.clone()),
        Health::Broken(e) => ("broken", e.clone()),
    };
    crate::ytdlp::set_js_runtime(json!({ "state": state_name, "runtime": detail, "image": image, "checked_at": crate::util::now() }));
    h
}

/// Finds (or makes) a JS runtime yt-dlp accepts; see the module notes.
pub async fn ensure(app: &crate::app::App) -> Health {
    let _g = CHECKING.lock().await;
    let was = state().health.clone();
    let image_rts = match probe(None).await {
        Ok(r) => r,
        Err(e) => return report(was, record(Health::Broken(e), "unknown", None)),
    };
    let image = describe(&image_rts);
    if let Some(r) = usable(&image_rts) {
        if std::path::Path::new(&tools_dir()).exists() {
            let _ = tokio::fs::remove_dir_all(tools_dir()).await;
            println!("[nyxframe] js runtime: the image's {} works again; removed the server's own Node", r.label());
        }
        return report(was, record(Health::Image(r.label()), &image, None));
    }
    let Some(platform) = platform() else {
        return report(was, record(Health::Broken(format!("the image's JS runtime is {image}, and no Node build exists for {}", std::env::consts::ARCH)), &image, None));
    };

    // The copy already here, moved to a newer LTS once a day.
    let mut current = installed_copy();
    let due = crate::util::now() - state().refreshed_at >= REFRESH_SECS;
    if current.is_some() && due {
        state().refreshed_at = crate::util::now();
        if let (Some((name, _)), Ok(latest)) = (&current, latest_lts(app, platform).await)
            && version_key(&latest) > version_key(copy_version(name))
        {
            match install_checked(app, &latest, platform).await {
                Ok((new, bin, _)) => {
                    println!("[nyxframe] js runtime: the server's own Node moved {} -> {latest}", copy_version(name));
                    switch_to(&new);
                    current = Some((new, bin));
                }
                Err(e) => println!("[nyxframe] js runtime: Node {latest} not taken: {e}"),
            }
        }
    }
    let mut problem = format!("the image's JS runtime is {image}");
    if let Some((_, bin)) = &current {
        match probe(Some(bin)).await {
            Ok(rts) => match usable(&rts) {
                Some(r) => return report(was, record(Health::Managed(r.label()), &image, Some(bin.clone()))),
                None => problem = format!("{problem}; the server's own Node is {}", describe(&rts)),
            },
            Err(e) => problem = format!("{problem}; the server's own Node: {e}"),
        }
    }

    // None that works: fetch the newest LTS.
    state().refreshed_at = crate::util::now();
    let result = match latest_lts(app, platform).await {
        Ok(v) => install_checked(app, &v, platform).await,
        Err(e) => Err(e),
    };
    match result {
        Ok((name, bin, r)) => {
            switch_to(&name);
            println!("[nyxframe] js runtime: {problem}; now using the server's own {}", r.label());
            report(was, record(Health::Managed(r.label()), &image, Some(bin)))
        }
        Err(e) => {
            // A copy that used to work stays on PATH (better than nothing).
            let keep = current.map(|(_, b)| b);
            report(was, record(Health::Broken(format!("{problem}; installing Node failed: {e}")), &image, keep))
        }
    }
}

/// One log line when the health changes.
fn report(was: Option<Health>, now: Health) -> Health {
    if was.as_ref() != Some(&now) {
        match &now {
            Health::Image(r) => println!("[nyxframe] js runtime: {r} (image)"),
            Health::Managed(r) => println!("[nyxframe] js runtime: {r} (server's own)"),
            Health::Broken(e) => println!("[nyxframe] js runtime BROKEN, YouTube downloads paused: {e}"),
        }
    }
    now
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_runtimes() {
        let r = parse_runtimes("[debug] Python 3.12\n[debug] JS runtimes: node-20.15.1 (unsupported)\n").unwrap();
        assert_eq!(r, vec![Runtime { name: "node".into(), version: "20.15.1".into(), supported: false }]);
        let r = parse_runtimes("[debug] JS runtimes: node-22.23.5").unwrap();
        assert!(r[0].supported && r[0].version == "22.23.5");
        assert_eq!(parse_runtimes("[debug] JS runtimes: none").unwrap(), vec![]);
        let r = parse_runtimes("[debug] JS runtimes: deno-2.3.1, node-21.0.0 (unsupported)").unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(usable(&r).unwrap().name, "deno");
        assert_eq!(describe(&r), "deno-2.3.1, node-21.0.0 (unsupported)");
        assert!(parse_runtimes("[debug] nothing here").is_none());
    }

    #[test]
    fn picks_newest_lts_with_build() {
        let idx = json!([
            { "version": "v27.0.0", "lts": false, "files": ["linux-x64-musl"] },
            { "version": "v26.15.0", "lts": "Lithium", "files": ["linux-x64-musl", "linux-x64-glibc-217"] },
            { "version": "v26.9.0", "lts": "Lithium", "files": ["linux-x64-musl"] },
            { "version": "v24.30.0", "lts": "Krypton", "files": ["linux-x64-musl"] },
            { "version": "v26.16.0", "lts": "Lithium", "files": ["linux-armv6l"] }
        ]);
        assert_eq!(newest_lts(&idx, "linux-x64-musl").as_deref(), Some("v26.15.0"));
        assert_eq!(newest_lts(&idx, "linux-riscv64-musl"), None);
    }

    #[test]
    fn reads_checksums() {
        let h = "533401eda25d4f517d668d1f93bc586eca1e120ca9d68f966518fd4268cfa352";
        let sums = format!("{h}  node-v26.15.0-linux-x64-musl.tar.gz\n{}  node-v26.15.0-linux-x64-musl.tar.xz\n", "0".repeat(64));
        assert_eq!(checksum_for(&sums, "node-v26.15.0-linux-x64-musl.tar.gz").as_deref(), Some(h));
        assert_eq!(checksum_for(&sums, "node-v26.15.0-linux-x64.tar.gz"), None);
        assert_eq!(copy_version("node-v26.15.0-linux-x64-musl"), "v26.15.0");
    }
}
