#!/usr/bin/env bash
# Run a frontend binary on a ROM under Xvfb and expect it to keep running.
# Usage: smoke-frontend.sh <binary> <rom> [seconds]
# Exit status 124 from `timeout` means the window opened and the emulator
# loop ran for the whole period without errors.
set -uo pipefail
bin=$1
rom=$2
secs=${3:-3}

xvfb-run -a timeout "$secs" "$bin" "$rom"
rc=$?
if [ "$rc" -ne 124 ]; then
  echo "$bin exited early with status $rc" >&2
  exit 1
fi
echo "$bin ran $rom for ${secs}s under Xvfb"
