# Nyxframe iOS / tvOS — to do

## 2026-12-22 — iPhone simulators missing + release runner

- [ ] **iPhone app has no screenshot or interaction simulator on GitHub.** Build both (like the Apple TV `tvos-ui-check.yml`: a screenshot tour + an `InteractionSweepTests` sweep that presses every button, row, scroll and Back, signed in as the test account). Owner decision (2026-12-22): this release (the Apple TV revamp + 5 small iPhone fixes) went out without them; every later iPhone change waits for them.
- [x] `release-ios.yml` takes an optional `runner` input (Auto release passes it through with `-f runner=…`). Use `macos-15-intel` when the Apple-silicon pools report "capacity constraints". Empty keeps the old attempt-based choice (macos-latest → macos-15 → macos-15-intel).
- Release gate: Auto release is dispatch-only, so nothing releases unless someone starts it after the review.

## 2026-12-18 — account sync (section 4)
- [x] `Services/SyncService.swift` (shared): forwards core sync events (`.nyxSyncChanged`), handoff, remote sign-out;
      widgets reload on progress/queue; iPhone offline list synced with the account.
- [x] iPhone: Settings > Devices & accounts (`DevicesView.swift`), "Continue on another device…" (`HandoffSheet`).
- [x] Apple TV: handed-over videos play at the same second (`TVLinkTarget.play`).
- [x] `KeychainTokenStore` implements `loadValue` / `saveValue` (saved accounts).
- [ ] Device check: handoff phone → TV and TV → phone; switching accounts on iPhone.

## 2026-12-17 — upload tools (core `uploads.rs`, thin Swift)
- [x] Upload form: Edit card (trim start/end for videos, turn for videos and pictures), "Keep camera info and
      location", storage line for the picked files, "Already posted" question (exact-copy check before sending).
- [x] `RecentUploadsSheet.swift`: uploads of the last day with Retry (clock button in the toolbar).
- [x] Linux check: bindings generated, every changed call type-checked with swift:6.0-jammy. The SwiftUI views
      compile in CI only.
- [ ] CI screenshots of the upload form with the Edit card and the Recent uploads sheet.

## 2026-12-16 — Verify age with Apple (Declared Age Range)
Logic in Rust: core `rust/core/src/agecheck.rs` (`verifyAgeApple`, `verifyAgeBirthdate`); server `rust/server/src/agecheck.rs`.
Swift: `Services/AppleAgeCheck.swift` (asks Apple, iOS 26+, `#if canImport(DeclaredAgeRange)`), `AgeVerificationView` draws it.
- [x] "Verify with Apple" in the 18+ sheet on iOS 26+; birthdate form kept below it (and alone on older iOS)
- [x] Birthdate request moved into the core (Swift `GalleryAPIClient.verifyAge` removed)
- [x] Linux check: core/server tests, bindings generated, `AppleAgeCheck.swift` + the view's core calls type-checked
      (swift:6.0-jammy, stub UIKit/DeclaredAgeRange shaped like Apple's docs). The SwiftUI view compiles in CI only
- [x] CI fix: Xcode 26.3's SDK has no `AgeRangeService.Error.invalidAccount` / `.network` (Apple's docs show a newer
      SDK); errors are now matched by name (`String(describing:)`), no case names in code
- [ ] Entitlement `com.apple.developer.declared-age-range` is NOT in the IPA: the ad-hoc entitlements stay App Group
      only (a free Apple ID may not be able to register it, and SideStore/AltStore installs would fail). Without it
      Apple most likely refuses, and the sheet says "isn't available in this copy of the app" and points to the
      birthdate. To try it: a test IPA with the entitlement added to `scripts/adhoc/ImageGallery.adhoc.entitlements`,
      installed on an iOS 26 phone; keep it if the install and the check both work
- [ ] With a paid team later: enable the Declared Age Range capability and add the key to `ImageGallery.entitlements`

## 2026-12-08 — replace image + site radio
- [x] Edit sheet: "Replace with another image" (PhotosPicker `.compatible`, core `replaceMediaImage`).
- [x] Music panel: site radio (Live · listening, station read-only unless owner, Up next / Recently played, no
      previous / radio mode / never-play); lock screen next only for the owner, previous off.
- [ ] Release + AltStore description mention of the radio / replace image.

Updated 2026-11-29 (Discord community card).



## 2026-12-08 — Apple TV redesign (owner: "Redesign and revamp the browsing section … categories subcategories too … home page, watch page, trending and library")
Logic in `rust/core/src/tv_browse.rs`; server `GET /api/tv/atlas` + Home's queue/pinned/premieres (`rust/server/src/tv.rs`).
- [x] Browse → Atlas: category rail (A–Z with letter index / Biggest), categories open into subcategories, subcategory cover tiles, one-line filter menus, Hide watched, cover backdrop
- [x] Home → Tonight: spotlight follows focus, time-of-day line, Premiering soon (countdowns), On air now (Channels), queue + pinned search shelves
- [x] Watch → Projector: six moods, reel counter
- [x] Trending → The Chart: top ten with movement since last look (6 h snapshot), focus spotlight, Climbing grid, creator podium; window list fixed (server has no "This year")
- [x] Library → Your Shelf: sidebar (Continue with progress bars, Queue, Notes → play at the moment, Liked, Following, Collections), Who's watching (profiles, PIN)
- [x] Atlas overlap fix (owner photo 2026-12-08): letter row ran out of the rail over the filters, filter menus wrapped letter-by-letter -> "Jump to a letter" menu, two-line filter chips in a sideways scroll, clipped rail and tile row
- [x] Atlas overlap fix (owner photo 2026-12-08): letter row ran out of the rail over the filters, filter menus wrapped letter by letter -> "Jump to a letter" menu, two-line filter chips in a sideways scroll, clipped rail and tile row
- [ ] CI screenshots of the five screens on tvOS
- [ ] Apple TV HD check: the backdrop crossfade + focus probes should stay smooth (watch for frame drops)

## 2026-12-07 — watching features (core `watching.rs`, thin Swift)
- [x] Player: Skip intro/credits/sponsor button + auto sponsor skip with Undo, binge to next episode, smart speed, even volume, audio only, notes markers, transcript sheet with find
- [x] Card long-press menu: Play next, Add to queue, Mark as watched, Not interested, Don't show this creator
- [x] Settings > Watching (switches, Your queue, Switch profile), profile sent as X-Nyx-Profile
- [x] Data saver: `preferredMaximumResolutionForExpensiveNetworks` 360p
- [x] tvOS: Channels tab, skip/smart speed/even volume in the TV player
- [ ] Linux swiftc type-check of the changed files (needs swift:6.0-jammy image; disk was full)
- [ ] CI screenshots of the new screens (Watching settings, Profiles, Queue, Transcript, TV Channels)

## 2026-11-29 — Discord community card
- [x] iOS `Views/Community/CommunityCard.swift`: server icon, name, description, online/member counts, Join button
      (opens the invite). On Home after the second section and at the top of Settings
- [x] tvOS `Screens/TVCommunityCard.swift`: same card with a QR code of the invite (TVQRCodeView), after the second
      shelf on Home
- [x] All data from the Rust core (`communityInfo()` / `await communityRefresh()`)
- [ ] Release + CI screenshots, AltStore description line



## 2026-11-24 — Apple TV: 15 upgrades
Logic in Rust: core `rust/core/src/tv.rs` (UniFFI: sign in with a code, QR matrix, Home bundle, unread counts, Top
Shelf snapshot, up next + its timing, Watch-row preview URL + settle time, search by meaning); server
`rust/server/src/tv.rs` + HLS changes in `serve.rs` / `extras.rs` / `video.rs`; player crate `ts::first_frame_len`
+ `m3u8::iframe_playlist`. Swift only draws and wires AVKit.
- [x] 1. Watch tab opens the real player (`TVMediaPlayerLoader` → `TVVideoPlayerScreen`): retries, resume, quality,
      captions, heatmap, music fade, Up Next, PiP — the bare `AVPlayer` full-screen view is gone
- [x] 2. Watch row previews wait for focus to settle (450 ms) and play the 480p rendition (the website's hover
      previews), not the full ladder; posters through `CachedAsyncImage`
- [x] 3. Scrub thumbnails: server `GET /api/media/{id}/hls/{q}/iframes.m3u8` (one keyframe per segment as a byte
      range, measured once per segment, kept as `iframes.idx` when the rendition is complete; never starts an
      encode); segments now answer Range; checked on real 480p/1080p/original segments (each cut decodes 1 frame,
      1080p 72 KB of 1.3 MB)
- [x] 4. Frame-rate matching + HEVC: the TV always plays the per-quality master, which now carries RESOLUTION,
      FRAME-RATE (new `SourceInfo.fps`, backfilled by `source_info_backfill`), the I-frame playlist and, for Apple
      players, the `-hevc` rung of that size when the warmer made it; `appliesPreferredDisplayCriteriaAutomatically`
- [x] 5. Player plumbing: one AVPlayer periodic observer (`TVPlaybackClock`) instead of a 0.5 s sleep loop; menus and
      chapter markers rebuilt only when they change; server resume (`playbackPlan.startAt`) now applied on the TV
- [x] 6. Up Next: contextual "Up Next" button near the end + countdown card at the end (core `upNext`: next video in
      the list it came from, else "more like this", else trending); "Skip to <chapter>" for the first 12 s of a
      chapter; Repeat A-B menu in the transport bar (core `playerAbJump`)
- [x] 7. Top Shelf extension `NyxframeTVTopShelf` (Continue Watching with progress, Trending, New Videos; Play +
      open actions as `nyxframe://` links); the app refreshes `topshelf.json` in the App Group (core
      `refreshTopShelf`) at launch, sign-in changes and going to the background
- [x] 8. Sign in with your phone: TV shows a code + QR (core `deviceLinkStart`/`deviceLinkPoll`), approve on
      `/link` (server page, same-origin form) or iPhone Settings → "Sign in an Apple TV" (`deviceLinkApprove`);
      password form kept as "Use a Password Instead"
- [x] 9. Watch parties on the TV: "Watch Party" on a post (hosts; QR to join), Home → "Join a Party" by code,
      `nyxframe://party/CODE`; overlay with members, chat lines, floating reactions; Party menu (react / leave)
- [x] 10. Picture in Picture (`TVPictureInPicture`): the session outlives the player screen, restores full screen
- [x] 11. tvOS 18 sidebar (`.sidebarAdaptable`, sections Explore / You, Night Gallery as its own place); tvOS 17 keeps
      the tab bar
- [x] 12. Nocturne look on TV: night sky (flattened gradients + seeded stars), numbered editorial section heads,
      neon focus edge on cards
- [x] 13. Search: "Looks like …" row from search by meaning (CLIP), tag suggestions while typing, search links
- [x] 14. Home in one request (`/api/tv/home`, built in parallel on the server; was 5 + up to 10 sequential calls),
      posters a few cards ahead prefetched, playback plans prefetched on the detail screen / hero; unread counts in
      one small request (`/api/me/unread`, also on iPhone) and no polling in the background
- [x] 15. release-ios.yml: tvOS failures print every error and turn the run red (iPhone IPA still ships), the Top
      Shelf appex must be inside, every part's signature + App Group printed, the published Apple TV IPA is
      downloaded back and verified; build-tvos.yml checks the appex too
- [x] Checked on Linux: core tests (QR, preview URL, up-next timing), server tests (device codes), player tests
      (first-frame cut, I-frame playlist), Swift type-check of every new core call site against the regenerated
      bindings. SwiftUI/AVKit views compile in CI only
- [ ] On a device: PiP restore, frame-rate switch (24/50 fps video), scrub thumbnails, Top Shelf images (remote URLs),
      sidebar on tvOS 18, QR sign-in end to end, party sync on the TV
- [ ] Top Shelf images are server URLs (the Home screen loads them); if tvOS won't load them for private posts,
      write posters into the App Group instead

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
- [x] Join a party from an invite link: `nyxframe://party/CODE` and `nyxframe://media/ID?party=CODE` (2026-11-22; universal links need a paid team)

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
- [x] App Group `group.com.imagegallery` in use (widget, 2026-11-22) through `Services/AppGroup.swift` (literal or `.<TeamID>` suffixed)
- [x] Watch feed oversized: the poster backdrop (scaledToFill) sat directly in the page ZStack and sized the page wider than the screen; now in an overlay on Color.clear, page frame capped + clipped
- [x] Media page: audio but spinner, then a duplicate stream: onChange(media id) replaced the controller the .task had just made; the old one kept playing off screen and the new one never started (same view, no onAppear). Keep the controller for the same id, VideoPlayerController.shutdown() for real replacements, player view keyed by controller identity

## 2026-11-12 quality names, 7 categories, playlist imports
- [x] Player quality menu: no "Original" — the server's list names the full-quality stream by its size; fallback list 1080p/720p/480p/360p/144p (iPhone + Apple TV transport bar, Apple TV settings)
- [x] Upload: up to 6 extra categories (fields appear as you fill them), 10 subcategories; Edit sheet: 6 extra pickers, 10 subcategories
- [x] Upload → Playlists tab (`PlaylistImportsView`): add a YouTube playlist with categories/subcategories/settings, list with counts, videos, check now, retry failed, edit, pause, remove. Calls in Rust (core/src/playlists.rs)
- [ ] Check the Playlists tab on a device
- [x] 1.54: Playlists tab says you can leave once the playlist is added; Analyze shows site-wide duplicates ("Already on Nyxframe")
- [x] 1.55: Playlists — schedule, filters, title cleanup, collection, notify toggle, channels, saved (archived) playlists with restore, check all, per-video Next/Skip/Retry; playlist_import notifications

## 2026-11-22 — offline videos, app links, widget, Live Activity (code written; CI build pending)
Swift stays the view layer; the work is in the Rust core.
- [x] **Offline videos**: core `offline.rs` `OfflineLibrary` (queue, resumable Range downloads from
      `/api/media/:id/download?quality=`, index `offline.json` in Application Support/Offline, storage limit dropping
      the longest-unwatched first, default quality 720p, `revalidate()` removes copies the owner made private /
      deleted / closed to downloads). Swift: `Services/OfflineStore.swift`, `Views/Library/OfflineView.swift` (orb in
      the Library masthead), "Save offline" in the post ··· menu, saved videos play from the phone
- [x] **App links**: core `links.rs` (`parseDeepLink`, `appLinkForMedia`); Info.plist `nyxframe` URL scheme;
      `.onOpenURL` → `QuickActionRouter.pendingLink` → `AppShellView` sheet (`Views/Shell/LinkDestination.swift`):
      media (clip start), party, user, collection; search opens Search. Website: "Open in app" on watch pages (iOS only)
- [x] **Widget** (new target `NyxframeWidgets`, iOS 16.2+): core `widget.rs` `refreshWidget(directory:)` writes
      widget.json + posters to the App Group; `Services/WidgetRefresher.swift` calls it on launch / sign-in / going to
      the background, then reloads timelines. Small / medium / large / lock-screen rectangular; taps open nyxframe://
- [x] **Upload Live Activity**: `Services/UploadActivity.swift` (attributes, shared with the widget) +
      `UploadActivityController.swift` (follows BackgroundUploadManager.progress); Info.plist NSSupportsLiveActivities
- [x] project.yml: widget target embedded in the app; tvOS excludes the new iOS-only services; app + widget
      entitlements carry the App Group; ad-hoc signing uses scripts/adhoc/Extension.adhoc.entitlements for the appex
- [ ] Linux Swift type-check of every changed file against the regenerated NyxframeCore.swift, then CI build
- [ ] On a device: widget fills after opening the app; Live Activity during an upload; Save offline in airplane
      mode; `nyxframe://party/CODE` from Safari
- [ ] Search links could prefill SearchView's query (needs an initial-query init)

## 2026-11-22 (later) — player mark
- [x] `Utils/NyxPlayerMark.swift` (logo + NYXFRAME, 42% opacity, top centre, no touches/focus): iPhone NyxPlayerView,
      offline player, Apple TV player (inside the safe area), TV watch screens
- [ ] Ships with the next release (with the background-music overhaul)

## 2026-12-15 — playback guardrails (tvOS first)
- [x] Stall watchdog in VideoPlayerController: every 2 s of a stall asks the core (`playerStallAction`, rust/player policy.rs) to wait, reload in place or step down; step-down only where the screen sets `onAutoQuality` (Apple TV, per-video, saved quality untouched).
- [x] After a network failure ends playback: NWPathMonitor retries once the network comes back (only on a real offline->online change).
- [x] Core transport: connect 10 s / read 60 s / TCP keepalive, jittered backoff, 429 + Retry-After for reads, body cut-off retried for reads, writes only resent when the connection never opened; party SSE buffer capped.
- [ ] Watch a step-down on real Apple TV HD over weak Wi-Fi (CI screenshot can't show it).
- [ ] Consider the iPhone player stepping down too (only reloads now; check whether its URL is already an adaptive master).


## 2026-12-18 — section 1 (profiles)
- [x] ProfilesView: add profiles, Kids / Teen / 18+ rating, emoji, remove (touch and hold).
- [x] TV: profile rows show the emoji and Teen; `WatchingPreferences.profileId` is per Apple TV user when
      TVUserManager gives one (looked up dynamically; needs the user-management entitlement to be non-nil).

## 2026-12-18 — section 2 (social)
- [x] "Repost to my channel…" in the post ⋯ menu (core `repost`).
- [ ] Community tab, social settings screen, message reactions (core calls are ready).

## 2026-12-18 — section 3 (downloads)
- [x] Offline screen: Smart downloads, Only on Wi-Fi toggles; "Nyx Origin" / "720p HEVC (smaller)" labels.
- [x] Offline player records progress and calls smart downloads at the end; streaming progress falls back to the offline queue.
- [x] tvOS: "Save on my iPhone" on the detail screen.
- [ ] BGProcessingTask so queued downloads run while the app is closed (charging + Wi-Fi).

## 2026-12-20 — Apple TV report (crash, telemetry review)
- [ ] Crash: selecting a "More like this" card on a post page closes the app (owner's video, post 8133 -> 8138).
      Not found by reading the code (no force unwraps / bad indexes on that path, environment objects present).
      `.github/workflows/tvos-ui-check.yml` + `NyxframeTVUITests/NavigationCrashTests.swift` reproduce it in the
      tvOS simulator with the Siri Remote and upload the crash report (.ips) and screenshots: fix from that report.
- [x] YouTube comments on the TV post page (`TVExternalCommentRow`, from the shared view model).
- [x] Up next: no ping-pong between two videos (core `tv.rs` autoplay memory) + "Still watching?" after 3 autoplays.
- [x] Comment shower over the TV player (core `CommentShower`, Account > Playback switch).
- [x] Telemetry: app diagnostics now carry `client` (ios / tvos) from X-Nyx-Client, so TV reports can be told apart.
- [ ] TV has no crash reporting of its own (no MetricKit); add MXDiagnostic upload so crashes reach the server.
- [x] Screen tour: `NyxframeTVUITests/ScreenTourTests.swift` signs in with the `NYX_TV_UI_TOKEN` secret (Debug-only
      `NYX_UI_TOKEN` / `NYX_UI_TAB` launch hook in `NyxframeTVApp.swift`) and screenshots every tab, a post, the player
      and a channel; the `tvos-ui-check` artifact holds them (used for the redesign before/after).
- [x] Prism redesign of every TV screen after the owner's ArtStation concept, in Nyxframe's own palette:
      `Components/TVPrism.swift` (TVSlant / TVNotch shapes, TVPrismCardStyle replaces `.card`, TVPrismChipStyle via
      `.tvChip()`, TVRingAvatar, TVMarquee, TVCreatorRow, TVWordmark), Home rebuilt (wordmark, slanted marquee, ringed
      feature, featured creators), one top bar for every tvOS (7 places; Explore = Browse/Trending/Channels/Night Gallery
      via `TVTabRouter.explore`), Profile banner + ring, restyled Post, Inbox, Library, Trending, Search, Account.
      Picks come from the core (`rust/core/src/tv_prism.rs`: tonight_marquee, featured_creators, compact_count).
- [x] Prism after-shots (run 50694046968, all 4 UI tests green): fixed the marquee pictures spilling past their slants,
      the top bar overflowing (7 places: Inbox count is a badge, "Me"), Home's logo under the bar (tile only), and
      Browse's filter Menus drawn blank in the tint (now Prism chips via `.menuStyle(.button)`).
- [ ] Prism: re-check the next tour's Home (marquee gaps) and Browse filters; the creator row's focused card isn't in
      a shot yet (add one to ScreenTourTests).
- [x] "More like this" crash: not reproduced in the simulator on 1.62.5 or Prism (deep link, twice in a row, and from
      Home). If it happens again on the real Apple TV, the MetricKit upload below is what will catch it.
- [~] Prism refine (branch `prism-refine`, not on main, no release yet): Trending as a chart (spotlight + top 10 rail with
      rank numerals + climbing grid + top creators from `chart_creators`), Channels as a TV guide (`channel_guide`:
      list on the left, preview + "Coming up" on the right, TVLiveBar), Me with a stats card and a Soundtrack/Playback/
      About switch, Home marquee auto-turn + dash indicator + on-air progress. Quality menus come from `quality_choices`.
      Screenshots via `gh workflow run tvos-ui-check.yml --ref prism-refine -f only=NyxframeTVUITests/ScreenTourTests`.
      Merge to main only after the owner approves the shots.
- [x] Review gate (owner's rule, 2026-12-21): auto-release.yml is dispatch-only (no more release after every green
      build on main); build-tvos runs on main or by hand only. Release only after the interaction sweep and the
      screenshot tour ran on the change and were reviewed, and the findings were fixed.
- [~] Interaction sweep (`NyxframeTVUITests/InteractionSweepTests.swift`, job `sweep` of tvos-ui-check, dispatch with
      `-f sweep=true`): every row/card/button on every screen + Back; findings (crash, error, back, focus, noop,
      overlap, tabbar, toggle) in "<screen> sweep.json" per group artifact. Every interaction is pressed as the admin
      test account (nyxpreview, signed in fresh per class from secrets NYX_TEST_USER/NYX_TEST_PASSWORD via
      `TestAccount.swift`): toggles pressed back, every menu/dialog item pressed, account reset (blocks, follows,
      likes) before/after each test, sign out last (`testZzSignOutLast`).
      Runner: macos-latest, then macos-15, then macos-15-intel on re-runs, or `-f runner=macos-15-intel` when
      GitHub's Apple-silicon pool is out of capacity (jobs get dropped after ~15 min "not acquired"). The UI checks
      build only the simulator slice for the runner's CPU (`SIM_ONLY=1 SIM_ARCHS=x86_64|arm64` in build-core.sh)
      and, on Intel, drop the appletvsimulator EXCLUDED_ARCHS line from project.yml before xcodegen (a command-line
      `EXCLUDED_ARCHS=` doesn't reach `-showdestinations`; release cores stay arm64 only). `-f probe=true` checks a
      runner's simulators in ~5 min (`ios/scripts/tvos-sim.sh`).
- [ ] Prism follow-ups: player transport bar and the Watch Party overlay still use the older look.
- [x] Sweep must not run site-wide radio controls (2026-12-21): once owner rights reached the TV, the sweep's
      presses of Skip for Everyone, the station cards and recently played (play now for everyone) hit the live radio
      (audit log: 05:51 and 21:23 UTC) and left the station pinned to Night; restored to the owner's "auto". These
      controls carry `nyx.broadcast.*` identifiers and the sweep lists them ("not pressed: changes the radio for every
      listener") instead of pressing them.
- [x] Owner decision (2026-12-21): the radio needs no testing. No test-only channel; the sweep keeps listing the broadcast controls without pressing them.
- [ ] Sweep: a press that opens a page on a slow runner can be read as an in-place toggle (the focused label turns into the post's "Play video" before the rest of the screen changes), and the "switch back" press then plays the video. Only call it a toggle when the rest of the screen stayed the same (labels mostly unchanged after a short settle). Seen on Home 2026-12-22, run 50942931746.
- [x] Sweep findings fixed 2026-12-21: comment shower flight split out of the ForEach (Intel CI type-checker
      timeout at TVVideoPlayer.swift:532); radio owner controls (`music.accountChanged()` on user change, core/server
      fix in rust/TODO.md); notification lines from the core (`notificationText`). Harness: Inbox walks each segment
      (`testInboxNotifications/Messages/Requests`), unresponsive cards reported once per layout (`noopRows`).

