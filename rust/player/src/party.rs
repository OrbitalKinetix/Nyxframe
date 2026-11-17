//! Watch parties: keeping everyone's player on the host's frame.
//!
//! The server holds the room's playback state, stamped with the server's
//! clock when it changed. Each guest works out where the video should be
//! *now* and corrects gently: a small drift is closed by playing slightly
//! faster or slower (no visible jump), a big one by seeking.

/// Drift (seconds) small enough to leave alone.
pub const IN_SYNC: f64 = 0.35;
/// Drift closed by nudging the speed; past this we seek.
pub const NUDGE_LIMIT: f64 = 2.5;
/// How much faster/slower a nudge plays.
pub const NUDGE: f64 = 0.06;

/// The room's playback, as last set by whoever controls it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct State {
    pub playing: bool,
    /// Position when the state was set.
    pub position: f64,
    pub rate: f64,
    /// Server clock (ms since the Unix epoch) when it was set.
    pub at_ms: f64,
}

impl State {
    /// Where the video should be at server time `now_ms`.
    pub fn expected(&self, now_ms: f64) -> f64 {
        if !self.playing {
            return self.position;
        }
        let elapsed = ((now_ms - self.at_ms) / 1000.0).max(0.0);
        self.position + elapsed * self.rate.clamp(0.25, 3.0)
    }
}

/// What a guest's player should do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Correction {
    /// In sync: play at the room's rate.
    Hold { rate: f64 },
    /// Close a small gap by playing at `rate` for a while.
    Nudge { rate: f64 },
    /// Too far off: jump to `to`.
    Seek { to: f64 },
    /// Start or stop to match the room (then re-check).
    Play,
    Pause { at: f64 },
}

/// One correction step for a guest at `local` seconds.
pub fn correct(local: f64, local_playing: bool, room: &State, now_ms: f64, duration: Option<f64>) -> Correction {
    let mut want = room.expected(now_ms);
    if let Some(d) = duration.filter(|d| d.is_finite() && *d > 0.0) {
        want = want.min(d);
    }
    let rate = room.rate.clamp(0.25, 3.0);
    if !room.playing {
        if local_playing {
            return Correction::Pause { at: want };
        }
        return if (local - want).abs() > IN_SYNC { Correction::Seek { to: want } } else { Correction::Hold { rate } };
    }
    let drift = local - want; // > 0: ahead
    if drift.abs() > NUDGE_LIMIT {
        return Correction::Seek { to: want };
    }
    if !local_playing {
        return Correction::Play;
    }
    if drift.abs() <= IN_SYNC {
        return Correction::Hold { rate };
    }
    Correction::Nudge { rate: if drift > 0.0 { rate * (1.0 - NUDGE) } else { rate * (1.0 + NUDGE) } }
}

/// Estimates the offset between this device's clock and the server's from
/// request round trips; the sample with the shortest round trip wins.
#[derive(Debug, Clone, Default)]
pub struct ClockSync {
    best_rtt: Option<f64>,
    offset: f64,
}

impl ClockSync {
    pub fn new() -> Self {
        Self::default()
    }

    /// `sent`/`received` on the local clock, `server` the server's clock
    /// in the reply (all ms).
    pub fn sample(&mut self, sent: f64, received: f64, server: f64) {
        let rtt = (received - sent).max(0.0);
        if self.best_rtt.is_none_or(|b| rtt <= b) {
            self.best_rtt = Some(rtt);
            self.offset = server - (sent + rtt / 2.0);
        }
    }

    /// Server time for a local time.
    pub fn server_now(&self, local_ms: f64) -> f64 {
        local_ms + self.offset
    }

    pub fn offset(&self) -> f64 {
        self.offset
    }
}

/// A room code: 6 letters/digits without look-alikes (0/O, 1/I/L).
pub fn code_from(seed: u64) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
    let mut x = seed ^ 0x9E37_79B9_7F4A_7C15;
    (0..6)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ALPHABET[(x % ALPHABET.len() as u64) as usize] as char
        })
        .collect()
}

/// A room code as typed by someone (case and spaces don't matter).
pub fn normalize_code(s: &str) -> Option<String> {
    let c: String = s.chars().filter(|c| !c.is_whitespace() && *c != '-').map(|c| c.to_ascii_uppercase()).collect();
    (c.len() == 6 && c.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(c)
}

/// A display name for a guest: trimmed, no control characters, at most 24
/// characters; empty means "Guest".
pub fn clean_name(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    let t: String = t.chars().take(24).collect();
    if t.is_empty() { "Guest".into() } else { t }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing(at: f64) -> State {
        State { playing: true, position: 10.0, rate: 1.0, at_ms: at }
    }

    #[test]
    fn expected_moves_only_while_playing() {
        assert_eq!(playing(1000.0).expected(3000.0), 12.0);
        let paused = State { playing: false, ..playing(1000.0) };
        assert_eq!(paused.expected(9000.0), 10.0);
        let fast = State { rate: 2.0, ..playing(0.0) };
        assert_eq!(fast.expected(1000.0), 12.0);
    }

    #[test]
    fn small_drift_is_left_alone_medium_is_nudged_big_is_seeked() {
        let room = playing(0.0);
        assert_eq!(correct(10.1, true, &room, 0.0, None), Correction::Hold { rate: 1.0 });
        match correct(11.0, true, &room, 0.0, None) {
            Correction::Nudge { rate } => assert!(rate < 1.0),
            c => panic!("{c:?}"),
        }
        match correct(9.0, true, &room, 0.0, None) {
            Correction::Nudge { rate } => assert!(rate > 1.0),
            c => panic!("{c:?}"),
        }
        assert_eq!(correct(30.0, true, &room, 0.0, None), Correction::Seek { to: 10.0 });
    }

    #[test]
    fn play_and_pause_follow_the_room() {
        let room = playing(0.0);
        assert_eq!(correct(10.0, false, &room, 0.0, None), Correction::Play);
        let paused = State { playing: false, ..room };
        assert_eq!(correct(10.0, true, &paused, 0.0, None), Correction::Pause { at: 10.0 });
        assert_eq!(correct(14.0, false, &paused, 0.0, None), Correction::Seek { to: 10.0 });
    }

    #[test]
    fn expected_stops_at_the_end() {
        let room = playing(0.0);
        assert_eq!(correct(20.0, true, &room, 60_000.0, Some(20.0)), Correction::Hold { rate: 1.0 });
    }

    #[test]
    fn clock_sync_prefers_short_round_trips() {
        let mut c = ClockSync::new();
        c.sample(0.0, 400.0, 10_300.0); // rtt 400: offset 10_100
        c.sample(1000.0, 1020.0, 11_010.0); // rtt 20: offset 10_000
        c.sample(2000.0, 2600.0, 12_900.0); // rtt 600: ignored
        assert_eq!(c.offset(), 10_000.0);
        assert_eq!(c.server_now(5.0), 10_005.0);
    }

    #[test]
    fn codes_and_names() {
        let a = code_from(1);
        assert_eq!(a.len(), 6);
        assert_ne!(a, code_from(2));
        assert!(!a.contains('0') && !a.contains('O') && !a.contains('1') && !a.contains('I'));
        assert_eq!(normalize_code(" ab-c d2e "), Some("ABCD2E".into()));
        assert_eq!(normalize_code("abc"), None);
        assert_eq!(clean_name("  Night\u{7}  owl  "), "Night owl");
        assert_eq!(clean_name(""), "Guest");
        assert_eq!(clean_name(&"x".repeat(40)).len(), 24);
    }
}
