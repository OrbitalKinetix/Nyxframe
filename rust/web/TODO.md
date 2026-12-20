# rust/web — to do

## 2026-12-18 — account sync (section 4)
- [x] `sync.rs` (both modules): live stream (EventSource, backoff, `nyx-sync` window event, bell stands down while live),
      handoff sheet, account switcher, phone sign-in (QR from `/api/auth/device/start` with `web: true`).
- [x] `devices.rs` (members): Settings > Devices & sync (sessions, offline copies per device, own player settings flag).
- [x] `playlists.rs`: Takeout subscriptions import.
- [ ] Website offline library (section 3) reports to `/api/me/downloads` too.

## 2026-12-17 — guardrails, fMP4, folder drop, cast without a file
- [x] `engine.rs`: `Plan::Init` / `set_init` / `push_cmaf` (fMP4 pass-through); test on the real fixture.
- [x] `stream.rs` / `warm.rs`: fetch init segments.
- [x] `upload/extras.rs` `dropped`: dragged folders (webkitGetAsEntry, 500 files, 8 levels), `nyxFolder` path.
- [x] `playerx.rs` cast via `nyxp:direct`; `ui.rs` `play_native_hls` when there's no plain file.
- [x] Caps: quickdrop, phone picker, resume map, context ids; warm skips slow links.

## 2026-12-08 — site radio, replace image, YouTube tab
- [x] Admin > Speed: "GPU encoder" line from `gpu` in /api/admin/speed (healthy / paused / stuck / test failing /
      worker not answering, with job counters); see server/src/gpu.rs.
- [x] `music.rs` rewritten as a broadcast follower: `/now` + 30 s `listen`, server clock skew, hand-over at the
      server's time (crossfade), drift > 3 s pulled back, rejoin live after mute / hidden tab; owner-only Skip;
      panel = Live · listening · station, Up next, Recently played, volume / crossfade / sleep.
- [x] `studio.rs`: "Replace image" in the edit drawer (image posts), thumbnail buttons now video-only.
- [x] `admin.rs`: YouTube tab (cookies status / replace / test / remove, yt-dlp version / update) and Music
      "On the air" (skip, station, per-track On air / Next).
- [ ] e2e pass over the radio with two browsers (same track, same second) and the replace flow.

## 2026-12-07 — watching & browsing
- [x] `watchx.rs`: skips + SponsorBlock auto-skip with Undo, binge, prefetch next, even volume / night mode (Web Audio; skipped on Safari native HLS), smart speed, creator prefs, notes (N), transcript + find, translated captions, caption styles, audio only, data saver, swipe volume
- [x] `browsex.rs`: card progress + ⋮ menu, scrub previews, instant search, J/K/Q/H, profiles page, premieres, channels, series, queue, hidden, saved-search pins
- [x] `nav.rs`: Back/Forward restore scroll position
- [ ] e2e: run the chromiumoxide harness over the new pages
- Build: `CARGO_TARGET_DIR=~/.cache/nyx-target sh web/build.sh` (wasm-bindgen-cli 0.2.100 is installed in ~/.cargo/bin)


The website's whole browser side in Rust: WebAssembly + web-sys, built with `sh web/build.sh` from `rust/`
in the builder image (output: `server/static/web/`, embedded by the server). Updated 2026-11-22.

## Done 2026-12-06 (round 2)
- [x] `ui.rs`: master URL `v=4`, quality playlist URLs `pv=2` (browsers had cached short playlists as immutable for a year).
- [x] `admin.rs` Storage tab: quota column for the largest accounts, upload reserve / "uploads paused" line.
- [x] `admin.rs` user drawer: Storage block (used, limit in force, set/clear the account's own limit) (2026-12-07).
- [ ] Web HEVC: play the fMP4 HEVC rungs through MSE directly where `isTypeSupported('video/mp4; codecs="hvc1..."')`
      (today the player only transmuxes H.264 TS, so the website keeps the H.264 ladder).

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
- [x] Split (2026-11-22): feature `members` gates the six signed-in page modules; `build.sh` builds the crate twice
      (nyxframe_web = full, nyxframe_web_public = without). Only one module ever loads per page, so
      `select::set_exclude` needed no change. [ ] Measure both sizes after the first build

## Exceptions (browsers require JS)
- `static/public/service-worker.js` (push notifications): a service worker's entry must be a script file.
- The wasm-bindgen generated loader + the one-line `boot` call.

## 2026-11-22
- [x] `<html data-nyx-boot="full|public">` set after boot (e2e harness waits for it)
- [x] Party: reconnects itself after EventSource gives up (server restart), backoff to 15 s
- [x] /search "By what's in the picture" (`app::meaning`, from /api/search/meaning), "Open in app" shown on iOS only
- [x] Admin: Speed tab, drives + HLS cache + quarantine (restore / delete) in Storage
- [x] Safari quality menu: one entry per name (HEVC rungs repeat sizes)

## 2026-11-22 (later) — pop-up cards + player mark (checked, not deployed yet)
- [x] `notify.rs`: console-style cards top right (art, heading, title, line, actions, draining bar, hover holds, max 3)
- [x] Music: "Now playing" card on every new track (not the track carried over from the last page, never while
      muted), Skip / Mute buttons; music button mute now goes through `set_muted`
- [x] Bell: polls every 30 s + on tab return; new notifications pop as cards (thumbnail / avatar / mark), the bell
      shakes; new messages pop a card; glowing ring + count pill; panel restyled as cards
- [x] Player: see-through Nyxframe mark (logo + name) top centre, also fullscreen / mini / embeds; 2× hint moved down
- [ ] Deploy with the background-music overhaul (one downtime, one iOS release)

## 2026-12-17 — upload page + playlists
- Done: resume, chunk checksums (sha2, members-only dep), precheck, client-side metadata strip (`nyxframe_forms::metastrip`), adaptive pace, drafts, apply-to-all, frame scrubber, trim/rotate fields, folder pick, quota preview, recent uploads + Retry, phone handoff page (`phone.rs`, page `upload_phone`), drop/paste anywhere (`quickdrop.rs`, IndexedDB via Reflect), playlist preview / new settings / health line.
- Open: folder drag-and-drop; a progress bar per file on the phone page (it shows a percentage now).

## 2026-12-17 — player + browsing
- Done: `playerx.rs` (sleep timer, zoom, cast, hold 2×, break rewind, watching now, next warm), `warm.rs` (instant starts), `context.rs` (play all / shuffle, prev / next, caught up), height cap in `engine.rs` / `stream.rs`, card colour + srcset in `util::card`.
- Open: zoom on picture posts uses the existing lightbox; a chapters side panel with sprite thumbnails.

## 2026-12-18 — section 1 (profiles)
- [x] `channel.rs` (members): Settings > Channel page form, verified links, look templates gallery.
- [x] `site.rs` (public): channel trailer (480p, muted, only while on screen; off with reduced motion,
      previews off or data saver) and channel search as you type (250 ms debounce, stale answers dropped).
- [x] `browsex.rs`: profile ratings (Kids / Teen / 18+) and emoji; handlers wired once (they were added on every redraw).

## 2026-12-18 — section 2 (social)
- [x] `site.rs` api_actions: one delegated handler for `[data-api]` buttons and `form[data-api-form]` forms
      (nested names, `lines:` lists, `name[]` checkbox lists, `data-tz`), so new social features are server markup.
- [x] `messages.rs`: reply-to bar, quick reactions, "Seen", folded muted messages, video-moment cards, redraw on
      reaction/receipt changes (hash of the page).

## 2026-12-18 — section 3 (downloads)
- [x] Download page is server-drawn (`/media/{id}/download`); radios in `form[data-api-form]`.
- [x] Downloader: several links at once, "Post privately".
- [ ] Web offline viewing (OPFS + MSE): blocked on needing a JS service worker (see server/src/dl/TODO.md).

## 2026-12-18 — section 5 (player)
- [x] `ui.rs`: KEYMAP (account `player_keys`, from the page's player config), LOW_POWER (720p cap, no glow, no
      sprites), `[`/`]` fine speed; `watchx::cap_quality`.
- [ ] Chapter side panel with sprite pictures; caption drag; HEVC via MSE (engine: hvc1 in MSE where supported).

## 2026-12-20 — section 6 (website look)
- [x] `settings.rs`: SITE_ATTRS covers the 15 new look attributes; hidden `data-tz` fields send the viewer's UTC offset.
- [x] `util.rs`: card view counts in `span.vc` (calm mode hides them).
- [ ] Nav style, per-page density and UI sounds would need browser code: keep them in the members module (public budget).

