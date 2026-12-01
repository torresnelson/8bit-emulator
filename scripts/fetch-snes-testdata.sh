#!/usr/bin/env bash
# Fetch third-party SNES test ROMs into the gitignored testdata/ folder.
# Nothing here runs during `cargo test`; the runners in
# crates/snes-core/tests/ skip when the data is missing. See README
# "SNES test ROMs".
#
# Usage: scripts/fetch-snes-testdata.sh
#   Fetches the prebuilt .sfc ROMs of Peter Lemon's (krom) SNES test
#   collection (https://github.com/PeterLemon/SNES, pinned commit below)
#   into testdata/snes-peterlemon/, keeping the repository layout:
#   CPUTest/CPU/* (65816 tests that print PASS/FAIL), BANK, PPU, HDMA,
#   Mode7, SPC700, a few demos and CHIP/GSU (Super FX: GSUTest/*
#   PASS/FAIL ROMs plus plot pixel/line and fill poly demos). The MSU-1
#   ROMs are skipped: it is not emulated. Each group is fetched only
#   when its folder is missing; existing files are kept.
set -euo pipefail
cd "$(dirname "$0")/.."

repo=https://github.com/PeterLemon/SNES.git
commit=350b394e86ec5d62f600b5cbf64cdce3721bb6ef
dest=testdata/snes-peterlemon

# fetch <path...>: sparse-checkout the given repository paths at
# $commit and copy their .sfc files into $dest.
fetch() {
  local tmp
  tmp=$(mktemp -d)
  git -C "$tmp" init -q
  git -C "$tmp" remote add origin "$repo"
  git -C "$tmp" sparse-checkout set --no-cone "${@/#//}"
  git -C "$tmp" fetch -q --depth 1 --filter=blob:none origin "$commit"
  git -C "$tmp" checkout -q FETCH_HEAD
  mkdir -p "$dest"
  (cd "$tmp" && find "$@" -name '*.sfc' -print0) |
    while IFS= read -r -d '' f; do
      mkdir -p "$dest/$(dirname "$f")"
      cp "$tmp/$f" "$dest/$f"
    done
  rm -rf "$tmp"
}

if [ ! -d "$dest/CPUTest" ]; then
  fetch BANK CPUTest Compress HelloWorld INPUT PPU PlotLine PlotPixel SPC700
fi
if [ ! -d "$dest/CHIP/GSU" ]; then
  fetch CHIP/GSU
fi
echo "snes-peterlemon: $(find "$dest" -name '*.sfc' | wc -l) ROMs in $dest"
