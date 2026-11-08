//! Small hot files (thumbnails, previews, avatars, sprite sheets, caption
//! files) kept in RAM so pages keep loading while the uploads drive is busy.
//! The drive is a USB disk that can take seconds to answer while it flushes
//! an upload; a page needs a dozen thumbnails at once.
//!
//! Entries are keyed by file path, dropped when the file is rewritten
//! through `serve::write_atomic` or removed through `forget_prefix`, and
//! expire after `TTL` so anything changed behind our back is picked up.
//! Size: `GALLERY_RAM_CACHE_MB` (default 128, 0 turns it off).

use bytes::Bytes;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Files bigger than this are streamed from disk as before.
pub const MAX_FILE: u64 = 1024 * 1024;
const TTL: Duration = Duration::from_secs(30 * 60);

struct Entry {
    data: Bytes,
    added: Instant,
    used: Instant,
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

pub fn get(path: &str) -> Option<Bytes> {
    let mut c = lock();
    let now = Instant::now();
    let stale = match c.map.get_mut(path) {
        Some(e) if now.duration_since(e.added) < TTL => {
            e.used = now;
            return Some(e.data.clone());
        }
        Some(_) => true,
        None => false,
    };
    if stale {
        if let Some(e) = c.map.remove(path) {
            c.bytes -= e.data.len();
        }
    }
    None
}

pub fn has(path: &str) -> bool {
    get(path).is_some()
}

pub fn put(path: &str, data: Bytes) {
    let mut c = lock();
    if c.cap == 0 || data.len() as u64 > MAX_FILE {
        return;
    }
    let now = Instant::now();
    let len = data.len();
    if let Some(old) = c.map.insert(path.to_string(), Entry { data, added: now, used: now }) {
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
}
