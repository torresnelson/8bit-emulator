//! Shared runner for blargg's NES test ROMs that report through PRG
//! RAM, used by `interrupt_test.rs`, `dmc_dma_test.rs` and
//! `accuracycoin.rs`.
//!
//! `$6001-$6003` hold `DE B0 61` once the result is valid, `$6000` is
//! `$80` while running and the result code when done (0 = passed), and
//! `$6004` holds a NUL-terminated message.

use std::fs;
use std::path::PathBuf;

use nes_core::Nes;

/// Frames to wait before giving up on a ROM.
const MAX_FRAMES: u32 = 3000;

pub fn data_dir(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../testdata")
        .join(name)
}

/// Runs a blargg ROM until it reports; returns the result code and text.
pub fn run(rom: &[u8]) -> Result<(u8, String), String> {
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
    Err(format!(
        "no result after {MAX_FRAMES} frames; screen:\n{}",
        screen_text(&nes)
    ))
}

/// The text on the first nametable, one line per row with trailing
/// blanks trimmed (blargg's font maps tile numbers to ASCII).
pub fn screen_text(nes: &Nes) -> String {
    let mut lines: Vec<String> = (0..30u16)
        .map(|row| {
            let line: String = (0..32u16)
                .map(|col| {
                    let tile = nes
                        .bus
                        .ppu
                        .vram_read(0x2000 + row * 32 + col, &nes.bus.cartridge);
                    if (0x20..0x7F).contains(&tile) {
                        char::from(tile)
                    } else {
                        ' '
                    }
                })
                .collect();
            line.trim_end().to_string()
        })
        .collect();
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Reports missing test data: prints `msg` and lets the caller skip, or
/// fails the test when `REQUIRE_TESTDATA=1` (set by the CI suite job,
/// which fetches the data first).
pub fn skip(msg: &str) {
    let required = std::env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
}

/// Expected outcome of one ROM: `None` to pass, or the result code and
/// the whole text the ROM printed (a failure, or a passing ROM whose
/// text, such as a CRC, must match too).
pub type Expected<'a> = (&'a str, Option<(u8, &'a str)>);

/// Runs every ROM of `suite` (fetched by `fetch-nes-testdata.sh
/// <target>`) and compares it with `expected`.
pub fn run_suite(suite: &str, target: &str, expected: &[Expected]) {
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
