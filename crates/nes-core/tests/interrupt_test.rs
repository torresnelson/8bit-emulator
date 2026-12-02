//! blargg's `cpu_interrupts_v2` and `ppu_vbl_nmi` runners (CPU
//! interrupt polling, NMI and vblank timing).
//!
//! Data (not committed, see README): the single ROMs from
//! christopherpow/nes-test-roms, `cpu_interrupts_v2/rom_singles/` and
//! `ppu_vbl_nmi/rom_singles/`, in `testdata/cpu_interrupts_v2/` and
//! `testdata/ppu_vbl_nmi/` at the workspace root
//! (`scripts/fetch-nes-testdata.sh cpu_interrupts ppu_vbl_nmi`). When a
//! folder is missing its test prints a skip message and passes, unless
//! `REQUIRE_TESTDATA=1`.
//!
//! The ROMs report through PRG RAM like `mmc3_test_2`: `$6001-$6003`
//! hold `DE B0 61` once the result is valid, `$6000` is `$80` while
//! running and the result code when done (0 = passed), and `$6004`
//! holds a NUL-terminated message.
//!
//! Each test keeps the expected outcome of every ROM (pass, or the
//! exact failure code and text) and fails if any ROM differs, so an
//! expected failure that starts passing must be moved to the pass list.
//! Status: the CPU still polls interrupts between instructions, so
//! `cpu_interrupts_v2` passes 0 / 5 and `ppu_vbl_nmi` 3 / 10 (01, 03
//! and 09); the other ROMs are recorded as expected failures.

use std::fs;
use std::path::PathBuf;

use nes_core::Nes;

/// Frames to wait before giving up on a ROM.
const MAX_FRAMES: u32 = 3000;

fn data_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(name)
}

/// Runs a blargg ROM until it reports; returns the result code and text.
fn run(rom: &[u8]) -> Result<(u8, String), String> {
    let mut nes = Nes::from_ines(rom).map_err(|e| e.to_string())?;
    for frame in 0..MAX_FRAMES {
        nes.run_frame().map_err(|e| format!("frame {frame}: {e}"))?;
        let signed = [0x6001, 0x6002, 0x6003].map(|a| nes.bus.peek(a)) == [0xDE, 0xB0, 0x61];
        if !signed {
            continue;
        }
        let code = nes.bus.peek(0x6000);
        if code < 0x80 {
            let text: Vec<u8> = (0x6004u16..0x7FFF)
                .map(|a| nes.bus.peek(a))
                .take_while(|&b| b != 0)
                .collect();
            return Ok((code, String::from_utf8_lossy(&text).trim().to_string()));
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

/// Expected outcome of one ROM: `None` to pass, or the failure code and
/// the whole text the ROM printed.
type Expected<'a> = (&'a str, Option<(u8, &'a str)>);

/// Runs every ROM of `suite` and compares it with `expected`.
fn run_suite(suite: &str, target: &str, expected: &[Expected]) {
    let dir = data_dir(suite);
    if !dir.is_dir() {
        skip(&format!(
            "skipping {suite}: {} not found (run scripts/fetch-nes-testdata.sh {target})",
            dir.display()
        ));
        return;
    }
    let mut failures = Vec::new();
    for &(name, expect) in expected {
        let path = dir.join(format!("{name}.nes"));
        let rom = fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let outcome = run(&rom);
        eprintln!("{name}: {outcome:?}");
        let ok = match (&outcome, expect) {
            (Ok((0, _)), None) => true,
            (Ok((code, text)), Some((want_code, want_text))) => {
                *code == want_code && text == want_text
            }
            _ => false,
        };
        if !ok {
            failures.push(format!("{name}: {outcome:?} (expected {expect:?})"));
        }
    }
    assert!(failures.is_empty(), "{suite}:\n{}", failures.join("\n"));
}

#[test]
fn cpu_interrupts_v2() {
    run_suite(
        "cpu_interrupts_v2",
        "cpu_interrupts",
        &[
            (
                "1-cli_latency",
                Some((
                    4,
                    "Exactly one instruction after CLI should execute before IRQ is taken\n\n1-cli_latency\n\nFailed #4",
                )),
            ),
            (
                "2-nmi_and_brk",
                Some((
                    1,
                    "NMI BRK 00\n27  36  00 \n27  36  00 \n27  36  00 \n26  36  00 \n26  36  00 \n26  36  00 \n26  36  00 \n26  36  00 \n26  36  00 \n26  36  00 \n\n24A85CA6\n2-nmi_and_brk\n\nFailed",
                )),
            ),
            (
                "3-nmi_and_irq",
                Some((
                    1,
                    "NMI BRK\n23  00 \n23  00 \n21  00 \n21  00 \n20  00 \n20  00 \n24  20 \n24  20 \n24  20 \n24  20 \n24  20 \n24  20 \n\nC8300862\n3-nmi_and_irq\n\nFailed",
                )),
            ),
            (
                "4-irq_and_dma",
                Some((
                    1,
                    "0 +0\n1 +1\n1 +2\n2 +3\n2 +4\n4 +5\n4 +6\n7 +7\n7 +8\n7 +9\n7 +10\n7 +11\n7 +12\n7 +13\n...\n7 +524\n7 +525\n9 +526\n9 +527\n\nA658BE48\n4-irq_and_dma\n\nFailed",
                )),
            ),
            (
                "5-branch_delays_irq",
                Some((
                    1,
                    "test_jmp\nT+ CK PC\n00 02 04 \n01 01 04 \n02 03 07 \n03 02 07 \n04 01 07 \n05 02 08 \n06 01 08 \n07 03 08 \n08 02 08 \n09 01 08 \n\ntest_branch_not_taken\nT+ CK PC\n00 02 04 \n01 01 04 \n02 02 06 \n03 01 06 \n04 02 07 \n05 01 07 \n06 04 0A \n07 03 0A \n08 02 0A \n09 01 0A \n\ntest_branch_taken_pagecross\nT+ CK PC\n00 02 0D \n01 01 0D \n02 04 00 \n03 03 00 \n04 02 00 \n05 01 00 \n06 04 03 \n07 03 03 \n08 02 03 \n09 01 03 \n\ntest_branch_taken\nT+ CK PC\n00 02 04 \n01 01 04 \n02 03 07 \n03 02 07 \n04 01 07 \n05 04 0A \n06 03 0A \n07 02 0A \n08 01 0A \n09 03 0A \n\n\nCA0FBC6A\n5-branch_delays_irq\n\nFailed",
                )),
            ),
        ],
    );
}

#[test]
fn ppu_vbl_nmi() {
    run_suite(
        "ppu_vbl_nmi",
        "ppu_vbl_nmi",
        &[
            ("01-vbl_basics", None),
            (
                "02-vbl_set_time",
                Some((
                    1,
                    "T+ 1 2\n00 - V\n01 - V\n02 - V\n03 - V\n04 - V\n05 V -\n06 V -\n07 V -\n08 V -\n\n4103C340\n02-vbl_set_time\n\nFailed",
                )),
            ),
            ("03-vbl_clear_time", None),
            (
                "04-nmi_control",
                Some((
                    11,
                    "Immediate occurence should be after NEXT instruction\n\n04-nmi_control\n\nFailed #11",
                )),
            ),
            (
                "05-nmi_timing",
                Some((
                    1,
                    "00 3\n01 3\n02 3\n03 3\n04 2\n05 2\n06 2\n07 2\n08 2\n09 2\n\n1B41CAA0\n05-nmi_timing\n\nFailed",
                )),
            ),
            (
                "06-suppression",
                Some((
                    1,
                    "00 - N\n01 - N\n02 - N\n03 - N\n04 - N\n05 V N\n06 V N\n07 V N\n08 V N\n09 V N\n\n3FE15516\n06-suppression\n\nFailed",
                )),
            ),
            (
                "07-nmi_on_timing",
                Some((
                    1,
                    "00 N\n01 N\n02 N\n03 N\n04 N\n05 N\n06 -\n07 -\n08 -\n\n2B1F5269\n07-nmi_on_timing\n\nFailed",
                )),
            ),
            (
                "08-nmi_off_timing",
                Some((
                    1,
                    "03 -\n04 -\n05 N\n06 N\n07 N\n08 N\n09 N\n0A N\n0B N\n0C N\n\n4CC88927\n08-nmi_off_timing\n\nFailed",
                )),
            ),
            ("09-even_odd_frames", None),
            (
                "10-even_odd_timing",
                Some((
                    3,
                    "08 07 \nClock is skipped too late, relative to enabling BG\n\n10-even_odd_timing\n\nFailed #3",
                )),
            ),
        ],
    );
}
