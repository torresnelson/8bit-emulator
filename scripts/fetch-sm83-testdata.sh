#!/usr/bin/env bash
# Fetch third-party SM83 (Game Boy CPU) test data into the gitignored
# testdata/ folder. Nothing here runs during `cargo test`; the runners
# skip when the data is missing. See README "SM83 CPU".
#
# Usage: scripts/fetch-sm83-testdata.sh [TARGET...] [OPCODE...]
#   sst         SingleStepTests/sm83 v1 (https://github.com/SingleStepTests/sm83):
#               500 JSON files (244 base opcodes and 256 `CB xx`
#               opcodes, 1000 cases each, about 160 MB) into
#               testdata/sm83/v1/.
#   cpu_instrs  Blargg's cpu_instrs individual ROMs (11 files, 32 KB
#               each, from the gb-test-roms collection) into
#               testdata/cpu_instrs/.
#   OPCODE      SingleStepTests file stem, for example `3e` or `cb11`:
#               fetch only those files.
# With no arguments, fetches `sst` and `cpu_instrs`. Existing files are
# kept, so an interrupted download can be resumed.
set -euo pipefail
cd "$(dirname "$0")/.."

# Pinned upstream commits, so CI caches (keyed on this file) stay stable.
sst_rev=f9c30210245dd691661db39f5ace022c465ecc2f
blargg_rev=c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15
sst_url=https://raw.githubusercontent.com/SingleStepTests/sm83/$sst_rev/v1
blargg_url=https://raw.githubusercontent.com/retrio/gb-test-roms/$blargg_rev/cpu_instrs/individual

# Opcodes without a SingleStepTests file: the eleven unused ones and CB.
sst_missing=" cb d3 db dd e3 e4 eb ec ed f4 fc fd "

cpu_instrs_roms=(
  "01-special" "02-interrupts" "03-op sp,hl" "04-op r,imm" "05-op rp"
  "06-ld r,r" "07-jr,jp,call,ret,rst" "08-misc instrs" "09-op r,r"
  "10-bit ops" "11-op a,(hl)"
)

# Percent-encodes the characters used in the file names above.
url_encode() {
  local s=$1
  s=${s// /%20}
  s=${s//,/%2C}
  s=${s//(/%28}
  s=${s//)/%29}
  printf '%s' "$s"
}

# fetch_all DIR URL STEM...: downloads URL/STEM.ext to DIR/STEM.ext
# (the extension is part of each stem), skipping existing files.
fetch_all() {
  local dir=$1 url=$2
  shift 2
  mkdir -p "$dir"
  local args=()
  for stem in "$@"; do
    [ -s "$dir/$stem" ] && continue
    args+=(-o "$dir/$stem" "$url/$(url_encode "$stem")")
  done
  if [ "${#args[@]}" -gt 0 ]; then
    curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
      --parallel --parallel-max 8 "${args[@]}"
  fi
}

fetch_sst() {
  local stems=()
  if [ "$#" -gt 0 ]; then
    stems=("$@")
  else
    for i in $(seq 0 255); do
      local op
      op=$(printf '%02x' "$i")
      case $sst_missing in *" $op "*) ;; *) stems+=("$op.json") ;; esac
      stems+=("cb $op.json")
    done
  fi
  fetch_all testdata/sm83/v1 "$sst_url" "${stems[@]}"
  echo "sst: $(find testdata/sm83/v1 -name '*.json' | wc -l) files in testdata/sm83/v1"
}

fetch_cpu_instrs() {
  local stems=()
  for rom in "${cpu_instrs_roms[@]}"; do
    stems+=("$rom.gb")
  done
  fetch_all testdata/cpu_instrs "$blargg_url" "${stems[@]}"
  echo "cpu_instrs: $(find testdata/cpu_instrs -name '*.gb' | wc -l) ROMs in testdata/cpu_instrs"
}

[ "$#" -eq 0 ] && set -- sst cpu_instrs
sst=0
opcodes=()
for arg in "$@"; do
  case $arg in
    sst) sst=1 ;;
    cpu_instrs) fetch_cpu_instrs ;;
    cb[0-9a-f][0-9a-f]) opcodes+=("cb ${arg#cb}.json") ;;
    [0-9a-f][0-9a-f]) opcodes+=("$arg.json") ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
if [ "${#opcodes[@]}" -gt 0 ]; then
  fetch_sst "${opcodes[@]}"
elif [ "$sst" -eq 1 ]; then
  fetch_sst
fi
