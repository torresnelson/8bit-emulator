#!/usr/bin/env bash
# End-to-end check of the browser frontend with a real ROM:
#
#   scripts/web-check.sh <rom.nes> [out-dir]     # default target/web-check
#
# 1. builds the site (scripts/build-web.sh -> target/web);
# 2. runs the wasm in Node (scripts/web-smoke.mjs): load, frames, audio;
# 3. drives the page in headless Chromium (scripts/web-browser-check.py):
#    ROM via the file input, keyboard Start, on-screen A, layout checks
#    and <out-dir>/<viewport>.png for desktop, phones and portrait.
#
# Node comes from the dev shell (scripts/dev); Playwright and its
# browsers come from nixpkgs (first run downloads them); nothing is
# installed into the repo.
set -euo pipefail

if [ $# -lt 1 ]; then
  sed -n '2,14p' "$0" >&2
  exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
rom=$(realpath "$1")
out=$(realpath -m "${2:-$root/target/web-check}")

"$root/scripts/dev" bash "$root/scripts/build-web.sh" "$root/target/web"

echo '== wasm smoke (node)'
"$root/scripts/dev" node "$root/scripts/web-smoke.mjs" \
  "$root/target/web/nes.wasm" "$rom" 300
# Game Boy, SNES and GBA test ROMs from the shared testdata, when fetched
# (scripts/fetch-gb-testdata.sh acid2, scripts/fetch-snes-testdata.sh,
# scripts/fetch-gba-testdata.sh); the browser check uses them too. The
# SNES and GBA runs report their wasm ms per frame, which must stay well
# under 16.6 ms; the GBA save test also checks the battery save.
for extra in \
  "$root"/testdata/acid2/dmg-acid2.gb \
  "$root"/testdata/acid2/cgb-acid2.gbc \
  "$root"/testdata/snes-peterlemon/HelloWorld/HelloWorld.sfc \
  "$root"/testdata/snes-peterlemon/PPU/Mode7/Perspective/Perspective.sfc \
  "$root"/testdata/snes-peterlemon/SPC700/Twinkle/Twinkle.sfc \
  "$root"/testdata/snes-peterlemon/PPU/HDMA/HiColor64PerTileRowPseudoHiRes/HiColor64PerTileRowPseudoHiRes.sfc \
  "$root"/testdata/snes-peterlemon/PPU/Interlace/InterlaceMoogle/InterlaceMoogle.sfc \
  "$root"/testdata/gba-tests/ppu/hello.gba \
  "$root"/testdata/gba-tests/save/sram.gba; do
  if [ -f "$extra" ]; then
    echo "-- $(basename "$extra")"
    "$root/scripts/dev" node "$root/scripts/web-smoke.mjs" \
      "$root/target/web/nes.wasm" "$extra" 300
  else
    echo "skipping $extra (not fetched)"
  fi
done

# The GB (DMG) GAMES setting: the DMG-only acid2 test on a CGB.
if [ -f "$root/testdata/acid2/dmg-acid2.gb" ]; then
  echo "-- dmg-acid2.gb in colour (cgb)"
  "$root/scripts/dev" node "$root/scripts/web-smoke.mjs" \
    "$root/target/web/nes.wasm" "$root/testdata/acid2/dmg-acid2.gb" 300 cgb
fi

echo '== browser check (playwright chromium)'
browsers=$(nix build --no-link --print-out-paths nixpkgs#playwright-driver.browsers)
python=$(nix build --no-link --print-out-paths --impure --expr \
  'with import (builtins.getFlake "nixpkgs") {}; python3.withPackages (p: [ p.playwright ])')
PLAYWRIGHT_BROWSERS_PATH=$browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true \
  "$python/bin/python3" -I "$root/scripts/web-browser-check.py" \
  "$root/target/web" "$rom" "$out"
echo "web check passed; screenshots in $out"
