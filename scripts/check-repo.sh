#!/usr/bin/env bash
# Repository hygiene checks run by CI (and locally):
# - tracked text files are ASCII only (no emoji or Unicode arrows);
# - Claude agent and skill definitions have valid frontmatter, and every
#   skill an agent lists exists under .claude/skills/;
# - changelog.d/ fragments follow the format (scripts/changelog.sh);
# - every workflow pins the same Rust version (the Nix workflow checks
#   that it is the dev shell's);
# - the Pages workflow runs for every crate the web build compiles.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

status=0
fail() {
  echo "error: $*" >&2
  status=1
}

# 1. ASCII-only tracked files (Cargo.lock is generated, skip binary files).
# Symlinks are skipped: they point into vendored content (the ai.skillz
# submodule at .claude/ai.skillz), which follows its own repository's rules.
while IFS= read -r -d '' f; do
  case $f in Cargo.lock) continue ;; esac
  [ -L "$f" ] && continue
  grep -Iq . "$f" 2>/dev/null || continue
  if grep -nP '[^\x00-\x7F]' "$f" >/dev/null; then
    grep -nP '[^\x00-\x7F]' "$f" | sed "s|^|$f:|" >&2
    fail "$f contains non-ASCII characters"
  fi
done < <(git ls-files -z)

# Print the value of a top-level frontmatter key (first match only).
frontmatter() {
  awk -v key="$2" '
    NR == 1 && $0 != "---" { exit }
    NR > 1 && $0 == "---" { exit }
    NR > 1 && index($0, key ":") == 1 {
      sub("^" key ":[ ]*", ""); print; exit
    }' "$1"
}

# 2. Skills: frontmatter name matches the folder, description present.
for skill in .claude/skills/*/SKILL.md; do
  [ -e "$skill" ] || continue
  dir=$(basename "$(dirname "$skill")")
  name=$(frontmatter "$skill" name)
  [ "$name" = "$dir" ] || fail "$skill: name '$name' does not match folder '$dir'"
  [ -n "$(frontmatter "$skill" description)" ] || fail "$skill: missing description"
done

# 3. Agents: name, description, and every listed skill exists.
for agent in .claude/agents/*.md; do
  [ -e "$agent" ] || continue
  [ -n "$(frontmatter "$agent" name)" ] || fail "$agent: missing name"
  [ -n "$(frontmatter "$agent" description)" ] || fail "$agent: missing description"
  skills=$(awk '
    NR > 1 && $0 == "---" { exit }
    /^skills:/ { on = 1; next }
    on && /^  - / { sub(/^  - /, ""); print; next }
    on { on = 0 }' "$agent")
  for s in $skills; do
    # A repo skill folder must exist; it may hold only a local override
    # (for example run-tests/test-harness-reference.md) for a global skill.
    [ -d ".claude/skills/$s" ] || fail "$agent: skill '$s' not found in .claude/skills/"
  done
done

# 4. Changelog fragments (changelog.d/README.md).
bash scripts/changelog.sh check >/dev/null || fail "changelog.d: bad fragment(s)"

# 5. Workflow Rust pins: `dtolnay/rust-toolchain@master` with one
# `toolchain:` version everywhere, never a moving channel.
if grep -n 'dtolnay/rust-toolchain@' .github/workflows/*.yml | grep -v '@master$' >&2; then
  fail "use dtolnay/rust-toolchain@master with a pinned toolchain:"
fi
pins=$(grep -ho '^ *toolchain: .*' .github/workflows/*.yml | sed 's/^ *toolchain: *//' | sort -u)
uses=$(grep -c 'dtolnay/rust-toolchain@' .github/workflows/*.yml | awk -F: '{ n += $2 } END { print n }')
pinned=$(grep -c '^ *toolchain: ' .github/workflows/*.yml | awk -F: '{ n += $2 } END { print n }')
if [ "$(printf '%s\n' "$pins" | grep -c .)" -ne 1 ] || [ "$uses" -ne "$pinned" ]; then
  fail "workflows must pin one Rust version in every toolchain step (found: $(echo $pins))"
fi

# 6. The Pages workflow's push paths list nes-web and every crate it
# depends on by path (normal and build dependencies, transitively).
path_deps() {
  awk '
    /^\[/ { on = ($0 ~ /^\[(target\..*\.)?(build-)?dependencies\]$/) }
    on && match($0, /path = "\.\.\/[^"]+"/) {
      print substr($0, RSTART + 11, RLENGTH - 12)
    }' "crates/$1/Cargo.toml"
}
todo=nes-web
seen=" "
while [ -n "$todo" ]; do
  set -- $todo
  c=$1
  shift
  todo="$*"
  case $seen in *" $c "*) continue ;; esac
  seen="$seen$c "
  grep -qF "\"crates/$c/**\"" .github/workflows/pages.yml ||
    fail ".github/workflows/pages.yml: push paths miss crates/$c/** (web build dependency)"
  todo="$todo $(path_deps "$c" | tr '\n' ' ')"
done

if [ "$status" -eq 0 ]; then
  echo "repo checks passed"
fi
exit "$status"
