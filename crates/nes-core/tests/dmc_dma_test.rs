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
//! tests, among them the explicit and implicit DMC DMA aborts, a page
//! of APU tests with the frame counter IRQ and step timing, and the
//! "CPU Behavior" and "CPU Behavior 2" pages with the open bus and
//! internal data bus tests; see [`accuracycoin_dma_tests`],
//! [`accuracycoin_apu_tests`], [`accuracycoin_cpu_tests`] and
//! [`accuracycoin_cpu2_tests`].

mod blargg;

use std::fs;

use blargg::{data_dir, run_suite, screen_text, skip};
use nes_core::{CpuRevision, Nes, buttons};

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
/// `menuCursorYPos`: the highlighted test, `$FF` for the page header.
const ACCURACYCOIN_MENU_CURSOR: u16 = 0x16;
/// Result byte of a test marked to be skipped (B on the test).
const ACCURACYCOIN_SKIPPED: u8 = 0xFF;

/// Expected outcome of one AccuracyCoin test.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// `$01`, or a pass with an alternate behaviour (`n << 2 | 1`).
    Pass,
    /// This exact result byte, a known failure. No test that runs
    /// fails today; kept for the next known failure.
    #[allow(dead_code)]
    Fail(u8),
    /// This exact result byte, a pass with one particular behaviour.
    Exact(u8),
    /// Marked to be skipped before the page runs (its result stays
    /// `$FF`): the test stops the emulated CPU, which would end the
    /// whole page.
    Skip,
}

/// One AccuracyCoin test: name, result address, expected outcome.
type AccuracyCoinTest = (&'static str, u16, Expect);

/// One AccuracyCoin menu page: its index in `TableTable` (the number
/// of Right taps from the first page) and its tests in menu order.
struct AccuracyCoinPage {
    name: &'static str,
    index: u8,
    tests: &'static [AccuracyCoinTest],
}

/// "CPU Behavior", with "Open Bus": a `$4015` read leaves the data
/// bus alone (error 7) and its bit 5 is open bus (error 9).
const ACCURACYCOIN_CPU_PAGE: AccuracyCoinPage = AccuracyCoinPage {
    name: "CPU Behavior",
    index: 0,
    tests: &[
        ("ROM is not writable", 0x405, Expect::Pass),
        ("RAM Mirroring", 0x403, Expect::Pass),
        ("PC Wraparound", 0x44D, Expect::Pass),
        ("The Decimal Flag", 0x474, Expect::Pass),
        ("The B Flag", 0x475, Expect::Pass),
        ("Dummy read cycles", 0x406, Expect::Pass),
        ("Dummy write cycles", 0x407, Expect::Pass),
        ("Open Bus", 0x408, Expect::Pass),
        ("All NOP instructions", 0x47D, Expect::Pass),
    ],
};

/// "CPU Behavior 2" (`Suite_CPUBehavior2`), with "Internal Data Bus"
/// (the reasons quote the ROM's README).
const ACCURACYCOIN_CPU2_PAGE: AccuracyCoinPage = AccuracyCoinPage {
    name: "CPU Behavior 2",
    index: 14,
    tests: &[
        ("Instruction Timing", 0x460, Expect::Pass),
        ("Implied Dummy Reads", 0x46D, Expect::Pass),
        ("Branch Dummy Reads", 0x48B, Expect::Pass),
        ("JSR Edge Cases", 0x47C, Expect::Pass),
        // A `$4015` read drives only the internal bus, which a DMC DMA
        // conflicting with `$4015` does not reach.
        ("Internal Data Bus", 0x490, Expect::Pass),
        // Passes with `$05`, success code 1: "The DMC Load DMA
        // occurred after 2 APU cycles. (The common behavior)".
        ("DMA Landing on Write", 0x496, Expect::Pass),
        ("DMC Reload Timing", 0x497, Expect::Pass),
        ("DMC Playback Rate", 0x498, Expect::Pass),
    ],
};

/// "APU Registers and DMA tests" (the reasons quote the ROM's README).
const ACCURACYCOIN_DMA_PAGE: AccuracyCoinPage = AccuracyCoinPage {
    name: "APU Registers and DMA tests",
    index: 12,
    tests: &[
        ("DMA + Open Bus", 0x46C, Expect::Pass),
        ("DMA + $2002 Read", 0x488, Expect::Pass),
        ("DMA + $2007 Read", 0x44C, Expect::Pass),
        ("DMA + $2007 Write", 0x44F, Expect::Pass),
        ("DMA + $4015 Read", 0x45D, Expect::Pass),
        ("DMA + $4016 Read", 0x45E, Expect::Pass),
        ("DMC DMA Bus Conflicts", 0x46B, Expect::Pass),
        ("DMC DMA + OAM DMA", 0x477, Expect::Pass),
        ("Explicit DMA Abort", 0x479, Expect::Pass),
        // `$09`, success code 2, "Implicit Abort Behavior 2" (a CPU
        // from before mid-1990, the default revision).
        ("Implicit DMA Abort", 0x478, Expect::Exact(0x09)),
    ],
};

/// "APU Tests" (`Suite_APUTiming`), with the frame counter tests.
const ACCURACYCOIN_APU_PAGE: AccuracyCoinPage = AccuracyCoinPage {
    name: "APU Tests",
    index: 13,
    tests: &[
        ("Length Counter", 0x465, Expect::Pass),
        ("Length Table", 0x466, Expect::Pass),
        ("Frame Counter IRQ", 0x467, Expect::Pass),
        ("Frame Counter 4-step", 0x468, Expect::Pass),
        ("Frame Counter 5-step", 0x469, Expect::Pass),
        ("Delta Modulation Channel", 0x46A, Expect::Pass),
        // Its test 5 runs `STA $4014` from `$3FFE`, so the OAM DMA
        // halts the CPU on `$4001` and reads `$4015-$4017` from page
        // `$50`; its writes to OAM put each byte on the bus, ending on
        // `$00`, a `BRK` at `$4001`. Passes with `$09`, success code
        // 2, "OAM DMA Bus Conflict Clocks": the conflicting port reads
        // of test 7 clock the pads.
        ("APU Register Activation", 0x45C, Expect::Pass),
        // A `$4016` write reaches the pads at the start of the next
        // put cycle, so `DEC $4016` starting on a put cycle never
        // strobes them (error 4).
        ("Controller Strobing", 0x45F, Expect::Pass),
        // Passes with `$05`, success code 1, "$4016 Double-Read like
        // NES": back-to-back reads of a port clock the pad once.
        ("Controller Clocking", 0x47A, Expect::Pass),
    ],
};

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

/// Selects an AccuracyCoin page after power-on, marks the tests
/// expected to stop the CPU to be skipped (Down to the test, B, Up
/// back to the header) and runs the page (A on its header runs every
/// test on it); returns each test's result byte.
fn run_accuracycoin_page(
    rom: &[u8],
    page: &AccuracyCoinPage,
    revision: CpuRevision,
) -> Result<Vec<u8>, String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    nes.set_cpu_revision(revision);
    let mut waited = 0;
    while nes.bus.peek(0xEC) < ACCURACYCOIN_MENU_READY {
        if waited == MAX_FRAMES {
            return Err(format!("no menu, $EC = {:02X}", nes.bus.peek(0xEC)));
        }
        run_frames(&mut nes, 1)?;
        waited += 1;
    }
    run_frames(&mut nes, 10)?;
    for _ in 0..page.index {
        tap(&mut nes, buttons::RIGHT)?;
    }
    let tab = nes.bus.peek(ACCURACYCOIN_MENU_TAB);
    if tab != page.index {
        return Err(format!("menu on page {tab}"));
    }
    for (i, &(name, addr, expect)) in page.tests.iter().enumerate() {
        if expect != Expect::Skip {
            continue;
        }
        for _ in 0..=i {
            tap(&mut nes, buttons::DOWN)?;
        }
        tap(&mut nes, buttons::B)?;
        for _ in 0..=i {
            tap(&mut nes, buttons::UP)?;
        }
        let cursor = nes.bus.peek(ACCURACYCOIN_MENU_CURSOR);
        if nes.bus.peek(addr) != ACCURACYCOIN_SKIPPED || cursor != 0xFF {
            return Err(format!("could not skip {name} (cursor {cursor:02X})"));
        }
    }
    tap(&mut nes, buttons::A)?;
    let results = |nes: &Nes| -> Vec<u8> {
        page.tests
            .iter()
            .map(|&(_, addr, _)| nes.bus.peek(addr))
            .collect()
    };
    for _ in 0..MAX_FRAMES {
        // 0: not run yet, 3: running.
        if results(&nes).iter().all(|r| !matches!(r, 0 | 3)) {
            return Ok(results(&nes));
        }
        run_frames(&mut nes, 1).map_err(|e| format!("{e}, results {:02X?}", results(&nes)))?;
    }
    Err(format!("unfinished: {:02X?}", results(&nes)))
}

/// Runs one AccuracyCoin page and checks every result. The ROM
/// targets an NTSC RP2A03G CPU and RP2C02G PPU, and its answer keys
/// were measured on consoles. The runner drives the menu like a
/// player: once it is up (`$EC` reaches `$0A`), Right `page.index`
/// times selects the page and A on its header runs every test on it.
/// Each test stores a result byte in RAM: `$01` passed, `n << 2 | 1`
/// passed with alternate behaviour `n`, `code << 2 | 2` failed with
/// error `code` (listed in the ROM's README; codes after 9 are the
/// letters A, B, ...).
fn check_accuracycoin_page(page: &AccuracyCoinPage) {
    check_accuracycoin_page_on(page, CpuRevision::EarlyG, &[]);
}

/// [`check_accuracycoin_page`] on CPU `revision`, with the expected
/// outcomes in `changed` (by test name) replacing the page's.
fn check_accuracycoin_page_on(
    page: &AccuracyCoinPage,
    revision: CpuRevision,
    changed: &[(&str, Expect)],
) {
    let path = data_dir("accuracycoin").join("AccuracyCoin.nes");
    if !path.is_file() {
        skip(&format!(
            "skipping AccuracyCoin: {} not found (run scripts/fetch-nes-testdata.sh accuracycoin)",
            path.display()
        ));
        return;
    }
    let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let results = run_accuracycoin_page(&rom, page, revision).unwrap();
    let mut failures = Vec::new();
    for (&(name, _, expect), &result) in page.tests.iter().zip(&results) {
        let expect = changed
            .iter()
            .find(|&&(changed, _)| changed == name)
            .map_or(expect, |&(_, expect)| expect);
        eprintln!("{name}: {result:02X}");
        let ok = match expect {
            Expect::Pass => result & 3 == 1,
            Expect::Fail(byte) | Expect::Exact(byte) => result == byte,
            Expect::Skip => result == ACCURACYCOIN_SKIPPED,
        };
        if !ok {
            failures.push(format!("{name}: {result:02X} (expected {expect:02X?})"));
        }
    }
    assert!(
        failures.is_empty(),
        "AccuracyCoin {}:\n{}",
        page.name,
        failures.join("\n")
    );
}

/// AccuracyCoin's "CPU Behavior" page: ROM writes, RAM mirroring, PC
/// wraparound, flags, dummy reads and writes, open bus and NOPs.
#[test]
fn accuracycoin_cpu_tests() {
    check_accuracycoin_page(&ACCURACYCOIN_CPU_PAGE);
}

/// AccuracyCoin's "CPU Behavior 2" page: instruction timing, dummy
/// reads, `JSR`, the internal data bus and DMC DMA timing.
#[test]
fn accuracycoin_cpu2_tests() {
    check_accuracycoin_page(&ACCURACYCOIN_CPU2_PAGE);
}

/// AccuracyCoin's "APU Registers and DMA tests" page.
#[test]
fn accuracycoin_dma_tests() {
    check_accuracycoin_page(&ACCURACYCOIN_DMA_PAGE);
}

/// The DMA page on a late RP2A03G or RP2A03H CPU: only "Implicit DMA
/// Abort" changes, to `$05`, success code 1, "Implicit Abort Behavior
/// 1" (the extra reload DMA of a mid-1990 or later CPU).
#[test]
fn accuracycoin_dma_tests_late_cpu() {
    check_accuracycoin_page_on(
        &ACCURACYCOIN_DMA_PAGE,
        CpuRevision::LateGOrH,
        &[("Implicit DMA Abort", Expect::Exact(0x05))],
    );
}

/// AccuracyCoin's "APU Tests" page: length counter, frame counter IRQ
/// and step timing, DMC, register activation and controllers.
#[test]
fn accuracycoin_apu_tests() {
    check_accuracycoin_page(&ACCURACYCOIN_APU_PAGE);
}
