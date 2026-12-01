#!/usr/bin/env bash
# Changelog fragments: each PR adds one changelog.d/<topic>.md file
# instead of editing CHANGELOG.md, so parallel PRs do not conflict.
# See changelog.d/README.md for the fragment format.
#
# Usage: scripts/changelog.sh check
#          Validate every fragment; non-zero exit on any error.
#        scripts/changelog.sh preview
#          Print the fragments as an `## [Unreleased]` section.
#        scripts/changelog.sh release <version> [YYYY-MM-DD]
#          Insert the fragments into CHANGELOG.md as
#          `## [<version>] - <date>` above the first `## ` section and
#          delete them. Date defaults to today. Run by a human.
#
# CHANGELOG_ROOT overrides the repository root (used by the tests).
set -euo pipefail
root=${CHANGELOG_ROOT:-$(git rev-parse --show-toplevel)}
cd "$root"

dir=changelog.d
categories=(Added Changed Deprecated Removed Fixed Security)
# Group order of the existing CHANGELOG.md; other groups sort after these.
groups=('CHIP-8' 'NES' 'Browser frontend' 'Game Boy and Game Boy Color'
  'SNES' 'Frontends' 'Save states' 'Tooling')
max_width=72

usage() {
  sed -n '6,13p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

# Fragment files, sorted, without the README.
fragments() {
  local f
  for f in "$dir"/*.md; do
    [ -e "$f" ] || continue
    [ "$(basename "$f")" = README.md ] && continue
    printf '%s\n' "$f"
  done | LC_ALL=C sort
}

# Print `file:line: message` for every format error in one fragment.
check_fragment() {
  local f=$1 name cats
  name=$(basename "$f")
  if ! [[ $name =~ ^[a-z0-9][a-z0-9._-]*\.md$ ]]; then
    echo "$f: file name must match [a-z0-9][a-z0-9._-]*.md"
  fi
  if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then
    echo "$f: missing newline at end of file"
  fi
  LC_ALL=C grep -nP '[^\x00-\x7F]' "$f" | cut -d: -f1 |
    sed "s|^|$f:|; s|\$|: non-ASCII character|" || true
  cats=$(
    IFS='|'
    echo "${categories[*]}"
  )
  LC_ALL=C awk -v f="$f" -v cats="$cats" -v width="$max_width" '
    function err(msg) { printf "%s:%d: %s\n", f, NR, msg }
    length($0) > width { err("line longer than " width " columns") }
    /[ \t]$/ { err("trailing whitespace") }
    /\t/ { err("tab character") }
    NR == 1 {
      if ($0 !~ "^Category: (" cats ")$")
        err("first line must be `Category: <" cats ">`")
      next
    }
    state == 0 && /^Group: [^ ]/ { state = 1; next }
    state <= 1 && $0 == "" { state = 2; next }
    state <= 1 { err("expected `Group: <name>` or a blank line"); state = 2; next }
    state == 2 {
      if ($0 ~ /^- [^ ]/) { bullets++; state = 3 }
      else err("expected a `- ` bullet after the blank line")
      next
    }
    /^- [^ ]/ { bullets++; next }
    /^  [^ ]/ { next }
    { err("bullet lines start with `- `, continuation lines with two spaces") }
    END {
      if (NR == 0) { printf "%s: empty fragment\n", f; exit }
      if (bullets == 0) printf "%s: no `- ` bullet\n", f
    }' "$f"
}

cmd_check() {
  local f errors=0 n=0 out
  while IFS= read -r f; do
    n=$((n + 1))
    out=$(check_fragment "$f")
    if [ -n "$out" ]; then
      printf '%s\n' "$out" | sed 's/^/error: /' >&2
      errors=1
    fi
  done < <(fragments)
  for f in "$dir"/*; do
    [ -e "$f" ] || continue
    case $f in *.md) ;; *)
      echo "error: $f: fragments must be .md files" >&2
      errors=1
      ;;
    esac
  done
  if [ "$errors" -ne 0 ]; then
    echo "error: bad changelog fragment(s); see $dir/README.md" >&2
    return 1
  fi
  echo "changelog fragments ok ($n)"
}

field() { sed -n "s/^$2: //p" "$1" | head -n 1; }
bullets() { awk 'body { print } !body && $0 == "" { body = 1 }' "$1"; }

# Rank a group: its index in `groups`, or 99 for unknown groups.
group_rank() {
  local i
  for i in "${!groups[@]}"; do
    [ "${groups[$i]}" = "$1" ] && echo "$i" && return
  done
  echo 99
}

# Print the category subsections built from all fragments (no heading).
render_body() {
  local cat f g files
  files=$(fragments)
  for cat in "${categories[@]}"; do
    local in_cat=()
    while IFS= read -r f; do
      [ -n "$f" ] && [ "$(field "$f" Category)" = "$cat" ] && in_cat+=("$f")
    done <<<"$files"
    [ "${#in_cat[@]}" -eq 0 ] && continue
    printf '\n### %s\n' "$cat"
    local first=1
    for f in "${in_cat[@]}"; do
      [ -n "$(field "$f" Group)" ] && continue
      [ "$first" -eq 1 ] && echo && first=0
      bullets "$f"
    done
    while IFS=$'\t' read -r _ g; do
      [ -n "$g" ] || continue
      printf '\n%s\n\n' "$g"
      for f in "${in_cat[@]}"; do
        [ "$(field "$f" Group)" = "$g" ] && bullets "$f"
      done
    done < <(for f in "${in_cat[@]}"; do
      g=$(field "$f" Group)
      [ -n "$g" ] && printf '%02d\t%s\n' "$(group_rank "$g")" "$g"
    done | LC_ALL=C sort -u)
  done
}

cmd_preview() {
  cmd_check >/dev/null
  echo '## [Unreleased]'
  render_body
}

cmd_release() {
  local version=${1:-} date=${2:-$(date +%F)} section f
  [ -n "$version" ] || usage
  [[ $version =~ ^[0-9A-Za-z][0-9A-Za-z.+-]*$ ]] ||
    { echo "error: bad version '$version'" >&2; return 1; }
  [[ $date =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] ||
    { echo "error: date must be YYYY-MM-DD, got '$date'" >&2; return 1; }
  cmd_check >/dev/null
  [ -n "$(fragments)" ] || { echo "error: no fragments in $dir/" >&2; return 1; }
  if grep -q "^## \[$version\]" CHANGELOG.md; then
    echo "error: CHANGELOG.md already has a [$version] section" >&2
    return 1
  fi
  section=$(mktemp)
  trap 'rm -f "$section" "$section.new"' RETURN
  {
    printf '## [%s] - %s\n' "$version" "$date"
    render_body
    echo
  } >"$section"
  awk -v section="$section" '
    !done && /^## / {
      while ((getline line < section) > 0) print line
      done = 1
    }
    { print }
    END {
      if (!done) {
        print ""
        while ((getline line < section) > 0) print line
      }
    }' CHANGELOG.md >"$section.new"
  cat "$section.new" >CHANGELOG.md
  fragments | while IFS= read -r f; do rm -- "$f"; done
  echo "CHANGELOG.md: added [$version] - $date; fragments removed"
}

case ${1:-} in
  check) cmd_check ;;
  preview) cmd_preview ;;
  release | render) shift; cmd_release "$@" ;;
  *) usage ;;
esac
