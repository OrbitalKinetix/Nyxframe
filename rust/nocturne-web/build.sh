#!/bin/sh
# Builds the Nocturne browser module to WebAssembly and writes it with its
# wasm-bindgen loader to server/static/nocturne/, where the server embeds
# them. Run from rust/ (the builder image has the wasm32 target and
# wasm-bindgen 0.2.100).
set -e
cargo build --release --target wasm32-unknown-unknown -p nyxframe-nocturne-web
mkdir -p server/static/nocturne
wasm-bindgen --target web --no-typescript --out-dir server/static/nocturne target/wasm32-unknown-unknown/release/nyxframe_nocturne_web.wasm
ls -la server/static/nocturne
