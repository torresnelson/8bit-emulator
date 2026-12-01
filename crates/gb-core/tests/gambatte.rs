//! Gambatte hwtests that check the post-boot state, on the full
//! [`GameBoy`].
//!
//! Gambatte's tests (by sinamas, GPLv2) carry their expected result in
//! the file name, verified on hardware: `_dmg08_outXX` on a DMG
//! (DMG-CPU-08), `_cgb04c_outXX` on a CGB (CGB-CPU-04, CPU CGB C) in
//! CGB mode (the ROMs' header byte `$0143` is `$C0`), `_dmg08_cgb04c_outXX`
//! on both. A test prints its result as two hex digits in the top-left
//! corner of the screen, black on white, using an 8x8 font stored in
//! the ROM at `$7A00` (16 tiles, both bit planes equal). Gambatte's
//! test runner checks the screen after 15 frames; so does this one,
//! reading the digits back by matching each tile against the font.
//!
//! The ROMs here pin the boot ROM's hand-over: `display_startstate/`
//! reads LY, STAT and IF a fixed number of M-cycles after `$0100`;
//! `div/` reads DIV.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh gambatte`
//! extracts those two folders from the prebuilt c-sp/game-boy-test-roms
//! v7.0 release into `testdata/gambatte/`. Missing data is skipped with
//! a message. `GAMBATTE_FILTER=<substring>` limits the run.

mod common;

use std::env;
use std::fs;
use std::path::Path;

use gb_core::{GameBoy, Model};

/// Gambatte's runner checks the screen after 15 frames.
const FRAMES: u32 = 15;
/// Where the test ROMs keep their hex digit font.
const FONT: usize = 0x7A00;
const WIDTH: usize = 160;

/// The folders (relative to `testdata/gambatte/`) this runner covers;
/// every ROM in them must pass on every model its name asks for,
/// except [`KNOWN_FAIL`].
const DIRS: &[&str] = &["display_startstate", "div"];

/// `(ROM, model)` runs known to fail. The DMG post-boot PPU position
/// (line 0 dot 3) is too late: hardware reads STAT `$85` (VBlank, LY
/// already 0 on line 153) in the 14th M-cycle from `$0100`, then `$84`
/// (mode 0 as line 0 starts) in the 15th; this emulator reads `$86`. A
/// known failure that passes fails the test, so the list stays current.
const KNOWN_FAIL: &[(&str, Model)] = &[
    ("display_startstate/stat_1_dmg08_out85", Model::Dmg),
    ("display_startstate/stat_2_dmg08_out84", Model::Dmg),
];

/// The `(model, expected)` pairs a ROM name asks for: the DMG-08 result
/// runs on [`Model::Dmg`], the CGB-04C result on [`Model::Cgb`].
fn expectations(name: &str) -> Vec<(Model, u8)> {
    let hex = |tag: &str| -> Option<u8> {
        let at = name.find(tag)? + tag.len();
        u8::from_str_radix(name.get(at..at + 2)?, 16).ok()
    };
    let mut out = Vec::new();
    if let Some(v) = hex("_dmg08_cgb04c_out") {
        out.push((Model::Dmg, v));
        out.push((Model::Cgb, v));
        return out;
    }
    if let Some(v) = hex("_dmg08_out") {
        out.push((Model::Dmg, v));
    }
    if let Some(v) = hex("_cgb04c_out") {
        out.push((Model::Cgb, v));
    }
    out
}

/// The 8 row masks of font glyph `digit` (bit 7 = leftmost pixel).
fn glyph(rom: &[u8], digit: usize) -> Option<[u8; 8]> {
    let tile = rom.get(FONT + 16 * digit..FONT + 16 * digit + 16)?;
    Some(core::array::from_fn(|row| tile[2 * row]))
}

/// The 8 row masks of the 8x8 screen tile at column `col` of the top
/// row, 1 = dark pixel.
fn screen_tile(frame: &[u32], col: usize) -> [u8; 8] {
    core::array::from_fn(|row| {
        (0..8).fold(0u8, |mask, x| {
            let rgb = frame[row * WIDTH + col * 8 + x];
            let sum = (rgb >> 16 & 0xFF) + (rgb >> 8 & 0xFF) + (rgb & 0xFF);
            mask | (u8::from(sum < 3 * 0x80) << (7 - x))
        })
    })
}

/// Runs `rom` on `model` and reads the two digits it printed.
fn run(rom: &[u8], model: Model) -> Result<u8, String> {
    let mut gb = GameBoy::with_model(rom, model).map_err(|e| format!("load: {e}"))?;
    for _ in 0..FRAMES {
        gb.run_frame().map_err(|e| format!("cpu: {e}"))?;
    }
    let frame = gb.framebuffer();
    let mut value = 0u8;
    for col in 0..2 {
        let tile = screen_tile(frame, col);
        let digit = (0..16)
            .find(|&d| glyph(rom, d) == Some(tile))
            .ok_or_else(|| format!("no digit on screen at tile {col}: {tile:02X?}"))?;
        value = value << 4 | digit as u8;
    }
    Ok(value)
}

#[test]
fn gambatte_boot_state() {
    let root = common::testdata("gambatte");
    if !root.join(DIRS[0]).is_dir() {
        common::skip(&format!(
            "skipping Gambatte: {} missing (scripts/fetch-gb-testdata.sh gambatte)",
            root.display()
        ));
        return;
    }
    let filter = env::var("GAMBATTE_FILTER").unwrap_or_default();
    let mut failures = Vec::new();
    let mut runs = 0;
    let mut known_failures = 0;
    for dir in DIRS {
        for path in common::roms_in(&root.join(dir)) {
            let name = rel_name(&root, &path);
            if !name.contains(&filter) {
                continue;
            }
            let rom = fs::read(&path).expect("read ROM");
            for (model, expected) in expectations(&name) {
                runs += 1;
                let known = KNOWN_FAIL.contains(&(name.as_str(), model));
                let outcome = match run(&rom, model) {
                    Ok(v) if v == expected => Ok(v),
                    Ok(v) => Err(format!("printed {v:02X}, expected {expected:02X}")),
                    Err(e) => Err(e),
                };
                match (outcome, known) {
                    (Ok(v), false) => eprintln!("pass {name} on {model:?}: {v:02X}"),
                    (Err(e), true) => {
                        known_failures += 1;
                        eprintln!("known failure {name} on {model:?}: {e}");
                    }
                    (Ok(_), true) => failures.push(format!(
                        "{name} on {model:?}: passes now, remove it from KNOWN_FAIL"
                    )),
                    (Err(e), false) => failures.push(format!("{name} on {model:?}: {e}")),
                }
            }
        }
    }
    eprintln!(
        "Gambatte: {runs} runs, {} unexpected results, {known_failures} known failures",
        failures.len(),
    );
    assert!(runs > 0 || !filter.is_empty(), "no Gambatte ROMs found");
    assert!(failures.is_empty(), "failures:\n{}", failures.join("\n"));
}

fn rel_name(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/")
}
