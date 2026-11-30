#!/usr/bin/env bash
# Fetch third-party NES test ROMs into the gitignored testdata/ folder.
# Nothing here runs during `cargo test`; the runners in
# crates/nes-core/tests/ skip when the data is missing. All files come
# from christopherpow/nes-test-roms, pinned to one commit so CI caches
# stay stable. See README "NES CPU: nestest" and "Audio (APU)".
#
# Usage: scripts/fetch-nes-testdata.sh [TARGET...]
#   nestest   kevtris' nestest.nes and Nintendulator's golden log
#             (8991 lines) into testdata/nestest/.
#   apu_test  blargg's `apu_test` single ROMs (8 files, about 200 KB)
#             into testdata/apu_test/.
#   mmc3      blargg's `mmc3_test_2` single ROMs (6 files) into
#             testdata/mmc3_test_2/.
# With no arguments, fetches all three. Existing files are kept.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=95d8f621ae55cee0d09b91519a8989ae0e64753b
url=https://raw.githubusercontent.com/christopherpow/nes-test-roms/$rev

# fetch_all DIR URL FILE...: downloads URL/FILE to DIR/FILE, skipping
# existing files.
fetch_all() {
  local dir=$1 base=$2
  shift 2
  mkdir -p "$dir"
  local args=()
  for file in "$@"; do
    [ -s "$dir/$file" ] && continue
    args+=(-o "$dir/$file" "$base/$file")
  done
  if [ "${#args[@]}" -gt 0 ]; then
    curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
      --parallel --parallel-max 8 "${args[@]}"
  fi
  echo "$(basename "$dir"): $(find "$dir" -type f | wc -l) files in $dir"
}

[ "$#" -eq 0 ] && set -- nestest apu_test mmc3
for arg in "$@"; do
  case $arg in
    nestest)
      fetch_all testdata/nestest "$url/other" nestest.nes nestest.log
      ;;
    apu_test)
      fetch_all testdata/apu_test "$url/apu_test/rom_singles" \
        1-len_ctr.nes 2-len_table.nes 3-irq_flag.nes 4-jitter.nes \
        5-len_timing.nes 6-irq_flag_timing.nes 7-dmc_basics.nes \
        8-dmc_rates.nes
      ;;
    mmc3)
      fetch_all testdata/mmc3_test_2 "$url/mmc3_test_2/rom_singles" \
        1-clocking.nes 2-details.nes 3-A12_clocking.nes \
        4-scanline_timing.nes 5-MMC3.nes 6-MMC3_alt.nes
      ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
