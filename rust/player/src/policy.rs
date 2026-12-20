//! Playback rules shared by every player: where to resume, when to save
//! progress, when a video counts as finished, speed steps, frame steps,
//! A-B repeat and skip lengths.

/// Resume at `saved` unless it's in the first few seconds or the last
/// stretch (then start from the top).
pub fn resume_position(saved: f64, duration: f64) -> f64 {
    if !saved.is_finite() || saved < 5.0 {
        return 0.0;
    }
    if duration > 0.0 && (saved > duration - 10.0 || saved / duration > 0.95) {
        return 0.0;
    }
    saved
}

/// Save progress when it moved at least this far since the last save.
pub const SAVE_EVERY_SECONDS: f64 = 10.0;

pub fn should_save(position: f64, last_saved: f64, playing: bool) -> bool {
    position.is_finite() && (!playing || (position - last_saved).abs() >= SAVE_EVERY_SECONDS)
}

/// True once there's nothing worth resuming (credits, last seconds).
pub fn finished(position: f64, duration: f64) -> bool {
    duration > 0.0 && (position >= duration - 10.0 || position / duration >= 0.95)
}

/// "1:05", "1:02:03".
pub fn format_time(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0) as u64 } else { 0 };
    let (h, m, s) = (s / 3600, (s / 60) % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// Playback speeds the speed menu and the < / > keys step through.
pub const SPEEDS: &[f64] = &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0];

/// The speed one step up (`dir` > 0) or down from `current`. A speed not
/// on the list snaps to the nearest step in that direction.
pub fn step_speed(current: f64, dir: i32) -> f64 {
    let cur = if current.is_finite() && current > 0.0 { current } else { 1.0 };
    if dir > 0 {
        SPEEDS.iter().copied().find(|s| *s > cur + 1e-6).unwrap_or(SPEEDS[SPEEDS.len() - 1])
    } else if dir < 0 {
        SPEEDS.iter().rev().copied().find(|s| *s < cur - 1e-6).unwrap_or(SPEEDS[0])
    } else {
        cur
    }
}

/// A fine speed step (0.05×) within 0.25-4×, rounded to two places.
pub fn fine_speed(current: f64, dir: i32) -> f64 {
    let cur = if current.is_finite() && current > 0.0 { current } else { 1.0 };
    let next = cur + 0.05 * dir.signum() as f64;
    ((next.clamp(0.25, 4.0)) * 100.0).round() / 100.0
}

/// Speed while a key or finger is held down on the video.
pub const HOLD_SPEED: f64 = 2.0;

/// One frame at `fps` (a 30 fps guess when the rate is unknown).
pub fn frame_seconds(fps: f64) -> f64 {
    if fps.is_finite() && (5.0..=240.0).contains(&fps) { 1.0 / fps } else { 1.0 / 30.0 }
}

/// Frames per second from the decoder's frame count over the time played,
/// rounded to the usual rates (23.976, 24, 25, 29.97, 30, 50, 59.94, 60).
pub fn estimate_fps(frames: f64, seconds: f64) -> f64 {
    if !(frames > 10.0 && seconds > 0.5) {
        return 0.0;
    }
    let raw = frames / seconds;
    const RATES: &[f64] = &[23.976, 24.0, 25.0, 29.97, 30.0, 48.0, 50.0, 59.94, 60.0, 120.0];
    RATES.iter().copied().min_by(|a, b| (a - raw).abs().total_cmp(&(b - raw).abs())).filter(|r| (r - raw).abs() / r < 0.08).unwrap_or(raw)
}

/// A-B repeat: where to jump back to when the playhead passed `b`, if a
/// loop from `a` to `b` is set. Loops shorter than half a second are off.
pub fn ab_jump(position: f64, a: f64, b: f64) -> Option<f64> {
    (a.is_finite() && b.is_finite() && b - a >= 0.5 && position >= b).then_some(a)
}

/// Skip length for a double tap or arrow key: grows by 10 s for every
/// quick repeat (10, 20, 30 ...), up to a minute.
pub fn skip_amount(repeats: u32) -> f64 {
    (10.0 * (repeats.min(5) as f64 + 1.0)).min(60.0)
}

/// What a player should do about a stall (apps that play one fixed quality,
/// like the Apple TV's per-quality master, have no adaptive step-down of
/// their own: a link slower than the stream just stalls again and again).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallAction {
    /// Give the player time; it usually recovers on its own.
    Wait,
    /// Reload the same quality at the same position (a stuck segment
    /// request or a dead connection, not a slow link).
    Reload,
    /// Switch to the next smaller quality at the same position.
    StepDown,
}

/// The player's recent history, as `stall_action` reads it.
#[derive(Debug, Clone, Copy, Default)]
pub struct StallState {
    /// How long the current stall has lasted (0 = playing).
    pub stalled_for: f64,
    /// Stalls that began in the last 60 s, this one included.
    pub stalls_last_minute: u32,
    /// Measured download speed (bits/s), 0 when unknown.
    pub observed_bps: f64,
    /// What the current quality needs (bits/s), 0 when unknown.
    pub needed_bps: f64,
    /// Seconds since the quality last changed (or the video started).
    pub since_switch: f64,
    /// Reloads already made during this stall streak.
    pub reloads: u32,
    /// Whether a smaller quality exists.
    pub can_step_down: bool,
}

/// Seconds a stall may last before the player is reloaded.
pub const STALL_RELOAD_AFTER: f64 = 15.0;
/// Short stalls in a minute that mean the link can't carry this quality.
pub const STALLS_PER_MINUTE_LIMIT: u32 = 3;

/// Decide what to do about a stall. Stepping down needs a reason (the link
/// measured too slow, or stalls keep coming), and waits a little after the
/// last switch so one slow start after a change doesn't cascade to 144p.
/// A long stall on a link that is fast enough is a stuck request: reload,
/// twice at most, then step down anyway.
pub fn stall_action(s: StallState) -> StallAction {
    if s.stalled_for <= 0.0 {
        return StallAction::Wait;
    }
    let settled = s.since_switch >= 12.0;
    let too_slow = s.observed_bps > 0.0 && s.needed_bps > 0.0 && s.observed_bps < s.needed_bps * 1.15;
    let choppy = s.stalls_last_minute >= STALLS_PER_MINUTE_LIMIT;
    if s.can_step_down && settled && (choppy || (too_slow && s.stalled_for >= 4.0)) {
        return StallAction::StepDown;
    }
    if s.stalled_for >= STALL_RELOAD_AFTER {
        if s.reloads >= 2 && s.can_step_down {
            return StallAction::StepDown;
        }
        return StallAction::Reload;
    }
    StallAction::Wait
}

/// Named sizes, largest first.
pub const QUALITY_LADDER: &[&str] = &["2160p", "1440p", "1080p", "720p", "480p", "360p", "144p"];

/// The next smaller quality among `available` (names like "720p"; "original"
/// and anything unnamed count as the largest), or None at the bottom.
pub fn step_down_quality(current: &str, available: &[String]) -> Option<String> {
    let rank = |q: &str| QUALITY_LADDER.iter().position(|l| *l == q);
    let cur = rank(current).unwrap_or(0);
    let mut lower: Vec<(usize, &String)> = available.iter().filter_map(|q| rank(q).map(|r| (r, q))).filter(|(r, _)| *r > cur).collect();
    lower.sort_by_key(|(r, _)| *r);
    lower.first().map(|(_, q)| (*q).clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(stalled_for: f64, stalls: u32, obs: f64, need: f64, since: f64, reloads: u32, down: bool) -> StallState {
        StallState { stalled_for, stalls_last_minute: stalls, observed_bps: obs, needed_bps: need, since_switch: since, reloads, can_step_down: down }
    }

    #[test]
    fn stalls_wait_reload_or_step_down() {
        use StallAction::*;
        // Playing, or a short stall on a fast link: wait.
        assert_eq!(stall_action(st(0.0, 0, 0.0, 0.0, 60.0, 0, true)), Wait);
        assert_eq!(stall_action(st(3.0, 1, 20e6, 5e6, 60.0, 0, true)), Wait);
        // The link measures slower than the stream: step down after 4 s.
        assert_eq!(stall_action(st(2.0, 1, 3e6, 5e6, 60.0, 0, true)), Wait);
        assert_eq!(stall_action(st(4.0, 1, 3e6, 5e6, 60.0, 0, true)), StepDown);
        // ...but not right after a switch.
        assert_eq!(stall_action(st(6.0, 1, 3e6, 5e6, 5.0, 0, true)), Wait);
        // Stalls keep coming: step down.
        assert_eq!(stall_action(st(1.0, 3, 0.0, 0.0, 60.0, 0, true)), StepDown);
        // Long stall on a fast link: reload, twice, then step down.
        assert_eq!(stall_action(st(15.0, 1, 20e6, 5e6, 60.0, 0, true)), Reload);
        assert_eq!(stall_action(st(15.0, 1, 20e6, 5e6, 60.0, 2, true)), StepDown);
        // Nothing smaller: only reloads.
        assert_eq!(stall_action(st(15.0, 4, 1e6, 5e6, 60.0, 5, false)), Reload);
        assert_eq!(stall_action(st(5.0, 4, 1e6, 5e6, 60.0, 0, false)), Wait);
    }

    #[test]
    fn steps_down_one_size_among_what_exists() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(step_down_quality("1080p", &v(&["1080p", "720p", "480p"])).as_deref(), Some("720p"));
        assert_eq!(step_down_quality("1080p", &v(&["1080p", "480p"])).as_deref(), Some("480p"));
        assert_eq!(step_down_quality("original", &v(&["720p", "360p"])).as_deref(), Some("720p"));
        assert_eq!(step_down_quality("144p", &v(&["720p", "144p"])), None);
        assert_eq!(step_down_quality("480p", &v(&[])), None);
    }

    #[test]
    fn rules() {
        assert_eq!(resume_position(3.0, 100.0), 0.0);
        assert_eq!(resume_position(50.0, 100.0), 50.0);
        assert_eq!(resume_position(96.0, 100.0), 0.0);
        assert!(finished(95.5, 100.0));
        assert_eq!(format_time(65.0), "1:05");
        assert_eq!(format_time(3723.0), "1:02:03");
        assert!(should_save(30.0, 15.0, true));
        assert!(!should_save(20.0, 15.0, true));
        assert_eq!(step_speed(1.0, 1), 1.25);
        assert_eq!(step_speed(1.0, -1), 0.75);
        assert_eq!(step_speed(4.0, 1), 4.0);
        assert_eq!(step_speed(0.25, -1), 0.25);
        assert_eq!(step_speed(1.1, 1), 1.25);
        assert_eq!(step_speed(1.1, -1), 1.0);
        assert_eq!(estimate_fps(299.0, 10.0), 29.97);
        assert_eq!(estimate_fps(600.0, 10.0), 60.0);
        assert_eq!(estimate_fps(5.0, 10.0), 0.0);
        assert!((frame_seconds(0.0) - 1.0 / 30.0).abs() < 1e-9);
        assert_eq!(ab_jump(10.0, 2.0, 9.0), Some(2.0));
        assert_eq!(ab_jump(5.0, 2.0, 9.0), None);
        assert_eq!(ab_jump(10.0, 2.0, 2.2), None);
        assert_eq!(skip_amount(0), 10.0);
        assert_eq!(skip_amount(9), 60.0);
    }
}

#[cfg(test)]
mod fine_tests {
    #[test]
    fn fine_steps_stay_in_range() {
        assert_eq!(super::fine_speed(1.0, 1), 1.05);
        assert_eq!(super::fine_speed(0.25, -1), 0.25);
        assert_eq!(super::fine_speed(4.0, 1), 4.0);
        assert_eq!(super::step_speed(3.0, 1), 4.0);
    }
}
