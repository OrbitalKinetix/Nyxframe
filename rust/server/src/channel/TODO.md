# server/src/channel — to do

Channel pages part 2 (2026-12-18, plan section 1). Overview in `mod.rs`.

## Done
- mod.rs: `users.channel` JSON (trailer, start here post + series, ≤6 shelves with per-shelf visibility,
  status with end date, show stats / calendar), validated in `clean`; `/api/me/channel` GET/PUT,
  `/api/users/:name/channel` (apps), `/api/users/:name/search`, `/@name` short links (fallback route).
- stats.rs: nightly sweep (job `channel_stats`, 25 channels per pass, only channels that show stats):
  views, likes, hours watched (heatmap bins × duration), top 5 tags, posts per day for 53 weeks.
- verify.rs: rel="me" or `/.well-known/nyxframe.txt`, fetched through the downloader's guarded client
  (public IPs, pinned, ≤512 KB, 6 checks an hour), max 5 links.
- card.rs: 1200×630 share card (colour, avatar, QR to /@name), 64 cached in memory, served for og:image
  (not preloaded).
- templates.rs: `look_templates` (≤20 each), gallery by uses, apply goes through `clean_user_settings`.
- Household profiles: `user_profiles.rating` (kids / teen / adult) + `avatar` (emoji); Kids can't
  comment or message (`watch::profiles::strict`).
- Status users are left out of `/api/users/suggested`.

## Open
- [ ] DNS TXT verification (needs a resolver crate; the server has none yet). Discord already shows
      its own badge (discord_verified_at).
- [ ] Apps: show trailer / shelves on the iPhone and TV channel screens (core `channel_extras` is ready).
- [ ] tvOS per-user profile needs the `com.apple.developer.user-management` entitlement (paid accounts);
      sideloaded builds keep one profile per box.
- [ ] Kill switches: GALLERY_DISABLE_CHANNEL, _CHANNEL_STATS, _LOOK_TEMPLATES.
