//! GPU isolation and hang guardrails (2026-12-08).
//!
//! On 2026-12-08 at 18:44 the Radeon's video engine (VCN) page-faulted under
//! a niced ffmpeg. That ffmpeg got stuck in the kernel driver (state D,
//! unkillable), the container's init waited on it forever, Docker could not
//! stop the container, and the next deploy left the site down until a reboot.
//!
//! The guardrails:
//! - Every ffmpeg that touches the GPU runs in a separate container,
//!   `nyxframe gpu-worker`, reached over a Unix socket (`GALLERY_GPU_WORKER`).
//!   The site's own container never opens the GPU, so a wedged GPU can only
//!   wedge that worker: the site keeps serving, restarts and deploys.
//! - The server starts such an ffmpeg through `nyxframe gpu-exec -- <argv>`
//!   ([`route`]). This small relay acts like the ffmpeg itself: it relays
//!   stdout/stderr and the exit status, dies if the ffmpeg dies, and its
//!   ffmpeg is killed the moment the relay is killed or the server goes away.
//!   The worker relays a heartbeat whenever the ffmpeg moved bytes, so the
//!   server's own stall check (`video::wait_supervised` reads the relay's
//!   /proc io counters) keeps working.
//! - The worker watches its ffmpegs: a thread waiting in the GPU driver for
//!   [`GPU_WAIT_SECS`], or no bytes in or out for the stall time, is killed;
//!   one that won't die within [`REAP_SECS`] marks the GPU **wedged**.
//! - A driver crash dump (`devcoredump` on the render node's device) pauses
//!   new GPU work, then a 1-second test encode decides: resume, or wedged.
//! - While the GPU isn't healthy every GPU job is refused at once (exit 255,
//!   "stopped on purpose"); [`usable`] turns false, so encodes aren't even
//!   started, finished renditions keep playing, and the owner gets a Discord
//!   DM when it goes bad and when it recovers.
//! - Without `GALLERY_GPU_WORKER` (tests, dev) ffmpeg runs in-process as
//!   before, still with the wedge check (`note_local_wedge`).

use crate::app::App;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

pub const SOCKET_ENV: &str = "GALLERY_GPU_WORKER";
/// A thread inside the GPU driver this long (no bytes moving): killed.
pub const GPU_WAIT_SECS: u64 = 60;
/// A killed ffmpeg still alive after this long is stuck in the kernel.
pub const REAP_SECS: u64 = 30;
/// Waiting on the disk counts as alive (the USB drives stall for minutes
/// under load), but not forever.
pub const DISK_WAIT_SECS: u64 = 900;
/// After a driver crash dump: no new jobs for this long, then the probe.
pub const FAULT_COOLDOWN_SECS: u64 = 120;
/// Exit code of a refused / lost job: 255 = "stopped on purpose" to the
/// callers (not the encoder's fault, see video::note_hevc_result).
pub const REFUSED: i32 = 255;

const F_OUT: u8 = 1;
const F_ERR: u8 = 2;
const F_BEAT: u8 = 3;
const F_EXIT: u8 = 4;
const F_FAIL: u8 = 5;

pub fn socket() -> Option<String> {
    std::env::var(SOCKET_ENV).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(payload.len() + 5);
    v.push(kind);
    v.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    v.extend_from_slice(payload);
    v
}

/// The only programs the worker runs: ffmpeg / ffprobe, optionally behind
/// `nice -n N` and `ionice -cX [-nY]`.
pub fn allowed(argv: &[String]) -> bool {
    let mut i = 0;
    if argv.get(i).map(String::as_str) == Some("nice") {
        i += 1;
        if argv.get(i).map(String::as_str) == Some("-n") {
            if !argv.get(i + 1).is_some_and(|n| n.parse::<i32>().is_ok()) {
                return false;
            }
            i += 2;
        }
    }
    if argv.get(i).map(String::as_str) == Some("ionice") {
        i += 1;
        while let Some(a) = argv.get(i).filter(|a| a.starts_with('-')) {
            match a.as_str() {
                "-c" | "-n" => {
                    if !argv.get(i + 1).is_some_and(|n| n.parse::<i32>().is_ok()) {
                        return false;
                    }
                    i += 2;
                }
                _ if a.len() > 2 && (a.starts_with("-c") || a.starts_with("-n")) && a[2..].parse::<i32>().is_ok() => i += 1,
                _ => return false,
            }
        }
    }
    let Some(prog) = argv.get(i) else { return false };
    let base = prog.rsplit('/').next().unwrap_or(prog);
    let configured = [crate::media_files::ffmpeg_bin(), crate::media_files::ffprobe_bin()];
    matches!(base, "ffmpeg" | "ffprobe") || configured.iter().any(|c| c == prog)
}

// ---- where a thread is waiting --------------------------------------------------------------------
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Wait {
    None,
    Disk,
    Gpu,
}

/// Kernel wait channel of a thread in state D: the GPU driver or the disk.
pub fn classify_wchan(w: &str) -> Wait {
    let w = w.trim();
    const GPU: [&str; 7] = ["dma_fence", "drm_", "amdgpu", "ttm_", "dma_resv", "radeon", "gpu_"];
    if GPU.iter().any(|g| w.contains(g)) {
        Wait::Gpu
    } else {
        Wait::Disk
    }
}

/// The worst wait among a process's threads (D state only).
fn process_wait(pid: u32) -> (Wait, String) {
    let mut worst = (Wait::None, String::new());
    let Ok(rd) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return worst };
    for t in rd.flatten() {
        let p = t.path();
        let stat = std::fs::read_to_string(p.join("stat")).unwrap_or_default();
        let state_d = stat.rsplit_once(')').is_some_and(|(_, r)| r.trim_start().starts_with('D'));
        if !state_d {
            continue;
        }
        let w = std::fs::read_to_string(p.join("wchan")).unwrap_or_default();
        match classify_wchan(&w) {
            Wait::Gpu => return (Wait::Gpu, w),
            k => {
                if worst.0 == Wait::None {
                    worst = (k, w);
                }
            }
        }
    }
    worst
}

fn io_counters(pid: u32) -> Option<(u64, u64)> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/io")).ok()?;
    let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().parse().ok());
    Some((get("rchar:")?, get("wchar:")?))
}

fn stall_secs() -> u64 {
    std::env::var("GALLERY_FFMPEG_STALL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(120)
}

// ---- the relay: `nyxframe gpu-exec -- argv...` ------------------------------------------------------
/// Runs `argv` on the GPU worker and behaves like it: same stdout/stderr,
/// same exit code ([`REFUSED`] when the worker refused or was lost).
pub fn exec_main(argv: Vec<String>) -> i32 {
    let Some(path) = socket() else {
        eprintln!("gpu-exec: {SOCKET_ENV} is not set");
        return REFUSED;
    };
    // As a File: read()/write() syscalls, not recv()/send(). Only read()
    // counts in /proc/<pid>/io rchar, which the server's stall check watches.
    let mut s = match std::os::unix::net::UnixStream::connect(&path) {
        Ok(s) => std::fs::File::from(std::os::fd::OwnedFd::from(s)),
        Err(e) => {
            eprintln!("gpu-exec: GPU worker unreachable ({e})");
            return REFUSED;
        }
    };
    let req = json!({ "argv": argv }).to_string() + "\n";
    if s.write_all(req.as_bytes()).is_err() {
        eprintln!("gpu-exec: GPU worker unreachable");
        return REFUSED;
    }
    let (mut out, mut err) = (std::io::stdout().lock(), std::io::stderr().lock());
    let mut head = [0u8; 5];
    let mut buf = Vec::new();
    loop {
        if s.read_exact(&mut head).is_err() {
            eprintln!("gpu-exec: the GPU worker went away");
            return REFUSED;
        }
        let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
        buf.resize(len, 0);
        if s.read_exact(&mut buf).is_err() {
            eprintln!("gpu-exec: the GPU worker went away");
            return REFUSED;
        }
        match head[0] {
            F_OUT => {
                if out.write_all(&buf).and_then(|_| out.flush()).is_err() {
                    // Our reader is gone: so is the job (dropping the socket kills it).
                    return REFUSED;
                }
            }
            F_ERR => {
                let _ = err.write_all(&buf);
            }
            F_EXIT => return buf.get(..4).map(|b| i32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(REFUSED),
            F_FAIL => {
                eprintln!("gpu-exec: {}", String::from_utf8_lossy(&buf));
                return REFUSED;
            }
            // F_BEAT: reading it is the point (the server's stall check sees
            // this process's read counter move while the ffmpeg makes progress).
            _ => {}
        }
    }
}

// ---- server side ----------------------------------------------------------------------------------
const S_UNKNOWN: u8 = 0;
const S_OK: u8 = 1;
const S_PAUSED: u8 = 2;
const S_WEDGED: u8 = 3;
const S_BROKEN: u8 = 4;
const S_UNREACHABLE: u8 = 5;

static STATE: AtomicU8 = AtomicU8::new(S_UNKNOWN);
static LOCAL_WEDGED: AtomicBool = AtomicBool::new(false);
static LAST: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

fn state_name(s: u8) -> &'static str {
    match s {
        S_OK => "ok",
        S_PAUSED => "paused",
        S_WEDGED => "wedged",
        S_BROKEN => "broken",
        S_UNREACHABLE => "unreachable",
        _ => "starting",
    }
}

fn state_code(name: &str) -> u8 {
    match name {
        "ok" => S_OK,
        "paused" => S_PAUSED,
        "wedged" => S_WEDGED,
        "broken" => S_BROKEN,
        _ => S_UNKNOWN,
    }
}

/// GPU work may start now.
pub fn usable(app: &App) -> bool {
    if LOCAL_WEDGED.load(Ordering::Relaxed) {
        return false;
    }
    match socket() {
        Some(_) => STATE.load(Ordering::Relaxed) == S_OK,
        None => std::path::Path::new(&app.settings.vaapi_device).exists(),
    }
}

/// The command to start in place of `c` (a GPU ffmpeg): the relay to the
/// GPU worker when there is one, else `c` itself. Set stdio after this.
pub fn route(c: tokio::process::Command) -> tokio::process::Command {
    if socket().is_none() {
        return c;
    }
    let std = c.as_std();
    let exe = std::env::current_exe().unwrap_or_else(|_| "nyxframe".into());
    let mut r = tokio::process::Command::new(exe);
    r.arg("gpu-exec").arg("--").arg(std.get_program()).args(std.get_args());
    r
}

/// An in-process ffmpeg (no worker) that would not die after SIGKILL.
pub fn note_local_wedge(pid: u32) {
    if !LOCAL_WEDGED.swap(true, Ordering::Relaxed) {
        println!("[nyxframe] gpu: ffmpeg {pid} can't be stopped (stuck in the kernel); GPU encoding is off until restart");
    }
}

/// What the admin Speed tab shows.
pub fn status() -> Value {
    let mut v = LAST.lock().ok().and_then(|g| g.clone()).unwrap_or_else(|| json!({}));
    let local = LOCAL_WEDGED.load(Ordering::Relaxed);
    v["mode"] = json!(if socket().is_some() { "worker" } else { "in-process" });
    v["state"] = json!(if local { "wedged" } else if socket().is_some() { state_name(STATE.load(Ordering::Relaxed)) } else { "ok" });
    v
}

async fn health(path: &str) -> Option<Value> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let f = async {
        let mut s = tokio::net::UnixStream::connect(path).await.ok()?;
        s.write_all(b"{\"health\":true}\n").await.ok()?;
        let mut line = String::new();
        tokio::io::BufReader::new(s).read_line(&mut line).await.ok()?;
        serde_json::from_str::<Value>(&line).ok()
    };
    tokio::time::timeout(Duration::from_secs(5), f).await.ok().flatten()
}

/// Polls the worker every 15 s; the owner hears about every change for
/// the worse (and the recovery). Unreachable only counts after 5 minutes
/// (a deploy restarts the worker).
pub fn start(app: &crate::app::AppRef) {
    let Some(path) = socket() else { return };
    let app = app.clone();
    tokio::spawn(async move {
        let mut since_ok = Instant::now();
        let mut told = S_OK;
        loop {
            let h = health(&path).await;
            let s = match &h {
                Some(v) => {
                    since_ok = Instant::now();
                    state_code(v["state"].as_str().unwrap_or(""))
                }
                None if since_ok.elapsed() >= Duration::from_secs(300) => S_UNREACHABLE,
                None => S_UNKNOWN,
            };
            if let Some(v) = h {
                if let Ok(mut g) = LAST.lock() {
                    *g = Some(v);
                }
            }
            let before = STATE.swap(s, Ordering::Relaxed);
            if s != before && s != S_UNKNOWN {
                println!("[nyxframe] gpu: {} -> {}", state_name(before), state_name(s));
            }
            // Alerts: once per bad state, and on the way back to ok.
            if s != S_UNKNOWN && s != told {
                let reason = LAST.lock().ok().and_then(|g| g.as_ref().and_then(|v| v["reason"].as_str().map(str::to_string))).unwrap_or_default();
                let msg = match s {
                    S_OK if told != S_OK => Some("Nyxframe: the GPU is healthy again; video encoding has resumed.".to_string()),
                    S_PAUSED => Some(format!("Nyxframe: GPU encoding is paused ({reason}). It resumes by itself once a test encode passes.")),
                    S_WEDGED => Some(format!("Nyxframe: the GPU is stuck ({reason}). GPU encoding is off until the computer restarts. The site keeps running and finished videos still play.")),
                    S_BROKEN => Some(format!("Nyxframe: the GPU test encode fails ({reason}). New renditions wait until it passes (retried every 10 minutes).")),
                    S_UNREACHABLE => Some("Nyxframe: the GPU worker (container nyxframe-gpu) hasn't answered for 5 minutes. New renditions wait; the site keeps running.".to_string()),
                    _ => None,
                };
                if let Some(m) = msg {
                    alert(&app, &m).await;
                }
                told = s;
            }
            tokio::time::sleep(Duration::from_secs(15)).await;
        }
    });
}

/// Log + audit + a Discord DM to every site owner who linked Discord.
pub async fn alert(app: &App, text: &str) {
    println!("[nyxframe] gpu alert: {text}");
    crate::routes::admin::audit(app, None, "gpu_alert", "system", None, Some(text.to_string())).await;
    if !crate::discord::bot_enabled(app) {
        return;
    }
    let emails: Vec<String> = crate::app::SITE_OWNER_EMAILS.iter().map(|e| e.to_string()).collect();
    let rows = app
        .db
        .all("SELECT discord_user_id FROM users WHERE lower(email) IN (SELECT lower(x) FROM jsonb_array_elements_text($1::jsonb) x) AND email_verified_at IS NOT NULL AND discord_verified_at IS NOT NULL AND discord_user_id IS NOT NULL", &[json!(emails).into()])
        .await;
    for r in rows {
        if let Some(d) = r["discord_user_id"].as_str().map(str::to_string).or_else(|| r["discord_user_id"].as_i64().map(|n| n.to_string())) {
            if let Err(e) = crate::discord::send_dm(app, &d, text).await {
                println!("[nyxframe] gpu alert: Discord DM failed: {e}");
            }
        }
    }
}

// ---- the worker: `nyxframe gpu-worker` --------------------------------------------------------------
struct Worker {
    st: std::sync::Mutex<WState>,
}

struct WState {
    state: &'static str,
    reason: String,
    since: i64,
    jobs: usize,
    done: u64,
    faults: u64,
    killed: u64,
}

impl Worker {
    fn set(&self, state: &'static str, reason: String) {
        if let Ok(mut g) = self.st.lock() {
            // Wedged is final: only a restart of the machine clears it.
            if g.state == "wedged" || (g.state == state && g.reason == reason) {
                return;
            }
            println!("[nyxframe-gpu] {} -> {state}{}", g.state, if reason.is_empty() { String::new() } else { format!(": {reason}") });
            g.state = state;
            g.reason = reason;
            g.since = crate::util::now();
        }
    }
    fn state(&self) -> &'static str {
        self.st.lock().map(|g| g.state).unwrap_or("wedged")
    }
    fn health(&self) -> Value {
        let g = self.st.lock();
        match g {
            Ok(g) => json!({ "state": g.state, "reason": g.reason, "since": g.since, "jobs": g.jobs, "done": g.done, "faults": g.faults, "killed": g.killed }),
            Err(_) => json!({ "state": "wedged", "reason": "worker state poisoned" }),
        }
    }
    fn bump(&self, f: impl FnOnce(&mut WState)) {
        if let Ok(mut g) = self.st.lock() {
            f(&mut g);
        }
    }
}

fn vaapi_device() -> String {
    std::env::var("GALLERY_VAAPI_DEVICE").unwrap_or_else(|_| "/dev/dri/renderD128".into())
}

/// The driver's crash dump for the render node's GPU, if one is up.
fn coredump_present() -> bool {
    let node = vaapi_device();
    let name = node.rsplit('/').next().unwrap_or("renderD128").to_string();
    std::path::Path::new(&format!("/sys/class/drm/{name}/device/devcoredump")).exists()
}

/// A 1-second test encode on the GPU. Ok, failed (with why), or hung (the
/// ffmpeg wouldn't even die: wedged).
async fn probe() -> Result<(), (bool, String)> {
    let mut c = tokio::process::Command::new(crate::media_files::ffmpeg_bin());
    c.args(["-nostdin", "-v", "error", "-vaapi_device"]).arg(vaapi_device());
    c.args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=1", "-vf", "format=nv12,hwupload", "-c:v", "h264_vaapi", "-f", "null", "-"]);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| (false, format!("test encode: {e}")))?;
    let mut err = child.stderr.take();
    let read_err = async move {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = tokio::io::AsyncReadExt::read_to_string(e, &mut s).await;
        }
        s
    };
    let both = async { tokio::join!(child.wait(), read_err) };
    match tokio::time::timeout(Duration::from_secs(45), both).await {
        Ok((Ok(s), _)) if s.success() => Ok(()),
        Ok((_, e)) => Err((false, format!("test encode failed: {}", e.lines().last().unwrap_or("no output").trim()))),
        Err(_) => {
            let _ = child.start_kill();
            match tokio::time::timeout(Duration::from_secs(REAP_SECS), child.wait()).await {
                Ok(_) => Err((false, "test encode hung (stopped)".into())),
                Err(_) => Err((true, "test encode stuck in the GPU driver".into())),
            }
        }
    }
}

pub async fn worker_main() -> anyhow::Result<()> {
    let path = socket().unwrap_or_else(|| "/run/nyxframe-gpu/worker.sock".into());
    if let Some(dir) = std::path::Path::new(&path).parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(&path);
    let listener = tokio::net::UnixListener::bind(&path)?;
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    println!("[nyxframe-gpu] listening on {path} (device {})", vaapi_device());
    let w = std::sync::Arc::new(Worker { st: std::sync::Mutex::new(WState { state: "starting", reason: "first test encode".into(), since: crate::util::now(), jobs: 0, done: 0, faults: 0, killed: 0 }) });
    // Faults and probes.
    {
        let w = w.clone();
        tokio::spawn(async move {
            let mut had_dump = false;
            let mut probe_at = Some(Instant::now());
            loop {
                let dump = coredump_present();
                if dump && !had_dump && w.state() != "starting" {
                    w.bump(|g| g.faults += 1);
                    w.set("paused", format!("GPU driver fault at {}", chrono_hm()));
                    probe_at = Some(Instant::now() + Duration::from_secs(FAULT_COOLDOWN_SECS));
                }
                had_dump = dump;
                let idle = w.st.lock().map(|g| g.jobs == 0).unwrap_or(false);
                if let Some(at) = probe_at.filter(|at| Instant::now() >= *at && w.state() != "wedged") {
                    // After a fault, wait for running jobs to end (up to 10 min).
                    if idle || at.elapsed() >= Duration::from_secs(600) {
                        match probe().await {
                            Ok(()) => {
                                w.set("ok", String::new());
                                probe_at = None;
                            }
                            Err((true, why)) => {
                                w.set("wedged", why);
                                probe_at = None;
                            }
                            Err((false, why)) => {
                                let s = if w.state() == "starting" || w.state() == "broken" { "broken" } else { "paused" };
                                w.set(s, why);
                                probe_at = Some(Instant::now() + Duration::from_secs(600));
                            }
                        }
                    }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
    loop {
        let (conn, _) = match listener.accept().await {
            Ok(c) => c,
            Err(e) => {
                println!("[nyxframe-gpu] accept: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        let w = w.clone();
        tokio::spawn(async move { serve_conn(w, conn).await });
    }
}

fn chrono_hm() -> String {
    // Local wall time for the message (TZ is set on the container).
    let out = std::process::Command::new("date").arg("+%H:%M").output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "now".into())
}

async fn serve_conn(w: std::sync::Arc<Worker>, conn: tokio::net::UnixStream) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
    let (rd, mut wr) = conn.into_split();
    let mut rd = tokio::io::BufReader::new(rd);
    let mut line = String::new();
    if tokio::time::timeout(Duration::from_secs(10), rd.read_line(&mut line)).await.ok().and_then(Result::ok).unwrap_or(0) == 0 {
        return;
    }
    let req: Value = serde_json::from_str(&line).unwrap_or_default();
    if req["health"].as_bool() == Some(true) {
        let _ = wr.write_all((w.health().to_string() + "\n").as_bytes()).await;
        return;
    }
    let argv: Vec<String> = req["argv"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
    if !allowed(&argv) {
        let _ = wr.write_all(&frame(F_FAIL, b"not an ffmpeg command")).await;
        return;
    }
    let state = w.state();
    if state != "ok" {
        let why = w.st.lock().map(|g| g.reason.clone()).unwrap_or_default();
        let _ = wr.write_all(&frame(F_FAIL, format!("GPU {state}: {why}").as_bytes())).await;
        return;
    }
    run_job(w, argv, rd, wr).await;
}

async fn run_job(w: std::sync::Arc<Worker>, argv: Vec<String>, mut rd: tokio::io::BufReader<tokio::net::unix::OwnedReadHalf>, mut wr: tokio::net::unix::OwnedWriteHalf) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut c = tokio::process::Command::new(&argv[0]);
    c.args(&argv[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            let _ = wr.write_all(&frame(F_FAIL, format!("start: {e}").as_bytes())).await;
            return;
        }
    };
    let pid = child.id().unwrap_or(0);
    w.bump(|g| g.jobs += 1);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(64);
    let pump = |mut r: Box<dyn tokio::io::AsyncRead + Unpin + Send>, kind: u8, tx: tokio::sync::mpsc::Sender<Vec<u8>>| {
        tokio::spawn(async move {
            let mut buf = vec![0u8; 16 * 1024];
            loop {
                match r.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tx.send(frame(kind, &buf[..n])).await.is_err() {
                            break;
                        }
                    }
                }
            }
        })
    };
    let p1 = child.stdout.take().map(|o| pump(Box::new(o), F_OUT, tx.clone()));
    let p2 = child.stderr.take().map(|e| pump(Box::new(e), F_ERR, tx.clone()));
    drop(tx);
    // A little past the server's own stall check, which wins (and marks the
    // rendition for CPU decoding next time); this one covers callers without it.
    let stall = match stall_secs() {
        0 => 0,
        s => s + 30,
    };
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    tick.tick().await;
    let mut last = io_counters(pid);
    let mut moved = Instant::now();
    let mut gpu_since: Option<Instant> = None;
    let mut disk_since: Option<Instant> = None;
    let mut probe_byte = [0u8; 1];
    // Some(reason) = stop it.
    let mut stop: Option<String> = None;
    let mut status = None;
    while status.is_none() && stop.is_none() {
        tokio::select! {
            s = child.wait() => status = Some(s),
            f = rx.recv() => {
                if let Some(f) = f {
                    if wr.write_all(&f).await.is_err() {
                        stop = Some(String::new());
                    }
                }
            }
            n = rd.read(&mut probe_byte) => {
                // The relay never writes after its request: EOF = it's gone.
                if !matches!(n, Ok(1..)) {
                    stop = Some(String::new());
                }
            }
            _ = tick.tick() => {
                let io = io_counters(pid);
                let (wait, wchan) = process_wait(pid);
                if io.is_some() && io != last {
                    last = io;
                    moved = Instant::now();
                    gpu_since = None;
                    disk_since = None;
                    if wr.write_all(&frame(F_BEAT, &[])).await.is_err() {
                        stop = Some(String::new());
                    }
                } else {
                    match wait {
                        Wait::Gpu => {
                            let t = *gpu_since.get_or_insert_with(Instant::now);
                            if t.elapsed() >= Duration::from_secs(GPU_WAIT_SECS) {
                                stop = Some(format!("ffmpeg {pid} waited {} s in the GPU driver ({})", t.elapsed().as_secs(), wchan.trim()));
                            }
                        }
                        Wait::Disk => {
                            gpu_since = None;
                            let t = *disk_since.get_or_insert_with(Instant::now);
                            if t.elapsed() >= Duration::from_secs(DISK_WAIT_SECS) {
                                stop = Some(format!("ffmpeg {pid} waited {} s on the disk ({})", t.elapsed().as_secs(), wchan.trim()));
                            } else {
                                // Slow disk is still alive: tell the server's stall check.
                                moved = Instant::now();
                                if wr.write_all(&frame(F_BEAT, &[])).await.is_err() {
                                    stop = Some(String::new());
                                }
                            }
                        }
                        Wait::None => {
                            gpu_since = None;
                            disk_since = None;
                            if stall > 0 && moved.elapsed() >= Duration::from_secs(stall) {
                                stop = Some(format!("ffmpeg {pid} read and wrote nothing for {} s", moved.elapsed().as_secs()));
                            }
                        }
                    }
                }
            }
        }
    }
    let code = match status {
        Some(Ok(s)) => {
            // Let the pipes drain (they close when the ffmpeg exits).
            let drain = async {
                while let Some(f) = rx.recv().await {
                    let _ = wr.write_all(&f).await;
                }
            };
            let _ = tokio::time::timeout(Duration::from_secs(5), drain).await;
            Some(s.code().unwrap_or(REFUSED))
        }
        Some(Err(_)) => Some(REFUSED),
        None => {
            let why = stop.unwrap_or_default();
            if !why.is_empty() {
                println!("[nyxframe-gpu] stopping it: {why}");
            }
            w.bump(|g| g.killed += 1);
            let _ = child.start_kill();
            match tokio::time::timeout(Duration::from_secs(REAP_SECS), child.wait()).await {
                Ok(_) => Some(REFUSED),
                Err(_) => {
                    let (_, wchan) = process_wait(pid);
                    w.set("wedged", format!("ffmpeg {pid} can't be stopped, stuck in the kernel ({}){}", wchan.trim(), if why.is_empty() { String::new() } else { format!(" after: {why}") }));
                    None
                }
            }
        }
    };
    for p in [p1, p2].into_iter().flatten() {
        p.abort();
    }
    if let Some(code) = code {
        let _ = wr.write_all(&frame(F_EXIT, &code.to_be_bytes())).await;
        w.bump(|g| {
            g.jobs = g.jobs.saturating_sub(1);
            g.done += 1;
        });
    }
    // A wedged job keeps counting as running: it is.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn only_ffmpeg_behind_nice_and_ionice() {
        assert!(allowed(&v("nice -n 19 ionice -c2 -n7 ffmpeg -i a b")));
        assert!(allowed(&v("nice -n 19 ionice -c3 ffmpeg -v error")));
        assert!(allowed(&v("nice -n 10 ffmpeg -i x")));
        assert!(allowed(&v("nice -n 0 ionice -c2 -n2 /usr/bin/ffmpeg -i x")));
        assert!(allowed(&v("ffmpeg -i x")));
        assert!(allowed(&v("ffprobe -v error x")));
        assert!(!allowed(&v("sh -c ffmpeg")));
        assert!(!allowed(&v("nice -n 19 sh")));
        assert!(!allowed(&v("nice -n x ffmpeg")));
        assert!(!allowed(&v("ionice -c2 -p 1 ffmpeg")));
        assert!(!allowed(&v("/tmp/ffmpeg-evil/bash")));
        assert!(!allowed(&[]));
    }

    #[test]
    fn wait_channels() {
        assert_eq!(classify_wchan("dma_fence_default_wait"), Wait::Gpu);
        assert_eq!(classify_wchan("drm_sched_entity_flush"), Wait::Gpu);
        assert_eq!(classify_wchan("amdgpu_vm_wait_idle"), Wait::Gpu);
        assert_eq!(classify_wchan("ttm_bo_wait_ctx"), Wait::Gpu);
        assert_eq!(classify_wchan("rq_qos_wait"), Wait::Disk);
        assert_eq!(classify_wchan("folio_wait_bit_common"), Wait::Disk);
        assert_eq!(classify_wchan("0"), Wait::Disk);
    }

    #[test]
    fn frames_carry_length() {
        let f = frame(F_EXIT, &7i32.to_be_bytes());
        assert_eq!(f[0], F_EXIT);
        assert_eq!(u32::from_be_bytes([f[1], f[2], f[3], f[4]]), 4);
        assert_eq!(i32::from_be_bytes([f[5], f[6], f[7], f[8]]), 7);
    }
}
