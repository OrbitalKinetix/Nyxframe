//! Background music: a shuffled queue that never plays the same track twice
//! in a row (even across reshuffles), and the volume rules the apps and the
//! website share (normal level, ducked under videos, fade timing).

pub const NORMAL_VOLUME: f64 = 0.35;
pub const DUCK_VOLUME: f64 = 0.06;
pub const FADE_SECONDS: f64 = 0.4;

#[derive(Debug, Clone)]
pub struct MusicQueue {
    count: usize,
    order: Vec<usize>,
    last: Option<usize>,
    state: u64,
}

impl MusicQueue {
    pub fn new(count: usize, seed: u64) -> Self {
        MusicQueue { count, order: Vec::new(), last: None, state: seed | 1 }
    }

    fn rand(&mut self) -> u64 {
        // xorshift64*
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn reshuffle(&mut self) {
        self.order = (0..self.count).collect();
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

/// Volume `t` seconds into a fade from `from` to `to`.
pub fn fade_volume(from: f64, to: f64, t: f64) -> f64 {
    let p = (t / FADE_SECONDS).clamp(0.0, 1.0);
    let eased = p * p * (3.0 - 2.0 * p);
    from + (to - from) * eased
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
