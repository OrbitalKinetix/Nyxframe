# Nyxframe

A self-hosted site for watching and sharing videos and art, with native iPhone and Apple TV apps.

Everything runs on Rust:

- **`rust/server`** (crate `nyxframe`): the web server. It serves the JSON API, the website (server-rendered with maud), streaming (HLS with VAAPI encodes), uploads, background jobs, RSS and web push. Postgres holds all data.
- **`rust/core`** (crate `nyxframe-core`): the app core shared by the iOS and tvOS apps through UniFFI (Swift module `NyxframeCore`). It owns sign-in state and every network call the apps make.
- **`rust/web`** (crate `nyxframe-web`): the website's whole browser side in Rust — every page's behaviour, the video player (Media Source streaming), uploads, settings, admin, watch parties, Night Gallery — built to WebAssembly with `web/build.sh` as two modules (the full one for the signed-in app pages, a ~30% smaller public one for everything else; output `server/static/web/`, embedded in the server). The only hand-written JavaScript left is the push service worker.
- **`rust/ml`** (crate `nyxframe-ml`): local AI on the CPU with candle — Whisper auto captions + searchable
  transcripts, CLIP embeddings for search by meaning and look-alikes. Models download once to `<drive>/_models/`.
- **`rust/baseup`** (`nyx-baseup`, outside the workspace): host tool run daily from cron that moves the server image
  to the newest Alpine release (runtime stage only, tested, swapped in with automatic rollback) and bumps the pin
  in `rust/Dockerfile`.
- **`rust/e2e`** (`nyx-e2e`, outside the workspace): end-to-end checks of a running site (HTTP contract + a headless
  Chromium driving the WASM pages). `NYX_E2E_URL=http://127.0.0.1:8788 cargo run --release` in `rust/e2e`.
- **`ios/`**: the SwiftUI apps (`ImageGallery` for iPhone, `NyxframeTV` for Apple TV, `NyxframeWidgets` widget + upload Live Activity). CI builds the Rust core into an XCFramework with `ios/scripts/build-core.sh` before building the apps.

## Website

| Area | Pages |
| --- | --- |
| Watch | `/`, `/media/:id` (`?t=&end=` clips, `?party=` watch parties), `/browse`, `/category/:id`, `/search`, `/trending`, `/visual-search`, `/media/:id/similar`, `/night-gallery`, `/constellation`, `/party/:code`, `/embed/:id` |
| You | `/library`, `/for-you`, `/following`, `/liked`, `/collections`, `/notifications`, `/messages`, `/friends`, `/year-recap` |
| Create | `/upload`, `/studio`, `/studio/look-alikes`, `/settings` |
| People | `/users`, `/users/:username` |
| Site | `/status`, `/api-docs`, `/other-projects`, `/admin` (owner only) |

## Develop

```sh
cd rust
cargo test -p nyxframe -p nyxframe-core     # tests
cargo run -p nyxframe                       # server (reads GALLERY_* env vars, see .env.example)
```

The server runs in Docker in production (`rust/Dockerfile`), with the GPU passed through for video encodes.

## Database changes

`scripts/pg_add_*.sql` are the schema migrations, applied by hand with `psql`.
