Category: Changed
Group: Tooling

- Agent tooling lives only under `.claude/`: the `ai.skillz` submodule
  moved from `.ai/ai.skillz` to `.claude/ai.skillz` and the test harness
  reference to `.claude/skills/run-tests/`; `scripts/skills.sh`
  (`status`, `link`, `update`) replaces upstream's `deploy.sh`, which
  expects the old path.
