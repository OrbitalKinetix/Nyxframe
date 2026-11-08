# Nyxframe iOS / tvOS — to do

Updated 2026-11-07 (v1.48.0 catch-up with the website).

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
- [ ] Apps page (`/other-projects`): list + download links for the other apps
- [ ] Status page (`/status`) and site announcements banner (model exists: `SiteAnnouncement`)
- [ ] Suggested people (`/api/users/suggested`) on the You tab
- [ ] tvOS: post page description with YouTube fallback, extra categories, A-B repeat
- [ ] Make Auto the default quality once it's proven on devices (default stays Original for now)

## Ideas
- Chapters on lock screen / Now Playing (MPNowPlayingInfo chapter metadata)
- Upload: remember the last bulk upload's shared settings
