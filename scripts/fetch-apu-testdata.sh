#!/usr/bin/env bash
# Fetch blargg's NES `apu_test` single ROMs into the gitignored
# testdata/apu_test/ folder (about 200 KB). Kept for compatibility; the
# download lives in scripts/fetch-nes-testdata.sh.
set -euo pipefail
exec bash "$(dirname "$0")/fetch-nes-testdata.sh" apu_test
