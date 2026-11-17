//! Nyxframe's whole browser side, in Rust.
//!
//! Compiled to WebAssembly (`build.sh`) and loaded on every page by a
//! one-line loader (wasm-bindgen's generated JS instantiates it — the only
//! JavaScript on the site besides the push service worker). `boot()` wires
//! whatever the page has:
//!
//! | Module | What |
//! | --- | --- |
//! | `select` | custom dropdowns + typed suggestions |
//! | `site` | shell: menus, likes, comments, sign in, prefetch, previews, hero, music start |
//! | `jump` | quick jump (Ctrl/Cmd+K) |
//! | `app` (+ `messages`, `playlists`, `upload`, `studio`, `settings`, `admin`) | the app pages |
//! | `ui` (+ `engine`, `stream`, `addons`) | the video player |
//! | `music` | background music |
//! | `page`, `party`, `gallery` | share menu, constellation, watch parties, Night Gallery |
//!
//! Decisions (streaming, quality, transmux, chapters, heatmap, party sync,
//! clip ranges, form rules, looks) live in `nyxframe-player` and
//! `nyxframe-forms`, shared with the server and the apps.

mod addons;
mod admin;
mod app;
mod dom;
mod engine;
mod gallery;
mod jump;
mod messages;
mod music;
mod page;
mod party;
mod playlists;
mod select;
mod settings;
mod site;
mod stream;
mod studio;
mod ui;
mod upload;
mod util;

use wasm_bindgen::prelude::*;

/// Wires the current page (once).
#[wasm_bindgen]
pub fn boot() {
    thread_local! { static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let body = dom::doc().body();
    let has = |c: &str| body.as_ref().is_some_and(|b| b.class_list().contains(c));
    if has("embed") {
        // An embedded player: just the player.
        ui::start();
        return;
    }
    if has("nightgallery") {
        dom::spawn(music::start());
        gallery::start();
        return;
    }
    select::start();
    site::start();
    jump::start();
    app::start();
    ui::start();
    page::start();
    party::start();
}
