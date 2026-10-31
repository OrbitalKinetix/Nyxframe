//! Playback rules shared by every player: where to resume, when to save
//! progress, and when a video counts as finished.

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
    }
}
