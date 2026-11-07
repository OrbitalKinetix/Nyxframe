//! Adaptive quality: which rendition to fetch next.
//!
//! Bandwidth is a pair of exponentially-weighted averages of measured
//! segment throughput (a fast one that reacts to drops and a slow one that
//! damps spikes; the lower wins). The pick is the best rendition that fits
//! in a safety margin of that, nudged by the buffer: drop a level when the
//! buffer is nearly empty, and only climb once there's a comfortable lead.

#[derive(Debug, Clone)]
pub struct Abr {
    fast: Ewma,
    slow: Ewma,
    /// Bandwidths of the renditions, in bits per second, lowest first is
    /// not assumed.
    ladder: Vec<u64>,
    current: Option<usize>,
}

#[derive(Debug, Clone)]
struct Ewma {
    alpha: f64,
    estimate: f64,
    weight: f64,
}

impl Ewma {
    fn new(half_life: f64) -> Self {
        Ewma { alpha: (0.5f64.ln() / half_life).exp(), estimate: 0.0, weight: 0.0 }
    }
    fn sample(&mut self, weight: f64, value: f64) {
        let adj = self.alpha.powf(weight);
        self.estimate = value * (1.0 - adj) + adj * self.estimate;
        self.weight += weight;
    }
    fn get(&self) -> f64 {
        let zero = 1.0 - self.alpha.powf(self.weight);
        if zero > 0.0 { self.estimate / zero } else { self.estimate }
    }
}

/// Below this much buffered video, step down one level.
pub const PANIC_BUFFER: f64 = 4.0;
/// Need this much buffered before stepping up.
pub const CLIMB_BUFFER: f64 = 8.0;

impl Abr {
    pub fn new(ladder: Vec<u64>) -> Self {
        Abr { fast: Ewma::new(3.0), slow: Ewma::new(9.0), ladder, current: None }
    }

    /// Record a finished download: `bytes` in `seconds` of wall time.
    pub fn sample(&mut self, bytes: u64, seconds: f64) {
        if bytes < 16_000 || seconds <= 0.0 {
            return;
        }
        let seconds = seconds.max(0.01);
        let bps = bytes as f64 * 8.0 / seconds;
        self.fast.sample(seconds, bps);
        self.slow.sample(seconds, bps);
    }

    /// Estimated bandwidth in bits per second (None until measured).
    pub fn estimate(&self) -> Option<f64> {
        if self.fast.weight == 0.0 { None } else { Some(self.fast.get().min(self.slow.get())) }
    }

    /// The rendition to fetch next, given seconds buffered ahead.
    pub fn choose(&mut self, buffered: f64, start_guess_bps: f64) -> usize {
        if self.ladder.is_empty() {
            return 0;
        }
        let estimate = self.estimate().unwrap_or(start_guess_bps);
        let mut order: Vec<usize> = (0..self.ladder.len()).collect();
        order.sort_by_key(|&i| self.ladder[i]);
        let fits = |margin: f64| order.iter().rev().copied().find(|&i| self.ladder[i] as f64 <= estimate * margin).unwrap_or(order[0]);
        let mut pick = fits(if buffered > CLIMB_BUFFER { 0.85 } else { 0.7 });
        if let Some(cur) = self.current {
            let rank = |i: usize| order.iter().position(|&o| o == i).unwrap_or(0);
            if rank(pick) > rank(cur) && buffered < CLIMB_BUFFER {
                pick = cur; // not enough lead to risk a bigger download
            }
            // Only once something has been measured: at startup the buffer
            // is empty because nothing has loaded yet, not because the
            // connection is struggling.
            // A thin buffer alone isn't a reason to drop (it is thin at every
            // start and after every seek); drop when the measured speed also
            // can't keep up with the current rendition.
            let behind = self.estimate().is_some_and(|e| e < self.ladder[cur] as f64);
            if buffered < PANIC_BUFFER && behind && rank(pick) >= rank(cur) && rank(cur) > 0 {
                pick = order[rank(cur) - 1];
            }
        }
        self.current = Some(pick);
        pick
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_by_bandwidth_and_buffer() {
        let mut a = Abr::new(vec![8_000_000, 5_000_000, 2_800_000, 1_000_000, 200_000]);
        assert_eq!(a.choose(0.0, 1_500_000.0), 3); // 1 Mb/s fits 1.5 Mb/s * 0.7
        for _ in 0..6 {
            a.sample(4_000_000, 1.0); // 32 Mb/s
        }
        assert_eq!(a.choose(6.0, 0.0), 3, "stays put while the buffer is thin");
        assert_eq!(a.choose(20.0, 0.0), 0, "climbs with a big lead");
        for _ in 0..20 {
            a.sample(100_000, 1.0); // 0.8 Mb/s
        }
        assert_eq!(a.choose(1.0, 0.0), 4);
    }
}
