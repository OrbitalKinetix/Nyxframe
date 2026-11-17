# Nyxframe iOS / tvOS — to do

Updated 2026-11-16 (v1.56.0 — Nocturne features in the apps).


## v1.56.0 (2026-11-16) — Nocturne features
Logic in the Rust core (`rust/core/src/nocturne.rs`, UniFFI): heatmap session + upload, extras parsing, heat curve
geometry, moment lookup, clip ranges/links/download, the whole watch-party client (SSE stream, reconnects, clock sync,
drift correction), Night Gallery deck, look-alikes, palettes, moon phase. Swift only draws / applies.
- [x] iPhone player: replay-heatmap glow above the seek bar, comment-moment dots (tap = seek with the comment), heatmap
      reporting (`HeatReporter`, every 90 s + on close), menu → Share: "Make a clip…", "Watch party"
- [x] Post page: scene strip (crops of the sprite sheet), colour palette (tap = copy hex), look-alikes rail (pictures)
- [x] Clip sheet: start/end, share the clip link, save the clip video (when downloads are on)
- [x] Watch parties: start from the player menu (invite link works for web guests), panel with members / chat /
      reactions (float over the video) / host controls; You → "Join a watch party" by code
- [x] Apple TV: Night Gallery (Browse → Night Gallery: diptychs, slow motion, clock + moon, keeps the TV awake);
      heatmap reporting from the TV player
- [x] Checked on Linux: core tests + live party test against the server; Swift type-check of the bindings,
      HeatReporter, WatchPartyController and every new core call site (swift:6.0-jammy). SwiftUI views compile in CI only
- [ ] Check on a device: party sync feel (nudge vs seek), scene strip crops on a 4K sprite, Night Gallery on the TV
- [ ] Join a party from an invite link (universal links aren't set up; today: type the code)

## Done in v1.48.0
- [x] Player: chapters, Auto quality + server's real rendition list, 0.25x-3x speeds, hold for 2x, growing double-tap skip, frame steps, A-B repeat, caption sizes
- [x] Post page: tappable links/timestamps (Rust `description_pieces`), YouTube description, chapter row, extra categories in the meta line
- [x] Upload: bulk (up to 20, per-file details, pick order), Files app import with title-from-filename, subcategories, extra categories, source link, duplicate-name check (Rust `nyxframe-forms`), HEIC sent as JPEG
- [x] Edit sheet: extra categories, source link
- [x] tvOS: chapter markers in the transport bar, full speed list
- [x] Server: `/hls/master.m3u8?subs=1` adds the captions rendition (the apps' Auto)

## Still behind the website
- [ ] "Save this frame" (web player snapshot) — needs AVPlayerItemVideoOutput + Photos add permission (already in Info.plist)
- [x] Owner admin screens (You → Admin, `Views/Admin/AdminHomeView.swift`): users, reports, flagged media, audit log, announcement/maintenance, incidents, storage + purge, background music (list, delete, playlist import; file upload stays on the web). Calls in Rust (core/src/admin.rs). Not yet checked on a device
- [ ] Studio: open a post's editor from the post page like web `/studio?edit=<id>` (iOS has the Edit sheet instead — fine), Studio bulk edit of categories
- [ ] tvOS: A-B repeat
- [ ] Make Auto the default quality once it's proven on devices (default stays Original for now)

## Unreleased (2026-11-08)
- [x] Admin screens (above); upload form fields built in Rust; frame steps use the video's real frame rate

## Ideas

## v1.49.0 (2026-11-08)
- [x] Site announcement banner on Home (dismiss hides that message; maintenance notice too)
- [x] Suggested people ("People to follow") on the You tab, with Follow buttons
- [x] Apps list (the website's /other-projects, via `GET /api/projects`) on the You tab, downloads open in Safari
- [x] Status page on the You tab (site health, media drive, incidents)
- [x] Now Playing / lock screen shows the current chapter ("Chapter · Creator")
- [x] Upload remembers the last upload's shared settings (visibility, comments, downloads, AI; category when AI is off)
- [x] tvOS: post description falls back to the YouTube source's + extra categories
- [x] Player: retries come back at the same position; up to 3 network retries (1, 2, 4 s) + one reload for other errors
- [x] Core: GET retries on 408/502/504/52x, stale-on-error cache, in-flight GET sharing

## v1.50.0 (2026-11-08) — Nocturne Editorial redesign
Every screen redone in one visual language: an art-gallery magazine printed on the night sky. Tokens and components live in `ImageGallery/Sources/Views/Nyx/` (see `ios/DESIGN.md`).
- [x] Theme: indigo night backdrop with static starfield and violet/magenta glows; neon violet default accent (viewer's own accent still wins); serif display headlines, monospaced kickers, neon gradient buttons and glows
- [x] Shared components: masthead (dateline + huge serif title + neon full stop), numbered section headers ("01 — TRENDING"), rules, tags, segmented control, empty state, field style, form headers, wordmark
- [x] Mosaic grid (feature / pair / trio / pair / mirrored trio) replaces the uniform poster grid on phones — Browse, categories, collections, search, trending, liked/following, profile gallery
- [x] Floating neon dock (glass capsule, glowing selected item, gradient upload orb)
- [x] Home: masthead greeting with dateline + moon phase, cover-story card, top-10 chart with giant serif rank numerals, numbered rails, mosaic "New arrivals", "End of issue" rule
- [x] Watch: mono For You / Following / Explore switcher, swipe-feed overlays (avatar, serif title, tag pills, glass orb rail), restyled comments sheet
- [x] Library: 3×2 numbered index cards, numbered rails, fanned collection stacks
- [x] Inbox: masthead + mono tabs, neon unread rows, chat bubbles with neon gradient
- [x] You: editorial cover (ringed avatar, serif name), stat strip, "table of contents" menu
- [x] Post page: kicker + № id, serif title, uploader byline, notes panel, chapter cards, numbered "More like this", restyled comments and YouTube comments
- [x] Player: neon play orb, glowing gradient scrubber, mono timecode
- [x] Channel, Studio (dashboard + content list), Upload (picker, chips, visibility cards, primary publish bar), Settings and every Form screen (indigo rows, mono section headers, serif nav titles), sign-in / register / 2FA / age gate / lock screen / launch
- [x] Categories → "Departments" cards; Collections → gallery grid with smart-collection shelf; Trending + leaderboard; Status and Apps pages

### Follow-ups from the redesign
- [ ] Check on device: mosaic tile sizes on small phones (SE) and iPad split view
- [ ] Check contrast of `Nyx.dim` text on panels in bright environments; bump if hard to read
- [ ] Optional: live video previews inside mosaic tiles (MediaCard's preview logic isn't used by the mosaic yet)
- [ ] `MediaCard` / `MasonryGrid` are no longer used by any screen — delete once the mosaic is proven
- [ ] tvOS keeps its own look; decide whether to bring the editorial type/palette there too

## 2026-11-12 sign in / sign up typing fix
- [x] `NyxNeonGlow` no longer swaps view identity when `active` flips (if/else -> one tree, shadow opacity only). Focused `NyxField`s were rebuilt the moment they took focus (keyboard dropped, nothing could be typed); pressed primary buttons lost their tap
- [x] `NyxField`: whole capsule is the touch target (tap anywhere focuses, haptic tick), enum focus state, show/hide password toggle that keeps focus + text, Go/Next return keys
- [x] Primary button: full-capsule hit area + pressed dim
- [x] Releases/CI IPAs are ad-hoc signed (`ios/scripts/adhoc-sign.sh`: frameworks/dylibs, then every .appex/Watch app, then the app; App Group `group.com.imagegallery` from `ios/scripts/adhoc/*.adhoc.entitlements`) and verified (`codesign --verify --strict` + App Group check) -- the build fails otherwise. 1.52.0 shipped as a bare unsigned zip; to be fixed in 1.52.1
- [ ] The app does not use an App Group yet; if a widget/extension is added, read the group via an AppGroup.swift helper that accepts both `group.com.imagegallery` and the `.<TeamID>` suffixed ID
- [x] Watch feed oversized: the poster backdrop (scaledToFill) sat directly in the page ZStack and sized the page wider than the screen; now in an overlay on Color.clear, page frame capped + clipped
- [x] Media page: audio but spinner, then a duplicate stream: onChange(media id) replaced the controller the .task had just made; the old one kept playing off screen and the new one never started (same view, no onAppear). Keep the controller for the same id, VideoPlayerController.shutdown() for real replacements, player view keyed by controller identity

## 2026-11-12 quality names, 7 categories, playlist imports
- [x] Player quality menu: no "Original" — the server's list names the full-quality stream by its size; fallback list 1080p/720p/480p/360p/144p (iPhone + Apple TV transport bar, Apple TV settings)
- [x] Upload: up to 6 extra categories (fields appear as you fill them), 10 subcategories; Edit sheet: 6 extra pickers, 10 subcategories
- [x] Upload → Playlists tab (`PlaylistImportsView`): add a YouTube playlist with categories/subcategories/settings, list with counts, videos, check now, retry failed, edit, pause, remove. Calls in Rust (core/src/playlists.rs)
- [ ] Check the Playlists tab on a device
- [x] 1.54: Playlists tab says you can leave once the playlist is added; Analyze shows site-wide duplicates ("Already on Nyxframe")
- [x] 1.55: Playlists — schedule, filters, title cleanup, collection, notify toggle, channels, saved (archived) playlists with restore, check all, per-video Next/Skip/Retry; playlist_import notifications
