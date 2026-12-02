//! PPU timing audit runners: the blargg-era ROMs that check the
//! values tuned in `ppu.rs` (the `PPUMASK` rendering delay, the
//! `PPUADDR` -> `v` delay, the `PPUDATA` read strobe delay and the I/O
//! latch decay) from angles the older runners do not, plus the
//! PPU-adjacent CPU and MMC3 ROMs of the same collection.
//!
//! Data (not committed, see README): ROMs from
//! christopherpow/nes-test-roms at the pinned commit, each suite in
//! `testdata/<suite>/` at the workspace root
//! (`scripts/fetch-nes-testdata.sh ppu_timing`, SHA-256 checked). When
//! a folder is missing its test prints a skip message and passes,
//! unless `REQUIRE_TESTDATA=1`.
//!
//! Three report styles:
//! - the `$6000` protocol (see `blargg/mod.rs`): `ppu_read_buffer`,
//!   `oam_read`, `oam_stress`, `cpu_dummy_writes`, `cpu_exec_space`
//!   and the older `mmc3_test`;
//! - a zero-page result code (1 = passed, 2 and up = the failed test's
//!   number) and a final `JMP` to itself, like `sprite_test.rs`:
//!   `$F8` for `vbl_nmi_timing` and `mmc3_irq_tests`, `$F0` for
//!   `blargg_ppu_tests_2005.09.15b`, whose `vbl_clear_time` also has a
//!   `JMP` to itself as its NMI wait, so its final loop is recognized
//!   by the `SEI; LDA #0; STA $2000` in front of it;
//! - screen text only: `cpu_dummy_reads` prints `Passed`, `Failed` or
//!   `Error n`.
//!
//! Every ROM's current outcome is pinned exactly (a pass, or the
//! failure code and its meaning from the ROM's readme), so a fix or a
//! regression fails the test until its expectation is updated.

// Only some of the shared blargg helpers are used here.
#[allow(dead_code)]
mod blargg;

use std::fs;

use blargg::{data_dir, run_suite, screen_text, skip};
use nes_core::Nes;

/// Frames to wait before giving up on a zero-page or screen-text ROM.
const MAX_FRAMES: u32 = 1200;
/// `SEI; LDA #0; STA $2000` in front of the final loop of
/// `blargg_ppu_tests_2005.09.15b`.
const FINAL_PREFIX: [u8; 6] = [0x78, 0xA9, 0x00, 0x8D, 0x00, 0x20];

/// Whether the CPU sits on a `JMP` to itself, preceded by `prefix`.
fn at_final_loop(nes: &Nes, prefix: &[u8]) -> bool {
    let pc = nes.cpu.pc;
    let target = u16::from_le_bytes([
        nes.bus.peek(pc.wrapping_add(1)),
        nes.bus.peek(pc.wrapping_add(2)),
    ]);
    let before = pc.wrapping_sub(prefix.len() as u16);
    nes.bus.peek(pc) == 0x4C
        && target == pc
        && (0..prefix.len()).all(|i| nes.bus.peek(before.wrapping_add(i as u16)) == prefix[i])
}

/// Runs a ROM until its final loop; returns the zero-page `result`.
fn run_zero_page(rom: &[u8], result: u16, prefix: &[u8]) -> Result<u8, String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    for frame in 0..MAX_FRAMES {
        nes.run_frame().map_err(|e| format!("frame {frame}: {e}"))?;
        if at_final_loop(&nes, prefix) {
            return Ok(nes.bus.peek(result));
        }
    }
    Err(format!(
        "no result after {MAX_FRAMES} frames; screen:\n{}",
        screen_text(&nes)
    ))
}

/// Runs every ROM of `suite` and compares the zero-page result code
/// at `result` with the expected one (1 = passed).
fn run_zero_page_suite(suite: &str, result: u16, prefix: &[u8], roms: &[(&str, u8)]) {
    let dir = data_dir(suite);
    if !dir.is_dir() {
        skip(&format!(
            "skipping {suite}: {} not found (run scripts/fetch-nes-testdata.sh ppu_timing)",
            dir.display()
        ));
        return;
    }
    let mut failures = Vec::new();
    for &(name, expected) in roms {
        let path = dir.join(format!("{name}.nes"));
        let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let outcome = run_zero_page(&rom, result, prefix);
        eprintln!("{name}: {outcome:?}");
        if outcome != Ok(expected) {
            failures.push(format!("{name}: {outcome:?} (expected {expected})"));
        }
    }
    assert!(failures.is_empty(), "{suite}:\n{}", failures.join("\n"));
}

#[test]
fn vbl_nmi_timing() {
    run_zero_page_suite(
        "vbl_nmi_timing",
        0xF8,
        &[],
        &[
            ("1.frame_basics", 1),
            ("2.vbl_timing", 1),
            ("3.even_odd_frames", 1),
            ("4.vbl_clear_timing", 1),
            ("5.nmi_suppression", 1),
            ("6.nmi_disable", 1),
            ("7.nmi_timing", 1),
        ],
    );
}

#[test]
fn blargg_ppu_tests() {
    run_zero_page_suite(
        "blargg_ppu_tests",
        0xF0,
        &FINAL_PREFIX,
        &[
            ("palette_ram", 1),
            // 2 = "Palette differs from table": the power-up palette
            // is blargg's console's own ("These values are probably
            // unique to my NES"); the PPU powers up with zeros here.
            ("power_up_palette", 2),
            ("sprite_ram", 1),
            ("vbl_clear_time", 1),
            ("vram_access", 1),
        ],
    );
}

#[test]
fn mmc3_irq_tests() {
    run_zero_page_suite(
        "mmc3_irq_tests",
        0xF8,
        &[],
        &[
            ("1.Clocking", 1),
            ("2.Details", 1),
            ("3.A12_clocking", 1),
            ("4.Scanline_timing", 1),
            // 3 = "IRQ shouldn't occur when reloading after counter
            // normally reaches 0": the mapper models revision B, and
            // the readme says "at most only one will pass".
            ("5.MMC3_rev_A", 3),
            ("6.MMC3_rev_B", 1),
        ],
    );
}

/// `test_ppu_read_buffer.nes`'s final `JSR set_result` (`STA $6000`),
/// with the result code in A; the forever loop follows.
const READ_BUFFER_REPORT: u16 = 0xEC00;
/// Frames to wait for `test_ppu_read_buffer` (about 20 s by its
/// readme).
const READ_BUFFER_FRAMES: u64 = 3000;

/// Bisqwit's `ppu_read_buffer` uses blargg's `$6000` shell, but it is a
/// CNROM board, which has no PRG RAM, so the report is lost (as on a
/// real cartridge) and its screen uses its own font. The runner stops
/// at the final report call instead and reads the code from A.
#[test]
fn ppu_read_buffer() {
    let dir = data_dir("ppu_read_buffer");
    if !dir.is_dir() {
        skip(&format!(
            "skipping ppu_read_buffer: {} not found (run scripts/fetch-nes-testdata.sh ppu_timing)",
            dir.display()
        ));
        return;
    }
    let path = dir.join("test_ppu_read_buffer.nes");
    let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut nes = Nes::from_ines(&rom).unwrap();
    let start = nes.bus.ppu.frame_count();
    let mut code = None;
    while nes.bus.ppu.frame_count() - start < READ_BUFFER_FRAMES {
        if nes.cpu.pc == READ_BUFFER_REPORT {
            code = Some(nes.cpu.a);
            break;
        }
        nes.step().unwrap();
    }
    let frames = nes.bus.ppu.frame_count() - start;
    eprintln!("test_ppu_read_buffer: {code:?} after {frames} frames");
    assert_eq!(code, Some(0), "test_ppu_read_buffer");
}

#[test]
fn oam_read() {
    run_suite("oam_read", "ppu_timing", &[("oam_read", None)]);
}

#[test]
fn oam_stress() {
    run_suite("oam_stress", "ppu_timing", &[("oam_stress", None)]);
}

#[test]
fn cpu_dummy_writes() {
    run_suite(
        "cpu_dummy_writes",
        "ppu_timing",
        &[
            ("cpu_dummy_writes_oam", None),
            ("cpu_dummy_writes_ppumem", None),
        ],
    );
}

#[test]
fn cpu_exec_space_ppuio() {
    run_suite(
        "cpu_exec_space",
        "ppu_timing",
        &[("test_cpu_exec_space_ppuio", None)],
    );
}

#[test]
fn mmc3_test() {
    run_suite(
        "mmc3_test",
        "ppu_timing",
        &[
            ("1-clocking", None),
            ("2-details", None),
            ("3-A12_clocking", None),
            ("4-scanline_timing", None),
            ("5-MMC3", None),
            // MMC6's IRQ is not modeled; mapper 4 acts as an MMC3
            // (this ROM is for MMC6 boards, `5-MMC3` passes).
            (
                "6-MMC6",
                Some((
                    3,
                    "IRQ shouldn't occur when reloading after counter normally reaches 0\n\n6-MMC6\n\nFailed #3",
                )),
            ),
        ],
    );
}

#[test]
fn cpu_dummy_reads() {
    let dir = data_dir("cpu_dummy_reads");
    if !dir.is_dir() {
        skip(&format!(
            "skipping cpu_dummy_reads: {} not found (run scripts/fetch-nes-testdata.sh ppu_timing)",
            dir.display()
        ));
        return;
    }
    let path = dir.join("cpu_dummy_reads.nes");
    let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut nes = Nes::from_ines(&rom).unwrap();
    let mut text = String::new();
    for frame in 0..MAX_FRAMES {
        nes.run_frame()
            .unwrap_or_else(|e| panic!("frame {frame}: {e}"));
        text = screen_text(&nes);
        if ["Passed", "Failed", "Error"]
            .iter()
            .any(|word| text.contains(word))
        {
            break;
        }
    }
    eprintln!("cpu_dummy_reads:\n{text}");
    assert!(text.contains("Passed"), "cpu_dummy_reads:\n{text}");
}
