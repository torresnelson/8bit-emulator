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
//! 100thCoin's AccuracyCoin, with its DMA page, has its own runner,
//! `accuracycoin.rs`.

mod blargg;

use std::fs;

use blargg::{data_dir, run_suite, screen_text, skip};
use nes_core::Nes;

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
