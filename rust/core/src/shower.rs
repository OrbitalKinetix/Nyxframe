//! Comment shower for the apps: the post's comments drifting across the
//! video in full screen. The schedule is `nyxframe_player::shower` (the
//! website's too); the apps only draw what `tick` returns.

use nyxframe_player::shower::{FLIGHT_SECONDS, LANES, Shower};
use std::sync::{Arc, Mutex};

#[derive(uniffi::Record, Clone, Debug)]
pub struct ShowerComment {
    pub text: String,
    pub author: String,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ShowerFlight {
    pub text: String,
    pub author: String,
    /// Row from the top, 0 to `shower_lanes() - 1`.
    pub lane: u32,
}

#[derive(uniffi::Object)]
pub struct CommentShower(Mutex<Shower>);

#[uniffi::export]
impl CommentShower {
    /// `comments` in the order they take turns (the post's own first).
    #[uniffi::constructor]
    pub fn new(comments: Vec<ShowerComment>) -> Arc<Self> {
        Arc::new(CommentShower(Mutex::new(Shower::new(comments.into_iter().map(|c| (c.text, c.author)).collect()))))
    }

    pub fn is_empty(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
    }

    /// Call with the playback position (at least once a second); returns
    /// the comments that start flying now.
    pub fn tick(&self, position: f64, playing: bool) -> Vec<ShowerFlight> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tick(position, playing)
            .into_iter()
            .map(|f| ShowerFlight { text: f.text, author: f.author, lane: f.lane })
            .collect()
    }
}

/// Seconds one comment takes to cross the screen.
#[uniffi::export]
pub fn shower_flight_seconds() -> f64 {
    FLIGHT_SECONDS
}

/// Rows comments fly on.
#[uniffi::export]
pub fn shower_lanes() -> u32 {
    LANES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flights_come_from_the_shared_schedule() {
        let s = CommentShower::new(vec![ShowerComment { text: "0:05 here".into(), author: "a".into() }]);
        assert!(!s.is_empty());
        let mut got = vec![];
        for i in 0..20 {
            got.extend(s.tick(i as f64 * 0.5, true));
        }
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, "0:05 here");
    }
}
