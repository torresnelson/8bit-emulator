#!/usr/bin/env bash
# Fetch third-party Game Boy test ROMs into the gitignored testdata/
# folder. Nothing here runs during `cargo test`; the runners in
# crates/gb-core/tests/ skip when the data is missing. See README
# "Game Boy test ROMs".
#
# Usage: scripts/fetch-gb-testdata.sh [TARGET...]
#   blargg    Blargg's cpu_instrs (combined ROM), instr_timing,
#             mem_timing and mem_timing-2 (from the gb-test-roms
#             collection) into testdata/gb-blargg/.
#   mooneye   Mooneye Test Suite release mts-20240926-1737-443f6e1
#             (prebuilt ROMs, https://gekkio.fi/files/mooneye-test-suite/)
#             into testdata/mooneye/.
#   acid2     dmg-acid2 v1.0 and cgb-acid2 v1.1 by Matt Currie, with
#             their reference images, into testdata/acid2/.
#   sound     Blargg's dmg_sound and cgb_sound single ROMs (12 each,
#             from the gb-test-roms collection) into
#             testdata/gb-sound/{dmg,cgb}/.
#   gambatte  Gambatte's boot state hwtests (`display_startstate/`,
#             `div/`; hardware-verified expected values in the names),
#             prebuilt in c-sp/game-boy-test-roms v7.0, into
#             testdata/gambatte/.
# With no arguments, fetches all five. Existing files are kept.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned upstream commits, so CI caches (keyed on this file) stay stable.
blargg_url=https://raw.githubusercontent.com/retrio/gb-test-roms/c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15
dmg_acid2_rev=8a98ce731f96dde032ffb22ec36dc985d78fdb18
cgb_acid2_rev=04c6ca40cf75b6a93513fe596de4ab797efaff97
mts=mts-20240926-1737-443f6e1
mts_url=https://gekkio.fi/files/mooneye-test-suite/$mts/$mts.tar.gz
csp=v7.0
csp_url=https://github.com/c-sp/game-boy-test-roms/releases/download/$csp/game-boy-test-roms-$csp.zip
csp_sha256=b9a9d7a1075aa35a3d07c07c34974048672d8520dca9e07a50178f5860c3832c

# get URL FILE: downloads URL to FILE unless FILE already exists.
get() {
  [ -s "$2" ] && return 0
  mkdir -p "$(dirname "$2")"
  curl -fsSL --retry 3 --retry-delay 2 -o "$2.tmp" "$1"
  mv "$2.tmp" "$2"
}

fetch_blargg() {
  local dir=testdata/gb-blargg
  get "$blargg_url/cpu_instrs/cpu_instrs.gb" "$dir/cpu_instrs.gb"
  get "$blargg_url/instr_timing/instr_timing.gb" "$dir/instr_timing.gb"
  get "$blargg_url/mem_timing/mem_timing.gb" "$dir/mem_timing.gb"
  get "$blargg_url/mem_timing-2/mem_timing.gb" "$dir/mem_timing-2.gb"
  echo "blargg: $(find "$dir" -name '*.gb' | wc -l) ROMs in $dir"
}

fetch_mooneye() {
  local dir=testdata/mooneye
  if [ ! -d "$dir/acceptance" ]; then
    local tmp
    tmp=$(mktemp -d)
    curl -fsSL --retry 3 --retry-delay 2 -o "$tmp/mts.tar.gz" "$mts_url"
    mkdir -p "$tmp/x"
    tar -xzf "$tmp/mts.tar.gz" -C "$tmp/x"
    mkdir -p "$dir"
    cp -r "$tmp/x/$mts/." "$dir/"
    rm -rf "$tmp"
  fi
  echo "mooneye: $(find "$dir" -name '*.gb' | wc -l) ROMs in $dir"
}

fetch_acid2() {
  local dir=testdata/acid2
  get https://github.com/mattcurrie/dmg-acid2/releases/download/v1.0/dmg-acid2.gb \
    "$dir/dmg-acid2.gb"
  get https://raw.githubusercontent.com/mattcurrie/dmg-acid2/$dmg_acid2_rev/img/reference-dmg.png \
    "$dir/dmg-acid2-reference.png"
  get https://github.com/mattcurrie/cgb-acid2/releases/download/v1.1/cgb-acid2.gbc \
    "$dir/cgb-acid2.gbc"
  get https://raw.githubusercontent.com/mattcurrie/cgb-acid2/$cgb_acid2_rev/img/reference.png \
    "$dir/cgb-acid2-reference.png"
  echo "acid2: $(find "$dir" -type f | wc -l) files in $dir"
}

# The single ROMs; names contain spaces, sent percent-encoded.
fetch_sound() {
  local kind name
  for kind in dmg cgb; do
    for name in "01-registers" "02-len ctr" "03-trigger" "04-sweep" \
      "05-sweep details" "06-overflow on trigger" \
      "07-len sweep period sync" "08-len ctr during power" \
      "09-wave read while on" "10-wave trigger while on" \
      "11-regs after power" "12-wave write while on"; do
      [ "$kind" = cgb ] && [ "${name:0:2}" = 12 ] && name="12-wave"
      get "$blargg_url/${kind}_sound/rom_singles/${name// /%20}.gb" \
        "testdata/gb-sound/$kind/$name.gb"
    done
  done
  echo "sound: $(find testdata/gb-sound -name '*.gb' | wc -l) ROMs in testdata/gb-sound"
}

# Only the folders a runner uses: the whole Gambatte set is ~4000 ROMs.
fetch_gambatte() {
  local dir=testdata/gambatte
  if [ ! -d "$dir/display_startstate" ]; then
    local tmp
    tmp=$(mktemp -d)
    curl -fsSL --retry 3 --retry-delay 2 -o "$tmp/csp.zip" "$csp_url"
    echo "$csp_sha256  $tmp/csp.zip" | sha256sum -c --quiet
    unzip -q "$tmp/csp.zip" 'gambatte/display_startstate/*' 'gambatte/div/*' \
      gambatte/README -d "$tmp/x"
    mkdir -p "$dir"
    cp -r "$tmp/x/gambatte/." "$dir/"
    rm -rf "$tmp"
  fi
  echo "gambatte: $(find "$dir" -name '*.gb*' | wc -l) ROMs in $dir"
}

[ "$#" -eq 0 ] && set -- blargg mooneye acid2 sound gambatte
for arg in "$@"; do
  case $arg in
    blargg) fetch_blargg ;;
    mooneye) fetch_mooneye ;;
    acid2) fetch_acid2 ;;
    sound) fetch_sound ;;
    gambatte) fetch_gambatte ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
