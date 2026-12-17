# baseup (nyx-baseup) — to do

Host tool (std only, outside the workspace) that keeps the server image on the newest Alpine release, and with it
a Node yt-dlp accepts. Daily from the user crontab (04:50); installed copy: `~/.local/bin/nyx-baseup`;
log: `~/.local/state/nyx-baseup/cron.log`; state: `~/.local/state/nyx-baseup/state`.

    cargo build --release && cp $CARGO_TARGET_DIR/release/nyx-baseup ~/.local/bin/   # rebuild after changes
    nyx-baseup --dry-run      # what it would do
    nyx-baseup --force        # rebuild + test + swap now (same Alpine if nothing newer)

## Done (2026-12-17)
- [x] Reads the pin (`ARG ALPINE=` in rust/Dockerfile), the newest stable Alpine (`alpine:latest`) and whether the
      running image's Node is accepted by yt-dlp.
- [x] Rebuilds when a newer Alpine is out, when the image's Node is too old and a newer Alpine exists, weekly, or
      with --force. Runtime stage only (`BINARY_FROM=web-stack-nyxframe:latest`): no Rust compile.
- [x] Tests the candidate, reporting every problem: versions, yt-dlp JS runtime (never worse than the running image),
      x264/AAC/WebP encode, VAAPI H.264 encode on /dev/dri/renderD128, YouTube format listing (not held against the
      candidate when the running image fails it too).
- [x] Swap via `:previous`, health wait (HTTP + "gpu: starting -> ok"), automatic rollback; a failed release waits a day.
- [x] Pin + CHANGELOG line committed and pushed when those files were clean and the repo is on main.
- [x] Unit tests: pin read/write, version compare, JS runtime line, CHANGELOG insert, timestamps.

## Ideas / to do
- [ ] The checks don't cover every ffmpeg command line the server uses (HLS segmenting, fMP4/CMAF, squeeze, trims).
      A small set of the server's real commands (shared with video.rs) run against the candidate would catch
      ffmpeg CLI changes across Alpine releases.
- [ ] `:previous` only lives for the run (docker-autoclean removes unused images after an hour). Add
      `web-stack-nyxframe:previous` to docker-autoclean's KEEP_IMAGES (root script) for manual rollbacks.
- [ ] The Rust build stage stays on `rust:1-alpine3.20` (static musl binary, so the runtime release doesn't matter);
      bump it when a full rebuild is done anyway.
- [ ] Report the result to the admin page / Discord instead of only the cron log.
