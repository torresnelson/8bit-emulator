//! blargg's `mmc3_test_2` runner (MMC3 scanline counter and IRQ).
//!
//! Data (not committed, see README): the six ROMs from
//! christopherpow/nes-test-roms, `mmc3_test_2/rom_singles/`, in
//! `testdata/mmc3_test_2/` at the workspace root. When the folder is
//! missing the test prints a skip message and passes.
//!
//! The ROMs report through PRG RAM: `$6001-$6003` hold the signature
//! `DE B0 61` once the result is valid, `$6000` is `$80` while running,
//! `$81` when the test wants a reset, and the result code when done (0 =
//! passed); `$6004` holds a NUL-terminated message.
//!
//! Expected results: 1, 2, 3 and 5 pass with the default Sharp ("new")
//! IRQ behavior. `6-MMC3_alt` checks the NEC MMC3A ("old") behavior, so
//! it runs with its header patched to NES 2.0 submapper 4, and passes.
//! `4-scanline_timing` checks the IRQ to the exact PPU dot and is a known
//! failure (#2, IRQ a few dots early): `Nes::step` runs whole
//! instructions before catching the PPU up, so `$2002` reads and the IRQ
//! line are only accurate to an instruction, not a CPU cycle. The runner
//! fails if a known failure starts passing, so the list stays current.

use std::fs;
use std::path::PathBuf;

use nes_core::Nes;

/// Frames to wait before giving up on a ROM.
const MAX_FRAMES: u32 = 1200;
/// Frames to wait after a `$81` reset request before pressing reset.
const RESET_DELAY_FRAMES: u32 = 10;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/mmc3_test_2")
}

/// Runs a blargg ROM until it reports; returns the result code and text.
fn run(rom: &[u8]) -> Result<(u8, String), String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    let mut reset_at = None;
    for frame in 0..MAX_FRAMES {
        nes.run_frame().map_err(|e| format!("frame {frame}: {e}"))?;
        let signed = [0x6001, 0x6002, 0x6003].map(|a| nes.bus.peek(a)) == [0xDE, 0xB0, 0x61];
        if !signed {
            continue;
        }
        match nes.bus.peek(0x6000) {
            0x80 => {}
            0x81 => {
                let at = *reset_at.get_or_insert(frame + RESET_DELAY_FRAMES);
                if frame >= at {
                    nes.reset();
                    reset_at = None;
                }
            }
            code => {
                let text: Vec<u8> = (0x6004u16..0x7FFF)
                    .map(|a| nes.bus.peek(a))
                    .take_while(|&b| b != 0)
                    .collect();
                return Ok((code, String::from_utf8_lossy(&text).trim().to_string()));
            }
        }
    }
    Err(format!("no result after {MAX_FRAMES} frames"))
}

/// Reports missing test data: prints `msg` and lets the caller skip, or
/// fails the test when `REQUIRE_TESTDATA=1` (set by the CI suite job,
/// which fetches the data first).
fn skip(msg: &str) {
    let required = std::env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
}

#[test]
fn mmc3_test_2() {
    let dir = data_dir();
    if !dir.is_dir() {
        skip(&format!(
            "skipping mmc3_test_2: {} not found (run scripts/fetch-nes-testdata.sh mmc3)",
            dir.display()
        ));
        return;
    }
    let expected = [
        ("1-clocking", true),
        ("2-details", true),
        ("3-A12_clocking", true),
        ("4-scanline_timing", false),
        ("5-MMC3", true),
        ("6-MMC3_alt", true),
    ];
    let mut failures = Vec::new();
    for (name, should_pass) in expected {
        let path = dir.join(format!("{name}.nes"));
        let mut rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        if name == "6-MMC3_alt" {
            // NES 2.0, mapper 4 submapper 4 (MMC3A, old IRQ behavior).
            rom[7] = (rom[7] & 0xF0) | 0x08;
            rom[8] = 0x40;
            rom[9] = 0;
        }
        let outcome = run(&rom);
        eprintln!("{name}: {outcome:?}");
        let passed = matches!(outcome, Ok((0, _)));
        if passed != should_pass {
            failures.push(format!(
                "{name}: {outcome:?} (expected pass = {should_pass})"
            ));
        }
    }
    assert!(failures.is_empty(), "mmc3_test_2:\n{}", failures.join("\n"));
}
