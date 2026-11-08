# Nyxframe iOS / tvOS — to do

Updated 2026-11-08 (v1.49.0).

## Done in v1.48.0
- [x] Player: chapters, Auto quality + server's real rendition list, 0.25x-3x speeds, hold for 2x, growing double-tap skip, frame steps, A-B repeat, caption sizes
- [x] Post page: tappable links/timestamps (Rust `description_pieces`), YouTube description, chapter row, extra categories in the meta line
- [x] Upload: bulk (up to 20, per-file details, pick order), Files app import with title-from-filename, subcategories, extra categories, source link, duplicate-name check (Rust `nyxframe-forms`), HEIC sent as JPEG
- [x] Edit sheet: extra categories, source link
- [x] tvOS: chapter markers in the transport bar, full speed list
- [x] Server: `/hls/master.m3u8?subs=1` adds the captions rendition (the apps' Auto)

## Still behind the website
- [ ] "Save this frame" (web player snapshot) — needs AVPlayerItemVideoOutput + Photos add permission (already in Info.plist)
- [ ] Owner admin screens: reports, flagged media, incidents, storage, audit log, site settings, background music (web `/admin`; iOS has users only)
- [ ] Studio: open a post's editor from the post page like web `/studio?edit=<id>` (iOS has the Edit sheet instead — fine), Studio bulk edit of categories
- [ ] tvOS: A-B repeat
- [ ] Make Auto the default quality once it's proven on devices (default stays Original for now)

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
