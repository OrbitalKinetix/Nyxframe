# rust/core — to do

## 2026-12-08 — site radio + replace image
- [x] `music.rs`: engine follows the server broadcast (apply_air, sync every 30 s, hand-over in tick, drift
      correction, owner controls via `/api/admin/background-music/air`); station/radio/hide/previous are no-ops;
      `MusicNowPlaying` gained `live`, `can_skip`, `up_next`. Tests rewritten (4).
- [x] `edit.rs`: `replace_media_image(media_id, file_path)` (magic-byte + size check, streamed upload). Tests: 2.

## 2026-12-07 — watching (`src/watching.rs`)
- [x] `WatchSession` (tick → skip button / auto-skip / smart-speed rate / binge; volume; notes; resume; creator prefs)
- [x] Calls: queue, notes, watched, hide/mute, creator prefs, card progress, profiles + switch (X-Nyx-Profile), premieres, channels, suggest, explore filters, transcript, translation
- [x] Pure helpers: `transcript_line_at`, `transcript_find`, `data_saver_quality`
- [ ] Night mode on the apps (needs an audio tap; the web has it)
