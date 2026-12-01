#!/usr/bin/env bash
# Fetch third-party Game Boy Advance test ROMs into the gitignored
# testdata/ folder. Nothing here runs during `cargo test`; the runners
# in crates/gba-core/tests/ skip when the data is missing. See README
# "Game Boy Advance".
#
# Usage: scripts/fetch-gba-testdata.sh [TARGET...]
#   jsmolka   Julian Smolka's gba-tests (MIT): the prebuilt arm, thumb,
#             memory, bios, nes, save (none, sram, flash64, flash128)
#             and ppu (hello, shades, stripes) ROMs into
#             testdata/gba-tests/<dir>/.
# With no arguments, fetches everything. Existing files are kept.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned upstream commit, so CI caches (keyed on this file) stay stable.
jsmolka_url=https://raw.githubusercontent.com/jsmolka/gba-tests/a7113b67e63f83a9b321696ddd7042ccfad6c881

# get URL FILE: downloads URL to FILE unless FILE already exists.
get() {
  [ -s "$2" ] && return 0
  mkdir -p "$(dirname "$2")"
  curl -fsSL --retry 3 --retry-delay 2 -o "$2.tmp" "$1"
  mv "$2.tmp" "$2"
}

fetch_jsmolka() {
  local dir=testdata/gba-tests rom
  for rom in arm/arm thumb/thumb memory/memory bios/bios nes/nes \
    save/none save/sram save/flash64 save/flash128 \
    ppu/hello ppu/shades ppu/stripes; do
    get "$jsmolka_url/$rom.gba" "$dir/$rom.gba"
  done
  echo "jsmolka: $(find "$dir" -name '*.gba' | wc -l) ROMs in $dir"
}

[ "$#" -eq 0 ] && set -- jsmolka
for arg in "$@"; do
  case $arg in
    jsmolka) fetch_jsmolka ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
