Category: Changed
Group: Tooling

- `master` history is a straight line of merge bubbles, one per PR:
  branches are rebased on the `master` tip before merging (no more
  `git merge origin/master` into PR branches), and every commit and
  merge passes the checks. Documented in `CLAUDE.md`.
