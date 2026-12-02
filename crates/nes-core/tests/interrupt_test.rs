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
//! Status: `cpu_interrupts_v2` passes 5 / 5 and `ppu_vbl_nmi` 7 / 10.
//! 02 and 06 (row 04) need a `$2002` read one PPU dot before vblank
//! to suppress the flag and NMI, and 10 needs PPU register writes to
//! land later in the CPU cycle than reads: PPU timing, not CPU.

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
            ("1-cli_latency", None),
            ("2-nmi_and_brk", None),
            ("3-nmi_and_irq", None),
            ("4-irq_and_dma", None),
            ("5-branch_delays_irq", None),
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
            ("04-nmi_control", None),
            ("05-nmi_timing", None),
            (
                "06-suppression",
                Some((
                    1,
                    "00 - N\n01 - N\n02 - N\n03 - N\n04 - N\n05 V -\n06 V -\n07 V N\n08 V N\n09 V N\n\nB6085CF5\n06-suppression\n\nFailed",
                )),
            ),
            ("07-nmi_on_timing", None),
            ("08-nmi_off_timing", None),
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
