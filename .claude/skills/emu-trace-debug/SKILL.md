---
name: emu-trace-debug
description: >
  Debug emulator inaccuracies by tracing execution and finding the first
  divergence from a reference (golden log, test suite, known-good state).
  Use when a ROM misbehaves, a suite case fails, graphics or timing are
  wrong, or the emulator hangs or crashes.
metadata:
  version: "0.1"
argument-hint: "[rom-or-test] [symptom]"
---

# Emulator Trace Debugging

Emulator bugs are almost always one wrong instruction, flag, timing or
mapping. Find the first point where state diverges; everything after it is
noise.

## 1. Reproduce Deterministically

- Fix every source of nondeterminism: seed RNGs (`seed_rng` in
  `chip8-core`), fixed instruction counts instead of wall-clock time, fixed
  input sequences.
- Turn the reproduction into a failing test before fixing whenever
  feasible. Prefer a unit test with a hand-built program over a full ROM.

## 2. Trace

- Add tracing behind a cargo feature (for example `trace`) or a test-only
  hook, never unconditional `println!` in the core. The core stays
  `no_std`; emit trace data through a callback or return a state snapshot
  the caller formats.
- One line per instruction, in the reference's format when one exists, for
  example nestest: `PC  OPCODE BYTES  A:.. X:.. Y:.. P:.. SP:.. CYC:..`.
- Diff against the reference and stop at the first mismatching line.

## 3. Narrow Down

At the first divergence, decide which class the bug is:

- decode: wrong instruction or operand length;
- addressing: wrong effective address (page wrap, zero-page wrap, index);
- flags: correct result but wrong status bits;
- timing: correct state, wrong cycle count, or devices out of sync;
- memory map: wrong mirroring, banking or I/O register behavior.

Check the primary reference for that behavior (NESdev wiki, Pan Docs,
6502.org, Z80 manual, CHIP-8 references) before changing code. If the
references disagree, say so and let a test suite decide.

## 4. Fix And Guard

- Make the minimal fix and add a regression test that would have caught it.
- Re-run the failing ROM or suite and the crate's full tests.

## 5. Report

State the root cause briefly (what was wrong and why), the fix, the new
regression test, and verification results. Remove temporary trace hooks
unless they were added as a deliberate feature.
