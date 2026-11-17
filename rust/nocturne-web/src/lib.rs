//! Nyxframe's Nocturne features, browser side, in Rust.
//!
//! Compiled to WebAssembly (`build.sh`) and loaded with wasm-bindgen's
//! generated loader — the only JavaScript involved. Two entry points:
//!
//! - [`boot`]: called once by a page; wires whatever the page has (share
//!   menu, comment "Now" button, watch party, Night Gallery, constellation
//!   map, look-alike deletes).
//! - [`player::Player`]: built by the website's video player; adds the
//!   replay heatmap, comment moments, scene strip, clip loop and clip maker.
//!
//! The decisions themselves (heatmap counting, party drift correction,
//! clip ranges, moment grouping, scene cuts) live in `nyxframe-player`,
//! shared with the server and the apps.

mod dom;
mod gallery;
mod page;
mod party;
pub mod player;

use wasm_bindgen::prelude::*;

pub use player::Player;

/// Wires the current page. Safe to call on any page.
#[wasm_bindgen]
pub fn boot() {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    page::start();
    party::start();
    gallery::start();
}
