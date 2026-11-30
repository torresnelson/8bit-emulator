#!/usr/bin/env bash
# Fetch blargg's NES `apu_test` single ROMs into the gitignored
# testdata/apu_test/ folder (about 200 KB). Nothing here runs during
# `cargo test`; `crates/nes-core/tests/apu_test.rs` skips when the data
# is missing. Source: christopherpow/nes-test-roms, `apu_test/rom_singles`.
set -euo pipefail
cd "$(dirname "$0")/.."

url=https://raw.githubusercontent.com/christopherpow/nes-test-roms/master/apu_test/rom_singles
mkdir -p testdata/apu_test
for rom in 1-len_ctr 2-len_table 3-irq_flag 4-jitter 5-len_timing \
  6-irq_flag_timing 7-dmc_basics 8-dmc_rates; do
  curl -fsSL --retry 3 --retry-delay 2 -o "testdata/apu_test/$rom.nes" "$url/$rom.nes"
done
echo "apu_test: $(find testdata/apu_test -name '*.nes' | wc -l) ROMs"
