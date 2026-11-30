#!/usr/bin/env bash
# Fetch third-party 6502 test data into the gitignored testdata/ folder.
# Nothing here runs during `cargo test`; the runners skip when data is
# missing. See README "6502 test suites".
#
# Usage: scripts/fetch-6502-testdata.sh [TARGET...] [OPCODE...]
#   klaus     Klaus Dormann's 6502_functional_test binary and listing and
#             the decimal test source (about 1.2 MB) into testdata/klaus/.
#   decimal   assemble 6502_decimal_test (needs `dasm`) into
#             testdata/klaus/6502_decimal_test.bin.
#   sst       Tom Harte's SingleStepTests nes6502/v1 (2A03, no decimal
#             mode): 256 opcode files, about 1.1 GB, into
#             testdata/single-step/nes6502/.
#   sst6502   the same for 6502/v1 (NMOS with decimal mode), about
#             1.1 GB, into testdata/single-step/6502/.
#   OPCODE    two lower-case hex digits (for example a9 6c): fetch only
#             those SingleStepTests files (for `sst` unless `sst6502` is
#             given).
# With no arguments, fetches `klaus`. Existing SingleStepTests files are
# kept, so an interrupted download can be resumed.
set -euo pipefail
cd "$(dirname "$0")/.."

klaus_url=https://raw.githubusercontent.com/Klaus2m5/6502_65C02_functional_tests/master
sst_url=https://raw.githubusercontent.com/SingleStepTests/65x02/main

fetch() {
  curl -fsSL --retry 3 --retry-delay 2 -o "$1" "$2"
}

fetch_klaus() {
  mkdir -p testdata/klaus
  fetch testdata/klaus/6502_functional_test.bin "$klaus_url/bin_files/6502_functional_test.bin"
  fetch testdata/klaus/6502_functional_test.lst "$klaus_url/bin_files/6502_functional_test.lst"
  fetch testdata/klaus/6502_decimal_test.a65 "$klaus_url/6502_decimal_test.a65"
  echo "klaus: $(wc -c < testdata/klaus/6502_functional_test.bin) bytes"
}

# Bruce Clark's decimal mode test ships only as as65 source. Convert it
# to dasm syntax, enable the N, V and Z checks (NMOS predictions), and
# assemble a raw image that loads at $0200 (`dasm` must be on PATH, for
# example `nix shell nixpkgs#dasm`).
build_decimal() {
  local src=testdata/klaus/6502_decimal_test.a65
  [ -s "$src" ] || fetch_klaus
  if ! command -v dasm > /dev/null; then
    echo "decimal: dasm not found, skipping (try: nix shell nixpkgs#dasm)" >&2
    return 0
  fi
  # Comments are stripped (dasm 2.20 crashes on the macro with its
  # comment). The `end_of_test` macro emits $DB (65C02 STP), which is the
  # unofficial DCP abs,Y on NMOS parts; it becomes a `JMP DONE` self-trap
  # (the runner stops when PC stops changing and checks ERROR at $000B).
  sed -e 's/ *;.*$//' \
    -e 's/^\(chk_[nvz] *= *\)0/\11/' \
    -e '/^end_of_test macro/,/endm/d' \
    -e 's/^\( *\)end_of_test *$/\1jmp DONE/' \
    -e 's/^\( *\)bss *$/\1SEG.U vars/' \
    -e 's/^\( *\)code *$/\1SEG code/' \
    -e '/^ *end TEST/d' \
    -e '1i\        processor 6502' \
    "$src" > testdata/klaus/6502_decimal_test.asm
  dasm testdata/klaus/6502_decimal_test.asm -f3 \
    -otestdata/klaus/6502_decimal_test.bin \
    -ltestdata/klaus/6502_decimal_test.lst > /dev/null
  echo "decimal: $(wc -c < testdata/klaus/6502_decimal_test.bin) bytes"
}

# fetch_sst VARIANT OPCODE...
fetch_sst() {
  local variant=$1
  shift
  local dir=testdata/single-step/$variant
  mkdir -p "$dir"
  local args=()
  for op in "$@"; do
    [ -s "$dir/$op.json" ] && continue
    args+=(-o "$dir/$op.json" "$sst_url/$variant/v1/$op.json")
  done
  if [ "${#args[@]}" -gt 0 ]; then
    curl -fsSL --retry 3 --retry-delay 2 --remove-on-error \
      --parallel --parallel-max 8 "${args[@]}"
  fi
  echo "sst: $(find "$dir" -name '*.json' | wc -l) files in $dir"
}

[ "$#" -eq 0 ] && set -- klaus
variants=()
opcodes=()
for arg in "$@"; do
  case $arg in
    klaus) fetch_klaus ;;
    decimal) build_decimal ;;
    sst) variants+=(nes6502) ;;
    sst6502) variants+=(6502) ;;
    [0-9a-f][0-9a-f]) opcodes+=("$arg") ;;
    *)
      echo "unknown argument: $arg" >&2
      exit 2
      ;;
  esac
done
if [ "${#opcodes[@]}" -gt 0 ] && [ "${#variants[@]}" -eq 0 ]; then
  variants=(nes6502)
fi
if [ "${#variants[@]}" -gt 0 ] && [ "${#opcodes[@]}" -eq 0 ]; then
  mapfile -t opcodes < <(for i in $(seq 0 255); do printf '%02x\n' "$i"; done)
fi
for variant in "${variants[@]}"; do
  fetch_sst "$variant" "${opcodes[@]}"
done
