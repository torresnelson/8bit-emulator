# Changelog fragments

Do not edit `CHANGELOG.md` in a PR. Add one fragment file here
instead, named after the branch or topic: `changelog.d/<topic>.md`
(lowercase letters, digits, `.`, `_`, `-`). Parallel PRs then touch
different files and never conflict on the changelog.

## Format

```
Category: Added
Group: SNES

- `snes-core`: run the GSU test suite from `testdata/` (#70).
- Second bullet, wrapped lines indented
  by two spaces.
```

- Line 1: `Category:` followed by one of the Keep a Changelog
  categories `Added`, `Changed`, `Deprecated`, `Removed`, `Fixed` or
  `Security`.
- Optional line 2: `Group:` and a heading used under `### Added` in
  `CHANGELOG.md`: `CHIP-8`, `NES`, `Browser frontend`,
  `Game Boy and Game Boy Color`, `SNES`, `Frontends`, `Save states`,
  `Tooling` (other names are allowed and sort after these).
  `Changed` and `Fixed` entries usually skip it and prefix the
  bullet with the system instead (`- NES: ...`).
- A blank line, then one or more `- ` bullets; continuation lines
  start with two spaces. ASCII only, at most 72 columns, no trailing
  whitespace or tabs.
- Add the PR number as `(#N)` when you know it.

## Commands

```sh
bash scripts/changelog.sh check     # validate (run by scripts/check-repo.sh)
bash scripts/changelog.sh preview   # print the unreleased section
bash scripts/changelog.sh release 0.2.0 [YYYY-MM-DD]
```

`release` (alias `render`) is for a human cutting a release: it
inserts `## [0.2.0] - <date>` above the first `## ` section of
`CHANGELOG.md`, grouped by category and group, and deletes the
fragments. The hand-written `## [Unreleased]` section predates the
fragments; retitle or fold it in by hand at the first release.
`bash scripts/test-changelog.sh` tests the script on scratch copies.
