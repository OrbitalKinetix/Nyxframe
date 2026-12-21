#!/bin/bash
# Builds the Rust app core (rust/core) for the Apple targets and writes:
#   ios/RustCore/NyxframeCore.xcframework   static libs + C header/module map
#   ios/RustCore/NyxframeCore.swift         UniFFI-generated Swift API
# Needs macOS with Xcode. PLATFORMS="ios tvos" (default) or a subset.
# SIM_ARCHS="arm64" (default), "x86_64" or "arm64 x86_64": the simulator slice's
# architectures (x86_64 lets the simulator run on Intel Macs / Intel CI runners).
# SIM_ONLY=1 skips the device slices (simulator test runs don't need them).
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
RUST="$ROOT/rust"
OUT="$ROOT/ios/RustCore"
PLATFORMS="${PLATFORMS:-ios tvos}"
SIM_ARCHS="${SIM_ARCHS:-arm64}"
SIM_ONLY="${SIM_ONLY:-0}"
export IPHONEOS_DEPLOYMENT_TARGET=16.0
export TVOS_DEPLOYMENT_TARGET=17.0

cd "$RUST"
LIBS=()
staticlib() { # toolchain target
  echo "==> $2"
  if [ "$1" = "nightly" ]; then
    cargo +nightly rustc -Z build-std=std,panic_abort --release -p nyxframe-core --lib --crate-type staticlib --target "$2"
  else
    cargo rustc --release -p nyxframe-core --lib --crate-type staticlib --target "$2"
  fi
}

# One simulator library for a platform: each SIM_ARCHS target, joined with lipo
# when there is more than one; added to LIBS. (No $(...) here: macOS bash 3.2 drops
# set -e inside command substitutions.)
simlib() { # toolchain name arm64-target x86_64-target
  local tc=$1 name=$2 triples=() libs=() a t
  for a in $SIM_ARCHS; do
    case $a in arm64) t=$3 ;; x86_64) t=$4 ;; *) echo "unknown SIM_ARCHS entry: $a" >&2; exit 1 ;; esac
    if [ "$tc" = stable ]; then rustup target add "$t"; fi
    staticlib "$tc" "$t"
    triples+=("$t"); libs+=("$RUST/target/$t/release/libnyxframe_core.a")
  done
  if [ ${#triples[@]} -eq 1 ]; then LIBS+=("${triples[0]}"); return; fi
  mkdir -p "$RUST/target/$name/release"
  lipo -create "${libs[@]}" -output "$RUST/target/$name/release/libnyxframe_core.a"
  LIBS+=("$name")
}

if [[ " $PLATFORMS " == *" ios "* ]]; then
  if [ "$SIM_ONLY" != 1 ]; then
    rustup target add aarch64-apple-ios
    staticlib stable aarch64-apple-ios
    LIBS+=(aarch64-apple-ios)
  fi
  simlib stable universal-apple-ios-sim aarch64-apple-ios-sim x86_64-apple-ios
fi
if [[ " $PLATFORMS " == *" tvos "* ]]; then
  # tvOS is a tier-3 Rust target: std is built from source on nightly.
  rustup toolchain install nightly --profile minimal --component rust-src
  if [ "$SIM_ONLY" != 1 ]; then
    staticlib nightly aarch64-apple-tvos
    LIBS+=(aarch64-apple-tvos)
  fi
  simlib nightly universal-apple-tvos-sim aarch64-apple-tvos-sim x86_64-apple-tvos
fi

echo "==> Swift bindings"
cargo build --release -p nyxframe-core --lib
GEN="$RUST/target/uniffi-gen"
rm -rf "$GEN" && mkdir -p "$GEN/include"
cargo run --release -p nyxframe-core --features bindgen --bin uniffi-bindgen -- \
  generate --library "$RUST/target/release/libnyxframe_core.dylib" --language swift \
  --config "$RUST/core/uniffi.toml" --out-dir "$GEN"
cp "$GEN/NyxframeCoreFFI.h" "$GEN/include/"
cp "$GEN/NyxframeCoreFFI.modulemap" "$GEN/include/module.modulemap"

echo "==> XCFramework"
rm -rf "$OUT" && mkdir -p "$OUT"
ARGS=()
for t in "${LIBS[@]}"; do ARGS+=(-library "$RUST/target/$t/release/libnyxframe_core.a" -headers "$GEN/include"); done
xcodebuild -create-xcframework "${ARGS[@]}" -output "$OUT/NyxframeCore.xcframework"
cp "$GEN/NyxframeCore.swift" "$OUT/"
du -sh "$OUT"/*
