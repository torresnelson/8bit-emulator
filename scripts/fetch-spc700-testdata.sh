#!/usr/bin/env bash
# Fetch Tom Harte's SingleStepTests/spc700 (MIT) into the gitignored
# testdata/spc700/ folder: `v1/`, 256 files of 1000 cases, about 80 MB
# unpacked (about 12 MB download). Pinned to one commit so CI caches stay
# stable. Nothing here runs during `cargo test`;
# crates/spc700/tests/single_step.rs skips when the data is missing. See
# README "SPC700 test suite".
#
# Usage: scripts/fetch-spc700-testdata.sh
# Does nothing when testdata/spc700/v1 already exists.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=67d15f492b2740964abd4efd1229e0ec9c342228
dir=testdata/spc700

if [ ! -d "$dir/v1" ]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  curl -fsSL --retry 3 --retry-delay 2 -o "$tmp/spc700.tar.gz" \
    "https://codeload.github.com/SingleStepTests/spc700/tar.gz/$rev"
  mkdir -p "$tmp/x" "$dir"
  tar -xzf "$tmp/spc700.tar.gz" -C "$tmp/x" --strip-components=1
  mv "$tmp/x/v1" "$dir/v1"
fi
echo "spc700: $(find "$dir/v1" -name '*.json' | wc -l) files in $dir/v1"
