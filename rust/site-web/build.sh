#!/bin/sh
# Builds the website's form helpers to WebAssembly and writes the module
# and its JS loader to server/static/site/, where the server embeds them.
# Run from rust/ (the builder image has the wasm32 target and wasm-bindgen).
set -e
cargo build --release --target wasm32-unknown-unknown -p nyxframe-site-web
mkdir -p server/static/site
wasm-bindgen --target web --no-typescript --out-dir server/static/site target/wasm32-unknown-unknown/release/nyxframe_site_web.wasm
ls -la server/static/site
