#!/usr/bin/env bash
# Builds the browser frontend into a static site directory.
#
#   scripts/dev bash scripts/build-web.sh [out-dir]   # default target/web
#
# Compiles `nes-web` for wasm32-unknown-unknown (release, LTO for size)
# and copies it next to the files in `web/`. Serve the directory with any
# static server, e.g. `python3 -m http.server -d target/web`.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$root/target/web}

CARGO_PROFILE_RELEASE_LTO=true CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
  cargo build --manifest-path "$root/Cargo.toml" --release --locked \
  -p nes-web --target wasm32-unknown-unknown

mkdir -p "$out"
cp "$root"/web/* "$out/"
cp "$root/target/wasm32-unknown-unknown/release/nes_web.wasm" "$out/nes.wasm"
echo "built $out ($(wc -c <"$out/nes.wasm") bytes of wasm)"
