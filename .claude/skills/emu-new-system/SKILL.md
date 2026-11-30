---
name: emu-new-system
description: >
  Add a new emulated machine or component crate (CPU, PPU, APU, mapper,
  frontend) to this Rust workspace. Use when starting a new system such as a
  6502 core, NES, Game Boy or Z80 machine, or when splitting a component
  into its own crate.
metadata:
  version: "0.1"
argument-hint: "[system-or-crate-name]"
---

# Add A New System Or Crate

Keep the workspace shaped like the CHIP-8 milestone: a pure core crate plus
an optional thin frontend.

## 1. Plan

- Name library crates after the system or component (for example
  `mos6502`, `nes-core`) and binaries `<system>-frontend`.
- Decide the milestone scope up front (for example "6502 core passes
  Klaus Dormann and SingleStepTests, no frontend yet") and state it.
- Reuse existing crates instead of duplicating: a NES core depends on the
  `mos6502` crate and implements its `Bus` trait.

## 2. Scaffold

1. Create `crates/<name>/Cargo.toml` with `version.workspace = true` and
   `edition.workspace = true`; no dependencies unless justified.
2. Add the crate to `members` in the workspace `Cargo.toml`.
3. Core crates: `#![no_std]`, no I/O, a small `Error` enum implementing
   `Display` and `core::error::Error`, public API documented with doc
   comments, unit tests in `src/tests.rs`.
4. Frontend crates: reuse `minifb` for video and input; any new crate (for
   example `cpal` for audio) needs a justification in the commit and
   README. Add required native libraries to `flake.nix` (`buildInputs` and
   `LD_LIBRARY_PATH`).
5. Gitignore any new third-party data folder (see `emu-test-roms`).

## 3. Document

Update `README.md`: goal list, layout tree, run commands, controls,
dependencies section and test data sources. Update
`.claude/skills/run-tests/test-harness-reference.md` with the new crate's
targeted test commands.

## 4. Verify

Run the full checks from the harness reference: `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings` and
`cargo test --workspace`. Report the crate added, its API surface, tests
and the next increment (hand CPU work to `emu-cpu-core`).
