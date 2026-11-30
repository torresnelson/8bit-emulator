# Test Harness Reference: 8bit-emulator

Repository override for the global `run-tests` skill. This is a Rust cargo
workspace; there is no Python code or pytest here.

## Environment

- Preferred: `nix develop` from the repo root provides cargo, rustc,
  clippy, rustfmt, pkg-config and the X11/Wayland runtime libraries.
  Flakes only see git-tracked files, so `flake.nix` must be committed.
- Fallback when `cargo` is not on `PATH`: prefix every command with

  ```sh
  nix shell nixpkgs#cargo nixpkgs#rustc nixpkgs#clippy nixpkgs#rustfmt nixpkgs#pkg-config -c
  ```

- Toolchain: stable Rust, edition 2024 (Rust 1.85 or newer).

## Test Roots

- `crates/<crate>/src/tests.rs`: unit tests (module `tests`).
- `crates/<crate>/tests/`: integration tests and reference suite runners.
- Third-party ROMs and suite data: `roms/`, `testdata/` (gitignored and
  possibly missing; runners must skip).
- `testdata/nestest/nestest.nes` and `testdata/nestest/nestest.log` (8991
  lines) feed `crates/nes-core/tests/nestest.rs`. Download commands are in
  `README.md` ("NES CPU: nestest"); CI fetches them before the Test step.

## Commands

| Purpose | Command |
|---------|---------|
| Full suite | `cargo test --workspace` |
| One crate | `cargo test -p chip8-core` (or `mos6502`, `nes-core`) |
| Filter by name | `cargo test -p mos6502 <substring>` |
| nestest golden log | `cargo test -p nes-core --test nestest -- --nocapture` |
| nestest by hand | `cargo run -p nes-core --example nestest -- testdata/nestest/nestest.nes [testdata/nestest/nestest.log]` |
| Ignored suite runners | `cargo test -p <crate> -- --ignored` |
| Format check | `cargo fmt --all --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Frontend build | `cargo build -p chip8-frontend` |

A change is verified only when the format check, lint and full suite all
pass. Also run `bash scripts/check-repo.sh` when touching `.claude/` or any
docs. CI (`.github/workflows/ci.yml`) runs all of these plus an Xvfb
frontend smoke test (`scripts/smoke-frontend.sh <binary> <rom> [secs]`);
`.github/workflows/nix.yml` checks the dev shell when the flake changes.

## Change-To-Test Mapping

| Changed paths | Run first |
|---------------|-----------|
| `crates/chip8-core/**` | `cargo test -p chip8-core`, then the full suite |
| `crates/chip8-frontend/**` | `cargo clippy -p chip8-frontend --all-targets -- -D warnings` |
| `crates/mos6502/**` | `cargo test -p mos6502`, then `cargo test -p nes-core` (nestest), then the full suite |
| `crates/nes-core/**` | `cargo test -p nes-core` with nestest data present, then the full suite |
| `.github/workflows/ci.yml` | `nix shell nixpkgs#actionlint -c actionlint .github/workflows/ci.yml` |
| `Cargo.toml`, `Cargo.lock` | full suite and lint |
| `flake.nix` | `nix-instantiate --parse flake.nix > /dev/null` |

## Known Outcomes

- `chip8-core`: 46 unit tests, all passing.
- `mos6502`: 53 unit tests, all passing.
- `nes-core`: 19 unit tests plus 2 integration tests in `tests/nestest.rs`,
  all passing. With the data present, `nestest_matches_golden_log` matches
  all 8991 lines and ends with `$02 = $03 = $00` (about 0.01 s); without it,
  it prints `skipping nestest: ...` and passes. Run with `--nocapture` to
  tell the two apart.
- `chip8-frontend`: no tests. Running it needs a display and the dev shell
  (`LD_LIBRARY_PATH`), so it is not part of automated runs.

## Hangs

Unit tests run in milliseconds. A hang usually means an emulation loop
without an instruction cap (for example waiting on `FX0A`, or a ROM's
infinite success loop); always bound test loops by instruction count.
