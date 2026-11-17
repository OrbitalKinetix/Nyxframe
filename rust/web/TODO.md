# web (nyxframe-web) — to do

The website's whole browser side in Rust: WebAssembly + web-sys, built with `sh web/build.sh` from `rust/`
in the builder image (output: `server/static/web/`, embedded by the server). Updated 2026-11-16.

## Done — port of the legacy JS (2026-11-16)
All of `site.js` (511 lines), `app.js` (1679) and `player/nyx-player.js` (1263) plus the `player-web` and
`site-web` crates are now this crate (behaviour reference: those files at commit 9f7a77d).
- [x] `dom` / `util`: listeners (boxed, one registration path), timers, fetch/API with server `detail` errors, toasts,
      guard, ago/compact/bytes, cards, boot JSON, join_all
- [x] `select`: custom dropdowns (`.value` / `.selectedIndex` setters repaint), typed suggestions ranked by `nyxframe_forms::rank`
- [x] `site`: no-devtools keys, uploaded banner, top bar, menus + sign out, row arrows, music start, hover previews,
      hero trailer, seek links, like/bookmark, comments, sign in (2FA) / sign up, hover prefetch, prefetched-view count
- [x] `jump`: quick jump
- [x] `app` + `messages`, `playlists`, `upload`, `studio`, `settings`, `admin`
- [x] `engine` (was player-web), `stream` (MSE), `ui` (whole player), `music`, `addons` (Nocturne)
- [x] Server: one loader (`assets::web_boot`, with modulepreload + wasm preload) on every page; removed site.js, app.js,
      nyx-player.js, player-web, site-web, the inline player scripts and the `/site/{site,app}.js` routes
- [x] Tested: 35-check headless Chromium run (signed out + a throwaway account: sign up, like, comment, collect, share,
      bell, upload, Studio edit, appearance preview/autosave, messages, playlists, player, MSE playback, menu,
      keyboard, scenes, lightbox, quick jump, previews, party, embed, Night Gallery, constellation) — all pass,
      no browser errors. Test accounts removed afterwards.

## Size
- 937 KB raw / 356 KB gzip (fat LTO, 1 codegen unit, panic=abort, opt-level z, no name section). Spread over ~9.7k
  functions (closures); no single hotspot. wasm-opt -Oz: smaller raw but 2% bigger gzipped (not used).
- [ ] Possible: split the signed-in pages (upload, studio, settings, admin, playlists, messages ≈ 25-30%) into a
      second module loaded only on those pages; `select::set_exclude` would then need to live on the element (JS
      property) since two instances don't share memory.

## Exceptions (browsers require JS)
- `static/public/service-worker.js` (push notifications): a service worker's entry must be a script file.
- The wasm-bindgen generated loader + the one-line `boot` call.
