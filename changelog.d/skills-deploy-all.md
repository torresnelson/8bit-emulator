Category: Changed
Group: Tooling

- Every ai.skillz skill is linked into `.claude/skills/` (the stale
  `commit-msg`, `commit-plan`, `pr-msg` and `run-tests` copies are now
  links), and the submodule is initialized automatically by
  `scripts/dev` and a SessionStart hook, so fresh worktrees see them.
  `test-harness-reference.md` moved to `.ai/run-tests/`.
