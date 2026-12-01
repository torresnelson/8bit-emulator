#!/usr/bin/env bash
# Manage the ai.skillz skills linked into `.claude/skills/`.
#
#   scripts/skills.sh status        pin vs upstream, missing or broken links
#   scripts/skills.sh link          create the links the manifest asks for
#   scripts/skills.sh update [ref]  move the pin to <ref> (default: the
#                                   upstream default branch), then link
#
# The submodule lives at `.claude/ai.skillz`. Its `deploy-manifest.conf`
# lists every skill as `skill|<name>|<shape>|<assets>|...`:
# - `generic`: `.claude/skills/<name>` is one link to the whole skill.
# - `hybrid`: `.claude/skills/<name>` is a real directory with one link
#   per listed asset, so repo-owned files (such as
#   `run-tests/test-harness-reference.md`) and the skills' runtime state
#   stay in this repo instead of inside the submodule.
# Nothing is committed; review and commit the changes yourself.
# (Upstream's `deploy.sh` expects the submodule at `.ai/ai.skillz`, so it
# is not used here.)
set -eo pipefail
root=$(git rev-parse --show-toplevel)
cd "$root"
sub=.claude/ai.skillz
skills=.claude/skills
manifest=$sub/deploy-manifest.conf

die() { echo "scripts/skills.sh: $*" >&2; exit 1; }

ensure_init() {
  [ -d "$sub/skills" ] || git submodule update --init --quiet "$sub" ||
    die "cannot initialize $sub"
  [ -f "$manifest" ] || die "missing $manifest"
}

# Prints `name shape assets` for every skill in the manifest.
manifest_skills() {
  awk -F'|' '$1 == "skill" { print $2, $3, $4 }' "$manifest"
}

# Makes `$1` a link to `$2` unless it already is one.
ensure_link() {
  local path=$1 target=$2
  if [ -L "$path" ] && [ "$(readlink "$path")" = "$target" ]; then
    return
  fi
  if [ -e "$path" ] && [ ! -L "$path" ]; then
    echo "skip $path: exists and is not a link" >&2
    return
  fi
  ln -sfn "$target" "$path"
  echo "linked $path -> $target"
}

cmd_link() {
  ensure_init
  local name shape assets asset
  while read -r name shape assets; do
    case $shape in
      generic) ensure_link "$skills/$name" "../ai.skillz/skills/$name" ;;
      hybrid)
        if [ -L "$skills/$name" ]; then rm "$skills/$name"; fi
        mkdir -p "$skills/$name"
        for asset in ${assets//,/ }; do
          ensure_link "$skills/$name/$asset" "../../ai.skillz/skills/$name/$asset"
        done
        ;;
      *) echo "skip $name: unknown shape $shape" >&2 ;;
    esac
  done < <(manifest_skills)
}

cmd_status() {
  ensure_init
  local pin upstream name shape assets problems=0
  pin=$(git -C "$sub" rev-parse --short HEAD)
  if git -C "$sub" fetch --quiet origin 2>/dev/null; then
    upstream=$(git -C "$sub" rev-parse --short origin/HEAD 2>/dev/null ||
      git -C "$sub" rev-parse --short origin/main)
    echo "pin $pin, upstream $upstream"
  else
    echo "pin $pin (upstream not reachable)"
  fi
  while read -r name shape assets; do
    if [ ! -e "$skills/$name/SKILL.md" ]; then
      echo "missing or broken: $skills/$name"
      problems=$((problems + 1))
    fi
  done < <(manifest_skills)
  while IFS= read -r l; do
    echo "broken link: $l"
    problems=$((problems + 1))
  done < <(find "$skills" -xtype l)
  echo "$problems problem(s)"
  [ "$problems" = 0 ]
}

cmd_update() {
  ensure_init
  local ref=${1:-origin/HEAD}
  git -C "$sub" fetch --quiet origin
  git -C "$sub" checkout --quiet --detach "$ref"
  echo "pin -> $(git -C "$sub" rev-parse --short HEAD)"
  cmd_link
  # Links to skills upstream removed are now broken: report them.
  find "$skills" -xtype l -printf 'now broken (removed upstream?): %p\n'
  git add "$sub"
}

case ${1:-} in
  status) cmd_status ;;
  link) cmd_link ;;
  update) shift; cmd_update "$@" ;;
  *) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
