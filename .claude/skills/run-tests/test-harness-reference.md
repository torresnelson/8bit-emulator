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

## Commands

| Purpose | Command |
|---------|---------|
| Full suite | `cargo test --workspace` |
| One crate | `cargo test -p chip8-core` |
| Filter by name | `cargo test -p chip8-core <substring>` |
| Ignored suite runners | `cargo test -p <crate> -- --ignored` |
| Format check | `cargo fmt --all --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Frontend build | `cargo build -p chip8-frontend` |

A change is verified only when the format check, lint and full suite all
pass. Also run `bash scripts/check-repo.sh` when touching `.claude/` or any
docs. CI (`.github/workflows/ci.yml`) runs all of these plus a release
build, an Xvfb frontend smoke test and the suite inside `nix develop`.

## Change-To-Test Mapping

| Changed paths | Run first |
|---------------|-----------|
| `crates/chip8-core/**` | `cargo test -p chip8-core`, then the full suite |
| `crates/chip8-frontend/**` | `cargo clippy -p chip8-frontend --all-targets -- -D warnings` |
| `Cargo.toml`, `Cargo.lock` | full suite and lint |
| `flake.nix` | `nix-instantiate --parse flake.nix > /dev/null` |

## Known Outcomes

- `chip8-core`: 46 unit tests, all passing.
- `chip8-frontend`: no tests. Running it needs a display and the dev shell
  (`LD_LIBRARY_PATH`), so it is not part of automated runs.

## Hangs

Unit tests run in milliseconds. A hang usually means an emulation loop
without an instruction cap (for example waiting on `FX0A`, or a ROM's
infinite success loop); always bound test loops by instruction count.
