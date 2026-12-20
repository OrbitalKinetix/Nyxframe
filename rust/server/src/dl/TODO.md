# server/src/dl — to do

Downloads part 2 (2026-12-18, plan section 3). Overview in `mod.rs`.

## Done
- `parts.rs`: one download from many pieces (memory, files, CRC-dependent bytes) with Range + ETag/If-Range.
- `zip.rs`: store-only ZIP64, byte-identical every time (fixed DOS date), CRC in data descriptors worked out while
  streaming; CRCs kept in `media_crc32` so a resume needn't re-read earlier files. Replaces the temp-zip path for
  collections and selections (old path stays behind GALLERY_DISABLE_STREAM_ZIPS). Test runs `unzip -t`.
- Stitched downloads: a finished CMAF rung (init.mp4 + .m4s) goes out as one fragmented MP4, no `_quality_cache` copy.
  Old .ts rungs and unfinished rungs still use `ensure_quality_cache`.
- Options with exact sizes (`/download/options`), page `/media/{id}/download` (server-drawn), audio-only M4A
  (AAC stream-copied when the source has it; 2 at a time, nice 10, 30/hour), extras zip (captions, chapters, transcript).
- `download_who`: everyone / followers / app (X-Nyx-Client from the core). Checked on /download, stitched, audio,
  extras and zips.
- Offline queue (TV / web -> phone), live-sync kind `offline_queue`.
- Downloader: several links at once (web, ≤20, waits on 429), "Post privately" (`/api/downloader/jobs/{id}/post`).

## Open
- [ ] Web offline (OPFS + MSE) — needs a service worker for offline page loads, which means hand-written JS; left
      out under the Rust-only rule. Revisit if wasm service workers become workable.
- [ ] Clip download as stream copy (keyframe-aligned) — the clip cutter still re-encodes for exact cuts.
- [ ] Downloader playlists (Upload > Playlists covers following a playlist; a one-off playlist download isn't there).
- [ ] HEVC stitched downloads use the same path; apps offer `720p-hevc` only offline.
