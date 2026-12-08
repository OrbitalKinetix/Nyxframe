#!/bin/sh
# Builds the website's browser side (crate nyxframe-web) to WebAssembly and
# writes it with its wasm-bindgen loader to server/static/web/, where the
# server embeds them. Run from rust/ (the builder image has the wasm32
# target and wasm-bindgen 0.2.100).
#
# Two modules: nyxframe_web (everything, for the signed-in pages: upload,
# Studio, settings, admin, playlists, messages) and nyxframe_web_public
# (without the `members` feature) for every other page.
set -e
build() {
  cargo build --release --target wasm32-unknown-unknown -p nyxframe-web "$@" \
    --config profile.release.lto=true --config profile.release.codegen-units=1 --config 'profile.release.panic="abort"'
}
bindgen() {
  wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir server/static/web --out-name "$1" ${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/nyxframe_web.wasm
}
mkdir -p server/static/web
build --no-default-features
bindgen nyxframe_web_public
build
bindgen nyxframe_web
# (wasm-opt -Oz was tried 2026-11-16: smaller raw, but 2% bigger gzipped — left out.)
ls -la server/static/web
