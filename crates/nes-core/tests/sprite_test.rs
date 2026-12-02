//! blargg's 2005 sprite ROMs: `sprite_hit_tests_2005.10.05` (sprite 0
//! hit) and `sprite_overflow_tests` (the `PPUSTATUS` overflow flag).
//!
//! Data (not committed, see README): the ROMs from
//! christopherpow/nes-test-roms in `testdata/sprite_hit_tests/` and
//! `testdata/sprite_overflow_tests/` at the workspace root
//! (`scripts/fetch-nes-testdata.sh sprite_hit sprite_overflow`, SHA-256
//! checked). When a folder is missing its test prints a skip message
//! and passes, unless `REQUIRE_TESTDATA=1`.
//!
//! These ROMs predate the `$6000` protocol: they print the result on
//! screen and keep the result code in zero page `$F8` (`result` in
//! their `validation.a`: 1 = passed, 2 and up = the failed test's
//! number). When done they spin on `exit: jmp exit`, which the runner
//! detects.

// Only `data_dir`, `screen_text` and `skip` of the shared blargg
// helpers are used here.
#[allow(dead_code)]
mod blargg;

use std::fs;

use blargg::{data_dir, screen_text, skip};
use nes_core::Nes;

/// Frames to wait before giving up on a ROM.
const MAX_FRAMES: u32 = 1200;
/// Zero-page result code.
const RESULT: u16 = 0xF8;

/// Runs a ROM until it spins on a `JMP` to itself; returns `$F8`.
fn run(rom: &[u8]) -> Result<u8, String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    for frame in 0..MAX_FRAMES {
        nes.run_frame().map_err(|e| format!("frame {frame}: {e}"))?;
        let pc = nes.cpu.pc;
        let target = u16::from_le_bytes([
            nes.bus.peek(pc.wrapping_add(1)),
            nes.bus.peek(pc.wrapping_add(2)),
        ]);
        if nes.bus.peek(pc) == 0x4C && target == pc {
            return Ok(nes.bus.peek(RESULT));
        }
    }
    Err(format!(
        "no result after {MAX_FRAMES} frames; screen:\n{}",
        screen_text(&nes)
    ))
}

/// Runs every ROM of `suite` (fetched by `fetch-nes-testdata.sh
/// <target>`); each must report its expected `$F8` (1 = passed), so a
/// known failure that starts passing must be moved to 1.
fn run_suite(suite: &str, target: &str, roms: &[(&str, u8)]) {
    let dir = data_dir(suite);
    if !dir.is_dir() {
        skip(&format!(
            "skipping {suite}: {} not found (run scripts/fetch-nes-testdata.sh {target})",
            dir.display()
        ));
        return;
    }
    let mut failures = Vec::new();
    for &(name, expected) in roms {
        let path = dir.join(format!("{name}.nes"));
        let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let outcome = run(&rom);
        eprintln!("{name}: {outcome:?}");
        if outcome != Ok(expected) {
            failures.push(format!("{name}: {outcome:?} (expected {expected})"));
        }
    }
    assert!(failures.is_empty(), "{suite}:\n{}", failures.join("\n"));
}

#[test]
fn sprite_hit_tests() {
    run_suite(
        "sprite_hit_tests",
        "sprite_hit",
        &[
            ("01.basics", 1),
            ("02.alignment", 1),
            ("03.corners", 1),
            ("04.flip", 1),
            ("05.left_clip", 1),
            ("06.right_edge", 1),
            ("07.screen_bottom", 1),
            ("08.double_height", 1),
            ("09.timing_basics", 1),
            ("10.timing_order", 1),
            ("11.edge_timing", 1),
        ],
    );
}

#[test]
fn sprite_overflow_tests() {
    run_suite(
        "sprite_overflow_tests",
        "sprite_overflow",
        &[
            ("1.Basics", 1),
            ("2.Details", 1),
            // 5: the flag is "Set ... too late for first scanline"
            // (evaluation runs at once on dot 257).
            ("3.Timing", 5),
            // 2: "Checks that second byte of sprite #10 is treated as
            // its Y" (the buggy overflow scan is not modeled).
            ("4.Obscure", 2),
            ("5.Emulator", 1),
        ],
    );
}
