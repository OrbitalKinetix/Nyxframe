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
//!   renditions off a root that is running low. Originals are never moved.
//!
//! Every path stays `<root>/<same relative path>`, so the database keeps
//! storing relative paths and nothing else needs to know about the pool.

use std::path::Path;
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

static ROOTS: RwLock<Vec<String>> = RwLock::new(Vec::new());
static FREE: Mutex<Option<(Instant, Vec<(String, u64, u64)>)>> = Mutex::new(None);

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
    *FREE.lock().unwrap_or_else(|e| e.into_inner()) = None;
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

/// Forget cached free space (after a big write or move).
pub fn invalidate() {
    *FREE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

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
    roots().into_iter().map(|r| format!("{r}/{rel}")).find(|p| Path::new(p).exists())
}

/// Existing location of `rel` (or of its in-progress `.pending` marker),
/// else a fresh path on the root with the most free space.
pub fn place(rel: &str) -> String {
    let Some(rel) = clean(rel) else { return format!("{}/{}", primary(), rel.trim_start_matches('/')) };
    let rs = roots();
    if rs.len() == 1 {
        return format!("{}/{rel}", rs[0]);
    }
    for r in &rs {
        let p = format!("{r}/{rel}");
        if Path::new(&p).exists() || Path::new(&format!("{p}.pending")).exists() {
            return p;
        }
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
    fn copy_tree(a: &Path, b: &Path, bytes: &mut u64) -> std::io::Result<()> {
        std::fs::create_dir_all(b)?;
        for e in std::fs::read_dir(a)? {
            let e = e?;
            let (from, to) = (e.path(), b.join(e.file_name()));
            if e.file_type()?.is_dir() {
                copy_tree(&from, &to, bytes)?;
            } else {
                *bytes += std::fs::copy(&from, &to)?;
            }
        }
        Ok(())
    }
    let tmp = format!("{dst}.moving");
    let _ = std::fs::remove_dir_all(&tmp);
    let mut bytes = 0;
    if let Err(e) = copy_tree(Path::new(src), Path::new(&tmp), &mut bytes) {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, dst)?;
    std::fs::remove_dir_all(src)?;
    invalidate();
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let _ = std::fs::remove_dir_all(&base);
    }
}
