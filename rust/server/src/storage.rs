//! Storage pool: the uploads dir plus extra roots on other drives
//! (`GALLERY_EXTRA_ROOTS`, comma separated), so stored media and the big
//! regenerable caches spread across drives instead of filling one.
//!
//! * Reads: `find(rel)` checks every root (uploads dir first).
//! * New files: `pick_root()` = the root with the most free space (cached
//!   statvfs, refreshed every 15 s); roots under `MIN_FREE` are skipped.
//! * `place(rel)` = where `rel` already lives (or its `.pending` marker,
//!   so a running transcode is never duplicated), else `pick_root()/rel`.
//! * `rebalance()` (jobs.rs) moves the least-recently-watched HLS
//!   renditions off a root that is running low, and moves originals over
//!   the large-file size (`GALLERY_LARGE_FILE_BYTES`, 2 GB) to the large
//!   root. No other originals move.
//! * `root_for_size(n)` = where a new original of `n` bytes goes: the large
//!   root (`GALLERY_LARGE_FILE_ROOT`, default the last extra root = the
//!   terabyte store) when it is over the large-file size, else `pick_root()`.
//!
//! Every path stays `<root>/<same relative path>`, so the database keeps
//! storing relative paths and nothing else needs to know about the pool.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

static ROOTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
static FREE: Mutex<Option<(Instant, Vec<(String, u64, u64)>)>> = Mutex::new(None);
/// (large-file size, large root). Root empty = no separate large root.
static LARGE: RwLock<(u64, String)> = RwLock::new((u64::MAX, String::new()));

/// Where `place` / `find` last found a relative path (root-qualified),
/// so a player's segment requests don't stat every drive each time: on the
/// USB disks a missed lookup can wait seconds behind a flush. Moves,
/// deletes and trims call `invalidate()`, which forgets everything.
static LOC: LazyLock<Mutex<HashMap<String, (String, Instant)>>> = LazyLock::new(Default::default);
const LOC_TTL: Duration = Duration::from_secs(60);
const LOC_MAX: usize = 20_000;

fn cached_loc(rel: &str) -> Option<String> {
    let g = LOC.lock().unwrap_or_else(|e| e.into_inner());
    g.get(rel).filter(|(_, t)| t.elapsed() < LOC_TTL).map(|(p, _)| p.clone())
}

fn remember_loc(rel: &str, path: &str) {
    let mut g = LOC.lock().unwrap_or_else(|e| e.into_inner());
    if g.len() >= LOC_MAX {
        g.retain(|_, (_, t)| t.elapsed() < LOC_TTL);
        if g.len() >= LOC_MAX {
            g.clear();
        }
    }
    g.insert(rel.to_string(), (path.to_string(), Instant::now()));
}

/// Never place new files on a root with less than this free.
const MIN_FREE: u64 = 5 * 1024 * 1024 * 1024;

pub fn init(primary: &str, extra: &[String]) {
    let mut v = vec![primary.trim_end_matches('/').to_string()];
    for e in extra {
        let e = e.trim_end_matches('/').to_string();
        if e.is_empty() || v.contains(&e) {
            continue;
        }
        match std::fs::create_dir_all(&e) {
            Ok(()) => v.push(e),
            Err(err) => eprintln!("[nyxframe] storage: extra root {e} unusable: {err}"),
        }
    }
    // Markers like `<variant>.pending` are written before their directory,
    // so the parent folders must already exist on every root.
    for r in &v {
        for d in ["media", "_hls_cache", "_video_cache", "_original_cache"] {
            let _ = std::fs::create_dir_all(format!("{r}/{d}"));
        }
    }
    println!("[nyxframe] storage pool: {}", v.join(", "));
    *ROOTS.write().unwrap_or_else(|e| e.into_inner()) = v;
    invalidate();
}

/// Big originals (over `threshold` bytes) go to `root`; empty `root` = the
/// last extra root. Call after `init`. A single-root pool has no large root.
pub fn init_large(threshold: u64, root: &str) {
    let rs = roots();
    let root = root.trim_end_matches('/');
    let r = if !root.is_empty() {
        if !rs.iter().any(|x| x == root) {
            eprintln!("[nyxframe] storage: large-file root {root} is not in the pool; big files use the usual pick");
        }
        rs.iter().find(|x| *x == root).cloned().unwrap_or_default()
    } else if rs.len() > 1 {
        rs.last().cloned().unwrap_or_default()
    } else {
        String::new()
    };
    if !r.is_empty() {
        println!("[nyxframe] storage: originals over {threshold} bytes go to {r}");
    }
    *LARGE.write().unwrap_or_else(|e| e.into_inner()) = (threshold, r);
}

/// (large-file size, large root or None).
pub fn large() -> (u64, Option<String>) {
    let g = LARGE.read().unwrap_or_else(|e| e.into_inner());
    (g.0, (!g.1.is_empty()).then(|| g.1.clone()))
}

/// Root for a new original of `size` bytes: the large root for big files
/// (while it has room for the file plus the pool floor), else `pick_root()`.
pub fn root_for_size(size: u64) -> String {
    let (threshold, root) = large();
    if let Some(r) = root.filter(|_| size > threshold) {
        let avail = space().into_iter().find(|(x, _, _)| *x == r).map(|(_, a, _)| a).unwrap_or(0);
        if avail >= size.saturating_add(MIN_FREE) {
            return r;
        }
    }
    pick_root()
}

/// All roots, uploads dir first.
pub fn roots() -> Vec<String> {
    ROOTS.read().unwrap_or_else(|e| e.into_inner()).clone()
}

pub fn primary() -> String {
    roots().into_iter().next().unwrap_or_default()
}

/// (available, total) bytes of the filesystem holding `path`.
pub fn fs_space(path: &str) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    let frs = s.f_frsize as u64;
    Some((s.f_bavail as u64 * frs, s.f_blocks as u64 * frs))
}

/// (root, available, total) for every root, cached for 15 s.
pub fn space() -> Vec<(String, u64, u64)> {
    let mut g = FREE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = g.as_ref() {
        if t.elapsed() < Duration::from_secs(15) {
            return v.clone();
        }
    }
    let v: Vec<(String, u64, u64)> = roots().into_iter().map(|r| {
        let (a, t) = fs_space(&r).unwrap_or((0, 0));
        (r, a, t)
    }).collect();
    *g = Some((Instant::now(), v.clone()));
    v
}

/// Forget cached free space and file locations (after a big write, a
/// move or a delete).
pub fn invalidate() {
    *FREE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    LOC.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

/// What an upload must leave free on the drive it lands on
/// (`GALLERY_UPLOAD_RESERVE_GB`, default 10): room for renditions, thumbs
/// and the database to keep working. Measured 2026-12-06: the terabyte
/// store (where every original over 2 GB goes) was down to 50 GB free.
pub fn upload_reserve() -> u64 {
    let gb: f64 = std::env::var("GALLERY_UPLOAD_RESERVE_GB").ok().and_then(|v| v.parse().ok()).unwrap_or(10.0);
    (gb.max(0.0) * 1024.0 * 1024.0 * 1024.0) as u64
}

/// What the uploader sees when there is no room (HTTP 507).
pub const LOW_DISK_MSG: &str = "Uploads are paused for now: the server is running low on storage space. Nothing was saved. Please try again later.";

/// Some drive can take `size` more bytes and still keep `reserve` free.
pub fn room_in(space: &[(String, u64, u64)], size: u64, reserve: u64) -> bool {
    space.iter().any(|(_, a, t)| *t > 0 && *a >= size.saturating_add(reserve))
}

/// Room for an upload of `size` bytes ([`upload_reserve`] left free).
/// Saving picks the drive with the most room (or the big-file drive when
/// that fits), so room on any drive is room enough. False also nudges the
/// HLS cache trim (renditions are what gives way).
pub fn upload_room(size: u64) -> bool {
    let ok = room_in(&space(), size, upload_reserve());
    if !ok {
        TRIM_WANTED.store(true, std::sync::atomic::Ordering::Relaxed);
        println!("[nyxframe] storage: refused an upload of {size} bytes, no drive keeps {} bytes free after it", upload_reserve());
    }
    ok
}

/// Set when an upload was refused for room: the HLS trim runs early.
pub static TRIM_WANTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Root for a new file: most free space, skipping nearly full drives.
pub fn pick_root() -> String {
    let s = space();
    s.iter()
        .filter(|(_, a, _)| *a >= MIN_FREE)
        .max_by_key(|(_, a, _)| *a)
        .or_else(|| s.iter().max_by_key(|(_, a, _)| *a))
        .map(|(r, _, _)| r.clone())
        .unwrap_or_else(primary)
}

fn clean(rel: &str) -> Option<&str> {
    let rel = rel.trim_start_matches('/');
    (!rel.is_empty() && !rel.split('/').any(|p| p == "..")).then_some(rel)
}

/// Where `rel` (file or directory) lives, if anywhere.
pub fn find(rel: &str) -> Option<String> {
    let rel = clean(rel)?;
    if let Some(p) = cached_loc(rel) {
        return Some(p);
    }
    let rs = roots();
    let found = crate::util::blocking(|| rs.into_iter().map(|r| format!("{r}/{rel}")).find(|p| Path::new(p).exists()))?;
    remember_loc(rel, &found);
    Some(found)
}

/// Existing location of `rel` (or of its in-progress `.pending` marker),
/// else a fresh path on the root with the most free space.
pub fn place(rel: &str) -> String {
    let Some(rel) = clean(rel) else { return format!("{}/{}", primary(), rel.trim_start_matches('/')) };
    let rs = roots();
    if rs.len() == 1 {
        return format!("{}/{rel}", rs[0]);
    }
    if let Some(p) = cached_loc(rel) {
        return p;
    }
    let found = crate::util::blocking(|| {
        rs.iter().map(|r| format!("{r}/{rel}")).find(|p| Path::new(p).exists() || Path::new(&format!("{p}.pending")).exists())
    });
    if let Some(p) = found {
        remember_loc(rel, &p);
        return p;
    }
    format!("{}/{rel}", pick_root())
}

/// Same directory under every root (sweeps walk them all).
pub fn dirs(rel: &str) -> Vec<String> {
    roots().into_iter().map(|r| format!("{r}/{}", rel.trim_start_matches('/'))).collect()
}

/// Give the calling thread idle (or back to normal) disk priority, so
/// background moves never slow down streaming. Linux ioprio_set.
pub fn idle_io(on: bool) {
    const IOPRIO_WHO_PROCESS: libc::c_int = 1;
    const IOPRIO_CLASS_SHIFT: libc::c_int = 13;
    let prio = if on { 3 << IOPRIO_CLASS_SHIFT } else { 0 };
    unsafe {
        libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, 0, prio);
    }
}

/// Copy a directory tree to `dst` (which must not exist) via `dst.moving`,
/// then remove the source. Readers keep finding the source (uploads dir is
/// searched first) until the copy is complete and renamed into place.
pub fn move_dir(src: &str, dst: &str) -> std::io::Result<u64> {
    /// Flush the destination drive every this many copied bytes. Left to
    /// the kernel, a 30 GB move piles up dirty pages until every writer on
    /// that drive (live transcodes included) is throttled for seconds.
    const SYNC_EVERY: u64 = 32 * 1024 * 1024;
    fn copy_tree(a: &Path, b: &Path, bytes: &mut u64, unsynced: &mut u64) -> std::io::Result<()> {
        std::fs::create_dir_all(b)?;
        for e in std::fs::read_dir(a)? {
            let e = e?;
            let (from, to) = (e.path(), b.join(e.file_name()));
            if e.file_type()?.is_dir() {
                copy_tree(&from, &to, bytes, unsynced)?;
            } else {
                let n = std::fs::copy(&from, &to)?;
                *bytes += n;
                *unsynced += n;
                if *unsynced >= SYNC_EVERY {
                    use std::os::fd::AsRawFd;
                    let f = std::fs::File::open(&to)?;
                    // SAFETY: f is an open descriptor for the call's duration.
                    unsafe { libc::syncfs(f.as_raw_fd()) };
                    *unsynced = 0;
                }
            }
        }
        Ok(())
    }
    let tmp = format!("{dst}.moving");
    let _ = std::fs::remove_dir_all(&tmp);
    let (mut bytes, mut unsynced) = (0, 0);
    if let Err(e) = copy_tree(Path::new(src), Path::new(&tmp), &mut bytes, &mut unsynced) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dst)?;
    std::fs::remove_dir_all(src)?;
    invalidate();
    Ok(bytes)
}

/// Move one file to `dst` (copy to `dst.moving`, fsync, rename, then
/// remove the source). Open readers keep the old inode; new lookups find
/// the source until the rename lands, then the copy.
pub fn move_file(src: &str, dst: &str) -> std::io::Result<u64> {
    if let Some(parent) = Path::new(dst).parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = format!("{dst}.moving");
    let res = (|| {
        let bytes = std::fs::copy(src, &tmp)?;
        std::fs::File::open(&tmp)?.sync_all()?;
        if bytes != std::fs::metadata(src)?.len() {
            return Err(std::io::Error::other("size changed while copying"));
        }
        std::fs::rename(&tmp, dst)?;
        Ok(bytes)
    })();
    match res {
        Ok(bytes) => {
            std::fs::remove_file(src)?;
            invalidate();
            Ok(bytes)
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uploads_leave_a_reserve() {
        const G: u64 = 1 << 30;
        // The drives as measured 2026-12-06.
        let sp = vec![("/fast".to_string(), 39 * G, 234 * G), ("/tera".to_string(), 50 * G, 688 * G)];
        assert!(room_in(&sp, 4 * G, 10 * G));
        assert!(room_in(&sp, 40 * G, 10 * G));
        assert!(!room_in(&sp, 41 * G, 10 * G));
        assert!(!room_in(&[("/x".into(), 9 * G, 0)], 1, 0), "a drive that can't be measured takes nothing");
        assert!(!room_in(&[], 1, 0));
    }

    #[test]
    fn place_find_and_move() {
        let base = std::env::temp_dir().join(format!("nyx-pool-{}", std::process::id()));
        let (a, b) = (base.join("a"), base.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        init(a.to_str().unwrap(), &[b.to_string_lossy().into_owned()]);
        assert_eq!(roots().len(), 2);
        // Existing file wins over free space.
        std::fs::create_dir_all(a.join("_hls_cache/1_480p_k")).unwrap();
        assert!(place("_hls_cache/1_480p_k").starts_with(a.to_str().unwrap()));
        // A pending marker pins the placement too.
        std::fs::create_dir_all(b.join("_hls_cache")).unwrap();
        std::fs::write(b.join("_hls_cache/2_720p_k.pending"), "1").unwrap();
        assert!(place("_hls_cache/2_720p_k").starts_with(b.to_str().unwrap()));
        assert!(find("../etc/passwd").is_none());
        // Move keeps contents and leaves no source behind.
        std::fs::write(a.join("_hls_cache/1_480p_k/seg_00000.ts"), "x").unwrap();
        let dst = b.join("_hls_cache/1_480p_k");
        move_dir(a.join("_hls_cache/1_480p_k").to_str().unwrap(), dst.to_str().unwrap()).unwrap();
        assert!(dst.join("seg_00000.ts").exists());
        assert_eq!(find("_hls_cache/1_480p_k").as_deref(), dst.to_str());
        // Big originals go to the large root (the last extra root by default).
        init_large(10, "");
        assert_eq!(large().1.as_deref(), b.to_str());
        assert_eq!(root_for_size(5), pick_root());
        // A test tmpfs may be under MIN_FREE: then the usual pick is used.
        let big = root_for_size(11);
        assert!(big == b.to_str().unwrap() || big == pick_root());
        init_large(10, "/not/in/pool");
        assert!(large().1.is_none());
        // move_file leaves one copy at the destination.
        std::fs::create_dir_all(a.join("media/ab")).unwrap();
        std::fs::write(a.join("media/ab/f.mp4"), "video").unwrap();
        let fdst = b.join("media/ab/f.mp4");
        assert_eq!(move_file(a.join("media/ab/f.mp4").to_str().unwrap(), fdst.to_str().unwrap()).unwrap(), 5);
        assert!(!a.join("media/ab/f.mp4").exists());
        assert_eq!(find("media/ab/f.mp4").as_deref(), fdst.to_str());
        let _ = std::fs::remove_dir_all(&base);
    }
}
