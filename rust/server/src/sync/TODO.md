# server/src/sync — to do

Account syncing (2026-12-18, plan section 4). Overview in `mod.rs`.

## Done
- sessions.rs: `sid` + `iat` in every new token, `user_sessions` rows, revoke one / others / everywhere,
  `sessions_valid_after` cut-off, new-device notification, kids-profile lock per device (middleware).
- hub.rs: per-account broadcast + 64-entry change ring, `/api/me/sync/events` (8 per account, 3,000 site-wide,
  25 s pings), `/api/me/sync?since=` cursor, writes mapped to kinds in the middleware (`kind_for`).
- handoff.rs (2 min pending queue), devices.rs (offline copies per device, remote delete), accounts.rs
  (web switcher cookie, 4 extra accounts), subs.rs (Takeout csv/json parse; following goes through playlists).
- One-time TOTP steps (`users.totp_last_step`), per-IP login lockout + per-name slowdown, logout revokes,
  password/2FA changes sign other devices out, `viewer()` ignores banned accounts, downloader DNS pin.

## Open
- [ ] Watch `user_sessions` growth (rows older than 45 days are pruned 1 in 50 inserts).
- [ ] Old tokens (no sid) don't show in the device list until they sign in again (by design).
