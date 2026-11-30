//! Blargg's `dmg_sound` and `cgb_sound` single ROMs on the full
//! [`GameBoy`] (the `gb_apu` APU wired into `GbBus`). Each reports
//! `Passed` or `Failed` through cartridge RAM at `$A000`.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh sound` puts the
//! ROMs in `testdata/gb-sound/{dmg,cgb}/`. Missing data is skipped with
//! a message. `dmg_sound` runs on a DMG, `cgb_sound` on a CGB (its ROMs
//! are DMG cartridges, so in compatibility mode).
//!
//! [`EXPECTED_PASS`] lists the ROMs that must pass; the others are
//! reported but do not fail the test.

mod common;

use std::fs;
use std::path::Path;

use gb_core::{GameBoy, Model};

/// About 30 emulated seconds; the slowest ROMs need a few seconds.
const MAX_FRAMES: u32 = 60 * 30;

/// `<dmg|cgb>/<rom stem>` of the ROMs that must pass.
///
/// Known failures: `dmg/09-wave read while on`, `dmg/10-wave trigger
/// while on`, `dmg/12-wave write while on` (the APU models wave RAM
/// access while channel 3 plays the CGB way, not the DMG's narrow
/// access window and trigger corruption) and `cgb/09-wave read while
/// on` (cause not investigated yet; likely wave position timing).
const EXPECTED_PASS: &[&str] = &[
    "cgb/01-registers",
    "cgb/02-len ctr",
    "cgb/03-trigger",
    "cgb/04-sweep",
    "cgb/05-sweep details",
    "cgb/06-overflow on trigger",
    "cgb/07-len sweep period sync",
    "cgb/08-len ctr during power",
    "cgb/10-wave trigger while on",
    "cgb/11-regs after power",
    "cgb/12-wave",
    "dmg/01-registers",
    "dmg/02-len ctr",
    "dmg/03-trigger",
    "dmg/04-sweep",
    "dmg/05-sweep details",
    "dmg/06-overflow on trigger",
    "dmg/07-len sweep period sync",
    "dmg/08-len ctr during power",
    "dmg/11-regs after power",
];

fn run_rom(path: &Path, model: Model) -> Result<String, String> {
    let rom = fs::read(path).map_err(|e| e.to_string())?;
    let mut gb = GameBoy::with_model(&rom, model).map_err(|e| e.to_string())?;
    for _ in 0..MAX_FRAMES {
        gb.run_frame().map_err(|e| e.to_string())?;
        if let Some(text) = common::sram_result(&gb) {
            return Ok(text);
        }
    }
    Err("timeout".into())
}

#[test]
fn blargg_sound() {
    let root = common::testdata("gb-sound");
    let mut passed = Vec::new();
    let mut failed = Vec::new();
    let mut regressions = Vec::new();
    for (kind, model) in [("dmg", Model::Dmg), ("cgb", Model::Cgb)] {
        let roms = common::roms_in(&root.join(kind));
        if roms.is_empty() {
            common::skip(&format!(
                "skipping {kind}_sound: no ROMs in {} (run scripts/fetch-gb-testdata.sh sound)",
                root.join(kind).display()
            ));
            continue;
        }
        for path in &roms {
            let name = format!("{kind}/{}", path.file_stem().unwrap().to_string_lossy());
            let result = run_rom(path, model);
            match result {
                Ok(text) if text.contains("Passed") => passed.push(name),
                other => {
                    let why = match other {
                        // The last line holds the result and checksum.
                        Ok(text) => text.trim().lines().last().unwrap_or("").to_owned(),
                        Err(e) => e,
                    };
                    eprintln!("{name}: FAIL ({why})");
                    if EXPECTED_PASS.contains(&name.as_str()) {
                        regressions.push(format!("{name}: {why}"));
                    }
                    failed.push(name);
                }
            }
        }
    }
    eprintln!("sound passed ({}): {}", passed.len(), passed.join(", "));
    eprintln!("sound failed ({}): {}", failed.len(), failed.join(", "));
    assert!(
        regressions.is_empty(),
        "sound regressions:\n{}",
        regressions.join("\n")
    );
}
