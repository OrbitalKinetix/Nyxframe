//! Replay heatmap: which parts of a video people actually watch (and watch
//! again). Each viewing session marks the slices of the video it played; the
//! server adds sessions together; the player draws the result as a glow
//! above the seek bar.
//!
//! A video is cut into [`BINS`] equal slices whatever its length. A session
//! counts a slice at most [`MAX_PER_SESSION`] times, so one person looping a
//! part can't paint the whole map.

/// Slices per video.
pub const BINS: usize = 100;
/// Most times one session may count the same slice.
pub const MAX_PER_SESSION: u8 = 3;
/// Sessions needed before a map is shown (fewer is just one person's taste).
pub const MIN_SESSIONS: i64 = 3;

/// Follows one viewing session on the client.
#[derive(Debug, Clone)]
pub struct Tracker {
    bins: [u8; BINS],
    /// Slice last counted, so playing through it counts once per pass.
    last_bin: Option<usize>,
    /// Position at the previous tick.
    last_pos: Option<f64>,
    played: f64,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker { bins: [0; BINS], last_bin: None, last_pos: None, played: 0.0 }
    }
}

/// The slice a position falls in.
pub fn bin_of(position: f64, duration: f64) -> Option<usize> {
    if !(duration.is_finite() && duration > 0.0 && position.is_finite() && position >= 0.0) {
        return None;
    }
    Some((((position / duration) * BINS as f64) as usize).min(BINS - 1))
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Called a few times a second while the page is open. Only playback
    /// counts: a jump (seek) or a pause just moves the cursor.
    pub fn tick(&mut self, position: f64, duration: f64, playing: bool) {
        let Some(bin) = bin_of(position, duration) else { return };
        let continuous = self.last_pos.is_some_and(|p| position >= p && position - p < 2.5);
        if playing && continuous {
            self.played += position - self.last_pos.unwrap_or(position);
            // Every slice between the last one and this one was played.
            let from = self.last_bin.or_else(|| self.last_pos.and_then(|p| bin_of(p, duration))).filter(|b| *b <= bin).unwrap_or(bin);
            for b in from..=bin {
                if Some(b) != self.last_bin {
                    self.bins[b] = self.bins[b].saturating_add(1).min(MAX_PER_SESSION);
                }
            }
            self.last_bin = Some(bin);
        } else if !continuous {
            // A seek: the next pass through this slice counts again.
            self.last_bin = None;
        }
        self.last_pos = Some(position);
    }

    /// Seconds actually played this session.
    pub fn played(&self) -> f64 {
        self.played
    }

    /// True once there is something worth sending (5+ seconds played).
    pub fn worth_sending(&self) -> bool {
        self.played >= 5.0 && self.bins.iter().any(|b| *b > 0)
    }

    /// The session's counts; the tracker starts over (a long session sends
    /// in parts).
    pub fn take(&mut self) -> Vec<u8> {
        let out = self.bins.to_vec();
        self.bins = [0; BINS];
        self.played = 0.0;
        out
    }
}

/// A session's counts as the server accepts them: exactly [`BINS`] values,
/// each at most [`MAX_PER_SESSION`], not all zero.
pub fn sanitize(bins: &[i64]) -> Option<Vec<i64>> {
    if bins.len() != BINS {
        return None;
    }
    let out: Vec<i64> = bins.iter().map(|b| (*b).clamp(0, MAX_PER_SESSION as i64)).collect();
    out.iter().any(|b| *b > 0).then_some(out)
}

/// Totals turned into 0..=1 heights for drawing, lightly smoothed. `None`
/// until enough sessions came in.
pub fn normalize(totals: &[i64], sessions: i64) -> Option<Vec<f32>> {
    if sessions < MIN_SESSIONS || totals.len() != BINS {
        return None;
    }
    let smooth: Vec<f64> = (0..BINS)
        .map(|i| {
            let get = |j: isize| totals.get(j.clamp(0, BINS as isize - 1) as usize).copied().unwrap_or(0).max(0) as f64;
            let i = i as isize;
            (get(i - 1) + 2.0 * get(i) + get(i + 1)) / 4.0
        })
        .collect();
    let max = smooth.iter().cloned().fold(0.0, f64::max);
    if max <= 0.0 {
        return None;
    }
    Some(smooth.iter().map(|v| ((v / max) as f32 * 1000.0).round() / 1000.0).collect())
}

/// The slice watched most (the "most replayed" label), if one stands out:
/// at least 1.5x the median.
pub fn peak(values: &[f32]) -> Option<usize> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    let (i, v) = values.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))?;
    (*v > 0.0 && *v >= median * 1.5).then_some(i)
}

/// An SVG path (filled area) for `values` in a `width` x `height` box,
/// drawn as a smooth curve through the middle of each slice.
pub fn svg_path(values: &[f32], width: f64, height: f64) -> String {
    if values.is_empty() || width <= 0.0 || height <= 0.0 {
        return String::new();
    }
    let n = values.len() as f64;
    let pts: Vec<(f64, f64)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| ((i as f64 + 0.5) / n * width, height - (*v as f64).clamp(0.0, 1.0) * height * 0.92))
        .collect();
    let r = |v: f64| (v * 10.0).round() / 10.0;
    let mut d = format!("M0 {}L0 {}", r(height), r(pts[0].1));
    d.push_str(&format!("L{} {}", r(pts[0].0), r(pts[0].1)));
    for w in pts.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        let mx = (x0 + x1) / 2.0;
        d.push_str(&format!("C{} {} {} {} {} {}", r(mx), r(y0), r(mx), r(y1), r(x1), r(y1)));
    }
    let last = pts[pts.len() - 1];
    d.push_str(&format!("L{} {}L{} {}Z", r(width), r(last.1), r(width), r(height)));
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_through_counts_each_slice_once() {
        let mut t = Tracker::new();
        let d = 100.0; // 1 s per slice
        let mut p = 0.0;
        while p < 10.0 {
            t.tick(p, d, true);
            p += 0.25;
        }
        let bins = t.take();
        assert!(bins[..10].iter().all(|b| *b == 1), "{:?}", &bins[..12]);
        assert!(bins[10..].iter().all(|b| *b == 0));
    }

    #[test]
    fn seeking_and_pausing_count_nothing() {
        let mut t = Tracker::new();
        t.tick(0.0, 100.0, true);
        t.tick(50.0, 100.0, true); // a jump
        t.tick(60.0, 100.0, false); // paused
        assert!(!t.worth_sending());
        assert_eq!(t.take().iter().map(|b| *b as u32).sum::<u32>(), 0);
    }

    #[test]
    fn replays_count_up_to_the_cap() {
        let mut t = Tracker::new();
        for _ in 0..6 {
            t.tick(20.0, 100.0, true);
            t.tick(20.5, 100.0, true);
            t.tick(21.2, 100.0, true);
            t.tick(5.0, 100.0, true); // jump back
        }
        let bins = t.take();
        assert_eq!(bins[20], MAX_PER_SESSION);
        assert_eq!(bins[21], MAX_PER_SESSION);
    }

    #[test]
    fn skipped_slices_between_ticks_are_filled() {
        let mut t = Tracker::new();
        t.tick(0.0, 1000.0, true); // 10 s per slice
        t.tick(2.0, 1000.0, true);
        assert_eq!(t.take()[0], 1);
        let mut t = Tracker::new();
        t.tick(9.0, 10.0, true); // 0.1 s per slice: one tick spans many
        t.tick(10.0, 10.0, true);
        let bins = t.take();
        assert!(bins[90..].iter().all(|b| *b == 1), "{:?}", &bins[88..]);
    }

    #[test]
    fn sanitize_rejects_bad_input() {
        assert!(sanitize(&[1; 5]).is_none());
        assert!(sanitize(&[0; BINS]).is_none());
        let s = sanitize(&[9; BINS]).unwrap();
        assert!(s.iter().all(|v| *v == MAX_PER_SESSION as i64));
    }

    #[test]
    fn normalize_needs_sessions_and_scales_to_one() {
        let mut totals = vec![1i64; BINS];
        totals[40] = 30;
        assert!(normalize(&totals, 2).is_none());
        let v = normalize(&totals, 5).unwrap();
        assert_eq!(v.len(), BINS);
        assert!((v[40] - 1.0).abs() < 1e-6);
        assert!(v[0] < 0.1);
        assert_eq!(peak(&v), Some(40));
        assert_eq!(peak(&vec![0.5; BINS]), None);
    }

    #[test]
    fn path_is_closed_and_in_the_box() {
        let d = svg_path(&[0.0, 1.0, 0.5], 300.0, 40.0);
        assert!(d.starts_with("M0 40") && d.ends_with('Z'), "{d}");
        assert!(d.contains("150 3.2"), "{d}");
    }
}
