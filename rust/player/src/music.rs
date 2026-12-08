//! Background music: every decision the website (WASM) and the apps (core,
//! UniFFI) share, so all three behave the same:
//!
//! * a shuffled queue that never repeats the last track (even across
//!   reshuffles), skips tracks the listener hid, and stays inside a station;
//! * stations / moods, with "auto" picking the night station after dark;
//! * radio mode: a schedule every listener computes the same way from the
//!   clock, so everyone hears the same track at the same moment;
//! * crossfade timing, trims, and the volume rules (listener volume, a
//!   per-track adjustment, ducked under videos, fade curve).

pub const NORMAL_VOLUME: f64 = 0.35;
pub const DUCK_VOLUME: f64 = 0.06;
pub const FADE_SECONDS: f64 = 0.4;
/// Overlap between two tracks when crossfading.
pub const CROSSFADE_SECONDS: f64 = 6.0;
/// A hidden tab / backgrounded app pauses the music after this long.
pub const HIDDEN_PAUSE_SECONDS: f64 = 300.0;
/// Night station hours (local time): from 22:00 until 06:00.
pub const NIGHT_FROM: u32 = 22;
pub const NIGHT_UNTIL: u32 = 6;

/// One track as the clients see it.
#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub id: i64,
    /// Seconds (0 = unknown).
    pub duration: f64,
    pub trim_start: f64,
    /// 0 = play to the end.
    pub trim_end: f64,
    /// Per-track loudness tweak on top of the normalised file (dB).
    pub volume_db: f64,
    pub stations: Vec<String>,
}

impl Track {
    /// Where playback starts.
    pub fn start(&self) -> f64 {
        self.trim_start.max(0.0)
    }
    /// Where playback ends (seconds into the file).
    pub fn end(&self) -> f64 {
        let full = if self.duration > 0.0 { self.duration } else { f64::MAX };
        if self.trim_end > self.start() { self.trim_end.min(full) } else { full }
    }
    /// Playing length after trims (0 when unknown).
    pub fn length(&self) -> f64 {
        if self.duration > 0.0 { (self.end() - self.start()).max(0.0) } else { 0.0 }
    }
    /// Whether the track belongs to `station` ("" / "all" = every track).
    pub fn in_station(&self, station: &str) -> bool {
        matches!(station, "" | "all" | "auto") || self.stations.iter().any(|s| s == station)
    }
}

/// The station to play: the listener's choice, or for "auto" (and no
/// choice) the night station between 22:00 and 06:00 when it has tracks,
/// else every track.
pub fn station_for(choice: &str, local_hour: u32, has_night: bool) -> String {
    match choice {
        "" | "auto" => {
            let night = local_hour >= NIGHT_FROM || local_hour < NIGHT_UNTIL;
            if night && has_night { "night".into() } else { "all".into() }
        }
        other => other.to_string(),
    }
}

/// Indexes of the tracks to play from: in the station, not hidden. Falls
/// back to every non-hidden track when the station has none.
pub fn playable(tracks: &[Track], station: &str, hidden: &[i64]) -> Vec<usize> {
    let pick = |st: &str| tracks.iter().enumerate().filter(|(_, t)| t.in_station(st) && !hidden.contains(&t.id)).map(|(i, _)| i).collect::<Vec<_>>();
    let v = pick(station);
    if v.is_empty() { pick("all") } else { v }
}

/// Volume for a track: base level (normal or ducked) x the listener's
/// volume (0..1) x the track's adjustment, kept within 0..1.
pub fn track_volume(base: f64, listener: f64, volume_db: f64) -> f64 {
    (base * listener.clamp(0.0, 1.0) * 10f64.powf(volume_db.clamp(-12.0, 6.0) / 20.0)).clamp(0.0, 1.0)
}

/// Volume `t` seconds into a fade from `from` to `to` (smoothstep).
pub fn fade_volume(from: f64, to: f64, t: f64) -> f64 {
    fade_over(from, to, t, FADE_SECONDS)
}

/// Same, over `secs`.
pub fn fade_over(from: f64, to: f64, t: f64, secs: f64) -> f64 {
    let p = if secs <= 0.0 { 1.0 } else { (t / secs).clamp(0.0, 1.0) };
    let eased = p * p * (3.0 - 2.0 * p);
    from + (to - from) * eased
}

/// Equal-power crossfade gains (outgoing, incoming) at progress 0..1.
pub fn crossfade_gains(p: f64) -> (f64, f64) {
    let p = p.clamp(0.0, 1.0) * std::f64::consts::FRAC_PI_2;
    (p.cos(), p.sin())
}

/// When the next track should start (seconds into the current file):
/// `CROSSFADE_SECONDS` before the end, or at the end with crossfade off or
/// tracks too short to overlap.
pub fn next_at(t: &Track, crossfade: bool) -> Option<f64> {
    let len = t.length();
    if len <= 0.0 {
        return None;
    }
    let overlap = if crossfade && len > CROSSFADE_SECONDS * 3.0 { CROSSFADE_SECONDS } else { 0.0 };
    Some(t.end() - overlap)
}

#[derive(Debug, Clone)]
pub struct MusicQueue {
    count: usize,
    order: Vec<usize>,
    last: Option<usize>,
    state: u64,
    /// Indexes allowed (station / hidden filter); empty = all.
    allowed: Vec<usize>,
}

impl MusicQueue {
    pub fn new(count: usize, seed: u64) -> Self {
        MusicQueue { count, order: Vec::new(), last: None, state: seed | 1, allowed: Vec::new() }
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn pool(&self) -> Vec<usize> {
        if self.allowed.is_empty() { (0..self.count).collect() } else { self.allowed.clone() }
    }

    fn reshuffle(&mut self) {
        self.order = self.pool();
        for i in (1..self.order.len()).rev() {
            let j = (self.rand() % (i as u64 + 1)) as usize;
            self.order.swap(i, j);
        }
        // The next track (taken from the end) must differ from the last one.
        if self.order.len() > 1 && self.order.last().copied() == self.last {
            let n = self.order.len();
            self.order.swap(n - 1, 0);
        }
    }

    /// Limits the queue to these indexes (a station, minus hidden tracks);
    /// takes effect from the next pick.
    pub fn restrict(&mut self, allowed: Vec<usize>) {
        if allowed != self.allowed {
            self.allowed = allowed.into_iter().filter(|i| *i < self.count).collect();
            self.order.clear();
        }
    }

    /// Index of the next track to play (None with no tracks).
    pub fn next(&mut self) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        if self.order.is_empty() {
            self.reshuffle();
        }
        let n = self.order.pop();
        self.last = n;
        n
    }

    /// Start from a specific track (resuming after a page change).
    pub fn start_at(&mut self, index: usize) {
        if index < self.count {
            self.reshuffle();
            self.order.retain(|&i| i != index);
            self.last = Some(index);
        }
    }
}

/// Radio mode: where the station is right now. Every listener runs this
/// with the same tracks and clock, so they hear the same thing. The order
/// is a fixed shuffle per station and day; the position walks through it
/// continuously. Returns (track index, seconds into that track's playing
/// part).
pub fn radio_position(tracks: &[Track], allowed: &[usize], station: &str, now_secs: f64) -> Option<(usize, f64)> {
    let mut order: Vec<usize> = allowed.iter().copied().filter(|i| tracks.get(*i).is_some_and(|t| t.length() > 0.0)).collect();
    if order.is_empty() {
        return None;
    }
    // Stable order: by id, then a seeded shuffle (seed = station + day).
    order.sort_by_key(|i| tracks[*i].id);
    let day = (now_secs / 86_400.0).floor() as u64;
    let mut seed = station.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3)) ^ day.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    for i in (1..order.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let j = (seed % (i as u64 + 1)) as usize;
        order.swap(i, j);
    }
    let total: f64 = order.iter().map(|i| tracks[*i].length()).sum();
    let mut at = now_secs.rem_euclid(86_400.0).rem_euclid(total.max(1.0));
    for i in &order {
        let len = tracks[*i].length();
        if at < len {
            return Some((*i, at));
        }
        at -= len;
    }
    Some((order[0], 0.0))
}

// ---- site radio (2026-12-08): one broadcast for every listener -----------------------------------------
//
// The server keeps what is on the air (`OnAir`): the current track, when it
// started, what comes next. Every listener (website, iPhone, Apple TV) asks
// for it and plays the same track at the same moment, so the site has one
// soundtrack. Listeners only choose their own volume / mute / crossfade.

/// How long a track holds the air: with the crossfade, the next track starts
/// `CROSSFADE_SECONDS` before this one ends (short tracks play whole).
pub fn air_slot(t: &Track) -> f64 {
    let len = t.length();
    if len <= 0.0 {
        0.0
    } else if len > CROSSFADE_SECONDS * 3.0 {
        len - CROSSFADE_SECONDS
    } else {
        len
    }
}

/// Seconds into the track's playing part a listener should be at, given
/// when it went on the air (both in ms on the server's clock).
pub fn air_position(started_ms: i64, now_ms: i64) -> f64 {
    ((now_ms - started_ms) as f64 / 1000.0).max(0.0)
}

/// How far a listener may drift from the broadcast before being moved back
/// in step (seconds).
pub const AIR_DRIFT_SECONDS: f64 = 3.0;

/// After this long with nothing advancing it (server down), the schedule
/// starts fresh instead of replaying the hours it missed.
const AIR_STALE_MS: i64 = 6 * 3600 * 1000;

/// What's on the air, kept by the server.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OnAir {
    pub current: Option<i64>,
    /// When `current` went on the air (unix ms).
    pub started_ms: i64,
    /// Coming up, in order (admin picks first, then a shuffle).
    pub upcoming: Vec<i64>,
    /// Played, newest last (at most 20).
    pub recent: Vec<i64>,
    pub seed: u64,
}

impl OnAir {
    fn rand(&mut self) -> u64 {
        if self.seed == 0 {
            self.seed = 0x9E37_79B9_7F4A_7C15;
        }
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 7;
        self.seed ^= self.seed << 17;
        self.seed
    }

    /// The next track: the queue's first one that can still play, else a
    /// fresh shuffle of `allowed` that doesn't start with what just played.
    fn pop(&mut self, slot: &dyn Fn(i64) -> f64, allowed: &[i64]) -> Option<i64> {
        self.upcoming.retain(|id| slot(*id) > 0.0);
        if self.upcoming.is_empty() {
            let mut order: Vec<i64> = allowed.iter().copied().filter(|id| slot(*id) > 0.0).collect();
            order.sort_unstable();
            order.dedup();
            for i in (1..order.len()).rev() {
                let j = (self.rand() % (i as u64 + 1)) as usize;
                order.swap(i, j);
            }
            if order.len() > 1 && order.first() == self.current.as_ref() {
                let last = order.len() - 1;
                order.swap(0, last);
            }
            self.upcoming = order;
        }
        if self.upcoming.is_empty() { None } else { Some(self.upcoming.remove(0)) }
    }

    fn put_on(&mut self, next: Option<i64>, at_ms: i64) {
        if let Some(c) = self.current {
            self.recent.push(c);
            if self.recent.len() > 20 {
                self.recent.remove(0);
            }
        }
        self.current = next;
        self.started_ms = at_ms;
    }

    /// Brings the schedule up to `now_ms`. `slot(id)` is a track's air time
    /// in seconds (0 = can't play: gone or disabled); `allowed` are the
    /// tracks the station may shuffle in. Returns true when it changed.
    pub fn advance(&mut self, slot: &dyn Fn(i64) -> f64, allowed: &[i64], now_ms: i64) -> bool {
        let before = (self.current, self.started_ms, self.upcoming.len());
        if self.current.is_some_and(|c| slot(c) <= 0.0) || now_ms - self.started_ms > AIR_STALE_MS || self.started_ms > now_ms + 60_000 {
            let n = self.pop(slot, allowed);
            self.put_on(n, now_ms);
        }
        if self.current.is_none() {
            let n = self.pop(slot, allowed);
            self.put_on(n, now_ms);
        }
        let mut guard = 0;
        while let Some(c) = self.current {
            let ends = self.started_ms + (slot(c) * 1000.0) as i64;
            if now_ms < ends || guard > 2000 {
                break;
            }
            guard += 1;
            let n = self.pop(slot, allowed);
            self.put_on(n, ends);
        }
        // Keep a couple of tracks known ahead so listeners can show Up next.
        if self.upcoming.len() < 3 {
            let cur = self.current;
            let mut more: Vec<i64> = allowed.iter().copied().filter(|id| slot(*id) > 0.0 && Some(*id) != cur && !self.upcoming.contains(id)).collect();
            more.sort_unstable();
            for i in (1..more.len()).rev() {
                let j = (self.rand() % (i as u64 + 1)) as usize;
                more.swap(i, j);
            }
            self.upcoming.extend(more);
        }
        before != (self.current, self.started_ms, self.upcoming.len())
    }

    /// When the current track hands over to the next (ms), if known.
    pub fn ends_ms(&self, slot: &dyn Fn(i64) -> f64) -> Option<i64> {
        self.current.map(|c| self.started_ms + (slot(c) * 1000.0) as i64)
    }

    /// Admin: the next track now.
    pub fn skip(&mut self, slot: &dyn Fn(i64) -> f64, allowed: &[i64], now_ms: i64) {
        let n = self.pop(slot, allowed);
        self.put_on(n, now_ms);
    }

    /// Admin: play `id` right now.
    pub fn play_now(&mut self, id: i64, now_ms: i64) {
        self.upcoming.retain(|x| *x != id);
        self.put_on(Some(id), now_ms);
    }

    /// Admin: `id` goes next.
    pub fn play_next(&mut self, id: i64) {
        self.upcoming.retain(|x| *x != id);
        self.upcoming.insert(0, id);
    }

    /// The station changed: the shuffle is rebuilt (the playing track finishes).
    pub fn reshuffle(&mut self) {
        self.upcoming.clear();
    }
}

/// Sleep timer: the volume factor `left` seconds before it ends (fades
/// over the last 60 s; 0 means stop).
pub fn sleep_factor(left: f64) -> f64 {
    if left <= 0.0 { 0.0 } else { (left / 60.0).clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: i64, d: f64, st: &[&str]) -> Track {
        Track { id, duration: d, trim_start: 0.0, trim_end: 0.0, volume_db: 0.0, stations: st.iter().map(|s| s.to_string()).collect() }
    }

    #[test]
    fn queue_covers_all_without_repeats() {
        let mut q = MusicQueue::new(5, 42);
        let mut seen: Vec<usize> = (0..5).map(|_| q.next().unwrap()).collect();
        seen.sort();
        assert_eq!(seen, vec![0, 1, 2, 3, 4]);
        let mut prev = q.next().unwrap();
        for _ in 0..50 {
            let n = q.next().unwrap();
            assert_ne!(n, prev);
            prev = n;
        }
        assert_eq!(MusicQueue::new(0, 1).next(), None);
        assert_eq!(MusicQueue::new(1, 1).next(), Some(0));
        assert!((fade_volume(0.35, 0.06, 1.0) - 0.06).abs() < 1e-9);
    }

    #[test]
    fn restricted_queue_stays_in_station() {
        let mut q = MusicQueue::new(6, 7);
        q.restrict(vec![1, 3, 5]);
        for _ in 0..30 {
            assert!([1, 3, 5].contains(&q.next().unwrap()));
        }
    }

    #[test]
    fn stations_and_playable() {
        let tr = vec![t(1, 100.0, &["night"]), t(2, 100.0, &["chill"]), t(3, 100.0, &[])];
        assert_eq!(station_for("auto", 23, true), "night");
        assert_eq!(station_for("auto", 23, false), "all");
        assert_eq!(station_for("auto", 12, true), "all");
        assert_eq!(station_for("chill", 23, true), "chill");
        assert_eq!(playable(&tr, "night", &[]), vec![0]);
        assert_eq!(playable(&tr, "all", &[3]), vec![0, 1]);
        // Empty station falls back to everything.
        assert_eq!(playable(&tr, "hype", &[]), vec![0, 1, 2]);
    }

    #[test]
    fn trims_and_crossfade_points() {
        let mut a = t(1, 200.0, &[]);
        assert_eq!(next_at(&a, true), Some(194.0));
        assert_eq!(next_at(&a, false), Some(200.0));
        a.trim_start = 10.0;
        a.trim_end = 150.0;
        assert_eq!(a.length(), 140.0);
        assert_eq!(next_at(&a, true), Some(144.0));
        assert_eq!(next_at(&t(2, 0.0, &[]), true), None);
        let (o, i) = crossfade_gains(0.5);
        assert!((o - i).abs() < 1e-9 && (o * o + i * i - 1.0).abs() < 1e-9);
        assert!((track_volume(0.35, 1.0, 0.0) - 0.35).abs() < 1e-9);
        assert!(track_volume(0.35, 0.5, -6.0) < 0.1);
    }

    #[test]
    fn on_air_walks_the_schedule() {
        let tr = vec![t(1, 100.0, &[]), t(2, 50.0, &[]), t(3, 80.0, &[])];
        let slot = |id: i64| tr.iter().find(|x| x.id == id).map(air_slot).unwrap_or(0.0);
        let all = vec![1, 2, 3];
        let mut a = OnAir { seed: 5, ..Default::default() };
        assert!(a.advance(&slot, &all, 1_000_000));
        let first = a.current.unwrap();
        assert_eq!(a.started_ms, 1_000_000);
        assert!(a.upcoming.len() >= 2);
        // Nothing changes inside the slot; the next track starts exactly at its end.
        assert!(!a.advance(&slot, &all, 1_000_000 + 10_000));
        let end = a.ends_ms(&slot).unwrap();
        assert_eq!(end, 1_000_000 + (slot(first) * 1000.0) as i64);
        a.advance(&slot, &all, end + 1);
        assert_ne!(a.current, Some(first));
        assert_eq!(a.started_ms, end);
        assert_eq!(a.recent, vec![first]);
        // Never the same track twice in a row, over many hand-overs.
        let mut prev = a.current;
        let mut t_ms = end;
        for _ in 0..200 {
            t_ms = a.ends_ms(&slot).unwrap();
            a.advance(&slot, &all, t_ms);
            assert_ne!(a.current, prev);
            prev = a.current;
        }
        // A day off the air starts fresh at "now".
        a.advance(&slot, &all, t_ms + 2 * AIR_STALE_MS);
        assert_eq!(a.started_ms, t_ms + 2 * AIR_STALE_MS);
    }

    #[test]
    fn on_air_admin_controls_and_removed_tracks() {
        let tr = vec![t(1, 100.0, &[]), t(2, 50.0, &[]), t(3, 80.0, &[])];
        let slot = |id: i64| tr.iter().find(|x| x.id == id).map(air_slot).unwrap_or(0.0);
        let all = vec![1, 2, 3];
        let mut a = OnAir::default();
        a.advance(&slot, &all, 0);
        a.play_next(3);
        assert_eq!(a.upcoming[0], 3);
        a.play_now(2, 5_000);
        assert_eq!((a.current, a.started_ms), (Some(2), 5_000));
        a.skip(&slot, &all, 6_000);
        assert_eq!((a.current, a.started_ms), (Some(3), 6_000));
        // The playing track was deleted: something else goes on at once.
        let gone = |id: i64| if id == 3 { 0.0 } else { slot(id) };
        a.advance(&gone, &[1, 2], 7_000);
        assert!(matches!(a.current, Some(1) | Some(2)));
        assert_eq!(a.started_ms, 7_000);
        // Nothing playable: off the air.
        let none = |_: i64| 0.0;
        let mut b = OnAir::default();
        b.advance(&none, &all, 0);
        assert_eq!(b.current, None);
        assert_eq!(air_slot(&t(9, 100.0, &[])), 94.0);
        assert_eq!(air_slot(&t(9, 10.0, &[])), 10.0);
        assert_eq!(air_position(1_000, 3_500), 2.5);
    }

    #[test]
    fn radio_is_the_same_for_everyone_and_moves() {
        let tr = vec![t(1, 100.0, &[]), t(2, 50.0, &[]), t(3, 80.0, &[])];
        let all = vec![0, 1, 2];
        let a = radio_position(&tr, &all, "all", 1_000_000.0).unwrap();
        let b = radio_position(&tr, &all, "all", 1_000_000.0).unwrap();
        assert_eq!(a, b);
        let later = radio_position(&tr, &all, "all", 1_000_010.0).unwrap();
        assert!(later != a);
        assert!(radio_position(&tr, &[], "all", 5.0).is_none());
        assert_eq!(sleep_factor(30.0), 0.5);
        assert_eq!(sleep_factor(0.0), 0.0);
    }
}
