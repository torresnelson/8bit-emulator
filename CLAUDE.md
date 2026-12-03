# retrobox

Multi-system retro console emulator (NES, Game Boy, Game Boy Color,
SNES) in Rust (cargo workspace under `crates/`).
GitHub: `torresnelson/retrobox` (public, for Pages), default branch
`master`.

## Commands

Run everything through `scripts/dev` (cached Nix dev shell, shared
`testdata/` across worktrees):

```sh
scripts/dev cargo fmt --all --check
scripts/dev cargo clippy --workspace --all-targets -- -D warnings
scripts/dev cargo test --workspace            # or -p <crate>
bash scripts/check-repo.sh                    # ASCII + .claude/ frontmatter
scripts/dev --refresh-seed                    # rebuild the target/ seed
```

New worktrees copy `target/` from a seed build of origin/master in
`~/.cache/retrobox/seed` (refreshed in the background when
`Cargo.lock` or the flake changed; see the top of `scripts/dev`).

CI pins the dev shell's Rust version (`toolchain:` in
`.github/workflows/*.yml`), so a clippy run in `scripts/dev` matches CI.
When a `flake.lock` update changes `rustc --version`, update every pin
in the same PR; `scripts/check-repo.sh` and the Nix workflow fail
otherwise.

`.claude/skills/run-tests/test-harness-reference.md` has the full
command table and the change-to-test mapping. Run the targeted tests first, then
the full suite.

## Workflow

- Work in small slices: one device, instruction group, mapper or feature
  per branch, about 10 minutes of work, with its tests.
- Branch from `origin/master` (`git switch -c <topic> origin/master`).
  Never stack on open PRs and never push to `master`. Force-push only
  your own PR branch, with `--force-with-lease`; never `master`.
- History shape: `master` is a straight line of merge bubbles, one per
  PR. Each PR branch sits on the current `origin/master` tip when it
  merges, and merges with a merge commit (`gh pr merge --merge`, never
  squash or rebase merges), so `git log --graph` shows no crossing lines.
  Every commit and every merge must pass fmt, clippy, tests and
  `scripts/check-repo.sh`.
- When fmt, clippy, tests and `scripts/check-repo.sh` pass: commit, push
  the branch and open a PR against `master` with `gh pr create`. CI is the
  final gate; fix the branch until it is green.
- Add a `changelog.d/<topic>.md` fragment instead of editing
  `CHANGELOG.md` (format in `changelog.d/README.md`).
- Merge your own PR as soon as CI is green: first `git fetch origin`. If
  `git merge-base HEAD origin/master` is not `origin/master` (master moved),
  `git rebase origin/master` (never `git merge origin/master` into the
  branch), fix conflicts, re-run the checks on every commit
  (`git rebase origin/master --exec '<checks>'` is fine for multi-commit
  branches), `git push --force-with-lease` and wait for CI again. Then
  `gh pr merge <n> --merge`. Report the merge commit. Never merge a red PR.
- PR body: summary, verification (commands and results), limitations, and
  the line `Generated with [Claude Code](https://claude.com/claude-code)`.

## Commit messages

- Subject: present tense, <= 67 chars, backticks around code identifiers.
- Body wrapped at 67 columns, `-` bullets, optional `Deats,`/`Also,`
  sections, root cause stated for bug fixes.
- End with:
  `(this patch was generated in some part by `claude-code` using `<model>` (`anthropic`))`

## Conventions

- No emoji or Unicode arrows anywhere (use `->`, `<-`, `=>`);
  `scripts/check-repo.sh` enforces ASCII on tracked files.
- Core crates are `#![no_std]`, no I/O, no panics on bad input; frontends
  are thin `minifb` binaries. New dependencies need a justification.
- Third-party ROMs and test suites live in gitignored `roms/` and
  `testdata/`; never commit them. Runners skip when data is missing.
- Parallel agents: each owns its crate(s); do not edit
  `.github/workflows/` or another slice's crate unless the task says so.
  Keep README edits to your own section to avoid merge conflicts.
- The `emu-rust` agent and the repo skills in `.claude/skills/` hold the
  domain guidance (CPU cores, test ROMs, trace debugging, new systems).
  `emu-rust` can hand research to the `emu-investigator` agent
  (cited, cross-checked facts on hardware, test ROMs and reference
  emulators; it never edits the repo).
  The `nes-frontend` agent owns `crates/nes-frontend`, `crates/nes-web`,
  `web/` and the Pages deploy (skills `nes-desktop-frontend`,
  `nes-web-frontend`, `frontend-verify`).
  The `game-designer` agent designs original games for the emulated
  systems (pitch, GDD, systems, levels, narrative, UI and feel,
  playtests; skills `game-*`) and hands code to the engineering agents.

## ai.skillz

General workflow skills (commit-msg, commit-plan, git-mgmt, gish,
code-review, pr-msg, run-tests, ...) come from the `ai.skillz` submodule
at `.claude/ai.skillz` (https://github.com/baudco/ai.skillz) and are
linked into `.claude/skills/` with relative symlinks; everything agents
use lives under `.claude/` (there is no `.ai/` directory). Upstream's
`deploy-manifest.conf` sets each skill's shape: most are one link to the
whole skill; `commit-msg`, `commit-plan`, `pr-msg` and `run-tests` are
real directories linking only their listed files, so repo-owned files
and the skills' runtime state stay out of the submodule. The `emu-*`,
`frontend-verify` and `nes-*` skills and
`.claude/skills/run-tests/test-harness-reference.md` are this repo's own
files. Fresh clones and worktrees do not initialize the submodule, so
`scripts/dev` and a SessionStart hook in `.claude/settings.json` run
`git submodule update --init .claude/ai.skillz` when it is missing.

```sh
git submodule update --init                 # after cloning
scripts/skills.sh status                    # pin vs upstream, broken links
scripts/skills.sh update                    # bump the pin and relink
```

Upstream's `deploy.sh` expects `.ai/ai.skillz` and is not used here. The
upstream workflow skills may create an ignored `.ai/` for runtime state;
it is never committed.

Linked skill content is vendored: `scripts/check-repo.sh` skips symlinks
for the ASCII rule, so edit those skills upstream, not here.
