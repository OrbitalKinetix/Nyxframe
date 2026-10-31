#!/bin/sh
# Builds the website's player engine to WebAssembly and writes the module
# and its JS loader to server/static/player/, where the server embeds them.
# Run from rust/ (the builder image has the wasm32 target and wasm-bindgen).
set -e
cargo build --release --target wasm32-unknown-unknown -p nyxframe-player-web
wasm-bindgen --target web --no-typescript --out-dir server/static/player target/wasm32-unknown-unknown/release/nyxframe_player_web.wasm
ls -la server/static/player
