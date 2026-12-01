//! Mooneye Test Suite acceptance and misc ROMs on the full [`GameBoy`].
//!
//! A test ends by executing `LD B,B` (`$40`, the debugger breakpoint).
//! It passed when the registers then hold the Fibonacci numbers
//! `B=3 C=5 D=8 E=13 H=21 L=34`; a failure loads `$42` into all six.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh mooneye` unpacks
//! release `mts-20240926-1737-443f6e1` into `testdata/mooneye/`. Missing
//! data is skipped with a message.
//!
//! [`EXPECTED_PASS`] lists the acceptance tests this emulator passes and
//! [`EXPECTED_PASS_MISC`] the `misc/` ones (CGB and AGB boot state); a
//! test fails if one of its ROMs regresses. `MOONEYE_ALL=1` also runs
//! every other ROM of the folder and prints the full pass/fail list
//! (without failing on them). `MOONEYE_FILTER=<substring>` limits the
//! run.
//!
//! A ROM name's suffix names the models it was verified on
//! ([`models_for`]); the ROM runs on each of them and passes only if
//! it passes on all. ROMs without a model suffix use the model the
//! cartridge header asks for.

mod common;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use gb_core::{GameBoy, Model};

/// Mooneye tests finish within a few emulated seconds.
const MAX_FRAMES: u32 = 60 * 20;

/// Acceptance tests (paths relative to `acceptance/`) that must pass.
const EXPECTED_PASS: &[&str] = &[
    "add_sp_e_timing",
    "bits/mem_oam",
    "bits/reg_f",
    "bits/unused_hwio-GS",
    "boot_div-S",
    "boot_div-dmg0",
    "boot_div-dmgABCmgb",
    "boot_div2-S",
    "boot_hwio-S",
    "boot_hwio-dmg0",
    "boot_hwio-dmgABCmgb",
    "boot_regs-dmg0",
    "boot_regs-dmgABC",
    "boot_regs-mgb",
    "boot_regs-sgb",
    "boot_regs-sgb2",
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
    "serial/boot_sclk_align-dmgABCmgb",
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

/// `misc/` tests (paths relative to `misc/`) that must pass.
const EXPECTED_PASS_MISC: &[&str] = &[
    "bits/unused_hwio-C",
    "boot_hwio-C",
    "boot_div-A",
    "boot_div-cgb0",
    "boot_div-cgbABCDE",
    "boot_regs-A",
    "boot_regs-cgb",
    "ppu/vblank_stat_intr-C",
];

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Pass,
    Fail(String),
}

/// The models a Mooneye ROM name's suffix names (`boot_div-dmg0`,
/// `di_timing-GS`, ...): `dmg0`, `dmgABC`, `mgb`, `sgb`, `sgb2`,
/// `cgb0`, `cgbABCDE`, `cgb` and `C` (every CGB revision), `A` (AGB),
/// `S` (SGB and SGB2), `G` (DMG0, DMG-ABC and MGB), or combinations of
/// them. An empty list means no suffix: use the header's model.
fn models_for(name: &str) -> Vec<Model> {
    use Model::*;
    /// Longest tags first, so `sgb2` is not read as `sgb` + `2`.
    const TAGS: &[(&str, &[Model])] = &[
        ("cgbABCDE", &[Cgb]),
        ("cgb0", &[Cgb0]),
        ("dmgABC", &[Dmg]),
        ("dmg0", &[Dmg0]),
        ("sgb2", &[Sgb2]),
        ("mgb", &[Mgb]),
        ("sgb", &[Sgb]),
        ("cgb", &[Cgb0, Cgb]),
        ("G", &[Dmg0, Dmg, Mgb]),
        ("S", &[Sgb, Sgb2]),
        ("C", &[Cgb0, Cgb]),
        ("A", &[Agb]),
    ];
    let Some((_, mut suffix)) = name.rsplit_once('-') else {
        return Vec::new();
    };
    let mut models = Vec::new();
    while !suffix.is_empty() {
        // Anything else is not a model suffix: use the header's
        // model.
        let Some((tag, found)) = TAGS.iter().find(|(tag, _)| suffix.starts_with(tag)) else {
            return Vec::new();
        };
        models.extend_from_slice(found);
        suffix = &suffix[tag.len()..];
    }
    models
}

/// Runs `path` on each model its name asks for.
fn run_rom(path: &Path, name: &str) -> Outcome {
    let rom = match fs::read(path) {
        Ok(r) => r,
        Err(e) => return Outcome::Fail(e.to_string()),
    };
    let models = models_for(name);
    if models.is_empty() {
        return run_on(&rom, None);
    }
    for model in models {
        if let Outcome::Fail(why) = run_on(&rom, Some(model)) {
            return Outcome::Fail(format!("{model:?}: {why}"));
        }
    }
    Outcome::Pass
}

/// Runs one ROM image on `model` (`None`: the header's model).
fn run_on(rom: &[u8], model: Option<Model>) -> Outcome {
    let gb = match model {
        Some(model) => GameBoy::with_model(rom, model),
        None => GameBoy::new(rom),
    };
    let mut gb = match gb {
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
fn model_suffixes() {
    use Model::*;
    assert_eq!(models_for("add_sp_e_timing"), []);
    assert_eq!(models_for("boot_div-dmg0"), [Dmg0]);
    assert_eq!(models_for("boot_div-dmgABCmgb"), [Dmg, Mgb]);
    assert_eq!(models_for("boot_regs-sgb2"), [Sgb2]);
    assert_eq!(models_for("boot_regs-sgb"), [Sgb]);
    assert_eq!(models_for("boot_div2-S"), [Sgb, Sgb2]);
    assert_eq!(
        models_for("ppu/vblank_stat_intr-GS"),
        [Dmg0, Dmg, Mgb, Sgb, Sgb2]
    );
    assert_eq!(models_for("boot_regs-cgb"), [Cgb0, Cgb]);
    assert_eq!(models_for("boot_div-cgbABCDE"), [Cgb]);
    assert_eq!(models_for("boot_div-cgb0"), [Cgb0]);
    assert_eq!(models_for("bits/unused_hwio-C"), [Cgb0, Cgb]);
    assert_eq!(models_for("timer/tim00_div_trigger"), []);
    assert_eq!(models_for("boot_regs-A"), [Agb]);
    assert_eq!(models_for("boot_div-A"), [Agb]);
}

#[test]
fn mooneye_acceptance() {
    run_suite("acceptance", "mooneye", EXPECTED_PASS);
}

#[test]
fn mooneye_misc() {
    run_suite("misc", "mooneye misc", EXPECTED_PASS_MISC);
}

/// Runs the ROMs of `testdata/mooneye/<dir>` (only `expected` unless
/// `MOONEYE_ALL` is set), prints the pass/fail lists prefixed with
/// `label` and fails if one of `expected` fails or is missing.
fn run_suite(dir: &str, label: &str, expected_pass: &[&str]) {
    let root = common::testdata(&format!("mooneye/{dir}"));
    let roms: Vec<PathBuf> = common::roms_in(&root);
    if roms.is_empty() {
        common::skip(&format!(
            "skipping {label}: no ROMs in {} (run scripts/fetch-gb-testdata.sh mooneye)",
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
        let expected = expected_pass.contains(&name.as_str());
        if !name.contains(&filter) || !(expected || all) {
            continue;
        }
        match run_rom(path, &name) {
            Outcome::Pass => passed.push(name),
            Outcome::Fail(why) => {
                eprintln!("{label} {name}: FAIL ({why})");
                if expected {
                    regressions.push(format!("{name}: {why}"));
                }
                failed.push(name);
            }
        }
    }
    eprintln!("{label} passed ({}): {}", passed.len(), passed.join(" "));
    eprintln!("{label} failed ({}): {}", failed.len(), failed.join(" "));
    for name in expected_pass {
        assert!(
            roms.iter().any(|p| name_of(&root, p) == *name),
            "expected ROM {name} is missing from {}",
            root.display()
        );
    }
    assert!(
        regressions.is_empty(),
        "{label} regressions:\n{}",
        regressions.join("\n")
    );
}
