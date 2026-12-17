# rust/player — to do

## 2026-12-17 — fMP4 / CMAF segments
- [x] `cmaf.rs`: codec string + tracks from an init segment, `retime` (moves a segment onto the playlist timeline,
      all tracks by one shift), `first_frame_len` (I-frame byte ranges). Bounds-checked; fuzz + real-ffmpeg tests
      (`testdata/cmaf`, made with the server's ffmpeg 6.1 hls muxer).
- [x] `m3u8.rs`: `MediaPlaylist.map` (`#EXT-X-MAP`), `iframe_playlist(.., map)` for fMP4 I-frame playlists.
- [ ] HEVC codec string from `hvcC` (`hvc1.…`) so Chrome/Edge with HEVC decode could use the HEVC rungs too.
- [ ] Stream copies ("original") are still MPEG-TS: the segment muxer cuts them at planned keyframes; a CMAF
      version needs per-segment init handling (or `-f mp4` fragments + one shared init).

## 2026-12-08 — site radio
- [x] `music.rs`: `air_slot`, `air_position`, `AIR_DRIFT_SECONDS`, `OnAir` (advance / skip / play_now / play_next /
      reshuffle) shared by the server, website and apps. Tests: 2 new.
- [ ] `radio_position` (the old per-listener clock radio) is unused now; remove once old app builds are gone.
