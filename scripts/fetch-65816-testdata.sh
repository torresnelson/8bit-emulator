#!/usr/bin/env bash
# Fetch Tom Harte's SingleStepTests/65816 into the gitignored testdata/
# folder, pinned to one commit so CI caches stay stable. Nothing here runs
# during `cargo test`; crates/wdc65816/tests/single_step.rs skips when the
# data is missing. See README "65816 test suite".
#
# Usage: scripts/fetch-65816-testdata.sh [--cases N] [STEM...]
#   (default)   all 512 files (`<op>.n.json`, `<op>.e.json`, 10000 cases
#               each, 100 for MVN/MVP), about 2.8 GB, into
#               testdata/65816/v1/ (same as a clone of the repository).
#   --cases N   keep only the first N cases of each file, streaming just
#               the start of it, into testdata/65816-first<N>/v1/. With
#               N = 1000 (the runner's default `SST_LIMIT`) that is about
#               330 MB and runs the same cases as the full data; point the
#               runner at it with `SST65816_DIR`.
#   STEM        `a9` (both modes) or `a9.n`, `a9.e`: fetch only those.
# Existing files are kept, so an interrupted download can be resumed.
set -euo pipefail
cd "$(dirname "$0")/.."

rev=307c63f5673c8c6b861c52f71ddb89212a227480
url=https://raw.githubusercontent.com/SingleStepTests/65816/$rev/v1

cases=0
stems=()
while [ "$#" -gt 0 ]; do
  case $1 in
    --cases)
      cases=${2:?--cases needs a number}
      shift
      ;;
    [0-9a-f][0-9a-f]) stems+=("$1.n" "$1.e") ;;
    [0-9a-f][0-9a-f].[ne]) stems+=("$1") ;;
    *)
      echo "unknown argument: $1" >&2
      exit 2
      ;;
  esac
  shift
done
if [ "${#stems[@]}" -eq 0 ]; then
  for i in $(seq 0 255); do
    op=$(printf '%02x' "$i")
    stems+=("$op.n" "$op.e")
  done
fi

if [ "$cases" -eq 0 ]; then
  dir=testdata/65816/v1
  mkdir -p "$dir"
  args=()
  for stem in "${stems[@]}"; do
    [ -s "$dir/$stem.json" ] && continue
    args+=(-o "$dir/$stem.json" "$url/$stem.json")
  done
  if [ "${#args[@]}" -gt 0 ]; then
    curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
      --parallel --parallel-max 8 "${args[@]}"
  fi
  echo "65816: $(find "$dir" -name '*.json' | wc -l) files in $dir"
  exit 0
fi

# Each file holds one case per line: `[{...},` then `{...},` and a last
# `{...}]`. Keep the first N lines and close the array on the last one.
# `head` closes the pipe early, so curl's own exit status is ignored and
# the result is checked instead.
fetch_first() {
  local cases=$1 url=$2 dir=$3 stem=$4
  local out=$dir/$stem.json
  [ -s "$out" ] && return 0
  local attempt
  for attempt in 1 2 3; do
    { curl -fsL "$url/$stem.json" || true; } | head -n "$cases" > "$out.tmp"
    sed -i '$ s/},$/}]/' "$out.tmp"
    if [ "$(head -c 2 "$out.tmp")" = '[{' ] && tail -n 1 "$out.tmp" | grep -q '}]$'; then
      mv "$out.tmp" "$out"
      return 0
    fi
    sleep "$attempt"
  done
  rm -f "$out.tmp"
  echo "65816: failed to fetch $stem.json" >&2
  return 1
}
export -f fetch_first

dir=testdata/65816-first$cases/v1
mkdir -p "$dir"
printf '%s\n' "${stems[@]}" |
  xargs -P 8 -I '{}' bash -c 'fetch_first "$@"' _ "$cases" "$url" "$dir" '{}'
echo "65816: $(find "$dir" -name '*.json' | wc -l) files of $cases cases in $dir"
