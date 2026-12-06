//! Small hot files (thumbnails, previews, avatars, sprite sheets, caption
//! files) kept in RAM so pages keep loading while the uploads drive is busy.
//! The drive is a USB disk that can take seconds to answer while it flushes
//! an upload; a page needs a dozen thumbnails at once.
//!
//! Entries are keyed by file path, dropped when the file is rewritten
//! through `serve::write_atomic` or removed through `forget_prefix`, and
//! checked again after `TTL` so anything changed behind our back is picked
//! up: an entry whose file still has the size and modification time it had
//! when it was cached stays (one `stat`, normally answered from the inode
//! cache); otherwise it goes. Before 2026-12-06 every entry was dropped
//! after 30 min, so a hot grid thumbnail was read from the USB disk again
//! twice an hour (bursts of 9 thumbnails at 380-680 ms each in Admin >
//! Speed while the disk served video). Cold entries still leave first (LRU).
//! Size: `GALLERY_RAM_CACHE_MB` (default 128, 0 turns it off).

use bytes::Bytes;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// Files bigger than this are streamed from disk as before.
pub const MAX_FILE: u64 = 1024 * 1024;
const TTL: Duration = Duration::from_secs(30 * 60);

/// (size, modification time) of a cached file.
type Stamp = (u64, SystemTime);

struct Entry {
    data: Bytes,
    /// When it was cached or last found unchanged on disk.
    added: Instant,
    used: Instant,
    /// The file as it was when cached; None = can't be checked (dropped at TTL).
    stamp: Option<Stamp>,
}

struct Cache {
    map: HashMap<String, Entry>,
    bytes: usize,
    cap: usize,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(|| {
    let mb = std::env::var("GALLERY_RAM_CACHE_MB").ok().and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(128);
    Mutex::new(Cache { map: HashMap::new(), bytes: 0, cap: mb * 1024 * 1024 })
});

fn lock() -> std::sync::MutexGuard<'static, Cache> {
    CACHE.lock().unwrap_or_else(|e| e.into_inner())
}

fn stamp_of(path: &str) -> Option<Stamp> {
    let m = crate::util::blocking(|| std::fs::metadata(path)).ok()?;
    Some((m.len(), m.modified().ok()?))
}

pub fn get(path: &str) -> Option<Bytes> {
    get_checked(path, TTL)
}

/// `get`, with entries older than `ttl` checked against the file first.
fn get_checked(path: &str, ttl: Duration) -> Option<Bytes> {
    let now = Instant::now();
    let stamp = {
        let mut c = lock();
        let e = c.map.get_mut(path)?;
        if now.duration_since(e.added) < ttl {
            e.used = now;
            return Some(e.data.clone());
        }
        e.stamp
    };
    // Outside the lock: the stat may wait on the disk.
    let unchanged = stamp.is_some() && stamp_of(path) == stamp;
    let mut c = lock();
    let e = c.map.get_mut(path)?;
    // Put again while we looked (added after `now`): that copy is current.
    if now.duration_since(e.added) < ttl || (unchanged && e.stamp == stamp) {
        let t = Instant::now();
        (e.added, e.used) = (t, t);
        return Some(e.data.clone());
    }
    if let Some(e) = c.map.remove(path) {
        c.bytes -= e.data.len();
    }
    None
}

pub fn has(path: &str) -> bool {
    get(path).is_some()
}

pub fn put(path: &str, data: Bytes) {
    if data.len() as u64 > MAX_FILE || lock().cap == 0 {
        return;
    }
    // The file these bytes came from (just read or written, so the stat is
    // answered from memory); a file that already differs isn't stamped.
    let stamp = stamp_of(path).filter(|s| s.0 == data.len() as u64);
    let mut c = lock();
    let now = Instant::now();
    let len = data.len();
    if let Some(old) = c.map.insert(path.to_string(), Entry { data, added: now, used: now, stamp }) {
        c.bytes -= old.data.len();
    }
    c.bytes += len;
    if c.bytes > c.cap {
        // Drop the least recently used until we're at 90% of the cap.
        let mut by_use: Vec<(Instant, String)> = c.map.iter().map(|(k, e)| (e.used, k.clone())).collect();
        by_use.sort_unstable_by_key(|x| x.0);
        let target = c.cap / 10 * 9;
        for (_, k) in by_use {
            if c.bytes <= target {
                break;
            }
            if let Some(e) = c.map.remove(&k) {
                c.bytes -= e.data.len();
            }
        }
    }
}

pub fn forget(path: &str) {
    let mut c = lock();
    if let Some(e) = c.map.remove(path) {
        c.bytes -= e.data.len();
    }
}

/// Drops every entry whose path starts with `prefix`.
pub fn forget_prefix(prefix: &str) {
    let mut c = lock();
    let keys: Vec<String> = c.map.keys().filter(|k| k.starts_with(prefix)).cloned().collect();
    for k in keys {
        if let Some(e) = c.map.remove(&k) {
            c.bytes -= e.data.len();
        }
    }
}

/// (entries, bytes, cap) for the status page.
pub fn stats() -> (usize, usize, usize) {
    let c = lock();
    (c.map.len(), c.bytes, c.cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_forget() {
        put("/t/a_1.webp", Bytes::from_static(b"abc"));
        put("/t/a_2.webp", Bytes::from_static(b"defg"));
        assert_eq!(get("/t/a_1.webp").as_deref(), Some(&b"abc"[..]));
        forget_prefix("/t/a_");
        assert!(get("/t/a_1.webp").is_none() && get("/t/a_2.webp").is_none());
        put("/t/b.webp", Bytes::from_static(b"x"));
        forget("/t/b.webp");
        assert!(!has("/t/b.webp"));
    }

    #[test]
    fn expired_entries_are_checked_not_dropped() {
        let dir = std::env::temp_dir().join(format!("nyx-ramcache-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("7_640.webp");
        let p = f.to_string_lossy().into_owned();
        std::fs::write(&f, b"thumb").unwrap();
        put(&p, Bytes::from_static(b"thumb"));
        // Past its TTL but the file is unchanged: kept (and fresh again).
        assert_eq!(get_checked(&p, Duration::ZERO).as_deref(), Some(&b"thumb"[..]));
        assert_eq!(get_checked(&p, Duration::from_secs(60)).as_deref(), Some(&b"thumb"[..]));
        // Rewritten behind the cache's back: dropped at the next check.
        std::fs::write(&f, b"new thumbnail").unwrap();
        assert!(get_checked(&p, Duration::ZERO).is_none());
        assert!(get(&p).is_none(), "removed, not just skipped");
        // An entry with no file to check (never on disk): dropped at TTL.
        put("/nonexistent/nyx/x.webp", Bytes::from_static(b"x"));
        assert!(get("/nonexistent/nyx/x.webp").is_some());
        assert!(get_checked("/nonexistent/nyx/x.webp", Duration::ZERO).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
