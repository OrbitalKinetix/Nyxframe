//! Outgoing video bandwidth governor (2026-12-14).
//!
//! The site is served from one home connection, so the number of people who
//! can watch at once is set by the upload speed, not by RAM or CPU: past it,
//! every viewer buffers. Every video/audio byte the server sends is counted
//! (`add`, from `serve::file_reply`'s body stream, i.e. as the socket takes
//! it) over a rolling 10 s window. When that nears `GALLERY_UPLINK_MBPS`, new
//! master playlists top out at a smaller rung, so more people fit:
//! `>= 70 %` -> 720p, `>= 85 %` -> 480p, `>= 95 %` -> 360p.
//! People already watching keep their master (their players' Auto still
//! steps down on its own when segments slow). Unset / 0 = off.

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

const WINDOW: u64 = 10;

/// Bytes sent per second over the last `WINDOW` seconds (a ring of 1 s slots).
pub struct Meter {
    bytes: [AtomicU64; WINDOW as usize],
    second: [AtomicU64; WINDOW as usize],
}

impl Default for Meter {
    fn default() -> Self {
        Meter { bytes: std::array::from_fn(|_| AtomicU64::new(0)), second: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
}

impl Meter {
    pub fn add_at(&self, now: u64, n: u64) {
        let i = (now % WINDOW) as usize;
        let seen = self.second[i].load(Relaxed);
        if seen != now && self.second[i].compare_exchange(seen, now, Relaxed, Relaxed).is_ok() {
            // This slot held an older second: start it over with these bytes.
            self.bytes[i].store(n, Relaxed);
            return;
        }
        self.bytes[i].fetch_add(n, Relaxed);
    }

    /// Average bits per second over the window ending at `now`.
    pub fn bps_at(&self, now: u64) -> u64 {
        let total: u64 = (0..WINDOW as usize)
            .filter(|&i| {
                let s = self.second[i].load(Relaxed);
                s <= now && now - s < WINDOW
            })
            .map(|i| self.bytes[i].load(Relaxed))
            .sum();
        total * 8 / WINDOW
    }
}

static METER: LazyLock<Meter> = LazyLock::new(Meter::default);

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Count bytes handed to a viewer's connection.
pub fn add(n: u64) {
    METER.add_at(now_secs(), n);
}

/// Current outgoing video/audio rate, bits per second.
pub fn bps() -> u64 {
    METER.bps_at(now_secs())
}

/// `GALLERY_UPLINK_MBPS` in bits per second (None = governor off).
pub fn limit_bps() -> Option<u64> {
    static LIMIT: LazyLock<Option<u64>> = LazyLock::new(|| {
        std::env::var("GALLERY_UPLINK_MBPS").ok().and_then(|v| v.trim().parse::<f64>().ok()).filter(|m| m.is_finite() && *m > 0.0).map(|m| (m * 1_000_000.0) as u64)
    });
    *LIMIT
}

/// Highest rung new viewers get at this share of the uplink (None = no cap).
pub fn cap_for(load: f64) -> Option<&'static str> {
    if load >= 0.95 {
        Some("360p")
    } else if load >= 0.85 {
        Some("480p")
    } else if load >= 0.70 {
        Some("720p")
    } else {
        None
    }
}

/// The cap right now; logs when it changes.
pub fn current_cap() -> Option<&'static str> {
    let limit = limit_bps()?;
    let rate = bps();
    let cap = cap_for(rate as f64 / limit as f64);
    static LAST: AtomicU8 = AtomicU8::new(0);
    let code = match cap {
        None => 0,
        Some("720p") => 1,
        Some("480p") => 2,
        _ => 3,
    };
    if LAST.swap(code, Relaxed) != code {
        println!("[uplink] {:.1} of {:.1} Mbit/s in use: new viewers capped at {}", rate as f64 / 1e6, limit as f64 / 1e6, cap.unwrap_or("none (full quality)"));
    }
    cap
}

/// Lines (the "p" number) of a rung name, HEVC twins included ("720p-hevc").
fn lines(q: &str) -> Option<i64> {
    crate::video::profile(crate::video::hevc_base(q).unwrap_or(q)).map(|p| p.lines)
}

/// May a master offer rung `q` under `cap`?
pub fn allows(q: &str, cap: Option<&str>) -> bool {
    match (cap.and_then(lines), lines(q)) {
        (Some(max), Some(l)) => l <= max,
        _ => true,
    }
}

/// May a master offer a stream at `bps` (the untouched original) under `cap`?
pub fn allows_bps(bps: i64, cap: Option<&str>) -> bool {
    cap.is_none_or(|c| bps <= crate::video::bandwidth(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meter_window() {
        let m = Meter::default();
        m.add_at(100, 1_000_000);
        m.add_at(100, 250_000);
        m.add_at(105, 1_250_000);
        // 2.5 MB over 10 s = 2 Mbit/s.
        assert_eq!(m.bps_at(105), 2_000_000);
        // Second 100 falls out of the window at 110.
        assert_eq!(m.bps_at(110), 1_000_000);
        // Second 115 reuses second 105's slot (105 is outside 106..=115 by
        // now) and must start over: only its own 125 kB count, not 1.375 MB.
        m.add_at(115, 125_000);
        assert_eq!(m.bps_at(115), 100_000);
        assert_eq!(m.bps_at(200), 0);
    }

    #[test]
    fn caps_by_load() {
        assert_eq!(cap_for(0.2), None);
        assert_eq!(cap_for(0.69), None);
        assert_eq!(cap_for(0.70), Some("720p"));
        assert_eq!(cap_for(0.9), Some("480p"));
        assert_eq!(cap_for(1.4), Some("360p"));
    }

    #[test]
    fn rung_rules() {
        assert!(allows("1080p", None));
        assert!(!allows("1080p", Some("720p")));
        assert!(allows("720p", Some("720p")));
        assert!(!allows("720p-hevc", Some("480p")));
        assert!(allows("144p", Some("360p")));
        assert!(allows_bps(1_000_000, Some("720p")));
        assert!(!allows_bps(50_000_000, Some("720p")));
        assert!(allows_bps(50_000_000, None));
    }
}
