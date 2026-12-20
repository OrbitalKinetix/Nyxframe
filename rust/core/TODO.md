# rust/core — to do

## 2026-12-18 — account sync (section 4)
- [x] `sync.rs`: sessions, revoke, sign out others/everywhere, handoff send/take, `report_downloads`, live stream
      (`start_sync` / `stop_sync`, SSE parse, cursor catch-up), saved accounts via `PlatformStore.load_value/save_value`.
- [x] `offline.rs`: `sync_with_account` (report + delete what another device asked).
- [x] `X-Nyx-Client: ios|tvos` on every request (device labels).

## 2026-12-17 — upload tools for the apps (`uploads.rs`)
- [x] `upload_quota`, `upload_quota_line`, `upload_jobs`, `retry_upload_job`, `upload_precheck` (SHA-256 of the
      file in Rust, files up to 2 GB), `upload_edits` (trim/turn checked; `nyxframe_forms::parse_clock`).
- [x] `UploadFormValues`: `trim_start`, `trim_end`, `rotate`, `keep_metadata` (UniFFI defaults, old callers fine).
- [ ] Drafts (`/api/upload/drafts`) in the apps.
- [ ] Phone handoff from the app (open `/upload/phone#token` links in the app instead of Safari).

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

## 2026-12-18 — section 1 (profiles)
- [x] `ViewerProfile` gains `rating` + `avatar`; `create_profile`, `update_profile`, `delete_profile`.
- [x] `channel_extras(username)` -> trailer, start here, shelves, status, verified links.
- [ ] Use `channel_extras` on the iPhone / TV channel screens.

## 2026-12-18 — section 2 (social)
- [x] `social.rs`: repost/unrepost, heart/pin comment, community posts + vote, social settings (with the device's
      UTC offset).
- [ ] Comments in the core (iOS still decodes them in Swift), then show hearts / pinned / held.

## 2026-12-18 — section 3 (downloads)
- [x] offline.rs: `pull_queue`, `flush_progress`/`record_progress`, smart downloads (`finished_watching`),
      Wi-Fi only (`set_conditions_ok` from the app's NWPathMonitor), `720p-hevc`, X-Nyx-Client on downloads.
- [x] `queue_for_phone` (Apple TV).
- [ ] Background downloads while the app is closed (iOS BGProcessingTask calling `resume`).
