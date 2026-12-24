# Nyxframe Rust workspace — to do

## 2026-12-22 — Storage: unplayed 360p copies dropped, squeeze moved to x264 (owner chose "CPU H.264")
- [x] 336 never-played 360p renditions (no `.last_watched`; 27 GB, both drives) deleted and added to
      `_hls_cache/.evicted` (read at start, so the server was restarted right after) so the warmer doesn't remake
      them; a viewer pressing play still makes one. Fast SSD 36 -> 63 GB free.
- [x] Found: 805 squeeze rows "failed" (757 "original not found", 271 GB) all from 2026-12-12 07:23-07:33 (drive
      not mounted then); every file exists now, they were just never retried. Only 45 videos were ever squeezed.
- [x] Measured on real 1080p60 imports (this box: Ryzen 3 7320U 4C/8T, Radeon 610M, Mesa 26.3.1, FFmpeg 9.1):
      hevc_vaapi still codes 1088 lines and a corrupt green picture (crop_bottom bsf doesn't help); h264_vaapi at
      55-65% of the bits = SSIM 0.94-0.97; x264 slow CRF 24-25 = SSIM 0.986-0.99 at 68-98% of the source
      depending on the scene, 0.3-0.8x playback speed, ~530 MB RSS; x265 fast 44% / 0.984 but 0.24x and HEVC
      (Firefox/Chrome on Linux); SVT-AV1 p10 93% (and no AV1 on Apple TV).
- [x] `squeeze.rs`: x264 `-preset slow -crf 25`, VBV capped at the source's video bitrate, CPU decode,
      SCHED_IDLE + idle I/O + oom_score_adj 1000, no GPU slot held and no waiting for one (SSIM check still GPU). One-minute sample
      (3 x 20 s) first: a video whose sample isn't <= 85% is recorded "lean" without a full encode. A finished
      copy waits (up to 6 h) while the video is in use (`.last_watched` or a view in 3 h). `media_squeeze.encoder`
      ('x264'); GPU-squeezed videos aren't encoded twice, GPU kept/lean/failed ones get another go, failures
      retry after 7 days. New imports first (the warmer waits for them), then biggest. Env: `GALLERY_SQUEEZE_CRF`,
      `_PRESET`, `_THREADS` (4). Direct uploads still untouched (owner: leave them).
- [x] Found while checking the first encode: musl's `sched_setscheduler()` is a stub (ENOSYS), so `ytdlp::light`
      Background (yt-dlp imports, comments, and now the squeeze) never got SCHED_IDLE in the Alpine image.
      Now nice 19 + the raw `SYS_sched_setscheduler` call. The ytdlp test passes on glibc only, so it didn't catch it.
- [ ] AUTO-RELEASE PENDING (owner OK'd 2026-12-24 before closing the session: "when github finally gets a runner let
      it auto run and release"). GitHub gave no Mac to any job from 2026-12-23 ~05:45 UTC on. A detached script,
      `~/.local/share/nyx-autorelease/run.sh` (log + STATUS beside it), retries every 30 min (Intel / macos-15 /
      macos-latest, up to 7 days): tvOS screen tour + Home sweep on this branch -> if it passes, merge to main, wait
      for CI -> auto-release.yml until "Release iOS + tvOS" succeeds -> check both IPAs carry the App Group on every
      bundle and altstore.json lists the version -> repo back to private. It stops (nothing merged/published) if the
      check or the release build actually fails. Read STATUS first in the next session.
- [x] tvOS sweep 2026-12-23 (Home, run 51248830976): the Home marquee showed 8178 while it was re-encoding (it picks
      from every shelf, the new `reencodes` one too). `tv_prism::showable` now skips `"reencoding": true`, so the
      marquee and featured creators leave it out; ships with the next app release (1.62.8 still shows it).
- [x] One squeeze at a time, now on all 8 threads (owner chose this over 2-3 encodes at once, 2026-12-23): only
      ~1 GB RAM free with 4.3 GB in swap during an encode, each x264 slow encode ~600 MB; one encode already took
      ~390% CPU. Backlog then: 1146 videos, 510 h, 633 GB (~40 days at slow). `GALLERY_SQUEEZE_THREADS` still overrides.
- [x] Lock while re-encoding (owner: "give them an error that says ..."): `squeeze::Busy` marks a video from its full
      encode's start to the swap (or the copy being dropped); `squeeze::refuse_play` answers 423 + no-store with
      `nyxframe_player::REENCODING_MSG` on `/file`, the HLS master, rendition playlists, segments, I-frames, the
      per-quality master and the audio-only stream (not captions/chapters/transcript, not downloads). The waiting-for-
      viewers loop before the swap is gone (nobody can be playing it). Page config, embed and media JSON carry
      `reencoding: true`; the web player shows the message at once, on a 423 from its own fetches, and after a media
      error when the master answers 423 (Safari's own HLS, the stored file).
- [x] Found while checking it: `server/static/web/*.wasm` (committed, embedded by the server) had not been rebuilt
      since 2026-12-20, and the Docker image only compiles the server. So this morning's Nyx Origin website part
      (saved-quality migration, height cap from RESOLUTION, master `v=5`) was not live until now. Any change under
      `rust/web` or `rust/player` needs `sh web/build.sh` in `nyx-wasm-builder` (Dockerfile.builder) and the
      four files committed BEFORE the image is built.
- [x] Apps show `REENCODING_MSG` (next app release): core `ProbeReply.message` (423 -> the message, no retries) for
      the HLS preflight, and `NyxCore::playback_lock(media_id)` (master 423?) when the stored file fails (direct
      play has no preflight). Swift: two lines in the shared `VideoPlayerController` (iPhone + Apple TV).
- [x] "Current Re-Encodes" (owner: Home row on the website and Apple TV): while `squeeze::Busy` holds a video it
      leaves every list (`squeeze::hide_sql` in `media::feed_rows`, Browse `query_media`, For you, signal feed,
      search, TV channels; `hide_rows` for similar, random, continue watching) and is listed only by
      `media::fetch_reencodes` as the website Home row (after pinned searches, hidden when empty) and the
      `/api/tv/home` shelf `reencodes` (the TV renders any shelf, so 1.62.8 already shows it). Start and end clear
      cached queries, the signed-out TV Home and mark cached pages stale, so it moves within a page view.
      TV channels: schedules holding it are rebuilt when it starts; it rejoins with the next day's schedules.
      Studio, admin and the owner's own lists are untouched. One video at a time (the squeeze runs one).
- [ ] Watch the first results (saved GB, kept/lean share) and tune CRF if most come back "lean".

## 2026-12-22 — "Nyx Origin" in every quality menu (owner: "the quality list still says 1080P")
- [x] Checked first: no 1080p/1440p/480p renditions are left on disk (`_hls_cache` on both drives: 720p, 720p-hevc,
      360p, 144p, original only). The "1080p" in the menus was the untouched original, named by its size in the master.
- [x] Server master names the top rung `nyxframe_player::m3u8::ORIGIN_NAME` ("Nyx Origin"); its size stays in
      RESOLUTION=. `video::source_label`/`LABELS` removed (unused).
- [x] Shared parser: `Variant.height` from RESOLUTION (short side); `current_quality_name` maps old saved names
      (1080p/1440p/original/high/direct -> Nyx Origin, 480p -> 360p).
- [x] Website: height cap reads `Variant.height` (Nyx Origin still fits a big player), saved choice migrated on load,
      telemetry still sends the key "original", master `v=5` (and the prefetch link) skips masters cached under the old name.
- [x] Core (next app release): the "original" key is always shown as Nyx Origin, even from a cached old master.
      Installed apps already show it from the server's master (their menus show the server's names; public masters
      are cached up to an hour).
- [x] Deployed 2026-12-22 15:3x UTC (`nyxframe` only; rollback image `web-stack-nyxframe:pre-origin-20261222`).
- [x] e2e (`rust/e2e`): the HLS check requires NAME="Nyx Origin" and no 1080p/1440p/480p; new browser check opens the
      player's quality menu (NYX_E2E_MENU_SHOT=<png> saves a picture). The music check no longer expects Skip for a
      guest (owner-only since 2026-12-08; it failed on every run). 23/23 on the public site. Ran in a throwaway
      `rust:1-bookworm` + Debian chromium container (no Chromium on the PC).
- [ ] e2e workflow stays skipped until the repo variable NYX_E2E_URL is set (owner's call).

## 2026-12-21 — fixes found by the tvOS interaction sweep (released in 1.62.7; server deployed 2026-12-22 08:45 UTC on the Gentoo PC, `nyxframe` only, rollback image `web-stack-nyxframe:pre-20261222`)
- [x] Radio owner rights: `/listen` (the heartbeat while music plays) never sent `can_control`, and the core and the
      website read a missing field as false, so the owner's station picker and Skip for Everyone vanished every 30 s.
      Server: `broadcast::set_can_control` on `/now` and `/listen` (always explicit, false for guests). Core
      (`music.rs`): a missing field keeps the old value; `account_changed()` asks `/now` straight away on sign in/out
      (`rights_gen`/`rights_read` so a request sent before the change can't count). Apps call it on user change.
      Test: `owner_rights_survive_answers_without_them`.
- [x] Notification wording in one place: `forms/src/notice.rs` (`notice(kind, actor, media_title, preview)`), used by
      web push (`routes/notify.rs`), the notifications page (`pages/social.rs`), the website (`web/src/app.rs`) and the
      apps (core `social.rs::notification_text`). The apps' own list said "Someone did something." for new sign-ins,
      finished uploads, premieres and other newer kinds.
- [x] YouTube comment bodies go through `nyxframe_forms::clean_multiline` when served (`external_comments::shape_comments`):
      one with ~30 empty lines drew a screen-high empty card on Apple TV.
- [ ] Deploy the server after the owner's OK (the `/listen` fix only reaches the website and older app builds then).

## 2026-12-18 — owner plan: 95 features (sync, profiles, social, downloads, player, looks) + "Nyx Origin" ladder
Plan: profiles 15, social 15, downloads 15, account sync 15, player 15, website looks 20, guardrails, speed,
storage at the same quality; the original is the top quality ("Nyx Origin", untouched at any size), ffmpeg makes
only 720p / 360p / 144p. One release per section; owner approved all.
- [x] Section 4 — account sync (server `server/src/sync/`, web `web/src/sync.rs` + `devices.rs`, core `core/src/sync.rs`,
      Swift `Services/SyncService.swift`, `Views/Settings/DevicesView.swift`). Schema `scripts/pg_add_sync.sql` (run at start).
      `guard.rs`: the one "may this person see this post" check for every new feature.
- [x] Section 1 — profiles (server `server/src/channel/`, web `web/src/channel.rs` + trailer/search in `site.rs`,
      profile ratings in `browsex.rs`, core `watching.rs` ChannelExtras + profile management, Swift ProfilesView).
      Schema `scripts/pg_add_channel.sql` (run at start). Open items in `server/src/channel/TODO.md`.
- [x] Section 2 — social (server `server/src/talk/`, web `site.rs` api_actions + `messages.rs`, core `social.rs`,
      Swift repost item). Schema `scripts/pg_add_social.sql`. Open items in `server/src/talk/TODO.md`.
- [x] Section 3 — downloads (server `server/src/dl/`, download page, streamed zips, core offline queue/smart/
      Wi-Fi/offline progress, Swift glue). Schema `scripts/pg_add_downloads.sql`. Open items in `server/src/dl/TODO.md`.
- [x] Section 5 — player. Most of the plan's list was already in `web/src/ui.rs` / `addons.rs` (chapters on the bar,
      A-B repeat, frame step + snapshot, scrub sprites, ambient glow, PiP/mini player, stats, heatmap with a viewer
      minimum, comment dots, clip maker, zoom, transcript search, caption styles). Added: 4× + fine 0.05× steps,
      synced custom keys (`player_keys`), low-power mode (`player_low_power`), iOS Low Power Mode 720p cap.
      Open: chapter side panel with sprite pictures, caption drag, HEVC through MSE, keys/gestures in the apps.
- [x] Section 6 — website look (`forms/src/look.rs` choices + `site()` attributes, theme studio `--s-*` vars with a
      4.5:1 contrast check, `video_accent`; `server/src/user_settings.rs` defaults/validation; `pages/mod.rs` day/night
      theme on the viewer's clock, start-page redirect, video accent; `static/site.css` "Website look, part 2";
      Appearance card in `pages/settings.rs`, live preview/autosave through `web/src/settings.rs`).
      Deferred: nav style, home layout builder, density per page, UI sounds, per-category accents, theme gallery.
- [x] Ladder ("Nyx Origin" + 720p/360p/144p): `video::QUALITIES` is 720/360/144, HEVC only 720p; 1440p/1080p/480p
      are `video::retired_rung` (playlists redirect: 1080/1440 -> original, 480 -> 360; segments of a retired rung are
      never re-encoded; downloads map the same way); `rates_upgrade` deletes retired renditions once idle an hour
      (2026-12-20: 385 x 480p = ~55 GB). Warmer: unviewed -> 360p, watched -> 360p + 720p. Uplink caps 720p/360p/144p.
- [ ] Storage at the same quality: re-check after the retired rungs are gone (`du` per rung in `_hls_cache`); next
      candidates: originals with a fat bitrate (squeeze.rs) and HEVC 720p for the most watched instead of H.264.
- [x] 2026-12-20 owner report: Night Gallery 18+ leak closed (`nocturne/gallery.rs` RISKY_GROUPS for viewers not
      cleared for 18+), soundtrack event loop (core `music.rs` play-event dedupe, no restart past the air slot,
      ended-debounce; server counts one play per listener/track/minute), comment shower (`player/src/shower.rs`,
      web `addons.rs`, core `shower.rs`). Track 35's inflated play count was left as is.
- Public wasm budget (gzip): 356,098 B before → 362,280 B after section 4 (+1.7%), 365,462 B after section 1 (+2.6%), 367,270 B after section 2 (+3.1%), 367,351 B after section 3 (+3.2%), 368,651 B after section 5, 368,690 B after section 6 (+3.5%; plan cap +5% overall: ~5.2 KB left,
  so sections 3/5/6 keep UI server-drawn or in the members module).

## 2026-12-17 — YouTube imports failing ("Requested format is not available")
- [x] Cause: yt-dlp nightly (2026.12.14) needs Node >= 22 for the n-challenge; the Alpine 3.20 image has Node 20.15
      ("JS runtimes: node-20.15.1 (unsupported)"), so YouTube handed back storyboard images only.
- [x] Runtime image moved to Alpine 3.21 (nodejs 22); the Docker build now fails if yt-dlp reports node unsupported.
- [x] Failed playlist videos reset for another try after the redeploy.
- [x] Self-healing JS runtime (`server/src/jsruntime.rs`): at start, after every yt-dlp update and every 20 min the
      server checks `yt-dlp -v`; when the image's Node isn't accepted it fetches the newest LTS musl Node
      (unofficial-builds.nodejs.org, sha256-checked) into `<uploads>/_tools/node/`, puts it first on yt-dlp's PATH and
      keeps it on the newest LTS daily; it's removed once the image's Node works again. No runtime at all: playlist
      downloads pause (no tries used) and the yt-dlp update rolls back to the version that worked.
- [x] Base image updater `baseup/` (nyx-baseup, daily cron): newest Alpine, runtime-only rebuild, tests, swap with
      rollback, pin + changelog commit. See `baseup/TODO.md`.
- [x] Dockerfile: `ARG ALPINE` (the pin) and `ARG BINARY_FROM` (reuse a built binary instead of compiling).
- [ ] Show `js_runtime` (image / server's own / broken) on Admin > YouTube (rust/web admin.rs; needs a WASM
      rebuild). The broken state already shows there as the yt-dlp error.

## 2026-12-17 — guardrails on the upload / playlist / player work, fMP4 switch

### Guardrails (server)
- [x] `upgrades::ready()` / `not_ready()`: features on the new columns stand down (one log line) until the schema
      upgrade ran: playlist sweep + digest, WebSub, presence, drafts; `squeeze` works with or without the column.
- [x] Kill switches `GALLERY_DISABLE_<NAME>=1`: websub, handoff, presence, removed_actions, previews, feed_checks,
      cmaf (new renditions stay MPEG-TS).
- [x] Handoff: only init / chunk / finish / GET job; uploads forced private (no publish_at, pinned); 100 files per
      link per 30 min; a handoff can't mint a handoff; token length capped.
- [x] Presence: only posts the viewer may see; `presence_prune` job every 5 min.
- [x] WebSub notice: bodies over 256 KB ignored (202).
- [x] Preview: 2 listings at a time site-wide (429), cache 40 entries / 3 per user.
- [x] `mark_removed`: a hidden video that comes back is made visible again (playlist's visibility).
- [x] `site_link_ok`: a site import's page link must be https on that import's site (no port / login).
- [x] Trim: start past the end keeps the original; 30 min timeout; result must probe ≥ 0.5 s; exact cut by
      re-encoding (libx264 veryfast crf 18, 4 threads) when the start is > 0.3 s after a keyframe (MP4/MOV, ≤ 30 min).
- [x] `rotate_image`: decode limits (20000 px, 512 MB). Metadata strip behind `catch_unwind`; fuzz test in forms.
- [x] `.kept` files only with 3× their size free; `my_jobs` scans at most 5000 entries; retry 30/h.
- [x] Phone page `X-Robots-Tag: noindex`.

### Guardrails (website)
- [x] quickdrop 50 files / 8 GB; phone picker 50; resume map 50 sessions; context ids 500 and a sanity check.
- [x] warm: skipped on Save-Data / 2G / 3G; only `/api/media/` masters.
- [x] Sleep timer volume restore on pause / off; zoom reset on `emptied`; cast goes through `nyxp:direct`
      (`play_direct`, or `play_native_hls` when there's no plain file).

### fMP4 (CMAF)
- [x] New transcoded H.264 rungs are fMP4 (`video::rung_fmp4`): `.cmaf` marker, one format per rendition (a dir
      with .ts segments stays TS), resumed runs write `init_r.mp4` (checked: ffmpeg 6.1 keeps timestamps on resume).
- [x] Web engine: `Plan::Init`, init segments checked (`cmaf::codecs`), segments appended as they are (`retime`
      per rendition run, re-anchored on a > 0.5 s jump). TS renditions still go through the transmuxer.
- [x] I-frame playlists for fMP4 rungs (`EXT-X-MAP`, video-track byte ranges).
- [ ] Watch after deploy: first plays of new renditions on Chrome, Firefox, Safari (native HLS) and Apple TV.
- [ ] Stream copies ("original") stay MPEG-TS (see `rust/player/TODO.md`).

### Second check (after the user asked whether everything has strict guardrails)
- [x] Exact trims: one re-encode at a time (semaphore), 10 min wait then keyframe cut.
- [x] `init.mp4` served only once `cmaf::init_complete` (moov fits, has tracks), up to 5 s wait.
- [x] iOS precheck: 512 MB per file, 15 s per file.
- [ ] Not browser-tested by hand: folder drop, cast via native HLS, fMP4 playback in Firefox/Chrome/Safari
      (unit tests + live server checks only). Check on real browsers.

### Not done (needs the owner)
- [ ] Cloudflare Early Hints: the API token in `.env` can't edit zone settings (9109). Turn on in the dashboard
      (Speed → Optimization → Early Hints) or give the token "Zone Settings: Edit".

## 2026-12-17 — debug pass + guardrail audit

Whole-project pass (server, core, web wasm, iOS glue): clippy + tests over the workspace, then a guardrail review
of every write route (auth, rate limits), outbound fetches (SSRF), sessions/2FA, request memory, DB and the app core.

### Fixed in this pass
- [x] **CSRF** (`http.rs` `cross_site_write`): the session cookie is SameSite=None and the body parser took any
      content type *containing* `application/json`, so another site could post JSON as a signed-in viewer with a
      no-preflight `text/plain; x=application/json` fetch. Now: cookie-signed writes (no `Authorization`) need an
      `Origin` of this host or an allowed CORS origin (else `Sec-Fetch-Site` same-origin/none); JSON/multipart are
      matched by media type only. Telemetry counter `csrf_blocked`.
- [x] **Request memory budget** (`http.rs` `BIG_BODIES`): buffered bodies over 1 MB (or unsized) reserve their
      size from a 384 MB budget (wait up to 60 s, then 503 + Retry-After); a declared Content-Length over the limit
      is a 413 before any read. Before, N parallel 32 MB posts (no sign-in needed) could OOM the 6 GB host.
- [x] **Web push SSRF** (`webpush.rs` `endpoint_ok`): subscription endpoints must be https on a real push service
      (FCM, Mozilla, Apple, WNS); old rows that aren't are dropped on the next send (answered as 410); push posts
      never follow redirects. Subscribe is rate limited (30/h).
- [x] **2FA**: `POST /api/me/2fa/enroll` reset the secret and switched working 2FA off with no password; now 409
      while 2FA is on. Confirm is limited 10/10 min; password checks (change password, 2FA off) 10/15 min;
      passwords capped at 1024 bytes.
- [x] **DB timeouts** (`db.rs`): `statement_timeout` (`GALLERY_DB_STATEMENT_TIMEOUT_MS`, default 120 s, 0 = off)
      and `idle_in_transaction_session_timeout` 60 s on every pooled connection.
- [x] **App core** (`core/src/transport.rs` `bearer_for`): the token is sent only to the backend's exact origin
      (the old `starts_with(base)` also matched `https://host.evil.test`) and only over https or to loopback http
      (reqwest is outside App Transport Security). Every lock read/write in the core is poison-tolerant now,
      so one panic can't make every later FFI call panic.
- [x] `.env.example`: DB port 3306 -> 5432 (Postgres), new timeout variable documented.

### Open (found, not changed: need a decision or a schema change)
- [ ] **Session revocation**: tokens are stateless HMAC, valid 14 days. Logout, password change and 2FA changes
      don't end other sessions. Proposal: `users.sessions_valid_after timestamptz` (+ `scripts/pg_add_session_epoch.sql`),
      token `iat`, compare in `current_user`/`viewer` (user row is already cached 5 s); "Sign out everywhere" button.
- [ ] Downloader `public_host` checks DNS, then reqwest/yt-dlp resolve again (DNS-rebinding window). Pin the checked
      address per request (`ClientBuilder::resolve`) for the reqwest path; yt-dlp path is owner/allowlist only.
- [ ] Login lockout counts failures per username too: anyone can lock an account out for 15 min with 8 bad tries.
      Consider per-IP-only lockout plus a CAPTCHA/slowdown per username.
- [ ] TOTP codes can be reused inside their 30 s window (no last-used step stored).
- [ ] `viewer()` (optional auth) doesn't check bans; banned users can still read signed-in-only GETs that use it.
- [ ] [iOS] A manual http:// LAN server override (e.g. `http://192.168.1.67:8789`) now signs the app out on purpose;
      use https or 127.0.0.1 for local testing.

## 2026-12-16 — stronger 18+ checks
- [x] `agecheck.rs`: `POST /api/me/age-verification/apple` (the iPhone app's Apple age range answer). 18+ -> verified;
      under 18 -> 18+ off and the account is remembered as under 18 (`nyx_age_checks.minor_at`), after which the
      birthdate form (`verify_age`) refuses it. Apple gives no signed token: the server takes the app's word, like
      the birthdate form
- [x] Admin: `POST /api/admin/users/{id}/age-check/clear` lifts a wrong under-18 flag (site owner only, audited)
- [ ] Admin page button for the clear route (web wasm; route only for now)
- [ ] Next ideas from the 2026-12-16 review: lock the first birthdate, log attempts, Stripe Identity (ID + selfie,
      $1.50/check), wallet digital IDs (Digital Credentials API, `age_over_18`; Rust `isomdl`)

## 2026-12-08 — replace image, yt-dlp nightly, YouTube cookies tab, site radio, video wipe

Owner asked: replace a post's image (upscaled copy), yt-dlp nightly + auto-updater, an admin tab to replace
invalidated YouTube cookies, delete all videos and re-import from every saved playlist (archived too) except
MODDED WARFARE (deleted), and background music as ONE site-wide broadcast.

### Done
- [x] `server/src/replace.rs`: `POST /api/media/{id}/replace` (streamed multipart, images only, uploader or site owner;
      quota counts only growth; new sha/dims/phash/dhash/colour; palette + CLIP embedding forgotten; thumb/preview/
      watermark/original caches dropped; old file deleted when unused; edit history `image` entry). Tests: 3.
- [x] `server/src/ytdlp.rs`: `ytdlp_update` job every 20 min (GitHub nightly tag → PyPI `<y>.<m>.<d>.<hms>.dev0`, pinned
      `pip install "yt-dlp[default]==<v>"` so deps stay stable; failed version retried after 2 h; status in
      `<uploads>/_ytdlp_status.json`). Old daily `pip -U` in `external_comments::sweep` removed. Dockerfile installs
      the newest nightly (`pip index versions --pre`).
- [x] Site cookies: `<uploads>/_secrets/yt-cookies.txt` (0600) wins over the shared read-only `GALLERY_YTDLP_COOKIES`;
      every yt-dlp caller goes through `ytdlp::cookies_path()/private_copy()`. Admin > YouTube (`/api/admin/youtube*`):
      paste/upload cookies.txt or extension JSON (converted), checked (youtube.com sign-in cookies, not expired),
      tested against Watch Later before saving (422 keeps the old ones), Test now, back-to-shared, yt-dlp status +
      Check/Update now. `youtube_cookie_check` job every 6 h; playlist downloads report rotated cookies. Tests: 5.
- [x] `server/src/broadcast.rs` + `player/src/music.rs` `OnAir`: one site radio. Lazy schedule (no task), slot =
      length − crossfade, saved in `<music>/_on_air.json`, catalog cached 30 s and dropped on admin edits.
      `GET /api/background-music/now`, `listen` answers with it, `POST /api/admin/background-music/air`
      (skip / play_now / play_next / station). Night station by site time: compose sets `TZ=America/Chicago`.
- [x] Playlist cap (25 active) no longer applies to the site owner.
- [x] Video wipe (2026-12-08, owner chose "keep the 56 direct uploads"): every video with a YouTube id deleted
      (rows + originals + caches), MODDED WARFARE import deleted, all 56 remaining playlists un-archived and every
      item re-queued as pending. Script kept in the session scratchpad only (one-off).

- [x] Squeeze (`server/src/squeeze.rs`, job `squeeze` every 10 min): imported YouTube originals re-encoded once
      with h264_vaapi at 65% of their video bitrate (`-fps_mode passthrough`, keyframe per segment, audio copied),
      kept only when ≤85% of the size and SSIM ≥ 0.975 over three 6 s windows (GPU-decoded, matched by time:
      frame numbers differ between the files). Results in table `media_squeeze` (created by the job). Sample
      2026-12-08: 262 MB → 176 MB (−33%), SSIM 0.985. Direct uploads untouched. `GALLERY_SQUEEZE=0` off,
      `GALLERY_SQUEEZE_RATIO`, `GALLERY_SQUEEZE_MIN_SSIM`. (Replaced by x264 on 2026-12-22, see that section.)
- [x] Warmer: a video with no views gets only 480p ahead of time (all rungs of a new 10-min 1080p import were
      ~340 MB, twice the squeezed original); imports wait for their squeeze before any warming. Squeeze skips
      videos with a viewer request (`.last_watched`) or a view in the last 3 h.
- [x] Apple 1080p HEVC rung removed: Mesa hevc_vaapi + FFmpeg 6.1 code 1080-line keyframes as 1088 lines with
      no crop (sample entry says 1080). HEVC rungs now need both sides in multiples of 16 (`hevc_dims_ok`).
      Alpine 3.22 (Mesa 25.1) has the same bug; alpine:edge (FFmpeg 9.1) wrote a corrupt stream.
- [x] **GPU hang guardrails** (`server/src/gpu.rs`, 2026-12-08). Incident: 18:44 VCN page fault under a niced
      ffmpeg; it stuck in the kernel (state D), the container's init waited on it forever, Docker couldn't stop
      the container and the deploy left the site down until a reboot. Now:
      - every GPU ffmpeg (HLS rungs, MP4 downloads, squeeze encode + SSIM, clips) runs in container
        `nyxframe-gpu` (`nyxframe gpu-worker`, socket `/run/nyxframe-gpu/worker.sock`, `GALLERY_GPU_WORKER`);
        the site container has no /dev/dri. The server starts `nyxframe gpu-exec -- <argv>` (`gpu::route`), a relay
        that behaves like the ffmpeg (stdout/stderr/exit code; killing it kills the job within ms; heartbeats make
        its /proc rchar move with the ffmpeg's I/O so `wait_supervised` still works).
      - worker kills: a thread in the GPU driver (wchan dma_fence/drm_/amdgpu/ttm_) 60 s, no I/O stall+30 s, disk
        wait 15 min. Not dead 30 s after SIGKILL → **wedged** (final until reboot). Driver crash dump
        (`/sys/class/drm/renderD128/device/devcoredump`) → paused 2 min, then a 1 s test encode → ok / paused /
        wedged. Probe failing → broken, retried every 10 min.
      - not ok → jobs refused (exit 255 = "stopped on purpose"), `vaapi_available` false, finished renditions still
        play; server polls health every 15 s, owner gets a Discord DM + audit `gpu_alert` on each change; Admin >
        Speed shows it. Without `GALLERY_GPU_WORKER` ffmpeg runs in-process with the same wedge check.
      - Deploy: `docker compose build nyxframe && docker compose up -d nyxframe nyxframe-gpu`. If nyxframe-gpu is
        wedged, `docker compose up -d --no-deps nyxframe` only (it can't be stopped until a reboot).
      - Don't test experimental Mesa/FFmpeg builds against the live GPU: the 16:56 hung kworkers started with
        such tests, before the 18:44 fault.

### Open
- [ ] HEVC originals (~20% smaller again at the same SSIM) once the encoder headers are right; needs HEVC in
      `nyxframe_player::transmux`, an fMP4 "original" copy and CODECS filtering in the web player.
- [ ] Watch the re-import (Admin > Playlists): ~1,300 videos at 4 per pass; check FASTSSD / pgstore free space daily.
- [ ] First `ytdlp_update` runs: Admin > YouTube should show the newest nightly installed.
- [ ] Owner: paste fresh cookies in Admin > YouTube (currently still the shared music-bot file).
- [ ] `music_prefs.station/radio` and `music_hidden` are unused now (kept for old app builds); drop later.

## 2026-12-07 — 15 watching features + watching/browsing improvements (owner: "I like all of them! … stability and server responsiveness, not much memory or cpu")

Code: `server/src/watch/` (one module per feature, `mod.rs` documents them), web `web/src/watchx.rs`
(player add-on) + `web/src/browsex.rs` (cards, search, pages), core `core/src/watching.rs` (apps), Swift
`ios/ImageGallery/Sources/Views/Watching/`, `Services/WatchingPreferences.swift`, TV `Screens/ChannelsScreen.swift`.
Schema: `scripts/pg_add_watch_features.sql`.

### Done
- [x] Profiles (cookie `nyx_profile` / header `X-Nyx-Profile`, kids = no adult, PINs), progress/queue/notes/prefs per profile
- [x] Play queue + "Play next" (cards, watch page Up Next consumes it), "Your queue" row in Library
- [x] Skip intro/recap/credits (Haitsma–Kalker fingerprints from `audio_scan`, matched across a series), binge
- [x] SponsorBlock for imported YouTube (auto-skip sponsor with Undo)
- [x] Transcript panel + find-in-video marks; translated captions (Whisper translate, queue capped at 50)
- [x] Auto chapters (TextTiling-lite on the transcript, scene-cut fallback), editable in Studio
- [x] Even volume (BS.1770 loudness) + night mode (web compressor), smart speed through silences
- [x] Notes at a moment (N key), Library > Notes page
- [x] Premieres (Studio checkbox, countdown page, reminders, server-hosted party room when it starts)
- [x] Nyx Channels (deterministic per-day schedules, `/channels`, TV tab)
- [x] Audio only (server strips video PIDs from finished TS rungs; never starts an encode)
- [x] Hide & mute (posts, tags, creators; never hides your own posts; Settings > Hidden)
- [x] Series pages, card progress bars + watched dim, length filter + hide watched, pinned saved searches,
      instant typo-tolerant suggestions + related tags, back keeps place, keyboard J/K/Q/H, scrub previews
- [x] Per-creator speed/quality/captions, prefetch next at 75%, data saver
- [x] Server tests (watch:: 24 new), core tests (watching 6), player ts audio_only test

### Open
- [ ] Apply `scripts/pg_add_watch_features.sql` on deploy (dry-run in a transaction passed 2026-12-07)
- [ ] Watch the first runs of `audio_scan`, `auto_chapters`, `premieres` jobs (Admin > Jobs) for CPU/disk
- [ ] Apps: profile management (create/rename/PIN) is website-only; apps can switch only
- [ ] Apps: transcript on Apple TV, notes list, premieres row and channels on iPhone
- [ ] e2e harness pass over /channels, /profiles, /library/notes, /settings/hidden, card menu

## Done 2026-12-07 — AltStore source icon
- Lumisound's icon in the source/Apps page was the old "S" logo; `static/public/lumisound.png` is now the iOS AppIcon-1024 at 256 px. Deployed, commit 1aeab24.
- Icon URLs (`pages::info::img_url`) carry `?v=<FNV hash of the bytes>`, so SideStore/AltStore/browsers refetch a changed icon. When an app's icon changes, replace its PNG here (and SwarmPanel `static/images/` keeps its own copy, still the old Lumisound logo).

## Done 2026-12-06 (round 2) — storage, many viewers, slow SQL, short renditions, codecs
Measured first (2026-12-06 ~21:05, read-only): FASTSSD 39 GB free of 234 (media 77.7, `_hls_cache` 54.0,
`_original_cache` 5.3); pgstore 50 GB free of 688 (7.3%, under the 8% trim floor; media 602.9, `_hls_cache` 48.4).
HLS 107 GB: 480p 584 dirs / 40.9 GB, 720p 266 / 28.1, stream copies 29 / 23.2 (all < 7 h old), 720p-hevc 21 / 8.9,
144p 134 / 4.0, 360p 56 / 1.9. `.last_watched` was never written (trim LRU = encode time).
- [x] **Short renditions** (`video.rs` readiness section): 18 of 910 finished renditions played short (4.7 GB):
      15 pieced together after restarts served the *last run's* playlist (e.g. 5747 480p 961 s of 1033 s,
      6673 720p 223 s of 1101 s), 3 marked done by the old "ENDLIST + 97%" rule with the tail missing
      (6704 720p-hevc 45 segments / 271 s). Plus SIGTERM stubs: a terminated ffmpeg closes the segment it was
      writing (5747 seg 11 = 0.17 s); a size + PTS scan found 102 cut-off segments in 89 transcoded renditions
      (8 of them marked finished). Fix: a rendition is ready only when the playlist covers the whole video with
      every segment on disk (`playlist_covers`, `audit`, `stub_segments`, `small_segments` +
      `ts_video_seconds`), finished ones get the whole-video playlist written back + `.complete`; encoders are
      stopped with SIGKILL (`kill_encoder`, also the idle reaper); stubs dropped before a re-run; a re-run starts
      at the first gap and stops when the gaps are filled (`-t`); stream copies always cut at the planned
      keyframes (segment muxer, verified from 0 on a mixed-IDR source: every segment starts with an IDR);
      tiny tails (< 0.1 s) folded into the last segment (7 renditions never finished because of one).
      Doctor check `truncated_renditions` (`video::repair`): rewrite playlist / reopen / remove copy / drop stubs.
      Players: master `pv=2` on playlist URLs, web master `v=4`, ready playlists cached 1 day not 1 year.
- [x] **Many viewers** (`video.rs`): "busy" 503s on the stream copy (269 in 7 days; one viewer retried 30 s
      and gave up) came from copies of videos nobody watched holding all 3 slots: a waiting viewer now stops
      the most idle copy (`preempt_idle_copy`, 20 s idle / 180 s paused) and waits up to 6 s for a slot.
      Copies read at 8x playback (`-readrate`, `GALLERY_COPY_READRATE`) instead of ~50x, so the USB drives
      keep serving segments.
- [x] **Codecs**: hardware (Radeon 610M) encodes H.264 + HEVC only (AV1/VP9 VAAPI: EINVAL). Measured on two
      real 1080p clips at 720p: HEVC at 60% of the H.264 bitrate = same SSIM (0.9767 vs 0.9770; 0.9697 vs
      0.9712), 26-38% smaller, same encode speed. Apple players: a made HEVC rung replaces its H.264 twin in the
      master; CODECS on every line (rungs from the encoder's real profile bytes, stream copy from a probe of the
      source, `SourceInfo.avc/aac`, backfilled). `-level` now passed as level_idc (360p said 3, HEVC said 4).
- [x] **Storage**: `trim_needs` (a low drive sheds when rebalancing can't help), warmer only for videos
      uploaded/watched in 30 days and only when the landing drive keeps 14% free (`warm_room`),
      `flush_watch_marks` writes `.last_watched`, upload guard (`storage::upload_room`, 10 GB reserve, 507 +
      clear message, nudges the trim), per-account quota (`GALLERY_USER_QUOTA_GB`, owners exempt, optional
      `users.storage_quota_bytes`), admin Storage shows quota use.
- [x] **SQL**: pg_stat_statements since 2026-11-25: the colour-search browse query was 93% of DB time
      (114,772 calls, 58.8 ms mean) in its pre-0452c20 shape; now 8 ms with the feed index (not called since).
      Left: `scripts/pg_add_kind_id_index.sql` (warmer listing, 229k calls, 2.7 ms -> index scan).
### Open
- [x] Apply `scripts/pg_add_kind_id_index.sql` and `pg_add_user_storage_quota.sql` (both applied; quota column 2026-12-07).
- [x] Default `GALLERY_USER_QUOTA_GB=10` in `.env` (2026-12-07). Per-account override from the admin user drawer
      (`POST /api/admin/users/{id}/quota {gb: null|0|N}`, audited as `storage_quota`); upload page shows the
      uploader's use (`upload::usage_line`).
- [ ] Optional: count an account's renditions/HLS cache in its quota (today: originals only).
- [ ] First trim after deploy sheds ~19 GB (214 renditions older than a day) on the terabyte store
      (needs 40 GB to reach 12%); lower `GALLERY_HLS_MIN_FREE_PCT` to soften.
- [ ] HEVC on a viewer's request (fMP4 restarts mid-video untested), web HEVC via MSE fMP4 passthrough.
- [ ] AV1: no hardware encoder; CPU SVT-AV1 preset 10 (2 threads) did 720p at 3x realtime, SSIM 0.9736 at
      1.2 Mbit/s: an idle-time option later, but only Apple A17/M3+ and recent browsers decode it.

## 2026-12-06 — storage tricks + ms on every call (owner: "new storage optimization tricks, optimize ms")
Measured first (host, read-only): FASTSSD 22 GB free of 234 (media 77.7 GB, `_hls_cache` 67.9 GB,
`_original_cache` 8.9 GB, quarantine 1.4 GB, thumbs 1.2 GB, previews 0.9 GB); pgstore 52.6 GB free of 688
(media 603 GB, `_hls_cache` 45.7 GB). HLS cache 1,128 renditions / 119 GB (480p 44.8, 720p 33.6, stream copies
27.2, 720p-hevc 8.2, 144p 3.8). DB 150 MB (telemetry 7.5 MB: retention already fine). Duplicate originals:
none (uploads are content-addressed; 4 same-sha pairs already share one file).
- [x] **Original-bytes cache dedupe** (storage doctor check `original_cache`, `cleanup.rs`): all 1,362 files in
      `_original_cache` (1,331 images 5.47 GB + 31 videos 3.87 GB) are copies of originals that sit on the same
      drive (sampled: sha256 = the post's content_sha256). Made when originals lived in the DB; `source_path`
      preferred them. A copy goes only after a byte-for-byte compare with the original (or when its size isn't
      the post's, so no reader accepts it: 2 videos, 0.38 GB). Copies on another drive than their original, or
      next to an original that doesn't match its row, are left alone. Up to `GALLERY_ORIGINAL_CACHE_COMPARE_GB`
      (default 4) compared per pass, pauses while the disks stall, page cache dropped after each compare.
      Expected: ~9 GB back on FASTSSD over the first 2-3 doctor passes (every 6 h; or Admin > Storage > Clean up now).
- [x] **Fat renditions** (`jobs::hls_trim`, `GALLERY_HLS_FAT_RATIO`, default 0.9, 0 = off): a finished transcoded
      rung whose bytes are >= 90% of its whole source (fewer pixels at the same bitrate = bigger and worse than
      the original) goes once nobody watched it for 24 h, and is marked evicted (warmer won't redo it; a viewer
      gets a new one at the capped bitrate, ~50% of the source). 104 rungs / 11.8 GB match today, 93 / 11.4 GB
      idle; 108 of the >=0.8 ones were encoded before `encode_rates` capped rungs (2026-12-01).
- [x] **Stale markers pinned renditions forever**: `hls_trim` skipped any dir with a `.pid` file even when its
      ffmpeg was long gone (625 + 6027 stream copies, 0.85 GB, 13 days). Now busy = ffmpeg running or a
      `.pending` re-stamped within the hour (`jobs::rendition_busy`); `stale_cleanup` also drops the stale
      `.pending` of a finished rendition.
- [x] **RAM cache revalidates instead of expiring** (`ramcache.rs`): entries keep the file's (size, mtime); after
      30 min one stat decides (unchanged = kept) instead of dropping hot thumbnails and re-reading them from the
      USB disk. Admin > Speed showed bursts of 9 cached grid thumbs at 380-680 ms each while video streamed.
- [x] **playback-extras**: file checks (sprite / captions, USB disk) and the description query run together;
      the duplicate sprite stat pair is gone (was 266-521 ms in slow requests, 5 queries).
- [x] **Image warmer idle laps**: a lap that rendered nothing waits `GALLERY_IMAGE_WARMER_IDLE_SECS` (900) instead
      of 60 s and writes no telemetry row (36,006 listing queries in 41 h, all no-ops; its "pass_done" rows were
      15,886 of the 30,441 rows in telemetry_events; uploads warm their own renditions).
- [x] **Feed pages in two steps** (`media::paged_sql`, used by `fetch_feed`, `query_media` = GET /api/media,
      for-you): the page's ids first from a narrow scan, then the full rows (likes / comments / bookmark checks /
      description) for those ids only. Before, every row the sort touched and every row an OFFSET skipped
      carried the whole select list: the list SELECT was the top statement in Admin > Speed (24,536 calls in
      41 h, mean 41.8 ms, 1,025 s of DB time). EXPLAIN ANALYZE (anon, 5,632 posts): newest 15 -> 8 ms, page 41
      31 -> 10 ms, trending 30 -> 19 ms; same rows in the same order (checked by md5 of the ids, popular sort).
- [x] **Trending / for-you math in float8**: `EXTRACT(EPOCH ...)` is numeric, and numeric `POWER(x, 1.5)` for every
      post was most of the trending query (90 -> 32 ms one-step, same order).
- [ ] Apply `scripts/pg_add_feed_indexes.sql` (partial index on pinned_at DESC NULLS LAST, created_at DESC; CONCURRENTLY,
      no lock): lets the id step stop after the first page instead of scanning the 16 MB table (expected first
      page ~1-2 ms). Check with the EXPLAIN in the script.
- [ ] After deploy: Admin > Storage > storage doctor "Original copies already on disk" (found / freed); `df` on
      FASTSSD should gain ~9 GB within a day. `hls_cache_trim` summary shows `fat_trimmed`.
- [ ] Watch Admin > Speed thumb.webp p95 and `playback-extras` after a day of traffic.
- [ ] Not done (why): lossless PNG re-encode of originals (7.7 GB of PNG wallpapers; the site serves byte-exact
      originals and content addresses / dedupe use their sha256, see plan item 6 below); zstd for
      `_external_comments` (139 MB, ~0.1 GB to win, parsed per page view); dropping 720p-hevc twins (8.2 GB, they
      are the Apple players' rung); WASM bundle (already Brotli-11 precompressed: 240 KB public / 326 KB full,
      modulepreload + preload, wasm-opt was tried and lost on gzip size).

## 2026-12-02 — "This video couldn't load" on seek + automatic tags
- [x] Seek errors: telemetry showed every web failure was direct MP4 play, MEDIA_ERR_DECODE (code 3) after
      playback started, all 3 recoveries failed (posts 6563, 6336, 5959, 5953). Cause: YouTube imports mark
      open-GOP I-frames (NAL 1) as sync samples in `stss` next to real IDR frames (NAL 5); a seek restarts
      decoding there and the B-frames after it reference pictures before it. Reproduced in Chromium (6563 at
      150 s: "PIPELINE_ERROR_DECODE ... is_key_frame=0"). Files that play fine have IDR-only sync samples.
- [x] Fix `server/src/mp4sync.rs`: one scan per source (moov + a few bytes per keyframe) kept as
      `_extras_cache/<id>/sync.{idr,patch}`; `/file` splices in an `stss` listing only IDR frames, padded with
      a `free` box to the same length (file on disk untouched, Range offsets unchanged). Stream-copy HLS cuts
      only at IDR frames too (kept keyframe scans of affected sources are redone). Scans: first play, upload,
      and the `keyframe_backfill` job (60 per pass). Direct URLs carry `?sv=1` so browsers drop old moovs.
- [x] Deployed 2026-12-02: Chromium 29/29 random seeks pass on 6563, 5953, 6336, 5959 (local + public URL);
      before: decode error. A video never scanned still gets the old table on its very first play (the scan
      runs then, ~1-75 s on the USB disks); `keyframe_backfill` scans the rest of the library at idle.
- [ ] Watch `media_playback` errors with code 3 over the next days (should drop to ~0).
- [x] Auto tags `server/src/autotag.rs` + `autotag_kb.json` (247 entities): alias dictionary with context
      rules for ambiguous names (Foxy, Mira, Shadow, Cell...), booru-style implications (rumi -> huntrix ->
      kpop-demon-hunters), YouTube keywords kept only when they name a known entity, plus the site's own
      category/subcategory names as learned vocabulary. Runs in `upload::finalize` (site, iPhone, chunked,
      playlist imports) and the analyze endpoint; uploader's tags first and never dropped. Playlist imports
      now pass YouTube tags, channel and playlist name (`source_tags_json`, `source_channel`, `source_playlist`).
- [x] Backfill (`autotag_backfill` job, at start + every 6 h): tagged all 393 posts that had no tags; posts
      with any tag are never changed (e.g. 6671-6675 keep the playlist-wide `Food` tag).
- [x] Playlist placement (`autotag::PlaylistMenu`): a playlist's subcategories and tags were put on every video
      (each Mankaroy video was in all 9 subcategories, every MODDED WARFARE post in all 4, "Food" on every
      Markiplier Makes video). They're now a menu: games / platforms / topics / formats (and multi-word names)
      go only on the videos whose title or YouTube keywords name them (KB aliases count: "MKWii" = Mario Kart,
      "video ends" = Challenges, "rom hack" = Mods, "Pancakes" = food); cast / co-host names, genres, creators,
      names of the playlist itself, and names no title mentions stay on all; buckets ("Entertainment",
      "Other") only get videos nothing else matched. `playlists::form_for` sends `candidate_subcategory_names_json`,
      `candidate_tags`, `playlist_import_id`; `upload::finalize` picks per video against all the playlist's titles.
- [x] Re-placed and re-tagged all 2,102 existing playlist posts (2026-12-02): offline Rust run
      (`autotag::tests::placement_dry_run`, NYX_PLACEMENT_OUT) + one SQL transaction. Mankaroy now: 225
      Entertainment, 27 NSMBW, 25 Challenges, 17 Mario Kart, 6 Wii Sports, 6 Mods, 3 Luigi's Mansion, 2 DK
      Bananza, 1 Directs. MODDED WARFARE: PS5 only on PS5 videos, Jailbreak News only on news. Tags lowercase,
      stale ones that just spelled out the old placement dropped, "markimoo"/"mark" gone, people's own tags kept.
      Backups: tables `backup_20261202_media_tags_subs`, `backup_20261202_media_item_subcategories` (drop after
      a week if nobody complains).
- [x] Extra categories from a playlist are picked per video too (`PlaylistMenu::categories`): only a game,
      platform, event or topic, or a name built on one ("PS5 Piracy" -> ps5, "Console Jailbreaks" -> jailbreak),
      is per video; creators, franchises, genres, formats and themes stay on all. Existing posts: remove-only
      (a category someone took off by hand isn't put back). MODDED WARFARE now: Jailbreaks / Console
      Jailbreaks 504, PS5 Piracy 321 (was all 1016 each); 2 SonScotty animations lost "Garry's Mod".
      Backups: `backup_20261202_media_item_categories`, `backup_20261202b_media_tags`.
- [ ] 2 posts now have no subcategory (e.g. SnapCube "Sonic Destruction": none of its 4 game subcategories fit).
- [ ] Grow `autotag_kb.json` as new franchises show up (add aliases + `i` implications + `c` context).


## 2026-12-01 — owner zip "Revamp the Offset Browsing in NyxFrame"
- [x] Background music: uploads capped at 32 MB by the request limit and links failed silently (long mixes > 60 MB /
      5 min download, no cookies during the IPv4 bot wall). Now: upload route allows 95 MB (Cloudflare's cap),
      files stream to `<music drive>/_music/.incoming` and are moved (not held in memory), imports take up to 4 h
      (`--match-filter`), signed in first then signed out, conversions get length/8 time. Every import is a job
      the admin page (web + iPhone) shows: waiting / downloading / converting / added / failed + yt-dlp's reason.
      iPhone admin can upload files and import single links now (core `admin_upload_music`, `admin_import_music`).
- [x] Apple TV "Live" mode: (1) the I-frame (scrub) playlist was EVENT while a rendition encoded -> AVPlayer
      treated the video as live; now always VOD. (2) the stream copy's plan needs a full keyframe scan; the server
      waited 3 s then served the growing playlist (long videos on USB disks). The scan is now kept per source
      (`_extras_cache/<id>/keyframes.{cuts,plan}`), made right after upload and by the `keyframe_backfill` job for
      the library (idle IO, nobody watching), and the playlist waits up to 15 s for it. Growing playlists still
      served are logged once as hls_error `growing_playlist` — watch it.
- [x] End cards: `endcards.rs` imports YouTube end screens (watch page player response, signed-in cookies),
      `_external_comments/<id>.endcards.json`; new uploads after 20 s, the `end_cards` job fills the library
      (20 per 10 min, pauses 3 h on a bot check), refresh monthly. Served in `playback-extras.end_cards`;
      video cards on Nyxframe point at that post. Web: overlay placed over the picture (`addons.rs`), iPhone:
      overlay in NyxPlayerView, Apple TV: contextual actions near the end. Shared logic `player/src/endcards.rs`.
- [x] Storage: stream copies ("original" rung: byte-for-byte the source in TS) are dropped 6 h after the last view
      (`GALLERY_HLS_KEEP_COPY_HOURS`); they were 32 GB of the 137 GB HLS cache.
- [x] Apple TV redesign: Home "Marquee", detail "liner notes", Account "control room"; widths follow the screen
      (the sidebar made fixed 1060-px stages push rows off the right edge: "W at" party button).
- [ ] Device check on Apple TV: Marquee rotation pauses on focus, end-card actions, no Live badge on long videos.
- [ ] Watch `end_cards` job progress (2,226 YouTube posts) and `keyframe_backfill` (2,279 videos).

### Storage & compression plan (for a big library)
Measured 2026-12-01: 2,279 videos = 633 GB of sources, all H.264 + AAC, median 1.4 Mbps (bpp 0.022; p99 6.1 Mbps) —
already lean; 3,323 images = 12 GB (1,252 PNG wallpapers = 7.7 GB). HLS cache 137 GB (720p 49 GB, copies 32 GB).
1. Done: per-title rung bitrates (never above what the source had for those pixels) — `encode_rates`.
2. Done: stream copies are throwaway (above); transcoded rungs (real encoder time) keep the cache space.
3. Done: instant VOD plans for every rung (`.plan` from duration, keyframe scan kept per source) = any video starts
   at once in any quality, without pre-encoding the library.
4. Next: zero-copy original — serve the source's own keyframe ranges as segments (fMP4/TS on the fly, like
   nginx-vod-module) instead of writing the copy at all. Biggest structural win; needs segment-boundary audio care.
5. Next: future uploads over a bitrate ceiling per size/fps (1080p30 > 8 Mbps, 1080p60 > 12, 4K > 35) re-encoded
   once with x264 CRF 19 at idle, kept only if >= 25 % smaller and SSIM >= 0.985 on three sampled windows.
   (Not worth it for today's library: nothing is over the ceilings.)
6. Next: lossless PNG optimisation (oxipng, pixel-identical, ~15-25 % on wallpapers) with the content address
   rewritten (sha256 names) and previews kept (same pixels).
7. Not recommended now: HEVC/AV1 re-encodes of the H.264 sources (a second generation of loss on already-thin
   1.4 Mbps YouTube encodes; this GPU can't encode AV1; browsers need H.264 for the copy rung).
8. Hardware: FASTSSD sits on a USB2 hub (10 Gbps USB-C port free); pgstore 92 % full — more disk is the real
   capacity lever for "a big site".

Updated 2026-11-29 (CPU: captions decoder + backlog pacing, ffmpeg hang watchdog + thread caps; Discord panel).


## Done (2026-11-30) — passkeys + auto-release
- Server `server/src/passkeys.rs` (webauthn-rs 0.5, table nyx_passkeys): add/remove in Settings > Passkeys, "Sign in with a passkey" on /login, and `/app-auth` for the apps (passkey or password, then `nyxframe://auth?code=` + PKCE, `POST /api/auth/app-code`). Browser side is Rust/WASM (`web/src/passkey.rs`).
- Core `core/src/signin.rs` (`app_signin_start/finish`); iOS `BrowserSignIn.swift` (ASWebAuthenticationSession), Login "Sign in with a passkey", Settings "Set up a passkey". Sideloaded apps can't hold Associated Domains, so the passkey runs in Apple's sign-in sheet (Safari's iCloud Keychain passkeys).
- Dockerfiles: OpenSSL static (`openssl-libs-static`, `OPENSSL_STATIC=1`) for webauthn-rs.
- e2e: `NYX_E2E_PASSKEYS=1` against https runs a passkey add + sign-in with Chrome's virtual authenticator (throwaway `e2epk*` account: delete it afterwards). `LUMI_E2E_URL` does the same for Lumisound's bridge `/app-auth`.
- Auto release: `.github/workflows/auto-release.yml` + `.github/scripts/next-version.sh`; a green "Build iOS IPA" on main tags + dispatches "Release iOS + tvOS".

## To do (passkeys)
- Apple TV has no browser: TV sign-in stays device-link (approve from the phone, which can use its passkey).
- Check a real iPhone once: sheet opens, Face ID saves the passkey, app gets signed in.

## Done (2026-11-30) — long seeks, "live mode" on Apple TV
- [x] While a rendition encoded, players got ffmpeg's growing EVENT playlist (no ENDLIST): Apple TV showed old/long
      videos as live, a resume point or long jump past the encoded part went back to the start, far seeks asked
      for segments that didn't exist. Now every rendition has its full plan (`.plan`) from the start and the
      server serves it as a VOD playlist: transcoded rungs = 6 s each (forced keyframes), stream copy = the
      source's keyframe cuts (`.cuts`, one ffprobe pass; matched finished renditions exactly)
- [x] A segment > 5 ahead of the encoder (or behind where it started) restarts it there (`start_segment`):
      transcodes `-ss` + `-output_ts_offset` (+ the video stream's start time) + `-start_number`; stream copies
      the segment muxer at the planned cuts (`-copyts`, cut times 1 ms early). Verified: restarted segments
      have the same first timestamp and frame count as a straight-through run (VAAPI 720p and stream copy,
      62/62 segments). Max one restart per rendition per 3 s; a replaced run doesn't clean up its successor
- [x] A rendition finished in pieces counts as ready when every planned segment exists
- [ ] Deploy and watch hls_error telemetry; Apple TV check on device

## 2026-11-29 — CPU spikes + community Discord panel
Found: `nyxframe` averaged 1.74 cores over 15 h. Three `nyx-ml-*` threads (Whisper auto captions) ran nonstop on a
1,409-video backlog (~0.6x realtime), and one 720p HLS encode had sat 2 h 17 min at 100% of a core inside Mesa's
VA-API driver (libgallium_drv_video busy-wait) without writing a segment.
- [x] `ml/src/whisper_model.rs`: own encoder/decoder over the same weights with a self-attention KV cache (candle's
      decoder re-ran every earlier token each step). `ml/tests/whisper_cached.rs` (ignored; NYX_WHISPER_DIR +
      NYX_WHISPER_PCM): encoder diff 0, identical 60-token greedy sequence, decoder 2.8x faster; full 180 s clip at
      4.15x realtime (was ~1.5x in production), same caption text as the stored transcript
- [x] ML threads: nice 15 + SCHED_IDLE (only otherwise-idle CPU)
- [x] Backlog pacing: after an old video nobody asked for, captions rest as long as it took
      (`GALLERY_CAPTION_BACKLOG_REST`, default 1); videos someone opens skip the wait
- [x] `video::wait_supervised`: an ffmpeg that reads and writes nothing for `GALLERY_FFMPEG_STALL_SECS` (120) and isn't
      in disk wait is killed as hung; the rendition gets `.swdecode` and its next run decodes on the CPU (still
      encodes on the GPU), so a driver hang can't repeat on the same file
- [x] Background ffmpeg decoders capped at `GALLERY_FFMPEG_THREADS` (2; viewer-waiting renders 4) with
      filter_threads 1: posters, scene scans, sprites and webp renditions took every core for a moment before
- [x] Rungs the GPU can't encode are skipped like no-shrink rungs (`video::upscale_or_same`): h264_vaapi on the
      Radeon only does 256x128 and up, so a portrait video's 144p (192x256) failed with EINVAL (exit 234) on every try.
      `GALLERY_VAAPI_MIN_WIDTH` / `_HEIGHT` override the limits
- [x] `server/src/community.rs`: Discord invite panel (icon, name, description, online, members, Join) on Home (after
      Trending) and Apps; data from Discord's public invite endpoint every 5 min in the background (never on a
      request), `GET /api/community/discord` JSON; `GALLERY_DISCORD_INVITE` overrides the code
- [x] `core/src/community.rs` (UniFFI): `community_info` (instant), `community_refresh` (async, 5 min cache),
      `community_invite_url`, `community_count_label` -- the iOS/tvOS cards only draw it

## 2026-11-24 — Apple TV upgrades (server, core, player crate)
- [x] `tv.rs` (server): device link (`/api/auth/device/start|poll|approve`, `/link` page; in-memory codes, 10 min,
      8 chars without vowels/lookalikes, poll pace 2 s, approve rate-limited, POST /link same-origin only),
      `/api/tv/home` (parallel, anon copy 60 s), `/api/me/unread` (one round trip)
- [x] HLS: `iframes.m3u8` per rendition (byte ranges of each segment's first frame; `iframes.idx` cache), segments
      honour Range (scrub reads don't mark a rendition watched), per-quality master has RESOLUTION / FRAME-RATE /
      CODECS / I-frame line and swaps in a ready `-hevc` rung for Apple players; full master gets FRAME-RATE
- [x] `SourceInfo.fps` (probed with the rest; old files get it from `source_info_backfill`, -1 = no rate)
- [x] core `tv.rs` (see ios/TODO.md) + `qrcode` crate
- [ ] Watch Admin > Speed for `iframes.m3u8` timings after deploy (first request per rendition reads one keyframe
      per segment)

## 2026-11-24 — AltStore source descriptions (`/altstore.json`, `routes/projects.rs` STORE)
- [x] Rewrote subtitle + description for all 7 apps (Lumisound, Lumisound TV, Nyxframe, Nyxframe TV, PixelBoost,
      SwarmPanel, SwarmPanel TV) from each app's README / release notes / what the IPA actually ships (no Watch
      app in the Lumisound IPA, so it isn't mentioned); plain text with section headings + "•" bullets so it reads
      the same in AltStore, SideStore, Signulous and Feather
- [x] Source-level `description` added (AltStore 2 field)
- [ ] When an app gains or loses a headline feature, update its STORE entry (descriptions are hand-written)
- [ ] Optional: screenshotURLs are still empty for every app; per-version `localizedDescription` is only
      "Version X" / "Build N" (could carry release-note highlights)

## 2026-11-23 — lag under real traffic (Admin > Speed: playlist.m3u8 p95 20 s, master p95 54 s, /file p95 7.6 s)
Measured on the host: DB is fine (Nyxframe statements < 1 ms avg); the terabyte HDD sat at 100% busy doing
25–100 random IOPS, IO pressure 73% "some" / 46% "full". Every slow request touched a disk.
- [x] **Rebalance ping-pong** (`jobs::rebalance`): pgstore 10.8% free, FASTSSD 16.6%; each pass pushed ~29 GB onto
      the FASTSSD (leaving it ~4% free), so the next pass moved it all back (32 GB at 03:18 UTC, again at 04:45).
      Now the destination must stay over HIGH (20%) after the move (else the HLS trim frees space), a pass stops
      while the disks are stalled or anyone streamed in the last 2 min (`video::watched_within`), and
      `storage::move_dir` calls `syncfs` every 32 MB so dirty pages don't throttle live transcodes
- [x] Disk-stall gate (`spawn_loop` disk_heavy) now also covers storage_rebalance, auto_captions,
      clip_embeddings, music_migrate, source_info_backfill
- [x] `storage::place` / `find` cache where a path lives (60 s, cleared by every `invalidate()` = moves, trims,
      deletes) and do their stats via `util::blocking`; each segment/playlist request statted both drives
- [x] `playback-extras`: the sprite job's rendition lookup + ffprobe run in the background (was inline, 5–22 s)
- [x] New job `source_info_backfill` (10 min): probes source size/bitrate ahead of time, most viewed first,
      20 per pass, only when nobody streams; first-view `hls/master.m3u8` no longer waits on an ffprobe (only
      505 of 1815 videos had it)
- [x] `file_reply`: ranges ≥ 4 MB read in 1 MB chunks with POSIX_FADV_SEQUENTIAL (fewer HDD seeks per viewer)
- [x] Host: `/etc/udev/rules.d/60-nyxframe-media-io.rules` — pgstore loop0 direct IO on (no double page cache),
      readahead 2 MB; FASTSSD readahead 1 MB
- [x] pgstore (pool root `/data/pool-terabyte`) grown 500G → 700G (688 GB usable, 243 GB free; was 53 GB / 10.8%),
      so the rebalance has room again. Terabyte btrfs now has ~93 GB left for Steam etc.
- [ ] Hardware (biggest remaining win): FASTSSD is on the USB2 hub (queue depth 2, ~42 MB/s); the 10 Gbps USB-C
      port is free. pgstore is an ext4 image on a USB HDD: hot media there seeks for every viewer
- [x] Post 5953 "corrupt": its original was really wiped to 0 bytes by the HLS start (`video::ensure_hls_variant`
      linked source.bin with hard_link || symlink || copy; with a source.bin already there — two requests starting
      the same rendition, or a run cut off by a restart — copy() O_TRUNC'd the hard link = the original). Fixed by
      `link_source` + one-start-per-rendition `StartGuard` (+ test), commit daeb09a. Original re-downloaded from
      YouTube (signed-in yt-dlp, importer's format), validated (full decode, 680 s, faststart), new sha
      4a7b2ff5…; DB storage_path/file_size/content_sha256 updated, old HLS dirs removed. 5 other stale hard-linked
      source.bin files removed (625, 5990, 6143, 6145, 5830 — all originals intact)
- [x] Corruption scan 2026-11-24: all 1815 video originals size-checked against the DB (only 5953 was off) and
      ffprobed (container, streams, duration): no other damaged video
- [ ] Re-check Admin > Speed after a day of traffic

## 2026-11-22 — 15 upgrades (code written; build + tests pending)
Written while every Docker container was stopped by another session, so NOTHING below is compiled or tested
yet. Next steps are in "Verify" at the end of this section.

Speed
- [x] 1. **Brotli, compressed once**: `pages::assets::warm()` makes Brotli-11 + gzip-9 copies of every embedded text
      asset on a background thread at start; `/site/a/*` sends the copy the client takes (+ 304 on If-None-Match).
      Before: the 937 KB WASM was re-gzipped on every fetch (~31 ms CPU, 365 KB). Dynamic replies: Brotli q4 (else
      gzip 5) in `http::compress_response`. Dep: `brotli = 8`
- [x] 2. **WASM split**: crate feature `members` (default) gates admin/messages/playlists/settings/studio/upload;
      `web/build.sh` builds twice → `nyxframe_web` (full) + `nyxframe_web_public`; `assets::needs_members(path)` picks
      (/upload, /studio, /settings, /admin, /messages). `<html data-nyx-boot="full|public">` after boot
- [x] 3. **Cold renders**: `Server-Timing: app;dur, db;dur;desc="N queries", cache;desc=hit|stale|miss` on every
      reply (task-local `db::REQ_DB`); per-statement totals (`db::query_stats`); slow-request log (>250 ms);
      Admin > **Speed** tab (`GET /api/admin/speed`, `POST /api/admin/speed/reset`) incl. pg_stat_statements
      (`scripts/pg_add_speed.sql`; compose already preloads it). Signed-out page cache is now stale-while-revalidate
      (served stale up to 10 min while ONE background render refreshes; content writes mark pages dirty, player
      heartbeats don't) + `warm_public` renders /, /browse, /trending 3 s after start
- [x] 4. **HEVC rungs** `1080p-hevc` / `720p-hevc` / `1440p-hevc` (hevc_vaapi, 60% of the H.264 bitrate, fMP4 +
      init.mp4, `-tag:v hvc1`): only in masters for Apple players (AppleCoreMedia / Safari / `?hevc=1`), only once
      made, `CODECS` set, `Cache-Control: private` then. Made by `start_hevc_warmer` for videos with 3+ viewers in 7
      days, idle GPU only; 3 failed HEVC encodes in a row stop it until restart. `GALLERY_HEVC=false` turns it off.
      Download MP4s stay H.264. Safari quality menu dedupes names
- [x] 5. **Clips on the GPU**: `nocturne::clips::cut` uses h264_vaapi (CQP 21) in a transcode slot, libx264 fallback
- [x] 6. **HLS cache limits** `jobs::hls_trim` (job `hls_cache_trim`, 30 min): a drive under `GALLERY_HLS_MIN_FREE_PCT`
      (8%) when every drive is low sheds least-recently-watched renditions to floor+4%; optional
      `GALLERY_HLS_CACHE_MAX_GB` cap; keeps anything watched in 24 h (`GALLERY_HLS_KEEP_WATCHED_HOURS`). Trimmed
      names go to `_hls_cache/.evicted` so the warmer skips them; warmers pause while the pool is low. Admin >
      Storage shows drives (free/total meters), HLS cache per drive, last trim.
      Measured 2026-11-22: FASTSSD 2.6 GB free of 234 (100 GB is `_hls_cache`), pgstore 3.9 GB free of 492
Reliability
- [x] 7. **Watch parties survive restarts**: rooms saved to `<uploads>/_parties.json` (10 s after changes + at
      shutdown), restored paused at the saved spot with chat; web client reconnects itself when EventSource gives up
      (502 during a restart), backing off to 15 s; the apps already reconnected
- [x] 8. **Storage doctor**: leftovers walk threads per drive and stats only leftover-looking names (d_type), cache
      orphan scan by name first. Quarantine list + Restore / Delete now (Admin > Storage;
      `POST /api/admin/quarantine/{restore,delete} {root, path}`, path-traversal checked, audited)
- [x] 9. **Old usernames**: `routes::social::renamed_to` (`resolve_username`): `/users/<old>` 301 → current,
      `/api/users/<old>` answers the current profile (+ `renamed_from`), `/feed/user/<old>.xml` 301
- [x] 10. **Rust e2e** `rust/e2e` (outside the workspace, own lock): `nyx-e2e` = HTTP contract + headless Chromium
      (chromiumoxide) — every public page boots its module without exceptions, quick jump, player plays, embed,
      two-tab party, signed-in pages on the full module (NYX_E2E_USER/PASS). No fail-fast. CI: `.github/workflows/
      e2e.yml` (needs repo variable NYX_E2E_URL); ci.yml also checks the public module + harness build
Features
- [x] 11. Offline videos (core `offline.rs`, see ios/TODO.md). Server: `/api/media/:id/download?quality=720p` serves
      the H.264 MP4 when ready (same download rules), ranges on, counted once per download
- [x] 12. `nyxframe://` links (core `links.rs` `parse_deep_link`, `app_link_for_media`); watch page "Open in app"
      (hidden; the page module shows it on iPhone/iPad only)
- [x] 13. Widget + upload Live Activity (core `widget.rs` writes the App Group snapshot; ios/NyxframeWidgets)
- [x] 14. **Local Whisper captions + transcripts** (crate `ml`, candle on CPU; `server/src/localai.rs`): job
      `auto_captions` (2 min) — opened videos first, then newest without a transcript; 300 s audio blocks via
      ffmpeg; language detected; VTT + `captions.lang`; `media_transcripts` (tsvector 'simple') → `/search` matches
      spoken words. Replaces whisper.cpp (never in the image: 110 videos had empty `captions.none` markers; those are
      retried, real reasons kept). Captions menu shows the language ("Japanese (auto)")
- [x] 15. **Search by meaning**: CLIP ViT-B/32 image embeddings (`clip_embeddings` job, 96 / 15 min, thumbnails) in
      `media_embeddings` + an in-memory index; `GET /api/search/meaning?q=` (text side only, cached 10 min); /search
      shows "By what's in the picture" (loaded by the page module); "More like this" mixes in look-alikes (cos ≥ .82).
      Colour search now matches any palette swatch ≥ 8% (not only the dominant colour)
- Local AI notes: models download once to `<drive>/_models/` (~900 MB: whisper-base ~290 MB, CLIP ~600 MB), one
  model in RAM at a time, unloaded after 10 idle min, niced rayon pool (`GALLERY_ML_THREADS`, default 3),
  `GALLERY_LOCAL_AI=false` disables, `GET /api/ai/local/status` (owner). DB: `scripts/pg_add_local_ai.sql`

Verify (when the containers are back)
- [ ] Apply `scripts/pg_add_local_ai.sql` + `scripts/pg_add_speed.sql` (superuser) before deploying
- [ ] `sh web/build.sh` (both modules; the server embeds nyxframe_web_public*), then
      `cargo build --keep-going` / `cargo test --no-fail-fast` / `cargo clippy --keep-going` for the workspace,
      `cargo check` in rust/e2e. New deps to fetch: brotli, candle-*, tokenizers, chromiumoxide (e2e only)
- [ ] Swift type-check of every changed file against the regenerated bindings (offline, links, widget, Live Activity)
- [ ] Deploy, then `nyx-e2e` against the live site; check Server-Timing, Brotli sizes, Admin > Speed / Storage
- [ ] Whisper: check one caption run's speed / RAM in the 1.5 GB container (raise mem_limit if needed) and quality
- [ ] CLIP: first pass over ~5k posts (~96 per 15 min ≈ 13 h); try a few phrases; tune the 0.19 / 0.82 thresholds
- [ ] HEVC: confirm hevc_vaapi works on the 610M (else the 3-strike guard turns it off) and an iPhone picks it
- [ ] Watch the first `hls_cache_trim` on the full drives (log line + Admin > Storage)


## Done — Nocturne features (2026-11-16)
Ten new features, every line of new code in Rust (server: `server/src/nocturne/`, shared logic: `player/src/{heat,moments,clip,party,scenes}.rs`, browser side: the new `nocturne-web` crate → WebAssembly + web-sys). DB: `scripts/pg_add_nocturne_features.sql` (applied: `media_watch_heat`, `media_items.palette`).
- [x] **Replay heatmap**: player records which 1/100 slices a session plays (max 3 per slice); `POST /api/media/:id/heat` (1/min per viewer, first part counts the session); glow above the seek bar once 3+ sessions; peak in `data-peak`
- [x] **Crowd moments**: timestamps in the site's + imported YouTube comments (lists of 4+ stamps skipped, 4 s grouping, 40 max) → dots on the seek bar, hover shows the comment; opt-in "Show comment moments" pops; comment box "Now" button; video comments render clickable stamps
- [x] **Clips**: `?t=1:05&end=1:20` starts + loops the range (with a "Watch it all" note); clip maker in the player menu / Share menu; `GET /api/media/:id/clip.mp4` exact re-encode (libx264 veryfast, ≤1920 px, 4 threads, nice 10, ≤90 s, cached 6 h in `_extras_cache/<id>/clips`, `clip_cleanup` job)
- [x] **Watch parties**: in-memory rooms, `POST /api/parties`, SSE `GET /api/parties/:code/events`, state/chat/settings/end; guests need no account; drift correction (speed nudge ≤2.5 s, else seek) + clock sync in Rust; host heartbeat 10 s; reactions; `/party/CODE` invite links
- [x] **Embeds**: `/embed/:id` (public, published, non-18+ only; `frame-ancestors http: https: *`, no X-Frame-Options), `/oembed`, discovery link + `og:video` (MP4) on watch pages, "Copy embed code"
- [x] **Night Gallery**: `/night-gallery?collection|tag|user|category|q|color` + `/api/night-gallery`; crossfade, slow motions, diptychs for portrait pairs on wide screens, clock + moon phase, wake lock, keyboard/swipe, background music; "Everything" = random 240 each visit
- [x] **Constellation map**: `/constellation(?user=)` server-drawn SVG; top 90 tags (3+ posts), cosine links (4 per star), label-propagation constellations, seeded force layout + min-gap separation, cached 30 min; panel with neighbours + thumbs; search
- [x] **Look-alikes**: phash ≤3, dhash ≤4, sum ≤5, same shape ±3% (tuned on the 3.2k pictures); "Look-alikes" row on picture pages; `/studio/look-alikes` + `GET /api/me/look-alikes` to tidy copies
- [x] **Palettes**: OKLab k-means (6) on cached thumbnails → `media_items.palette` (`#hex:pct,…`), `palette_backfill` job (300 / 15 min, disk-heavy gate), swatch strip on post pages → `/search?color=`
- [x] **Scene strip**: cuts from the sprite sheet (biggest jumps above the 60th percentile, target scenes ∝ length, spaced) → `scenes.v2.json`; strip under the player, follows playback
- [x] Verified: 61 server + 37 player + 1 browser-crate tests; live curl checks; 30/30 headless-Chromium checks (player add-ons, share menu, clip link, Night Gallery, constellation, two-browser party, embed iframe)

## To do (Nocturne)
- [x] Apps (iOS/tvOS) v1.56.0: core `nocturne.rs` + SwiftUI (see ios/TODO.md); `GET /api/media/:id/palette` added for them
- [x] Palette search matches any palette colour ≥ 8% (2026-11-22)
- [x] Party rooms survive restarts (2026-11-22, `_parties.json`)
- [x] Clip cutting on VAAPI with CPU fallback (2026-11-22)
- [x] Ported the legacy JS (site.js, app.js, nyx-player.js) and the player-web / site-web crates to the `web` crate
      (2026-11-16, see web/TODO.md). Only the push service worker is still JS (browsers require it)

## Done (2026-11-15) — security pass (see ~/Projects/SECURITY-AUDIT.md)
- `http::client_ip`: from trusted proxies use `CF-Connecting-IP`, else the LAST X-Forwarded-For hop
  (the first hop is client-controlled, which let anyone dodge per-IP limits like register 10/h).
- Original/quality file responses: `Cache-Control: private` unless the post is public, not 18+, not expiring.

## Done — failed playlist imports + big files on the terabyte (2026-11-15)
Two of 200 imported videos had failed:
- Palu n' Sora "Series 1 Commentary" (6 h): the 1080p file is 2.78 GB, over the 2 GB cap -> "larger than the upload
  limit, or the download came back empty" (one try, marked permanent).
- SeeReax RE7 "FACING MY FEARS" (age-restricted -> signed-in -> YouTube gives only a 540-piece HLS stream): YouTube
  now and then answers one piece with no data ("Did not get any data blocks"), yt-dlp then crashes on the missing
  `.part-FragN`. Every retry deleted the part file and started over, so all 4 tries died late. Reproduced at
  piece 537; resuming the part file finished it in under a minute.
Fixes (`server/src/playlists.rs`, `storage.rs`, `media_files.rs`, `jobs.rs`, `config.rs`):
- [x] Lost HLS piece -> resume right away (up to 3 re-runs, `--continue`); part files are kept between tries (cleared
      on final failure, or after 24 h unused). Part-file names tagged per format / sign-in so a resume never mixes streams
- [x] Size: "The video is 2.59 GB, larger than the upload limit (2.00 GB)." vs "The download came back empty."
      (yt-dlp `before_dl` size print); over the limit at 1080p -> one 720p try
- [x] Upload cap 16 GB (.env). Originals over `GALLERY_LARGE_FILE_BYTES` (2 GB) are stored on
      `GALLERY_LARGE_FILE_ROOT` (default the last extra root = `/data/pool-terabyte`, `storage::root_for_size`);
      `storage_rebalance` moves existing big originals there (`storage::move_file`, idle IO, 30 GB/pass)
- [x] Playlist downloads land on the large root (`<root>/_playlist_downloads`), so files are renamed, not copied
      across the two USB drives
- [x] Both failed items re-queued

- [x] Transcode cutoff: the fixed 4 GB `TRANSCODE_SIZE_LIMIT` is now `video::transcode_limit` =
      `GALLERY_TRANSCODE_MAX_BYTES` (default = the upload limit, 16 GB), so big videos get the full HLS ladder
- [x] Long encodes: running HLS / quality-MP4 encodes re-stamp their `.pending` and slot files every 5 min
      (`video::wait_keepalive`). Before, an encode over 30 min lost its GPU slot (a 3rd encode could start) and
      stale_cleanup deleted its half-made rendition after 1 h, mid-encode
- [x] Removed 2 stale Oct 31 temp copies of PizzaProject (`media/0f/…mp4.tmp.*`, ~2 GB) from FASTSSD

## Done — storage doctor (2026-11-15)
- [x] `server/src/cleanup.rs`: one pass that checks every file on every pool root against Postgres. Checks:
      temp/partial leftovers anywhere (24 h), unreferenced originals + custom thumbs (7 days -> `<drive>/_quarantine/`,
      deleted 30 days later, restored if a post points at them again), originals on two drives (big -> large root),
      posts with missing files (report only), caches of deleted posts/users (thumb, preview, avatars, extras,
      watermark; imported comments only once the row is gone), unfinished renditions idle 7 days, renditions on two
      drives, slot claims not renewed for 1 h, empty shard folders
- [x] Safety: DB read fails / no posts -> no original or cache checks; more orphans than max(20, 5% of referenced)
      -> nothing moved; quarantine is a same-drive rename
- [x] Runs: job `storage_doctor` every 6 h (first 30 min after start; `GALLERY_STORAGE_DOCTOR=false` to disable),
      Admin > Storage "Storage doctor" panel (Check only / Clean up now, per-check details),
      `GET /api/admin/cleanup`, `POST /api/admin/cleanup/run {dry_run}`, CLI `nyxframe cleanup [--dry-run]`
      (`docker exec -e GALLERY_DISABLE_JOBS=1 nyxframe nyxframe cleanup --dry-run`). Report: `<uploads>/_cleanup_report.json`
- [x] First pass (dry run checked by hand first): 83 found / 83 fixed — 9 unreferenced originals (1.4 GB, Oct 22-31,
      no row / media_files / path match) quarantined until 2026-12-15, 63 cache files of deleted posts, 3 dead
      renditions (170 MB), 1 temp file, 7 empty folders. 184 MB freed

## To do (storage doctor)
- [x] Admin UI: quarantine list + Restore / Delete (2026-11-22)
- [x] Faster pass: threads per drive, stat only leftover-looking names (2026-11-22; measure after deploy)

## To do (big files)
- [ ] Web chunked uploads still stage on FASTSSD (needs 2x size + 2 GB free there); could stage big ones on the large root
- [x] `needs_account` tightened (2026-12-15): one `ytdlp::needs_account` with whole phrases ("age-restricted", "not a bot", "private video"…), used by playlists + YouTube captions; tested against "page"/"image" errors

## Done — order keeper, source thumbnails, browse/upload polish (2026-11-12)
- [x] Browse: category cards A to Z (`lower(name)`)
- [x] Upload: the Files / Playlists switch is now two cards ("From your device" / "From YouTube") with sized icons
      (the old `.tabs a` had no svg size, so the icons blew up into two huge buttons)
- [x] `server/src/tidy.rs` order keeper (`order_keeper` job, every 10 min): series read in order everywhere.
      Series = each playlist/channel import (YouTube order; direction checked against episode numbers in titles)
      + same-uploader posts whose titles differ only by a part number (Part/Pt/Ep/Episode/Chapter/Vol/Day/#N,
      S1E2, 3/5, "3 of 5"; grouped by the name before the number; all parts within 7 days; numbers unique).
      Out-of-order series get their own post times handed back out in order (same set of times, so nothing jumps
      the "New" list); collections holding parts get the same for `added_at`. First run fixed 88 posts in 4 series
- [x] Playlist listings refresh each video's `position` every check; channel backlogs download oldest first
- [x] `server/src/source_thumb.rs`: a video's source link gives its thumbnail. curl (added to the image) with
      age-gate cookies, then the shared signed-in cookie jar; og:image / twitter:image / JSON-LD thumbnailUrl /
      image_src / `<video poster>`; yt-dlp metadata as fallback; YouTube uses the existing ytimg path.
      SSRF guard: every hop must resolve to a public IP, curl pinned with `--resolve`, redirects followed by hand
- [x] Applied automatically after upload (when no thumbnail was picked) and when a video's source link changes;
      upload form "From source link" button (+ auto on pasting a link); Studio edit "From source link" button.
      API: `POST /api/media/source-thumbnail {url}` (image bytes), `POST /api/media/:id/thumbnail/source`

## Done — page links as image links (2026-11-12)
- [x] `/media/:id` answers image requests (Accept has image/ and not text/html) with a 302 to the full-size picture
      (image: preview size=detail; video: poster w=1440; GIF: the file), carrying the post's access key. Same at
      `/media/:id/image`. Watch page has a "Copy image link" button. 18+ / private rules unchanged (403 / 404)

## Done — playlist category edits reach posted videos (2026-11-12)
- [x] Editing a playlist's categories / subcategories applies the change to every post tied to it (videos it
      posted + your own posts it matched as "Already on your channel"), also for finished and saved playlists.
      Only the difference is applied (`playlists::placement_diff`): added slots are added, removed ones removed,
      a new main moves posts still on the old main; categories/subcategories added to one post by hand stay.
      PATCH reply has `applied` (posts changed); the edit toast says how many. Live-tested on playlist 3 (add + revert)

## To do (order keeper / source thumbnails)
- [ ] Apps (iOS/tvOS): "From source link" thumbnail button (server already applies it after upload)
- [x] Reddit (2026-12-15): Reddit now answers non-browsers with a JS bot check + 429s, so no scraping; posts are read via Reddit's API (application-only OAuth) when `GALLERY_REDDIT_CLIENT_ID` / `GALLERY_REDDIT_CLIENT_SECRET` are set (a "script" app at reddit.com/prefs/apps). Without them Reddit links fall back to yt-dlp as before.
- [ ] (blocked) Reddit app: reddit.com/prefs/apps no longer issues keys (Responsible Builder Policy, Nov 2025); needs Reddit's manual approval via their developer support form. User decided not to pursue for now (2026-12-16); the code stays inert until the variables exist.
- [x] source_thumb: the yt-dlp fallback's temporary cookie copy is now deleted after use

## Done — storage pool (2026-11-12)
- [x] `server/src/storage.rs`: uploads dir + `GALLERY_EXTRA_ROOTS` (web-stack mounts the 500G terabyte store at
      `/data/pool-terabyte`). Reads check every root; new uploads and HLS / `_video_cache` / `_original_cache`
      entries go to the root with the most free space; a `.pending` marker pins a running transcode to its root
- [x] Cleanup jobs (stale, idle reaper, orphan sweep, deleted purge, user purge, admin cache stats) cover all roots
- [x] `storage_rebalance` job (every 30 min): a root under 15% free sheds least-recently-watched finished
      renditions to the emptiest root until 20% free (max 30 GB/pass, idle IO priority). Originals never move

## To do (storage)
- [x] HLS cache floor / cap trim, LRU (2026-11-22, `jobs::hls_trim`)
- [x] Admin storage shows every drive's free space (2026-11-22)

## Done
- [x] `nyxframe-player::text` — description pieces (links, timestamps); the website's `rich_text` and the apps both use it
- [x] `nyxframe-core` exports for the apps: chapters, speeds, hold speed, frame step, A-B repeat, skip lengths, description pieces, playback plan with quality keys + chapters, upload-form rules + `UploadBatch`
- [x] `/hls/master.m3u8?subs=1` subtitle rendition for AVPlayer's Auto

## 2026-11-08 upgrade + stability pass
Found: on a cold page load every request stalled 5-8 s together. The FASTSSD USB drive
flushes uploads at <1 MB/s (IO pressure ~70-88% "some"), and the server checked cache files
with blocking `stat` calls on its 8 async worker threads, so 8 thumbnails froze the whole
server. Also: uploads often ended "missing data" (chunk writes weren't flushed before the
reply), a dropped connection mid-chunk came back as a fatal 413, and YouTube comment import
re-ran ~23 failing (age-restricted) videos every sweep.

Server
- [x] No blocking disk calls on async threads (`util::blocking` = `block_in_place`) in request paths, HLS, sprites, slots, reaper
- [x] RAM cache for small hot files (thumbs, previews, avatars, sprites, captions): `ramcache.rs`, `GALLERY_RAM_CACHE_MB` (default 128, 0 = off), 30 min TTL + invalidation on rewrite
- [x] Background jobs pause while the disk is stalled (`/proc/pressure/io` full avg10 >= `GALLERY_IO_STALL_FULL_PCT`, default 30)
- [x] Disk health on `/status` + `/api/status` (`storage`: state, IO pressure, lookup ms, RAM cache) and `uptime_seconds`
- [x] YouTube import: growing back-off for failed videos (1, 2, 4 ... 30 days; `attempts` / `retry_at` in the comments file)
- [x] YouTube import: `GALLERY_YTDLP_COOKIES` (Netscape cookies.txt; yt-dlp gets a private copy), wired in web-stack compose to `musicsplit-bots/cookies.txt` (read-only) with user approval 2026-11-08. `--ignore-no-formats-error` added (signed-in pages list no formats). Age-restricted videos give description + chapters but YouTube still withholds their comments. Old error files: `_external_comments_agegate_backup/`
- [x] Uploads: chunk data + range log flushed before replying (fixes "Upload is incomplete: missing data")
- [x] Interrupted request bodies answer 408 (not 413); the web uploader retries 408
- [x] `/api/users/search`: other people's `email_verified_at` / `adult_content_consent` no longer sent
- [x] `GET /api/projects`: the Apps page as JSON (for the apps)
- [x] `POST /api/media/:id/view`: counts a view for a prefetched watch page

Website
- [x] Instant navigation: Speculation Rules prefetch on hover (Chromium); prefetches don't count views (`Sec-Purpose`), the page counts it when opened
- [x] Player: reloads at the same spot after a network/media error or a 15 s hang (1, 2, 4 s back-off) before falling back or showing an error; reports `recoveries` + `media_error_code`
- [x] Quick jump palette (Ctrl/Cmd+K or "/"): posts, people, pages; header search shows the hint
- [-] Service worker thumbnail cache: dropped (HTTP cache already covers it; a fetch handler would slow every navigation)
- [-] Mini player: already existed (`setupMini`)

Core (apps)
- [x] GET retries on 408/502/504/520-524; stale cached reply (up to 30 min) on network/server failure
- [x] Identical in-flight cached GETs share one request

## 2026-11-08 memory pass
- [x] Upload analyzer read the whole uploaded file (up to 2 GB) into RAM to sniff 512 bytes; now reads only the first 512 (`upload.rs` `read_prefix`)
- [x] Checked: mimalloc already in use; media is streamed (256 KB chunks); every in-memory cache is capped (RAM cache 128 MB, parsed comments 96, rate-limit 2000 keys, user/seen maps pruned). Idle RSS ~22 MB
- [x] `MAX_BODY` 96 MB -> 32 MB (largest real body: a 30 MB admin background track; chunks <=16 MB, big files stream)

## Next
- [x] Core: upload form fields built in Rust (`upload_form_fields` / `UploadFormValues`, core/src/forms.rs); iOS only passes values
- [x] Core: admin calls (core/src/admin.rs): reports, flagged media, audit log, storage + purge, site settings, incidents, background music
- [x] Frame steps use the real frame rate: AVPlayerItemTrack.currentVideoFrameRate, snapped by `player_estimate_fps` (the access log has no frame counts)
- [ ] Server: move `_hls_cache` writes off the USB drive — on hold, user wants the cache to stay on that drive for now (2026-11-08)
- [x] Firefox/Safari prefetch: site.js fetches a link on hover/touch with `Purpose: prefetch`; prefetch replies are `private, max-age=10` (anon page cache too), so the click is a cache hit (verified in Firefox: 0-byte navigation)

## 2026-11-11 stuck upload queue fix
Found: a 9-video upload batch stopped after video 1 of the batch (post 4491). The job
finished fine (telemetry: chunked success), but its job file still said `stage: finishing`.
Stage updates were written by fire-and-forget `tokio::spawn` tasks, so the "finishing"
snapshot landed *after* the final "done" write and overwrote it; the client polled
`/api/media/upload/jobs/:id` forever and never started the next file. The job file was
patched to `done` by hand; the queue resumed and all 9 landed (posts 4491-4499).

- [x] `JobWriter` in `upload.rs`: every job-file write gets a sequence number (taken under the job lock) and writes are serialized; an older snapshot can never replace a newer one
- [x] `job_status` safety net: a job stuck at `finishing` with a post row and heartbeat older than 180 s answers `done` from the DB
- [ ] Optional: end-to-end test that forces a slow stage write (e.g. delay injection) to prove the ordering under load

## Username history (2026-11-12)
- Done: scripts/pg_add_username_history.sql (applied to image_gallery): `username_history` written by a
  trigger on every rename, `username_sync_targets` for any table that copies a username (none today),
  `resolve_username(name)` = current name or a former one nobody holds now. User 8 renamed
  HollowHeavenXR -> Voxelise.
- Done 2026-11-22 (was waiting on another session's edits):
  use `resolve_username($1)` instead of `username=$1` in `/users/{username}` (pages::profile_c),
  `/api/users/{username}` and `/profile` (routes/social.rs ~181), and `/feed/user/{name}.xml`
  (routes/feeds.rs:58), redirecting to the current name, so old profile links and feeds keep working.
- Nyxframe has no self-service rename yet; if one is added, allow 3 per rolling 30 days to match Lumisound
  (count rows in username_history).

## 2026-11-12 appearance revamp (website)
Found: of ~45 saved appearance settings only accent color and autoplay did anything on the website; the settings page showed 5 of them.

- [x] `nyxframe-forms::look`: one table of choices (server validation uses it) + settings -> `data-*` attributes / CSS variables. Server renders it into every page (no flash); `site-web` exports `site_look` / `channel_look` for the live preview
- [x] Site look on `<html>`: theme (system/dark/light — new light theme, CSS colors moved to tokens), accent + second accent, page tint, font, density, masonry, spacing, thumbnail shape, titles (below/overlay/minimal/hidden), hover (lift/zoom/glow/reveal/none), frame (soft/crisp/glow/neon), blur video thumbs, reduce motion
- [x] Behaviour: default sort + posts per page on browse/category/search, open originals in a new tab, previews with sound when "Start previews muted" is off, reduce motion stops trailers/hover previews
- [x] Personal CSS applies to the owner's own pages only (never shown to others)
- [x] Channel page rebuilt on the owner's channel look: 6 layouts, 6 banners, 5 header styles, 6 panel styles, avatar/name/stat/heading/media/friends styles, alignment, section order (focus / show first), backdrop image + strength, panel opacity/blur, channel color, quote, links, joined date, friends section
- [x] Settings: new Appearance + Channel look sections (quick-look presets, live preview, autosave, reset); Playback slimmed to playback
- [ ] Optional: signed-out theme toggle (cookie) for visitors

## 2026-11-12 quality ladder + playlist imports + 7 categories
Quality ladder (server/src/video.rs, serve.rs, static/player/nyx-player.js)
- [x] No "Original" / "Source file" choice anywhere: the full-quality stream (URL key `original`, a stream copy) is named by its size (`video::source_label`: "1080p" for 1920x1080 or 1080x1920, "2160p" for 4K); re-encoded rungs that wouldn't be smaller are skipped, so names never repeat
- [x] Rungs 1440p / 1080p / 720p / 480p / 360p / 144p; each fits a long x short box in either orientation (`out_dims`; fixes portrait 720p being upscaled to 1280 wide), never upscales
- [x] H.264 VAAPI VBR per rung (target/peak at 30 fps): 1440p 9/13.5, 1080p 5/7.5, 720p 2.7/4, 480p 1.1/1.65, 360p 0.65/1.0, 144p 0.14/0.22 Mb/s; >30 fps x1.5; 360p and below capped at 30 fps; per-rung H.264 level; AAC 192/192/160/128/96/48k stereo (was 320/256/192/64)
- [x] Thin sources: rung bitrates and master BANDWIDTH scale with pixels^0.75 (`scaled_source_bps`), strictly decreasing, so Auto can tell rungs apart
- [x] Warmer pre-makes 1080p/720p/480p/360p/144p; 1440p (4K uploads only) on demand. Old cached renditions stay valid (same dirs)
- [x] Web player: top rung plays the stored file when it can (no separate choice); old "direct" pref -> Auto; Safari reads names from the master; master URL `v=3`
- [ ] Check on a real 4K and a 60 fps upload that 1440p/1080p60 encodes on the 610M stay real-time

Categories
- [x] 7 categories per post (main + 6; `nyxframe_forms::MAX_CATEGORIES`), 10 subcategories (`MAX_SUBCATEGORIES`, enforced in `placement_error`). DB: scripts/pg_add_playlist_imports.sql widens media_item_categories.position to 2..7 (applied)
- [x] Upload form: up to 6 extra category fields, 10 subcategory slots; Studio editor: 6 extra selects filled in JS from the main select (one copy of the list in the HTML)

Playlist imports (server/src/playlists.rs, /upload/playlists, /api/playlists*)
- [x] Follow a YouTube playlist with categories (up to 7), subcategories (up to 10), tags, visibility, 18+, comments, downloads, "import videos already in it"
- [x] Every 30 min the playlist is listed (flat, up to 2000); new videos are downloaded one at a time (H.264+AAC <=1080p first) and posted via `upload::finalize` with the YouTube title; source link = the video, so description/chapters/comments import too
- [x] YouTube age-restricted videos post as 18+ automatically: the signed-out try answers "confirm your age" (signed in, yt-dlp says age_limit 0, so that field alone is not trusted); age_limit >= 18 also counts. Existing posts 4508, 4509, 4527 flagged after a signed-out recheck of all 62 imports
- [x] yt-dlp runs without cookies first (signed-in cookies make YouTube list no formats); cookies only as fallback for sign-in/age/private errors
- [x] Retries 30 min / 1 h / 2 h, then failed (Retry failed button); permanent errors (private, removed, too big) fail at once; already-posted videos (same youtube_video_id) link instead of re-downloading
- [x] Backlog videos post quietly (no Discord / follower / saved-search notices, form `notify=false`); videos added later announce like any upload
- [ ] Optional: per-user daily download cap if the queue gets large

## 2026-11-12 follow-up: leave-safe imports, source links, duplicate check
- [x] Adding a playlist runs in its own server task: once the request is in, closing the page/app can't cancel it; that first read is stored as the first check (no second listing)
- [x] Source link per imported video = https://www.youtube.com/watch?v=<id> (test checks it parses back and passes normalize_source_url)
- [x] Duplicate check always on for imports: same YouTube video or same file (sha256) already on the site -> not posted (own copy = linked "done", someone else's = "skipped")
- [x] Uploads (web + app): videos now get exact duplicate matches (same sha256 / same YouTube id) in possible_duplicates / possible_site_duplicates, at Analyze and after upload; site check defaults on
- [x] Age-restricted / signed-in YouTube videos failed ("age-restricted", "n challenge solving failed", "JS runtimes: none"): image now has yt-dlp from pip + bgutil PO-token plugin (host provider :4416) + Bun (musl) as JS runtime, set in /etc/yt-dlp.conf; daily update via pip. Verified on wkyM2VyxqnY (Nekopara Vol 0 Ep 4)
- [x] Restart: imports left "downloading" go back to the queue on the first pass (was 2 h), partial files removed

## 2026-11-12 playlist imports, round 2 (scripts/pg_playlist_imports_v2.sql, applied)
- [x] Every entered URL stays saved: Remove archives (Saved playlists: restore / delete for good); adding a saved link again restores it without re-downloading what it did
- [x] Hourly checks by default; per-playlist schedule 15 min - 24 h, next-check time, "Check all now"
- [x] Channels: @handle, /channel/UC…, /c/…, /user/… import the channel's uploads (/videos)
- [x] Filters: skip Shorts, shortest/longest, title must include / skip words; changing them re-filters queued and filter-skipped videos
- [x] Title cleanup: phrases removed from imported titles (stray separators trimmed, never empty)
- [x] Auto-collection: posts also go in a collection named after the playlist (made on first post)
- [x] Notifications to the importer per pass ("Vol 1: 3 new videos posted, 1 video failed"), kind playlist_import, push too; can be turned off
- [x] Per-video: Next (front of queue), Skip, Retry/Import; queue order = priority, attempts, age
- [x] Website + iPhone (core: restore/delete-forever/check-all/item actions + new settings fields)

## 2026-11-22/23 — background music overhaul (all 15 ideas) + pop-up cards + player mark
DB: `scripts/pg_music_overhaul.sql` (columns on background_music, music_stations, music_prefs, music_hidden).
- [x] 1. Files, not BYTEA: `<drive>/_music/<id>/{orig.*, track.m4a, art.webp}`; `music_migrate` job moves old rows out
      and clears `content`; versioned URLs, ranges, immutable caching (`server/src/music.rs`)
- [x] 2. Loudness: two-pass ffmpeg loudnorm to -16 LUFS at upload/import (LUFS measured + shown in admin)
- [x] 3. Crossfade: equal-power, 6 s (web: two `<audio>` decks; apps: two AVPlayers driven by the core engine)
- [x] 4. Soft navigation (web `nav.rs`): pages swap without reloads; `dom.rs` records page-level listeners/timers and
      `leave_page` undoes them; persistent nodes (music button/panel, cards); full loads for module changes,
      Night Gallery, embeds, parties, API/feeds; Back/Forward soft too
- [x] 5. Stations (chill/night/focus/hype, admin editable); Auto = Night 22:00–06:00
- [x] 6. Metadata + cover art from tags / import thumbnails
- [x] 7. Now Playing panel (web: music button opens it; iPhone: Settings > Music; TV: Account > Background music)
- [x] 8. Media Session (web) and lock screen / Control Center (iPhone) while no video owns them
- [x] 9. Settings follow the account (`/api/me/music`), local when signed out
- [x] 10. Fade under any audible media; pause after 5 min hidden/backgrounded, resume with a fade
- [x] 11. Radio mode: `nyxframe_player::music::radio_position` (same schedule everywhere) + "N listening"
- [x] 12. Beat glow (Web Audio analyser → `--beat`, `nyx-beat`), Night Gallery steps on the beat
- [x] 13. Admin: stations, rename/artist, on/off, stations per track, trims, volume dB, order, stats, reprocess,
      import single link or playlist (yt-dlp from PATH; the old path was wrong inside the container)
- [x] 14. "Never play this for me" (account / browser), sleep timer (web, iPhone, TV)
- [x] 15. Apps: `core/src/music.rs` MusicEngine (UniFFI) owns all logic; Swift `NyxMusic.swift` only plays;
      BackgroundMusicService / TVBackgroundMusic are thin wrappers keeping their API
- [x] Pop-up cards (`web/src/notify.rs`), bell restyle, player mark — deployed 2026-11-22
- [x] Tests: player 41, core 19 (3 engine tests), Swift call check against generated bindings
- [x] Deployed 2026-11-23, e2e 22/22, iOS/tvOS v1.58.0 released (AltStore source updated by hand: the release step hit a rebase conflict)
- [x] `music_migrate`: both tracks moved to files (-13.9 and -15.6 LUFS in, -16 out); [ ] listen for crossfade quality

## 2026-12-02 — Lumisound on Discord downloads
- [ ] (next build slot) Apps page: "Lumisound on Discord" card under Lumisound (zips + app-only binaries from
      the hosthub mirror, `routes/projects.rs::rpc_builds`), `lumisound-rpc*` kept off the Lumisound card,
      `/api/projects` JSON gains `desktop` for Lumisound, zips served as application/zip. Deploy after hosthub.

## 2026-12-15 — lighter video work (4fb3ea4, deployed on the Gentoo PC)
- [x] Renditions/download MP4s copy AAC-LC audio that fits the rung (audio_args in video.rs); was ~25% of each rendition's CPU.
- [x] Media warmer: 480p + 720p for watched videos (GALLERY_WARM_RUNGS); other rungs made when picked.
- [x] sha256_file memo by file identity: imports read each video once less.
- [x] Checked: every transcode is GPU decode+scale+encode; no `.swdecode` markers on either cache.
- [x] YouTube's own captions for imports (2026-12-15, `ytcaptions.rs`): written subs > `<lang>-orig` speech recognition; rolling auto-caption VTT cleaned to one cue per line; English track saved as the translation. Whisper only when YouTube has none (or a viewer is waiting and YouTube fails). Lost caption files are rebuilt from `media_transcripts.segments` (no rerun). `captions.src` = whisper / youtube / youtube-auto.
- [ ] Watch the first sweep: ~688 YouTube imports without captions get YouTube's tracks (one `yt-dlp -J` each, idle class, every 2 min while work is left).
- [x] Private downloader `/downloader` (2026-12-15, `downloader.rs` + web `downloader.rs`): user ids 8 + 137 only (`GALLERY_DOWNLOADER_USERS` overrides), 404 for everyone else; link auto-lookup (yt-dlp with the site cookies, else direct video files over HTTP with public-IP checks on every redirect hop); title / thumbnail / views / likes / top 20 comments; quality pick; 2 downloads at once, 8 GB cap, 10 GB free kept; files in `<uploads>/_downloader/<user>/<job>/`, deleted after 24 h (hourly sweep).
- [x] Downloader: downloads a restart cut off start again from the link on startup (job.json keeps `direct` for plain files).
- [ ] Re-measure a busy evening (several viewers) for per-viewer CPU; tunnels are on HTTP/2 since 2026-12-15.

## 2026-12-15 — lighter background work (a3c6cb5 + d818bf1, deployed 11:23 UTC on the Gentoo PC)
- [x] musl: `libc::sched_param` built zeroed (Alpine's has SCHED_SPORADIC fields; a literal only compiles on glibc).
- [x] One yt-dlp launcher (`ytdlp::command`/`light`): Background = SCHED_IDLE + idle I/O (imports, comments, thumbnails; inherited by bun + the ffmpeg merge), Interactive = nice 15 + lowest best-effort I/O (music); MALLOC_ARENA_MAX=2, no .pyc.
- [x] Playlist downloads: 1 fragment at a time + `--limit-rate` (`GALLERY_YTDLP_RATE`, default 8M, "0" = off).
- [x] CPU-heavy sweeps wait while host load/CPU >= `GALLERY_BUSY_LOAD_PER_CPU` (0.85), at most 30 min in a row.
- [x] web-stack: bgutil (PO tokens) capped at 1 core (`cpus: 1.0`).
- [x] Measured yt-dlp JS runtimes (2026-12-15, in the image, cgroup memory.peak per run): bun 458-472 MB, node 20 451-472 MB, same ~4.4 s; quickjs >6 min (unusable); Alpine 3.20 deno is 1.43 (yt-dlp needs 2.x). bun's BUN_JSC_forceRAMSize/--smol only -15%. No runtime caches the solved player (`_ENABLE_PREPROCESSED_PLAYER_CACHE = False`), so the win is running it less.
- [x] Image uses Alpine's nodejs 20 for yt-dlp's challenges instead of bun (deprecated, yt-dlp issue 16766); same cost, smaller.
- [x] YouTube captions: the lookup no longer passes --ignore-no-formats-error (a bot check returned "success" with no captions, so Whisper ran: post 8086); signed-in retry uses the signed-in clients; backlog takes YouTube-sourced videos first.
- [x] Downloader lighter (2026-12-15): the download starts from the lookup's details (`--load-info-json`, no second extraction / JS solve; falls back to the link once if they went stale); a new link stops the user's previous lookup (process group killed); same link within 10 min answered from memory; 2 lookups at once site-wide; downloads SCHED_IDLE + idle I/O, 1 fragment, `GALLERY_YTDLP_RATE` cap, `--progress-delta 1`.


## 2026-12-17 — upload + playlist upgrades (30 items)

Done (server: `upload.rs`, `upload_more.rs`, `metastrip.rs`, `playlists.rs`, `websub.rs`, `upgrades.rs`, `tidy.rs`; forms: `metastrip.rs`; web: `upload.rs`, `upload/extras.rs`, `phone.rs`, `quickdrop.rs`, `playlists.rs`):
- Uploads: resume after reload (`GET /api/media/upload/session/{sid}` + localStorage), per-chunk SHA-256 (`X-Chunk-Sha256`), adaptive chunk size / parallelism, drafts (`/api/upload/drafts`), exact-duplicate precheck (`/api/media/upload/precheck`), frame scrubber, apply-to-all, drop/paste anywhere (IndexedDB handover), phone handoff (signed 30-min token, upload endpoints only, QR via `qrcode`), "upload ready" notice, captions queued first, folder pick (folder -> subcategory), trim/rotate (ffmpeg stream copy + `-display_rotation`; images via `image`), quota preview, job history + Retry (failed files kept 24 h as `.kept`), EXIF/XMP/IPTC stripping on device and server (+ backfill job `metadata_strip`).
- Playlists: premieres/live wait instead of failing (old failures requeued), WebSub push (`/api/websub/youtube/{channel}`, job `websub_renew`, needs a public https origin), RSS feed checks between listings, removed-from-source handling (`on_removed` keep/flag/hide, 50% sanity guard), adaptive downloads per pass, new videos first, min views / published-after filters, skip re-uploads, preview (`POST /api/playlists/preview`, 15-min cache reused by Save), health (fail streak, failure categories, alert after 3), quality 1080/720/480 + squeeze opt-out, chapters + SponsorBlock on post, weekly digest (job `playlist_digest`), Vimeo/Twitch/Dailymotion sources, channel imports split into per-show series.
- Schema: `scripts/pg_add_upload_playlist_upgrades.sql` (also run at start by `upgrades::ensure`); dry-run verified against the live DB in a rolled-back transaction.

Open:
- WebSub needs GALLERY_CLOUDFLARE_PUBLIC_URL to be https and reachable by Google's hub; check `websub_until` fills in after deploy.
- Trim cuts at keyframes (stream copy); a frame-accurate option would need a re-encode.
- Folder drag-and-drop (webkitGetAsEntry) is not wired; the folder button is.
- iOS app: no handoff/drafts/trim UI yet (server APIs are ready).

## 2026-12-17 — general: playback, browsing, player (15 items)

Done:
- Player (`web/src/playerx.rs`, `engine.rs`, `stream.rs`, `ui.rs`): quality capped to the player's on-screen size (`Engine::set_height_cap`, lifted in fullscreen), sleep timer (end of video / 15 / 30 / 60, fade; disables Up next via `data-sleep-end`), pinch / Ctrl+wheel zoom + pan, Cast / AirPlay (Remote Playback; switches MSE streams to the direct file), hold-for-2× on touch, 8 s rewind when resuming after > 1 h (`playerx::after_break`), "watching now" (`POST /api/media/{id}/presence`, unlogged `media_presence`).
- Instant starts (`web/src/warm.rs`): card hover/touch warms master + start rendition + first segment (same Engine decision); Up next warmed in the last 25 s.
- Browsing (`web/src/context.rs`): Play all / Shuffle runs (Up next follows the run), prev / next within the grid you came from (buttons, Shift+P/N, swipes on pictures, next page prefetched), Home New badges + "You're caught up" (cards carry `data-t`).
- Cards: dominant-colour placeholders + thumbnail `srcset` 320/520/720 (`nyxframe_forms::{safe_hex_color, thumb_srcset}`), in both the server and wasm renderers.
- Early Hints: every page sends a `Link` header (CSS, font, browser module, og:image) for Cloudflare's 103.

Open:
- Cloudflare: Early Hints must be switched on in the zone (Speed > Optimization) for the 103s to go out.
- Cast of HLS-only videos (no direct file) isn't possible from the browser; the button says so.
- Filters (length / type / hide watched) already existed; Play all / Shuffle took that slot.
