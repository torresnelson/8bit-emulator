---
name: emu-cpu-core
description: >
  Implement or extend an 8-bit CPU core (6502, Z80, 8080, SM83, CHIP-8) in
  this Rust workspace. Use when adding opcodes, addressing modes, flags,
  interrupts or cycle timing to a CPU crate, or when starting a new CPU crate.
metadata:
  version: "0.1"
argument-hint: "[cpu] [opcode-group-or-feature]"
---

# Emulator CPU Core

Build CPU cores in small, verified increments. A core is only "done" for an
instruction group when its unit tests and, where available, a reference
suite pass.

## 1. Gather Context

- Read the workspace `Cargo.toml`, the target crate and its tests before
  editing; match existing naming, error and test conventions.
- Read `chip8-core` as the reference crate for structure: `no_std`, no I/O,
  no dependencies, errors instead of panics, `src/tests.rs` for unit tests.
- Identify the exact CPU variant (for example NMOS 6502 vs 65C02 vs 2A03
  without BCD). Ask when the request does not settle it.

## 2. Architecture Rules

- The CPU owns only its registers and internal state. Memory and devices sit
  behind a bus trait passed by `&mut`:

  ```rust
  pub trait Bus {
      fn read(&mut self, addr: u16) -> u8;
      fn write(&mut self, addr: u16, value: u8);
  }

  impl Cpu {
      pub fn step(&mut self, bus: &mut impl Bus) -> Result<u32, Error>;
  }
  ```

  `step` returns the cycles consumed. `read` takes `&mut self` because reads
  can have side effects (I/O registers, open bus, mapper latches).
- Never use `Rc<RefCell<..>>` to share the bus. Tests use a flat 64K RAM
  bus defined in the test module.
- Use explicit wrapping math (`wrapping_add`, `overflowing_sub`) for every
  8/16-bit operation. Debug-mode overflow panics are never behavior.
- Model flags as a small struct or `u8` with named bit constants and
  `get`/`set` helpers; keep packing and unpacking of the status byte in one
  place.
- Decode with a `match` on the opcode byte, grouping by addressing mode
  helpers. Do not add a code generator or macro DSL unless asked.
- Unknown or illegal opcodes: implement them if the variant documents them
  and the request needs them; otherwise return an error, never panic.

## 3. Increment Loop

For each instruction group (loads, stores, ALU, shifts, branches, stack,
jumps, interrupts):

1. Write failing unit tests first: one per opcode and addressing mode, plus
   flag edge cases (zero, negative, carry/borrow, overflow, BCD when
   applicable, page-crossing cycle penalties).
2. Implement the group.
3. Run the targeted tests, then the crate's full test set.
4. When a reference suite exists (see `emu-test-roms`), run its subset for
   the group before moving on.

## 4. Known Quirks To Test Explicitly

- 6502: indirect `JMP ($xxFF)` page wrap, BRK pushes PC+2 and sets B only
  on the pushed copy, decimal mode flags, zero-page index wrap, dummy reads
  on indexed page crossings when cycle accuracy matters.
- Z80: undocumented X/Y flags, `DAA`, `R` register increments, `EI` delay,
  block instruction repeat timing.
- SM83: HALT bug, `EI` delay, `DAA` differences vs Z80, no IX/IY.
- CHIP-8: see `chip8_core::Quirks`.

When unsure of a quirk, say so and add a test that a reference suite will
settle rather than guessing.

## 5. Finish

Run the checks from `.claude/skills/run-tests/test-harness-reference.md`.
Report the opcodes covered, tests added, suite results, and anything left
unimplemented or approximate.
