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
  `crates/nes-core/tests/render.rs` also uses `nestest.nes` (headless PPU
  rendering from the reset vector).
- 6502 suites (README "6502 test suites"), fetched by
  `scripts/fetch-6502-testdata.sh`: `testdata/klaus/` (Klaus Dormann
  functional test and the assembled decimal test, `decimal` target needs
  `dasm`) feeds `crates/mos6502/tests/klaus.rs`;
  `testdata/single-step/nes6502/` and `testdata/single-step/6502/`
  (SingleStepTests, about 1.1 GB each) feed
  `crates/mos6502/tests/single_step.rs`.

## Commands

| Purpose | Command |
|---------|---------|
| Full suite | `cargo test --workspace` |
| One crate | `cargo test -p chip8-core` (or `mos6502`, `nes-core`) |
| Filter by name | `cargo test -p mos6502 <substring>` |
| NES mapper unit tests | `cargo test -p nes-core -- uxrom cnrom axrom mmc3 mapper a12` |
| nestest golden log | `cargo test -p nes-core --test nestest -- --nocapture` |
| nestest by hand | `cargo run -p nes-core --example nestest -- testdata/nestest/nestest.nes [testdata/nestest/nestest.log]` |
| Ignored suite runners | `cargo test -p <crate> -- --ignored` |
| 6502 suite data | `scripts/fetch-6502-testdata.sh klaus sst` (plus `sst6502`; `nix shell nixpkgs#dasm -c scripts/fetch-6502-testdata.sh decimal`) |
| Klaus functional + decimal | `cargo test -p mos6502 --test klaus -- --nocapture` |
| SingleStepTests | `cargo test -p mos6502 --test single_step -- --nocapture` |
| SingleStepTests, some opcodes, all cases | `SST_OPCODE=6b,a9 SST_LIMIT=0 cargo test -p mos6502 --test single_step -- --nocapture` |
| Format check | `cargo fmt --all --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Frontend build | `cargo build -p chip8-frontend` (or `nes-frontend`) |
| blargg mmc3_test_2 (MMC3) | `cargo test -p nes-core --test mmc3_test -- --nocapture` (ROMs in `testdata/mmc3_test_2/`, see README) |
| NES headless render test | `cargo test -p nes-core --test render -- --nocapture` |
| NES screenshot / frame hash | `cargo run --release -p nes-core --example screenshot -- <rom.nes> <frames> <out.ppm> [start@61-63]` |
| NES frontend smoke (Xvfb) | `nix develop --command nix shell nixpkgs#xvfb-run -c env -u WAYLAND_DISPLAY xvfb-run -a timeout 5 cargo run --release -p nes-frontend -- testdata/nestest/nestest.nes` (expect exit 124) |

A change is verified only when the format check, lint and full suite all
pass. Also run `bash scripts/check-repo.sh` when touching `.claude/` or any
docs. CI (`.github/workflows/ci.yml`) runs all of these plus an Xvfb
frontend smoke test (`scripts/smoke-frontend.sh <binary> <rom> [secs]`)
for `chip8` and `nes`, with nestest and Klaus data fetched;
`.github/workflows/nix.yml` checks the dev shell when the flake changes;
`.github/workflows/suites.yml` runs all suites incl. every SingleStepTests
case weekly and when `crates/mos6502` changes.

## Change-To-Test Mapping

| Changed paths | Run first |
|---------------|-----------|
| `crates/chip8-core/**` | `cargo test -p chip8-core`, then the full suite |
| `crates/chip8-frontend/**` | `cargo clippy -p chip8-frontend --all-targets -- -D warnings` |
| `crates/mos6502/**` | `cargo test -p mos6502` with the 6502 suite data present (`SST_LIMIT=0` for CPU semantics changes), then `cargo test -p nes-core` (nestest), then the full suite |
| `scripts/fetch-6502-testdata.sh` | `bash scripts/fetch-6502-testdata.sh klaus a9`, then `cargo test -p mos6502 -- --nocapture` |
| `crates/nes-core/**` | `cargo test -p nes-core` with nestest data present, then the full suite |
| `crates/nes-core/src/mapper/**`, `crates/nes-core/src/cartridge.rs` | `cargo test -p nes-core mapper` plus `uxrom`, `cnrom` (or the new board's name), then `cargo test -p nes-core` (nestest and render hashes must stay unchanged) |
| `crates/nes-core/src/ppu.rs` | also `--test render`; if a rendering change is intended, re-check pictures with the `screenshot` example and update the hashes in `tests/render.rs` |
| `crates/nes-frontend/**` | `cargo test -p nes-frontend`, clippy for the crate, then the Xvfb smoke run |
| `.github/workflows/ci.yml` | `nix shell nixpkgs#actionlint -c actionlint .github/workflows/ci.yml` |
| `Cargo.toml`, `Cargo.lock` | full suite and lint |
| `flake.nix` | `nix-instantiate --parse flake.nix > /dev/null` |

## Known Outcomes

- `chip8-core`: 46 unit tests, all passing.
- `mos6502`: 72 unit tests plus 3 tests in `tests/klaus.rs` and 2 in
  `tests/single_step.rs`, all passing. With the data present (check with
  `--nocapture`): the functional test reaches the success trap `$3469`
  after 30,646,177 instructions (about 1.5 s), the decimal test ends with
  `ERROR = 0` (about 0.9 s), and SingleStepTests pass every case of all
  244 non-`JAM` opcodes in both `nes6502` and `6502` (default 1000 cases
  per file: about 7 s per variant on 4 cores; `SST_LIMIT=0`: 2,440,000
  cases per variant, about 5 s each on 12 cores). The `JAM` opcodes are
  skipped by design. Without data each prints `skipping ...` and passes.
- `nes-core`: 75 unit tests (including the UxROM/CNROM mapper tests and
  the A12/IRQ wiring checks with a probe mapper) plus 2 integration tests in `tests/nestest.rs`
  and 1 in `tests/render.rs`, all passing. With the data present,
  `nestest_matches_golden_log` matches all 8991 lines (registers, cycles
  and the PPU scanline/dot column) and ends with `$02 = $03 = $00` (about
  0.02 s); without it, it prints `skipping nestest: ...` and passes.
  `nestest_menu_and_all_tests_pass_on_screen` renders 300 frames (about
  2 s in debug) and compares two recorded frame hashes; without the ROM it
  prints `skipping render test: ...`. Run with `--nocapture` to tell the
  cases apart.
- `nes-frontend`: 2 unit tests (key mapping, 3x scaling). The Xvfb smoke
  run exits 124 (still running after the timeout) when the window opens
  and frames run; exit 1 with a message means a load or window error.
- `chip8-frontend`: no tests. Running it needs a display and the dev shell
  (`LD_LIBRARY_PATH`), so it is not part of automated runs.

## Hangs

Unit tests run in milliseconds. A hang usually means an emulation loop
without an instruction cap (for example waiting on `FX0A`, or a ROM's
infinite success loop); always bound test loops by instruction count.
NES tests should bound loops by frames: `Nes::run_frame` always returns
(the PPU advances even while the CPU spins), unless the CPU errors.
