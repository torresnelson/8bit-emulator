---
name: emu-test-roms
description: >
  Validate emulator cores against reference test ROMs and JSON test suites
  (Timendus CHIP-8 suite, Klaus Dormann, nestest, Tom Harte SingleStepTests,
  ZEXALL, Blargg, Mooneye). Use when adding a suite runner, checking
  accuracy, or deciding which reference material proves a feature.
metadata:
  version: "0.1"
argument-hint: "[suite-name] [crate]"
---

# Emulator Test ROMs And Suites

Reference suites are the ground truth for accuracy. Unit tests show the
code does what we think; suites show what we think is right.

## 1. Never Commit Third-Party Test Data

- ROMs and JSON suites live in gitignored folders: `roms/` for ROMs,
  `testdata/<suite>/` for JSON suites (add it to `.gitignore` when first
  used).
- Document the download source and version in the README or the runner's
  doc comment. Do not add download code that runs during `cargo test`.
- Runners must skip with a clear message, not fail, when the data folder is
  missing, so `cargo test --workspace` stays green on a fresh clone. Mark
  them `#[ignore]` or check for the folder and return early with
  `eprintln!`.

## 2. Suite Catalog

| System | Suite | How it reports | Runner style |
|--------|-------|----------------|--------------|
| CHIP-8 | Timendus chip8-test-suite | on screen | manual via frontend; optional framebuffer snapshot |
| 6502 | Klaus Dormann 6502_functional_test | traps in a loop at the success PC | run until PC stops changing, compare with success address |
| 6502 | Tom Harte SingleStepTests (65x02) | JSON initial/final state per opcode | one test per opcode file, compare registers, RAM and cycle count |
| NES CPU | nestest.nes | golden log | start at `0xC000`, diff trace lines against the log |
| Z80 | ZEXDOC/ZEXALL | CP/M BDOS console output | stub BDOS calls 2 and 9, capture text |
| SM83 | Blargg cpu_instrs, Mooneye | serial output or register signature | capture serial bytes or check Fibonacci registers |

## 3. Writing A Runner

- Put runners in the core crate's `tests/` folder (integration tests) so
  they use only the public API.
- JSON suites need a parser. Prefer adding `serde` and `serde_json` as
  `[dev-dependencies]` of that crate only; justify it in the commit.
- Report the first failing case with full context: test name, initial
  state, expected vs actual registers, RAM diffs and cycle count.
- Allow filtering by opcode via an env var (for example
  `SST_OPCODE=a9 cargo test -p mos6502 --test single_step -- --ignored`).

## 4. Interpreting Failures

Fix the lowest-level failure first: decoding, then addressing, then flags,
then cycles. Hand persistent divergences to `emu-trace-debug`.

## 5. Report

List suites run, pass/fail counts per suite, and which failures are known
and accepted (for example undocumented opcodes not yet implemented).
