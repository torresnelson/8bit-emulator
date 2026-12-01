#!/usr/bin/env bash
# shellcheck disable=SC2016 # backticks in expected messages are literal
# Tests for scripts/changelog.sh on scratch copies (no repo changes).
# Usage: bash scripts/test-changelog.sh
set -euo pipefail
script=$(cd "$(dirname "$0")" && pwd)/changelog.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
failures=0

fail() {
  echo "FAIL: $*" >&2
  failures=$((failures + 1))
}

# Fresh scratch root with a small CHANGELOG.md and no fragments.
setup() {
  rm -rf "$tmp/root"
  mkdir -p "$tmp/root/changelog.d"
  printf '# Changelog\n\nIntro.\n\n## [Unreleased]\n\nOld text.\n' \
    >"$tmp/root/CHANGELOG.md"
  echo '# readme, ignored' >"$tmp/root/changelog.d/README.md"
}

run() { CHANGELOG_ROOT="$tmp/root" bash "$script" "$@"; }

# expect_bad <name> <content> <message substring>
expect_bad() {
  setup
  printf '%b' "$2" >"$tmp/root/changelog.d/$1"
  if out=$(run check 2>&1); then
    fail "check accepted $1"
  elif ! grep -qF -- "$3" <<<"$out"; then
    fail "check on $1: wanted '$3', got: $out"
  fi
}

# Good fragments: check passes and release renders them in order.
setup
cat >"$tmp/root/changelog.d/b-snes.md" <<'EOF'
Category: Added
Group: SNES

- SNES thing (#2).
EOF
cat >"$tmp/root/changelog.d/a-nes.md" <<'EOF'
Category: Added
Group: NES

- NES thing,
  wrapped.
- Second NES thing.
EOF
cat >"$tmp/root/changelog.d/c-new.md" <<'EOF'
Category: Added
Group: Zeta

- Unknown group sorts last.
EOF
cat >"$tmp/root/changelog.d/fix.md" <<'EOF'
Category: Fixed

- NES: a fix.
EOF
cat >"$tmp/root/changelog.d/change.md" <<'EOF'
Category: Changed

- A change.
EOF
run check >/dev/null || fail 'check rejected good fragments'
run release 0.2.0 2026-12-01 >/dev/null || fail 'release failed'
expected='# Changelog

Intro.

## [0.2.0] - 2026-12-01

### Added

NES

- NES thing,
  wrapped.
- Second NES thing.

SNES

- SNES thing (#2).

Zeta

- Unknown group sorts last.

### Changed

- A change.

### Fixed

- NES: a fix.

## [Unreleased]

Old text.'
[ "$(cat "$tmp/root/CHANGELOG.md")" = "$expected" ] ||
  fail "release output differs:
$(diff <(echo "$expected") "$tmp/root/CHANGELOG.md")"
left=$(ls "$tmp/root/changelog.d")
[ "$left" = README.md ] || fail "fragments not removed: $left"
run release 0.3.0 2026-12-02 >/dev/null 2>&1 && fail 'release with no fragments'

# Bad fragments: each is rejected with a clear message.
expect_bad bad.md 'Category: Addded\n\n- x\n' 'first line must be'
expect_bad bad.md 'Category: Added\n- x\n' 'expected `Group: <name>` or a blank'
expect_bad bad.md 'Category: Added\n\nno bullet\n' 'expected a `- ` bullet'
expect_bad bad.md 'Category: Added\n\n- x\n bad indent\n' 'continuation lines'
expect_bad bad.md 'Category: Added\n\n- x \n' 'trailing whitespace'
expect_bad bad.md 'Category: Added\n\n- caf\xc3\xa9\n' 'non-ASCII'
expect_bad bad.md "Category: Added\n\n- $(printf 'x%.0s' {1..80})\n" \
  'longer than 72'
expect_bad bad.md 'Category: Added\n\n- x' 'missing newline'
expect_bad bad.md 'Category: Added\n' 'no `- ` bullet'
expect_bad Bad.md 'Category: Added\n\n- x\n' 'file name must match'
expect_bad notes.txt 'x\n' 'must be .md files'

if [ "$failures" -ne 0 ]; then
  echo "$failures changelog test(s) failed" >&2
  exit 1
fi
echo 'changelog tests passed'
