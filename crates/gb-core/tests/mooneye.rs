//! Mooneye Test Suite acceptance ROMs on the full [`GameBoy`].
//!
//! A test ends by executing `LD B,B` (`$40`, the debugger breakpoint).
//! It passed when the registers then hold the Fibonacci numbers
//! `B=3 C=5 D=8 E=13 H=21 L=34`; a failure loads `$42` into all six.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh mooneye` unpacks
//! release `mts-20240926-1737-443f6e1` into `testdata/mooneye/`. Missing
//! data is skipped with a message.
//!
//! [`EXPECTED_PASS`] lists the acceptance tests this emulator passes; the
//! test fails if one of them regresses. `MOONEYE_ALL=1` also runs every
//! other acceptance ROM and prints the full pass/fail list (without
//! failing on them). `MOONEYE_FILTER=<substring>` limits the run.

mod common;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gb_core::GameBoy;

/// Mooneye tests finish within a few emulated seconds.
const MAX_FRAMES: u32 = 60 * 20;

/// Acceptance tests (paths relative to `acceptance/`) that must pass.
///
/// Known failures (run with `MOONEYE_ALL=1`): `boot_div*`, `boot_hwio`
/// and `boot_regs` for other models, `boot_div-dmgABCmgb` and
/// `boot_hwio-dmgABCmgb` (post-boot DIV phase and I/O values) and
/// `serial/boot_sclk_align-dmgABCmgb`.
const EXPECTED_PASS: &[&str] = &[
    "add_sp_e_timing",
    "bits/mem_oam",
    "bits/reg_f",
    "bits/unused_hwio-GS",
    "boot_hwio-S",
    "boot_regs-dmgABC",
    "call_cc_timing",
    "call_cc_timing2",
    "call_timing",
    "call_timing2",
    "di_timing-GS",
    "div_timing",
    "ei_sequence",
    "ei_timing",
    "halt_ime0_ei",
    "halt_ime0_nointr_timing",
    "halt_ime1_timing",
    "halt_ime1_timing2-GS",
    "if_ie_registers",
    "instr/daa",
    "interrupts/ie_push",
    "intr_timing",
    "jp_cc_timing",
    "jp_timing",
    "ld_hl_sp_e_timing",
    "oam_dma/basic",
    "oam_dma/reg_read",
    "oam_dma/sources-GS",
    "oam_dma_restart",
    "oam_dma_start",
    "oam_dma_timing",
    "pop_timing",
    "ppu/hblank_ly_scx_timing-GS",
    "ppu/intr_1_2_timing-GS",
    "ppu/intr_2_0_timing",
    "ppu/intr_2_mode0_timing",
    "ppu/intr_2_mode0_timing_sprites",
    "ppu/intr_2_mode3_timing",
    "ppu/intr_2_oam_ok_timing",
    "ppu/lcdon_timing-GS",
    "ppu/lcdon_write_timing-GS",
    "ppu/stat_irq_blocking",
    "ppu/stat_lyc_onoff",
    "ppu/vblank_stat_intr-GS",
    "push_timing",
    "rapid_di_ei",
    "ret_cc_timing",
    "ret_timing",
    "reti_intr_timing",
    "reti_timing",
    "rst_timing",
    "timer/div_write",
    "timer/rapid_toggle",
    "timer/tim00",
    "timer/tim00_div_trigger",
    "timer/tim01",
    "timer/tim01_div_trigger",
    "timer/tim10",
    "timer/tim10_div_trigger",
    "timer/tim11",
    "timer/tim11_div_trigger",
    "timer/tima_reload",
    "timer/tima_write_reloading",
    "timer/tma_write_reloading",
];

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Pass,
    Fail(String),
}

fn run_rom(path: &Path) -> Outcome {
    let rom = match fs::read(path) {
        Ok(r) => r,
        Err(e) => return Outcome::Fail(e.to_string()),
    };
    let mut gb = match GameBoy::new(&rom) {
        Ok(gb) => gb,
        Err(e) => return Outcome::Fail(format!("load: {e}")),
    };
    let max_mcycles = u64::from(MAX_FRAMES) * 17556;
    while gb.bus.mcycles() < max_mcycles {
        let at_breakpoint = !gb.cpu.halted && gb.bus.peek(gb.cpu.pc) == 0x40;
        if let Err(e) = gb.step() {
            return Outcome::Fail(e.to_string());
        }
        if at_breakpoint {
            let c = &gb.cpu;
            let regs = [c.b, c.c, c.d, c.e, c.h, c.l];
            return if regs == [3, 5, 8, 13, 21, 34] {
                Outcome::Pass
            } else {
                Outcome::Fail(format!("registers {regs:02X?}"))
            };
        }
    }
    Outcome::Fail("timeout".into())
}

fn name_of(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
}

#[test]
fn mooneye_acceptance() {
    let root = common::testdata("mooneye/acceptance");
    let roms: Vec<PathBuf> = common::roms_in(&root);
    if roms.is_empty() {
        common::skip(&format!(
            "skipping mooneye: no ROMs in {} (run scripts/fetch-gb-testdata.sh mooneye)",
            root.display()
        ));
        return;
    }
    let all = env::var_os("MOONEYE_ALL").is_some();
    let filter = env::var("MOONEYE_FILTER").unwrap_or_default();

    let mut regressions = Vec::new();
    let (mut passed, mut failed) = (Vec::new(), Vec::new());
    for path in &roms {
        let name = name_of(&root, path);
        let expected = EXPECTED_PASS.contains(&name.as_str());
        if !name.contains(&filter) || !(expected || all) {
            continue;
        }
        match run_rom(path) {
            Outcome::Pass => passed.push(name),
            Outcome::Fail(why) => {
                eprintln!("mooneye {name}: FAIL ({why})");
                if expected {
                    regressions.push(format!("{name}: {why}"));
                }
                failed.push(name);
            }
        }
    }
    eprintln!("mooneye passed ({}): {}", passed.len(), passed.join(" "));
    eprintln!("mooneye failed ({}): {}", failed.len(), failed.join(" "));
    for name in EXPECTED_PASS {
        assert!(
            roms.iter().any(|p| name_of(&root, p) == *name),
            "expected ROM {name} is missing from {}",
            root.display()
        );
    }
    assert!(
        regressions.is_empty(),
        "mooneye regressions:\n{}",
        regressions.join("\n")
    );
}
