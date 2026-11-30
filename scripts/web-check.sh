#!/usr/bin/env bash
# End-to-end check of the browser frontend with a real ROM:
#
#   scripts/web-check.sh <rom.nes> [out-dir]     # default target/web-check
#
# 1. builds the site (scripts/build-web.sh -> target/web);
# 2. runs the wasm in Node (scripts/web-smoke.mjs): load, frames, audio;
# 3. drives the page in headless Chromium (scripts/web-browser-check.py):
#    ROM via the file input, keyboard Start, on-screen A, screenshots in
#    <out-dir>/desktop.png and <out-dir>/phone.png, no console errors.
#
# Node, Playwright and its browsers come from nixpkgs (first run
# downloads them); nothing is installed into the repo.
set -euo pipefail

if [ $# -lt 1 ]; then
  sed -n '2,13p' "$0" >&2
  exit 2
fi
root=$(cd "$(dirname "$0")/.." && pwd)
rom=$(realpath "$1")
out=$(realpath -m "${2:-$root/target/web-check}")

"$root/scripts/dev" bash "$root/scripts/build-web.sh" "$root/target/web"

echo '== wasm smoke (node)'
nix shell nixpkgs#nodejs -c node "$root/scripts/web-smoke.mjs" \
  "$root/target/web/nes.wasm" "$rom" 300

echo '== browser check (playwright chromium)'
browsers=$(nix build --no-link --print-out-paths nixpkgs#playwright-driver.browsers)
python=$(nix build --no-link --print-out-paths --impure --expr \
  'with import (builtins.getFlake "nixpkgs") {}; python3.withPackages (p: [ p.playwright ])')
PLAYWRIGHT_BROWSERS_PATH=$browsers PLAYWRIGHT_SKIP_VALIDATE_HOST_REQUIREMENTS=true \
  "$python/bin/python3" -I "$root/scripts/web-browser-check.py" \
  "$root/target/web" "$rom" "$out"
echo "web check passed; screenshots in $out"
