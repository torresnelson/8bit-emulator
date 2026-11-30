//! Blargg's Game Boy test ROMs on the full [`GameBoy`]: each prints its
//! result over the serial port (or into cartridge RAM) and ends with
//! `Passed` or `Failed`.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh blargg` puts
//! `cpu_instrs.gb` (all 11 groups in one ROM), `instr_timing.gb`,
//! `mem_timing.gb` and `mem_timing-2.gb` in `testdata/gb-blargg/`;
//! `scripts/fetch-sm83-testdata.sh cpu_instrs` puts the 11 individual
//! `cpu_instrs` ROMs in `testdata/cpu_instrs/`. Missing ROMs are skipped
//! with a message.

mod common;

use std::fs;
use std::path::Path;

use gb_core::GameBoy;

/// Upper bound per ROM in M-cycles (the combined `cpu_instrs` needs
/// about 60 million).
const MAX_MCYCLES: u64 = 150_000_000;

/// The result text of ROMs that report through cartridge RAM instead of
/// serial (`mem_timing-2`): signature `DE B0 61` at `$A001`, status at
/// `$A000` (`$80` while running), zero-terminated text from `$A004`.
fn sram_result(gb: &GameBoy) -> Option<String> {
    let sig = [0xA001, 0xA002, 0xA003].map(|a| gb.bus.peek(a));
    if sig != [0xDE, 0xB0, 0x61] || gb.bus.peek(0xA000) == 0x80 {
        return None;
    }
    let text: Vec<u8> = (0xA004..0xC000u16)
        .map(|a| gb.bus.peek(a))
        .take_while(|&b| b != 0)
        .collect();
    Some(String::from_utf8_lossy(&text).into_owned())
}

/// Runs a ROM until its serial output (or cartridge RAM report) says
/// `Passed` or `Failed`.
fn run_rom(path: &Path) -> Result<(String, u64), String> {
    let rom = fs::read(path).map_err(|e| e.to_string())?;
    let mut gb = GameBoy::new(&rom).map_err(|e| e.to_string())?;
    let mut mcycles = 0u64;
    while mcycles < MAX_MCYCLES {
        gb.run_frame().map_err(|e| e.to_string())?;
        mcycles = gb.bus.mcycles();
        if let Some(text) = sram_result(&gb) {
            return Ok((text, mcycles));
        }
        let text = String::from_utf8_lossy(gb.serial_output());
        if text.contains("Passed") || text.contains("Failed") {
            break;
        }
    }
    let text = String::from_utf8_lossy(gb.serial_output()).into_owned();
    Ok((text, mcycles))
}

fn run_all(suite: &str, roms: &[std::path::PathBuf]) {
    let mut failures = Vec::new();
    for path in roms {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        match run_rom(path) {
            Ok((out, mcycles)) if out.contains("Passed") => {
                eprintln!("{suite} {name}: Passed after {mcycles} M-cycles");
            }
            Ok((out, _)) => failures.push(format!("{name}: {:?}", out.trim())),
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "{suite} failures:\n{}",
        failures.join("\n")
    );
}

#[test]
fn blargg_combined_roms() {
    let dir = common::testdata("gb-blargg");
    let roms = common::roms_in(&dir);
    if roms.is_empty() {
        eprintln!(
            "skipping blargg: no ROMs in {} (run scripts/fetch-gb-testdata.sh blargg)",
            dir.display()
        );
        return;
    }
    run_all("blargg", &roms);
}

#[test]
fn blargg_cpu_instrs_individual() {
    let dir = common::testdata("cpu_instrs");
    let roms = common::roms_in(&dir);
    if roms.is_empty() {
        eprintln!(
            "skipping cpu_instrs: no ROMs in {} (run scripts/fetch-sm83-testdata.sh cpu_instrs)",
            dir.display()
        );
        return;
    }
    run_all("cpu_instrs", &roms);
}
