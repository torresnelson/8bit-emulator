//! 100thCoin's AccuracyCoin runner: every menu page of the ROM.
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

/// Frames to wait for the menu and for a page to finish. The slowest
/// page, "PPU VBlank Timing", takes about 1430 frames: its tests sync
/// the CPU to vblank anew for each of their 7 or 14 runs.
const MAX_FRAMES: u32 = 3000;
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

/// "Addressing mode wraparound" (`Suite_CPUInstructions`).
const ADDRESSING_PAGE: Page = Page {
    name: "Addressing mode wraparound",
    index: 1,
    tests: &[
        ("Absolute Indexed", 0x46E, Expect::Pass),
        ("Zero Page Indexed", 0x46F, Expect::Pass),
        ("Indirect", 0x470, Expect::Pass),
        ("Indirect, X", 0x471, Expect::Pass),
        ("Indirect, Y", 0x472, Expect::Pass),
        ("Relative", 0x473, Expect::Pass),
    ],
};

/// "Unofficial Instructions: SLO".
const SLO_PAGE: Page = Page {
    name: "Unofficial Instructions: SLO",
    index: 2,
    tests: &[
        ("$03 SLO (ind,X)", 0x409, Expect::Pass),
        ("$07 SLO zp", 0x40A, Expect::Pass),
        ("$0F SLO abs", 0x40B, Expect::Pass),
        ("$13 SLO (ind),Y", 0x40C, Expect::Pass),
        ("$17 SLO zp,X", 0x40D, Expect::Pass),
        ("$1B SLO abs,Y", 0x40E, Expect::Pass),
        ("$1F SLO abs,X", 0x40F, Expect::Pass),
    ],
};

/// "Unofficial Instructions: RLA".
const RLA_PAGE: Page = Page {
    name: "Unofficial Instructions: RLA",
    index: 3,
    tests: &[
        ("$23 RLA (ind,X)", 0x419, Expect::Pass),
        ("$27 RLA zp", 0x41A, Expect::Pass),
        ("$2F RLA abs", 0x41B, Expect::Pass),
        ("$33 RLA (ind),Y", 0x41C, Expect::Pass),
        ("$37 RLA zp,X", 0x41D, Expect::Pass),
        ("$3B RLA abs,Y", 0x41E, Expect::Pass),
        ("$3F RLA abs,X", 0x41F, Expect::Pass),
    ],
};

/// "Unofficial Instructions: SRE" (`$47` reports at `$47F`: the ROM
/// needs `$421` to stay `$00`).
const SRE_PAGE: Page = Page {
    name: "Unofficial Instructions: SRE",
    index: 4,
    tests: &[
        ("$43 SRE (ind,X)", 0x420, Expect::Pass),
        ("$47 SRE zp", 0x47F, Expect::Pass),
        ("$4F SRE abs", 0x422, Expect::Pass),
        ("$53 SRE (ind),Y", 0x423, Expect::Pass),
        ("$57 SRE zp,X", 0x424, Expect::Pass),
        ("$5B SRE abs,Y", 0x425, Expect::Pass),
        ("$5F SRE abs,X", 0x426, Expect::Pass),
    ],
};

/// "Unofficial Instructions: RRA".
const RRA_PAGE: Page = Page {
    name: "Unofficial Instructions: RRA",
    index: 5,
    tests: &[
        ("$63 RRA (ind,X)", 0x427, Expect::Pass),
        ("$67 RRA zp", 0x428, Expect::Pass),
        ("$6F RRA abs", 0x429, Expect::Pass),
        ("$73 RRA (ind),Y", 0x42A, Expect::Pass),
        ("$77 RRA zp,X", 0x42B, Expect::Pass),
        ("$7B RRA abs,Y", 0x42C, Expect::Pass),
        ("$7F RRA abs,X", 0x42D, Expect::Pass),
    ],
};

/// "Unofficial Instructions: *AX" (SAX and LAX).
const AX_PAGE: Page = Page {
    name: "Unofficial Instructions: *AX",
    index: 6,
    tests: &[
        ("$83 SAX (ind,X)", 0x42E, Expect::Pass),
        ("$87 SAX zp", 0x42F, Expect::Pass),
        ("$8F SAX abs", 0x430, Expect::Pass),
        ("$97 SAX zp,Y", 0x431, Expect::Pass),
        ("$A3 LAX (ind,X)", 0x432, Expect::Pass),
        ("$A7 LAX zp", 0x433, Expect::Pass),
        ("$AF LAX abs", 0x434, Expect::Pass),
        ("$B3 LAX (ind),Y", 0x435, Expect::Pass),
        ("$B7 LAX zp,Y", 0x436, Expect::Pass),
        ("$BF LAX abs,Y", 0x437, Expect::Pass),
    ],
};

/// "Unofficial Instructions: DCP".
const DCP_PAGE: Page = Page {
    name: "Unofficial Instructions: DCP",
    index: 7,
    tests: &[
        ("$C3 DCP (ind,X)", 0x438, Expect::Pass),
        ("$C7 DCP zp", 0x439, Expect::Pass),
        ("$CF DCP abs", 0x43A, Expect::Pass),
        ("$D3 DCP (ind),Y", 0x43B, Expect::Pass),
        ("$D7 DCP zp,X", 0x43C, Expect::Pass),
        ("$DB DCP abs,Y", 0x43D, Expect::Pass),
        ("$DF DCP abs,X", 0x43E, Expect::Pass),
    ],
};

/// "Unofficial Instructions: ISC".
const ISC_PAGE: Page = Page {
    name: "Unofficial Instructions: ISC",
    index: 8,
    tests: &[
        ("$E3 ISC (ind,X)", 0x43F, Expect::Pass),
        ("$E7 ISC zp", 0x440, Expect::Pass),
        ("$EF ISC abs", 0x441, Expect::Pass),
        ("$F3 ISC (ind),Y", 0x442, Expect::Pass),
        ("$F7 ISC zp,X", 0x443, Expect::Pass),
        ("$FB ISC abs,Y", 0x444, Expect::Pass),
        ("$FF ISC abs,X", 0x445, Expect::Pass),
    ],
};

/// "Unofficial Instructions: SH*" (SHA, SHS, SHY, SHX and LAE).
const SH_PAGE: Page = Page {
    name: "Unofficial Instructions: SH*",
    index: 9,
    tests: &[
        // The four store tests fail with error 7: "If the RDY line goes
        // low 2 cycles before the write cycle, the target address of
        // the instruction was not correct." (a DMA halting the CPU
        // there).
        ("$93 SHA (ind),Y", 0x446, Expect::Fail(0x1E)),
        ("$9F SHA abs,Y", 0x447, Expect::Fail(0x1E)),
        ("$9B SHS abs,Y", 0x448, Expect::Fail(0x1E)),
        ("$9C SHY abs,X", 0x449, Expect::Fail(0x1E)),
        ("$9E SHX abs,Y", 0x44A, Expect::Fail(0x1E)),
        ("$BB LAE abs,Y", 0x44B, Expect::Pass),
    ],
};

/// "Unofficial Immediates".
const IMMEDIATES_PAGE: Page = Page {
    name: "Unofficial Immediates",
    index: 10,
    tests: &[
        ("$0B ANC #imm", 0x410, Expect::Pass),
        ("$2B ANC #imm", 0x411, Expect::Pass),
        ("$4B ASR #imm", 0x412, Expect::Pass),
        ("$6B ARR #imm", 0x413, Expect::Pass),
        ("$8B ANE #imm", 0x414, Expect::Pass),
        ("$AB LXA #imm", 0x415, Expect::Pass),
        ("$CB AXS #imm", 0x416, Expect::Pass),
        ("$EB SBC #imm", 0x417, Expect::Pass),
    ],
};

/// "CPU Interrupts".
const INTERRUPTS_PAGE: Page = Page {
    name: "CPU Interrupts",
    index: 11,
    tests: &[
        // Error A: "Branch instructions should not poll for interrupts
        // before cycle 3."
        ("Interrupt flag latency", 0x461, Expect::Fail(0x2A)),
        ("NMI Overlap BRK", 0x462, Expect::Pass),
        ("NMI Overlap IRQ", 0x463, Expect::Pass),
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

/// "Power On State": five "DRAW" tests that only print what the ROM
/// recorded at power-on and test nothing. They share the result
/// address `$3FF`, which the ROM leaves out of its result table, so
/// each entry reads the last one's `$01`.
const POWER_ON_PAGE: Page = Page {
    name: "Power On State",
    index: 15,
    tests: &[
        ("PPU Reset Flag", 0x3FF, Expect::Exact(0x01)),
        ("CPU RAM", 0x3FF, Expect::Exact(0x01)),
        ("CPU Registers", 0x3FF, Expect::Exact(0x01)),
        ("PPU RAM", 0x3FF, Expect::Exact(0x01)),
        ("Palette RAM", 0x3FF, Expect::Exact(0x01)),
    ],
};

/// "PPU Behavior" (the reasons quote the ROM's README).
const PPU_PAGE: Page = Page {
    name: "PPU Behavior",
    index: 16,
    tests: &[
        ("CHR ROM is not writable", 0x485, Expect::Pass),
        ("PPU Register Mirroring", 0x404, Expect::Pass),
        // Error 5: "The PPU IO bus value should decay before 1 second
        // passes."
        ("PPU Register Open Bus", 0x44E, Expect::Fail(0x16)),
        // `$41`, success code G: "The Picture Processing Unit behaved
        // like revision G or earlier."
        ("PPU Read Buffer", 0x476, Expect::Exact(0x41)),
        // Error 6: "With "Greyscale Mode" enabled, the lower four bits
        // of the value read should all be zero."
        ("Palette RAM Quirks", 0x47E, Expect::Fail(0x1A)),
    ],
};

/// "PPU VBlank Timing" (`Suite_PPUTiming`), the slowest page (about
/// 1430 frames).
const PPU_VBLANK_PAGE: Page = Page {
    name: "PPU VBlank Timing",
    index: 17,
    tests: &[
        ("VBlank beginning", 0x450, Expect::Pass),
        ("VBlank end", 0x451, Expect::Pass),
        ("NMI Control", 0x452, Expect::Pass),
        ("NMI Timing", 0x453, Expect::Pass),
        ("NMI Suppression", 0x454, Expect::Pass),
        ("NMI at VBlank end", 0x455, Expect::Pass),
        ("NMI disabled at VBlank", 0x456, Expect::Pass),
    ],
};

/// "Sprite Evaluation" (`Suite_SpriteZeroHits`; the reasons quote the
/// ROM's README).
const SPRITE_PAGE: Page = Page {
    name: "Sprite Evaluation",
    index: 18,
    tests: &[
        ("Sprite overflow behavior", 0x459, Expect::Pass),
        ("Sprite 0 Hit behavior", 0x457, Expect::Pass),
        // Error 1: "The flags were not cleared on the correct ppu
        // cycle."
        ("$2002 flag timing", 0x48D, Expect::Fail(0x06)),
        // Error 4: "Writing to $2000 to disable 16 pixel tall sprites
        // at the beginning of HBlank should properly prevent an
        // otherwise in-range 16 pixel tall sprite from extending into
        // the current scanline."
        ("Suddenly Resize Sprite", 0x489, Expect::Fail(0x12)),
        ("Misaligned OAM DMA", 0x494, Expect::Pass),
        // Error 2: "The first processed sprite of a scanline should be
        // treated as "sprite zero"."
        ("Arbitrary Sprite zero", 0x458, Expect::Fail(0x0A)),
        // Error 1: "Misaligned OAM should be able to trigger a sprite
        // zero hit."
        ("Misaligned OAM behavior", 0x45A, Expect::Fail(0x06)),
        // Error 2: "OAM Corruption should "corrupt" a row in OAM by
        // copying the 8 values from row 0 to another row."
        ("OAM Corruption", 0x47B, Expect::Fail(0x0A)),
    ],
};

/// "PPU Misc." (the reasons quote the ROM's README).
const PPU_MISC_PAGE: Page = Page {
    name: "PPU Misc.",
    index: 19,
    tests: &[
        ("t Register Quirks", 0x482, Expect::Pass),
        // Error 4: "Reads from $2004 during PPU cycles 1 to 64 of a
        // visible scanline (with rendering enabled) should always read
        // $FF."
        ("Address $2004 behavior", 0x45B, Expect::Fail(0x12)),
        ("INC $4014", 0x480, Expect::Pass),
        ("Rendering Flag Behavior", 0x486, Expect::Pass),
        // Error 2: "Reading from $2007 while rendering is enabled
        // should result in a vertical increment of v."
        ("$2007 read w/ rendering", 0x48A, Expect::Fail(0x0A)),
        // Error 2: "Reading from $2004 (with rendering enabled) should
        // read from the "OAM Buffer" used during OAM Evaluation." (the
        // case where OAMADDR overflows).
        ("$2004 Stress Test", 0x48C, Expect::Fail(0x0A)),
        // Error 2: "Reading from $2007 should set up the PPU Read
        // Buffer two ppu cycles after the CPU Read ends", from the
        // background or sprite fetch of that cycle while rendering.
        ("$2007 Stress Test", 0x48E, Expect::Fail(0x0A)),
    ],
};

/// "Advanced Background Evaluation" (the reasons quote the ROM's
/// README).
const BG_EVAL_PAGE: Page = Page {
    name: "Advanced Background Evaluation",
    index: 20,
    tests: &[
        ("Attributes As Tiles", 0x481, Expect::Pass),
        // Error 3: "The background shift registers should not be
        // clocked during H-Blank or F-Blank."
        ("Stale BG Shift Registers", 0x483, Expect::Fail(0x0E)),
        // Error 2: "Background shift registers should bring in a 1
        // into bit 0 when shifted."
        ("BG Serial In", 0x487, Expect::Fail(0x0A)),
        // Error 2: "A well timed read from $2007 should be able to
        // affect the PPU Address Bus during the background read
        // cadence, reading a bit plane from an unintended address."
        ("ALE + Read", 0x491, Expect::Fail(0x0A)),
        // Error 2: "A well timed to $2006 should be able to affect the
        // PPU Address Bus during the background read cadence,
        // performing a nametable fetch from an unintended address."
        ("Hybrid Addresses", 0x492, Expect::Fail(0x0A)),
    ],
};

/// "Advanced Sprite Evaluation" (the reasons quote the ROM's README).
const SPRITE_EVAL_PAGE: Page = Page {
    name: "Advanced Sprite Evaluation",
    index: 21,
    tests: &[
        // Error 2: "A sprite should be able to be drawn at Y=0 via the
        // pre-render scanline's sprite fetch with stale secondary OAM
        // data."
        ("Sprites On Scanline 0", 0x484, Expect::Fail(0x0A)),
        // Error 3: "The sprite shift registers should not be clocked
        // during F-Blank or H-Blank."
        ("Stale Sprite Shift Regs", 0x48F, Expect::Fail(0x0E)),
        // Error 2: "If the "OAM2 Overflowed Flag" is raised, the OAM2
        // Address cannot be incremented."
        ("Frozen OAM2 Increment", 0x493, Expect::Fail(0x0A)),
        // Error 3: "If rendering is disabled temporarily during sprite
        // fetch and quickly re-enabled, then the OAM2 Address did not
        // increment while rendering was disabled", so a `$2004` read
        // on dots 321-340 reads another OAM2 address.
        ("Misaligned OAM2 Address", 0x495, Expect::Fail(0x0E)),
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

/// "Addressing mode wraparound": page and zero-page wraps of every
/// addressing mode.
#[test]
fn accuracycoin_addressing_tests() {
    check_page(&ADDRESSING_PAGE);
}

/// "Unofficial Instructions: SLO".
#[test]
fn accuracycoin_slo_tests() {
    check_page(&SLO_PAGE);
}

/// "Unofficial Instructions: RLA".
#[test]
fn accuracycoin_rla_tests() {
    check_page(&RLA_PAGE);
}

/// "Unofficial Instructions: SRE".
#[test]
fn accuracycoin_sre_tests() {
    check_page(&SRE_PAGE);
}

/// "Unofficial Instructions: RRA".
#[test]
fn accuracycoin_rra_tests() {
    check_page(&RRA_PAGE);
}

/// "Unofficial Instructions: *AX" (SAX and LAX).
#[test]
fn accuracycoin_ax_tests() {
    check_page(&AX_PAGE);
}

/// "Unofficial Instructions: DCP".
#[test]
fn accuracycoin_dcp_tests() {
    check_page(&DCP_PAGE);
}

/// "Unofficial Instructions: ISC".
#[test]
fn accuracycoin_isc_tests() {
    check_page(&ISC_PAGE);
}

/// "Unofficial Instructions: SH*" (SHA, SHS, SHY, SHX and LAE).
#[test]
fn accuracycoin_sh_tests() {
    check_page(&SH_PAGE);
}

/// "Unofficial Immediates" (ANC, ASR, ARR, ANE, LXA, AXS, `$EB` SBC).
#[test]
fn accuracycoin_immediate_tests() {
    check_page(&IMMEDIATES_PAGE);
}

/// "CPU Interrupts": `I` flag latency and NMI hijacking BRK and IRQ.
#[test]
fn accuracycoin_interrupt_tests() {
    check_page(&INTERRUPTS_PAGE);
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

/// "Power On State": the "DRAW" tests.
#[test]
fn accuracycoin_power_on_tests() {
    check_page(&POWER_ON_PAGE);
}

/// "PPU Behavior": CHR ROM writes, register mirroring and open bus, the
/// read buffer and palette RAM.
#[test]
fn accuracycoin_ppu_tests() {
    check_page(&PPU_PAGE);
}

/// "PPU VBlank Timing": the vblank flag and NMI timing.
#[test]
fn accuracycoin_ppu_vblank_tests() {
    check_page(&PPU_VBLANK_PAGE);
}

/// "Sprite Evaluation": overflow, sprite 0 hit, OAM DMA and OAM.
#[test]
fn accuracycoin_sprite_tests() {
    check_page(&SPRITE_PAGE);
}

/// "PPU Misc.": `t`, `$2004`, `INC $4014`, rendering flags and the
/// `$2004` and `$2007` stress tests.
#[test]
fn accuracycoin_ppu_misc_tests() {
    check_page(&PPU_MISC_PAGE);
}

/// "Advanced Background Evaluation".
#[test]
fn accuracycoin_bg_eval_tests() {
    check_page(&BG_EVAL_PAGE);
}

/// "Advanced Sprite Evaluation".
#[test]
fn accuracycoin_sprite_eval_tests() {
    check_page(&SPRITE_EVAL_PAGE);
}
