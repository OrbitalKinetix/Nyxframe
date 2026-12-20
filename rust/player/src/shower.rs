//! Comment shower: the post's comments drifting across the video in full
//! screen, see-through. One schedule for the website and the Apple TV.
//!
//! A comment that names a moment ("2:14 this part") flies by at that
//! moment; the rest take turns, one every few seconds of playback (never
//! while paused). Seeking back lets the timed ones come round again.

use crate::text::{Piece, pieces};

/// Seconds of playback between two untimed comments.
pub const GAP_SECONDS: f64 = 6.0;
/// The longest comment shown (longer ones are cut with "…").
pub const MAX_CHARS: usize = 120;
/// Comments kept (the rest are ignored).
pub const MAX_COMMENTS: usize = 300;
/// Seconds one comment takes to cross the screen.
pub const FLIGHT_SECONDS: f64 = 11.0;
/// Rows comments fly on (the UI spreads them over the top two thirds).
pub const LANES: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Flight {
    pub text: String,
    pub author: String,
    /// Which row (0 = top).
    pub lane: u32,
}

#[derive(Debug, Clone)]
struct Item {
    at: Option<f64>,
    text: String,
    author: String,
}

#[derive(Debug, Clone, Default)]
pub struct Shower {
    items: Vec<Item>,
    /// Untimed comments in turn: the next one's index among them.
    next: usize,
    untimed: Vec<usize>,
    last_t: Option<f64>,
    since_untimed: f64,
    lane: u32,
}

/// The comment cut to `MAX_CHARS` on a character boundary, on one line.
pub fn tidy(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= MAX_CHARS {
        return one;
    }
    let mut s: String = one.chars().take(MAX_CHARS - 1).collect();
    s.push('…');
    s
}

/// The first moment a comment names, if any.
pub fn moment(text: &str) -> Option<f64> {
    pieces(text).into_iter().find_map(|p| match p {
        Piece::Stamp { seconds, .. } => Some(seconds),
        _ => None,
    })
}

impl Shower {
    /// `comments`: (text, author), in the order they should take turns.
    pub fn new(comments: Vec<(String, String)>) -> Self {
        let items: Vec<Item> = comments
            .into_iter()
            .filter(|(t, _)| !t.trim().is_empty())
            .take(MAX_COMMENTS)
            .map(|(t, a)| Item { at: moment(&t), text: tidy(&t), author: a })
            .collect();
        let untimed = items.iter().enumerate().filter(|(_, i)| i.at.is_none()).map(|(n, _)| n).collect();
        Shower { items, untimed, since_untimed: GAP_SECONDS - 1.5, ..Default::default() }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn fly(&mut self, i: usize) -> Flight {
        let it = &self.items[i];
        let f = Flight { text: it.text.clone(), author: it.author.clone(), lane: self.lane };
        self.lane = (self.lane + 2) % LANES; // 0, 2, 4, 1, 3: neighbours never share a row
        f
    }

    /// Call a few times a second with the playback position; `playing`
    /// false while paused or buffering. Returns what starts flying now.
    pub fn tick(&mut self, t: f64, playing: bool) -> Vec<Flight> {
        let mut out = Vec::new();
        let last = self.last_t.replace(t);
        let Some(last) = last else { return out };
        let step = t - last;
        // A seek (either way) or a pause: nothing is owed for the jump.
        if !playing || !(0.0..=2.0).contains(&step) {
            return out;
        }
        let timed: Vec<usize> = self.items.iter().enumerate().filter(|(_, i)| i.at.is_some_and(|a| a > last && a <= t)).map(|(n, _)| n).take(3).collect();
        for i in timed {
            out.push(self.fly(i));
        }
        self.since_untimed += step;
        if out.is_empty() && self.since_untimed >= GAP_SECONDS && !self.untimed.is_empty() {
            self.since_untimed = 0.0;
            let i = self.untimed[self.next % self.untimed.len()];
            self.next += 1;
            out.push(self.fly(i));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(t: &str) -> (String, String) {
        (t.to_string(), "someone".to_string())
    }

    #[test]
    fn timed_comments_fly_at_their_moment() {
        let mut s = Shower::new(vec![c("great"), c("2:14 this part"), c("lol")]);
        let mut got = vec![];
        let mut t = 130.0;
        s.tick(t, true);
        while t < 140.0 {
            t += 0.25;
            for f in s.tick(t, true) {
                got.push((t, f.text));
            }
        }
        assert!(got.iter().any(|(at, txt)| txt == "2:14 this part" && (134.0..=134.25).contains(at)), "{got:?}");
    }

    #[test]
    fn untimed_take_turns_and_wait_while_paused() {
        let mut s = Shower::new(vec![c("a"), c("b")]);
        let mut seen = vec![];
        let mut t = 0.0;
        s.tick(t, true);
        for _ in 0..100 {
            t += 0.25;
            seen.extend(s.tick(t, true).into_iter().map(|f| f.text));
        }
        assert_eq!(seen.len(), 4, "25 s of playback at one every 6 s: {seen:?}");
        assert_eq!(seen[..2], ["a".to_string(), "b".to_string()]);
        // Paused: nothing, however long.
        for _ in 0..100 {
            assert!(s.tick(t, false).is_empty());
        }
    }

    #[test]
    fn seeking_owes_nothing_and_lanes_differ() {
        let mut s = Shower::new(vec![c("0:30 x"), c("0:31 y"), c("0:32 z")]);
        s.tick(0.0, true);
        assert!(s.tick(600.0, true).is_empty(), "a seek forward doesn't fire everything in between");
        s.tick(29.9, true);
        let mut lanes = vec![];
        let mut t = 29.9;
        while t < 33.0 {
            t += 0.25;
            lanes.extend(s.tick(t, true).into_iter().map(|f| f.lane));
        }
        assert_eq!(lanes.len(), 3);
        assert!(lanes[0] != lanes[1] && lanes[1] != lanes[2]);
    }

    #[test]
    fn long_comments_are_cut_on_a_character() {
        let long = "é".repeat(400);
        let t = tidy(&long);
        assert_eq!(t.chars().count(), MAX_CHARS);
        assert!(t.ends_with('…'));
        assert_eq!(tidy("a\n\n b"), "a b");
    }
}
