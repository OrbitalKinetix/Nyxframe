# nocturne-web — to do

Browser side of the Nocturne features, in Rust (wasm-bindgen 0.2.100 + web-sys 0.3.77). Build: `sh nocturne-web/build.sh` from `rust/` in the builder image (writes `server/static/nocturne/`, embedded by the server). Updated 2026-11-16.

## How it loads
- Pages call `assets::nocturne_boot()`: one shared promise `window.__nyxNocturne` instantiates the module once, then `boot()` wires the page. The video player (`nyx-player.js`) uses the same promise to build `Player`. Never instantiate the module twice: a second instance splits the object table (seen 2026-11-16 as "Cannot set properties of undefined" in the party panel).

## Modules
- `dom.rs` — element/event/timer/fetch/storage/clipboard/toast helpers
- `player.rs` — `Player`: heatmap (records + draws), moment dots + hover text + pops, scene strip, clip loop, clip maker, menu entries
- `party.rs` — watch-party client (SSE, clock sync, corrections, chat, reactions, host controls)
- `gallery.rs` — Night Gallery slideshow
- `page.rs` — share menu, comment "Now", constellation interactions, look-alike deletes

## To do
- [ ] Size: 494 KB (149 KB gzip). serde_json + format machinery dominate; js_sys::JSON for parsing or wasm-opt in the builder image would shrink it
- [ ] Port the legacy JS (site.js, app.js, nyx-player.js) into this crate (or a sibling) so the site is Rust-exclusive
- [ ] Party: show a "you're behind/ahead" hint while nudging; let the host pass control to someone
