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
//!
//! The six signed-in page modules are behind the `members` feature: the
//! server loads the full module on those pages and the smaller public one
//! (built without the feature) everywhere else.
//! | `ui` (+ `engine`, `stream`, `addons`, `watchx`) | the video player |
//! | `browsex` | cards (progress, scrub, menu), instant search, profiles, channels, premieres, keyboard browsing |
//! | `music` | background music |
//! | `page`, `party`, `gallery` | share menu, constellation, watch parties, Night Gallery |
//!
//! Decisions (streaming, quality, transmux, chapters, heatmap, party sync,
//! clip ranges, form rules, looks) live in `nyxframe-player` and
//! `nyxframe-forms`, shared with the server and the apps.

#![cfg_attr(not(feature = "members"), allow(dead_code, unused_imports))]

mod addons;
#[cfg(feature = "members")]
mod admin;
mod app;
mod dom;
#[cfg(feature = "members")]
mod downloader;
mod engine;
mod gallery;
mod jump;
#[cfg(feature = "members")]
mod messages;
mod music;
mod nav;
mod notify;
mod page;
mod passkey;
mod context;
mod playerx;
mod warm;
#[cfg(feature = "members")]
mod phone;
mod quickdrop;
mod party;
#[cfg(feature = "members")]
mod playlists;
mod select;
#[cfg(feature = "members")]
mod settings;
mod site;
mod stream;
mod sync;
#[cfg(feature = "members")]
mod devices;
#[cfg(feature = "members")]
mod channel;
#[cfg(feature = "members")]
mod studio;
mod ui;
#[cfg(feature = "members")]
mod upload;
mod util;
mod watchx;
mod browsex;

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
    } else if has("nightgallery") {
        dom::spawn(music::start());
        gallery::start();
    } else {
        // Pages swap in without reloads from here on (nav.rs).
        nav::start();
        sync::start();
        wire();
    }
    // Marks the page as wired ("full" or "public" module): the end-to-end
    // checks (rust/e2e) wait for it.
    if let Some(root) = dom::doc().document_element() {
        let _ = root.set_attribute("data-nyx-boot", if cfg!(feature = "members") { "full" } else { "public" });
    }
}

/// Wires a normal page: everything the page has.
fn wire() {
    select::start();
    site::start();
    jump::start();
    app::start();
    ui::start();
    page::start();
    party::start();
    passkey::start();
    browsex::start();
    sync::wire();
}

/// After a soft navigation swapped in a new page (nav.rs).
pub(crate) fn rewire() {
    wire();
    if let Some(root) = dom::doc().document_element() {
        let _ = root.set_attribute("data-nyx-boot", if cfg!(feature = "members") { "full" } else { "public" });
    }
}

/// Per-page state the modules keep, cleared before a new page swaps in.
pub(crate) fn reset_page_state() {
    ui::teardown();
    jump::reset();
    select::reset();
    addons::reset();
    watchx::reset();
}
