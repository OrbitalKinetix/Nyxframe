# Nyxframe

A self-hosted site for watching and sharing videos and art, with native iPhone and Apple TV apps.

Everything runs on Rust:

- **`rust/server`** (crate `nyxframe`): the web server. It serves the JSON API, the website (server-rendered with maud), streaming (HLS with VAAPI encodes), uploads, background jobs, RSS and web push. Postgres holds all data.
- **`rust/core`** (crate `nyxframe-core`): the app core shared by the iOS and tvOS apps through UniFFI (Swift module `NyxframeCore`). It owns sign-in state and every network call the apps make.
- **`rust/web`** (crate `nyxframe-web`): the website's whole browser side in Rust — every page's behaviour, the video player (Media Source streaming), uploads, settings, admin, watch parties, Night Gallery — built to WebAssembly with `web/build.sh` (output `server/static/web/`, embedded in the server). The only hand-written JavaScript left is the push service worker.
- **`ios/`**: the SwiftUI apps (`ImageGallery` for iPhone, `NyxframeTV` for Apple TV). CI builds the Rust core into an XCFramework with `ios/scripts/build-core.sh` before building the apps.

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
