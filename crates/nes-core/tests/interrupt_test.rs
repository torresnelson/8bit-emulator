//! blargg's `cpu_interrupts_v2` and `ppu_vbl_nmi` runners (CPU
//! interrupt polling, NMI and vblank timing).
//!
//! Data (not committed, see README): the single ROMs from
//! christopherpow/nes-test-roms, `cpu_interrupts_v2/rom_singles/` and
//! `ppu_vbl_nmi/rom_singles/`, in `testdata/cpu_interrupts_v2/` and
//! `testdata/ppu_vbl_nmi/` at the workspace root
//! (`scripts/fetch-nes-testdata.sh cpu_interrupts ppu_vbl_nmi`). When a
//! folder is missing its test prints a skip message and passes, unless
//! `REQUIRE_TESTDATA=1`.
//!
//! The ROMs report through PRG RAM like `mmc3_test_2` (see
//! `blargg/mod.rs`).
//!
//! Each test keeps the expected outcome of every ROM (pass, or the
//! exact failure code and text) and fails if any ROM differs, so an
//! expected failure that starts passing must be moved to the pass list.
//! All 15 ROMs pass: the CPU polls interrupts on each instruction's
//! second-to-last cycle (`mos6502`), the PPU suppresses vblank on a
//! `PPUSTATUS` read one dot early, and PPU writes land
//! `nes_core::WRITE_DOT` dots into their cycle.

mod blargg;

use blargg::run_suite;

#[test]
fn cpu_interrupts_v2() {
    run_suite(
        "cpu_interrupts_v2",
        "cpu_interrupts",
        &[
            ("1-cli_latency", None),
            ("2-nmi_and_brk", None),
            ("3-nmi_and_irq", None),
            ("4-irq_and_dma", None),
            ("5-branch_delays_irq", None),
        ],
    );
}

#[test]
fn ppu_vbl_nmi() {
    run_suite(
        "ppu_vbl_nmi",
        "ppu_vbl_nmi",
        &[
            ("01-vbl_basics", None),
            ("02-vbl_set_time", None),
            ("03-vbl_clear_time", None),
            ("04-nmi_control", None),
            ("05-nmi_timing", None),
            ("06-suppression", None),
            ("07-nmi_on_timing", None),
            ("08-nmi_off_timing", None),
            ("09-even_odd_frames", None),
            ("10-even_odd_timing", None),
        ],
    );
}
