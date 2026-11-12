# Nyxframe Rust workspace — to do

Updated 2026-11-11.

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
- To do (waiting while another session has uncommitted edits in routes/social.rs and pages/mod.rs):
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
