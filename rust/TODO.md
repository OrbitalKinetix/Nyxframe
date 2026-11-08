# Nyxframe Rust workspace — to do

Updated 2026-11-07.

## Done
- [x] `nyxframe-player::text` — description pieces (links, timestamps); the website's `rich_text` and the apps both use it
- [x] `nyxframe-core` exports for the apps: chapters, speeds, hold speed, frame step, A-B repeat, skip lengths, description pieces, playback plan with quality keys + chapters, upload-form rules + `UploadBatch`
- [x] `/hls/master.m3u8?subs=1` subtitle rendition for AVPlayer's Auto

## Next
- [ ] Core: move the apps' upload form building (`uploadForm`) into Rust so iOS only passes values
- [ ] Core: admin API calls for the iOS admin screens (see ios/TODO.md)
- [ ] Core: a frame-rate estimate from AVPlayer's access log (feeds `player_frame_seconds`)
