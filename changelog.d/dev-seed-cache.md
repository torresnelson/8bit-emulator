Category: Changed
Group: Tooling

- `scripts/dev` seeds new worktrees from a shared build of
  origin/master (`~/.cache/retrobox/seed`) instead of the main
  checkout's `target/`; `scripts/dev --refresh-seed` rebuilds it, and
  it refreshes in the background when `Cargo.lock` or the flake
  changed.
