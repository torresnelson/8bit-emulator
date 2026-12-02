//! 100thCoin's AccuracyCoin runner, one test per menu page.
//!
//! Data (not committed, see README): `AccuracyCoin.nes` (MIT, from
//! `github.com/100thCoin/AccuracyCoin`, pinned commit, SHA-256
//! checked) in `testdata/accuracycoin/`
//! (`scripts/fetch-nes-testdata.sh accuracycoin`). A missing file
//! prints a skip message and passes, unless `REQUIRE_TESTDATA=1`.
//!
//! The ROM targets an NTSC RP2A03G CPU and RP2C02G PPU, and its answer
//! keys were measured on consoles. The runner drives the menu like a
//! player, one test per page (`accuracycoin_*`): once the menu is up
//! (`$EC` reaches `$0A`), Right `page.index` times selects the page and
//! A on its header runs every test on it. Each test stores a result
//! byte in RAM: `$01` passed, `n << 2 | 1` passed with alternate
//! behaviour `n`, `code << 2 | 2` failed with error `code` (listed in
//! the ROM's README; codes after 9 are the letters A, B, ...), `$FF`
//! marked to be skipped.
//!
//! Every test's current result is pinned exactly: a pass, an exact
//! alternate success code, a known failure with its result byte, or a
//! skip for a test that stops the emulated CPU or the page. A test whose
//! result changes fails, so a fix must update its expectation.

// Only `data_dir` and `skip` of the shared blargg helpers are used here.
#[allow(dead_code)]
mod blargg;

use std::fs;
use std::time::Instant;

use blargg::{data_dir, skip};
use nes_core::{CpuRevision, Nes, buttons};

/// Frames to wait for the menu and for a page to finish.
const MAX_FRAMES: u32 = 1200;
/// `Debug_EC` once AccuracyCoin's menu is drawn and NMIs are on.
const MENU_READY: u8 = 0x0A;
/// `menuTabXPos`, the selected menu page.
const MENU_TAB: u16 = 0x14;
/// `menuCursorYPos`: the highlighted test, `$FF` for the page header.
const MENU_CURSOR: u16 = 0x16;
/// Result byte of a test marked to be skipped (B on the test).
const SKIPPED: u8 = 0xFF;

/// Expected outcome of one AccuracyCoin test.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Expect {
    /// `$01`, or a pass with an alternate behaviour (`n << 2 | 1`).
    Pass,
    /// This exact result byte, a known failure (`code << 2 | 2`).
    /// No test that runs fails today; kept for the next known failure.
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
type Test = (&'static str, u16, Expect);

/// One AccuracyCoin menu page: its index in `TableTable` (the number
/// of Right taps from the first page; the README numbers pages from 1)
/// and its tests in menu order.
struct Page {
    name: &'static str,
    index: u8,
    tests: &'static [Test],
}

/// "CPU Behavior", with "Open Bus": a `$4015` read leaves the data
/// bus alone (error 7) and its bit 5 is open bus (error 9).
const CPU_PAGE: Page = Page {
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

/// "APU Registers and DMA tests" (the reasons quote the ROM's README).
const DMA_PAGE: Page = Page {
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
const APU_PAGE: Page = Page {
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

/// "CPU Behavior 2" (`Suite_CPUBehavior2`), with "Internal Data Bus"
/// (the reasons quote the ROM's README).
const CPU2_PAGE: Page = Page {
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
/// test on it); returns each test's result byte and the frames the
/// page took.
fn run_page(rom: &[u8], page: &Page, revision: CpuRevision) -> Result<(Vec<u8>, u32), String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    nes.set_cpu_revision(revision);
    let mut waited = 0;
    while nes.bus.peek(0xEC) < MENU_READY {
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
    let tab = nes.bus.peek(MENU_TAB);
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
        let cursor = nes.bus.peek(MENU_CURSOR);
        if nes.bus.peek(addr) != SKIPPED || cursor != 0xFF {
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
    for frame in 0..MAX_FRAMES {
        // 0: not run yet, 3: running.
        if results(&nes).iter().all(|r| !matches!(r, 0 | 3)) {
            return Ok((results(&nes), frame));
        }
        run_frames(&mut nes, 1).map_err(|e| {
            format!(
                "{e} at PC {:04X}, results {:02X?}",
                nes.cpu.pc,
                results(&nes)
            )
        })?;
    }
    Err(format!("unfinished: {:02X?}", results(&nes)))
}

/// Runs one AccuracyCoin page on the default CPU revision (an early
/// RP2A03G) and checks every result.
fn check_page(page: &Page) {
    check_page_on(page, CpuRevision::EarlyG, &[]);
}

/// [`check_page`] on CPU `revision`, with the expected outcomes in
/// `changed` (by test name) replacing the page's.
fn check_page_on(page: &Page, revision: CpuRevision, changed: &[(&str, Expect)]) {
    let path = data_dir("accuracycoin").join("AccuracyCoin.nes");
    if !path.is_file() {
        skip(&format!(
            "skipping AccuracyCoin: {} not found (run scripts/fetch-nes-testdata.sh accuracycoin)",
            path.display()
        ));
        return;
    }
    let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let start = Instant::now();
    let (results, frames) = run_page(&rom, page, revision).unwrap();
    eprintln!(
        "AccuracyCoin {}: {frames} frames after A, {:.2?}",
        page.name,
        start.elapsed()
    );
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
            Expect::Skip => result == SKIPPED,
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

/// "CPU Behavior": ROM writes, RAM mirroring, PC wraparound, flags,
/// dummy reads and writes, open bus and NOPs.
#[test]
fn accuracycoin_cpu_tests() {
    check_page(&CPU_PAGE);
}

/// "APU Registers and DMA tests".
#[test]
fn accuracycoin_dma_tests() {
    check_page(&DMA_PAGE);
}

/// The DMA page on a late RP2A03G or RP2A03H CPU: only "Implicit DMA
/// Abort" changes, to `$05`, success code 1, "Implicit Abort Behavior
/// 1" (the extra reload DMA of a mid-1990 or later CPU).
#[test]
fn accuracycoin_dma_tests_late_cpu() {
    check_page_on(
        &DMA_PAGE,
        CpuRevision::LateGOrH,
        &[("Implicit DMA Abort", Expect::Exact(0x05))],
    );
}

/// "APU Tests": length counter, frame counter IRQ and step timing,
/// DMC, register activation and controllers.
#[test]
fn accuracycoin_apu_tests() {
    check_page(&APU_PAGE);
}

/// "CPU Behavior 2": instruction timing, dummy reads, `JSR`, the
/// internal data bus and DMC DMA timing.
#[test]
fn accuracycoin_cpu2_tests() {
    check_page(&CPU2_PAGE);
}
