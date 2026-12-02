//! DMA timing runners: blargg's `dmc_dma_during_read4` and
//! `sprdma_and_dmc_dma` (DMC DMA halting the CPU mid-instruction, the
//! repeated reads of the halted cycle and the overlap with OAM DMA).
//!
//! Data (not committed, see README): christopherpow/nes-test-roms'
//! `dmc_dma_during_read4/` and `sprdma_and_dmc_dma/` in
//! `testdata/dmc_dma_during_read4/` and `testdata/sprdma_and_dmc_dma/`
//! (`scripts/fetch-nes-testdata.sh dmc_dma`, SHA-256 checked). A
//! missing folder prints a skip message and passes, unless
//! `REQUIRE_TESTDATA=1`.
//!
//! `sprdma_and_dmc_dma` and `_512` report through PRG RAM (see
//! `blargg/mod.rs`) after checking a CRC of their clock table
//! themselves. The `dmc_dma_during_read4` ROMs predate that protocol:
//! they only print to the screen, which the runner reads from the
//! nametable once it stops changing. Three of them check their CRC
//! and print "Passed"; `dma_2007_read` and `double_2007_read` only
//! print the CRC of their output, whose accepted values come from the
//! sources' header comments (the outcome depends on the CPU-PPU
//! alignment at power-on):
//!
//! - `dma_2007_read`: `159A7A8F` (the DMA's halt and alignment reads
//!   reach `$2007`, its dummy read is ignored as a back-to-back read)
//!   or `5E3DF9C4` (all three count);
//! - `double_2007_read`: `85CFD627`, `F018C287`, `440EF923` or
//!   `E52F41A5`.
//!
//! The `dmc_tests` ROMs in the same repository are not run: they play
//! sounds (DAC steps and a beep) for a listener to judge and show
//! nothing on screen or in RAM.
//!
//! 100thCoin's AccuracyCoin (MIT, `testdata/accuracycoin/`,
//! `scripts/fetch-nes-testdata.sh accuracycoin`) has a page of DMA
//! tests, among them the explicit and implicit DMC DMA aborts; see
//! [`accuracycoin_dma_tests`].

mod blargg;

use std::fs;

use blargg::{data_dir, run_suite, screen_text, skip};
use nes_core::{Nes, buttons};

/// Frames to wait for a screen-only ROM to finish.
const MAX_FRAMES: u32 = 1200;
/// Frames the screen must stay the same to count as finished.
const STABLE_FRAMES: u32 = 120;

/// Runs a ROM that only prints to the screen until its text stops
/// changing; returns the non-empty lines, trimmed.
fn run_screen(rom: &[u8]) -> Result<String, String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    let mut last = String::new();
    let mut since = 0;
    for frame in 0..MAX_FRAMES {
        nes.run_frame().map_err(|e| format!("frame {frame}: {e}"))?;
        let screen = screen_text(&nes);
        let lines: Vec<&str> = screen
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        let text = lines.join("\n");
        if text != last {
            last = text;
            since = frame;
        } else if !last.is_empty() && frame - since >= STABLE_FRAMES {
            return Ok(last);
        }
    }
    Err(format!(
        "screen still changing after {MAX_FRAMES} frames:\n{last}"
    ))
}

/// Expected screen of one ROM: the accepted outputs, or `Err` with the
/// exact output of a known failure.
type Screen<'a> = (&'a str, Result<&'a [&'a str], &'a str>);

fn run_screen_suite(suite: &str, expected: &[Screen]) {
    let dir = data_dir(suite);
    if !dir.is_dir() {
        skip(&format!(
            "skipping {suite}: {} not found (run scripts/fetch-nes-testdata.sh dmc_dma)",
            dir.display()
        ));
        return;
    }
    let mut failures = Vec::new();
    for &(name, expect) in expected {
        let path = dir.join(format!("{name}.nes"));
        let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let outcome = run_screen(&rom);
        eprintln!("{name}: {outcome:?}");
        let ok = match (&outcome, expect) {
            (Ok(text), Ok(accepted)) => accepted.contains(&text.as_str()),
            (Ok(text), Err(failure)) => text == failure,
            _ => false,
        };
        if !ok {
            failures.push(format!("{name}: {outcome:?} (expected {expect:?})"));
        }
    }
    assert!(failures.is_empty(), "{suite}:\n{}", failures.join("\n"));
}

#[test]
fn dmc_dma_during_read4() {
    run_screen_suite(
        "dmc_dma_during_read4",
        &[
            (
                "dma_2007_read",
                Ok(&[
                    "11 22\n11 22\n33 44\n11 22\n11 22\n159A7A8F",
                    "11 22\n11 22\n44 55\n11 22\n11 22\n5E3DF9C4",
                ]),
            ),
            (
                "dma_2007_write",
                Ok(&["11 11 AA 33 44 55 66 77\n\
                      11 11 AA 33 44 55 66 77\n\
                      11 11 AA 33 44 55 66 77\n\
                      11 11 AA 33 44 55 66 77\n\
                      11 11 AA 33 44 55 66 77\n\
                      dma_2007_write\nPassed"]),
            ),
            (
                "dma_4016_read",
                Ok(&["08 08 07 08 08\ndma_4016_read\nPassed"]),
            ),
            (
                "double_2007_read",
                Ok(&[
                    "22 33 44 55 66\n22 44 55 66 77\n85CFD627",
                    "22 33 44 55 66\n22 33 44 55 66\nF018C287",
                    "22 33 44 55 66\n02 44 55 66 77\n440EF923",
                    "22 33 44 55 66\n32 44 55 66 77\nE52F41A5",
                ]),
            ),
            (
                "read_write_2007",
                Ok(&["33 11 22 33 09 55 66 77\n\
                      33 11 22 33 09 55 66 77\n\
                      read_write_2007\nPassed"]),
            ),
        ],
    );
}

#[test]
fn sprdma_and_dmc_dma() {
    run_suite(
        "sprdma_and_dmc_dma",
        "dmc_dma",
        &[
            ("sprdma_and_dmc_dma", None),
            ("sprdma_and_dmc_dma_512", None),
        ],
    );
}

/// `Debug_EC` once AccuracyCoin's menu is drawn and NMIs are on.
const ACCURACYCOIN_MENU_READY: u8 = 0x0A;
/// `menuTabXPos`, the selected menu page.
const ACCURACYCOIN_MENU_TAB: u16 = 0x14;
/// Index of "APU Registers and DMA tests" in `TableTable`.
const ACCURACYCOIN_DMA_PAGE: u8 = 12;

/// AccuracyCoin's DMA page in menu order: name, result address, and
/// `None` to pass or `Some` result byte of a known failure (the
/// reasons quote the ROM's README).
const ACCURACYCOIN_DMA_TESTS: [(&str, u16, Option<u8>); 10] = [
    ("DMA + Open Bus", 0x46C, None),
    // Error 2: "The DMC DMA was either on the wrong cycle, or the
    // halt/alignment cycles did not read from $2002."
    ("DMA + $2002 Read", 0x488, Some(0x0A)),
    ("DMA + $2007 Read", 0x44C, None),
    ("DMA + $2007 Write", 0x44F, None),
    ("DMA + $4015 Read", 0x45D, None),
    ("DMA + $4016 Read", 0x45E, None),
    // Error 2: "The DMC DMA did not correctly emulate the bus
    // conflict with the APU registers."
    ("DMC DMA Bus Conflicts", 0x46B, Some(0x0A)),
    ("DMC DMA + OAM DMA", 0x477, None),
    // Error 2: "The aborted DMAs did not spend the correct number of
    // CPU cycles."
    ("Explicit DMA Abort", 0x479, Some(0x0A)),
    // Error 2: "The aborted DMAs did not spend the correct number of
    // CPU cycles." The 1-cycle DMA when a 1-byte sample ends just
    // before the output unit needs the next byte is not modelled.
    ("Implicit DMA Abort", 0x478, Some(0x0A)),
];

fn run_frames(nes: &mut Nes, frames: u32) -> Result<(), String> {
    for _ in 0..frames {
        nes.run_frame().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Presses `button` for a few frames, then releases it: the menu acts
/// on newly pressed buttons, read once per NMI.
fn tap(nes: &mut Nes, button: u8) -> Result<(), String> {
    nes.set_buttons(0, button);
    run_frames(nes, 3)?;
    nes.set_buttons(0, 0);
    run_frames(nes, 3)
}

/// Selects AccuracyCoin's DMA page and runs it (A on the page header
/// runs every test on it); returns each test's result byte.
fn run_accuracycoin_dma_page(rom: &[u8]) -> Result<Vec<u8>, String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    let mut waited = 0;
    while nes.bus.peek(0xEC) < ACCURACYCOIN_MENU_READY {
        if waited == MAX_FRAMES {
            return Err(format!("no menu, $EC = {:02X}", nes.bus.peek(0xEC)));
        }
        run_frames(&mut nes, 1)?;
        waited += 1;
    }
    run_frames(&mut nes, 10)?;
    for _ in 0..ACCURACYCOIN_DMA_PAGE {
        tap(&mut nes, buttons::RIGHT)?;
    }
    let page = nes.bus.peek(ACCURACYCOIN_MENU_TAB);
    if page != ACCURACYCOIN_DMA_PAGE {
        return Err(format!("menu on page {page}"));
    }
    tap(&mut nes, buttons::A)?;
    let results = |nes: &Nes| -> Vec<u8> {
        ACCURACYCOIN_DMA_TESTS
            .iter()
            .map(|&(_, addr, _)| nes.bus.peek(addr))
            .collect()
    };
    for _ in 0..MAX_FRAMES {
        // 0: not run yet, 3: running.
        if results(&nes).iter().all(|r| !matches!(r, 0 | 3)) {
            return Ok(results(&nes));
        }
        run_frames(&mut nes, 1)?;
    }
    Err(format!("unfinished: {:02X?}", results(&nes)))
}

/// AccuracyCoin's "APU Registers and DMA tests" page. The ROM targets
/// an NTSC RP2A03G CPU and RP2C02G PPU, and its answer keys were
/// measured on consoles. The runner drives the menu like a player:
/// once it is up (`$EC` reaches `$0A`), Right 12 times selects the
/// page and A on its header runs every test on it. Each test stores a
/// result byte in RAM: `$01` passed, `n << 2 | 1` passed with
/// alternate behaviour `n`, `code << 2 | 2` failed with error `code`
/// (listed in the ROM's README).
#[test]
fn accuracycoin_dma_tests() {
    let path = data_dir("accuracycoin").join("AccuracyCoin.nes");
    if !path.is_file() {
        skip(&format!(
            "skipping AccuracyCoin: {} not found (run scripts/fetch-nes-testdata.sh accuracycoin)",
            path.display()
        ));
        return;
    }
    let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let results = run_accuracycoin_dma_page(&rom).unwrap();
    let mut failures = Vec::new();
    for (&(name, _, expect), &result) in ACCURACYCOIN_DMA_TESTS.iter().zip(&results) {
        eprintln!("{name}: {result:02X}");
        let ok = match expect {
            None => result & 3 == 1,
            Some(failure) => result == failure,
        };
        if !ok {
            failures.push(format!("{name}: {result:02X} (expected {expect:02X?})"));
        }
    }
    assert!(
        failures.is_empty(),
        "AccuracyCoin:\n{}",
        failures.join("\n")
    );
}
