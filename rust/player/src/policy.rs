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
pub const SPEEDS: &[f64] = &[0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0];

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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(step_speed(3.0, 1), 3.0);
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
