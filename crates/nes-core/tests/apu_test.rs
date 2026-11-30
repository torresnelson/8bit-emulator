//! Runs blargg's `apu_test` single ROMs (from the christopherpow
//! nes-test-roms collection, `apu_test/rom_singles/*.nes`).
//!
//! Data (not committed): `testdata/apu_test/*.nes`, fetched by
//! `scripts/fetch-apu-testdata.sh`. When it is missing the test prints a
//! skip message and passes.
//!
//! The ROMs report through PRG RAM: once `$6001-$6003` hold the signature
//! `DE B0 61`, `$6000` is `$80` while running, `$81` when they want the
//! reset button pressed, and the result code otherwise (0 = passed); a
//! zero-terminated message follows at `$6004`.
//!
//! Every ROM in [`EXPECTED_PASS`] must pass; the others are run and
//! reported (`--nocapture`) but not required.

use std::fs;
use std::path::PathBuf;

use nes_core::Nes;

/// ROMs this emulator passes.
const EXPECTED_PASS: &[&str] = &[
    "1-len_ctr",
    "2-len_table",
    "3-irq_flag",
    "4-jitter",
    "5-len_timing",
    "6-irq_flag_timing",
    "7-dmc_basics",
    "8-dmc_rates",
];
const ALL: &[&str] = EXPECTED_PASS;
/// Upper bound per ROM; each finishes in well under 10 emulated seconds.
const MAX_FRAMES: u32 = 60 * 20;
/// Frames to wait before pressing reset when a ROM asks for it.
const RESET_DELAY_FRAMES: u32 = 10;

enum Outcome {
    Passed,
    Failed(u8, String),
    Timeout,
    CpuError(String),
}

fn message(nes: &Nes) -> String {
    let mut text = String::new();
    for addr in 0x6004..0x7FFF {
        match nes.bus.peek(addr) {
            0 => break,
            b => text.push(char::from(b)),
        }
    }
    text.trim().replace('\n', " | ")
}

fn run(rom: &[u8]) -> Outcome {
    let mut nes = Nes::from_ines(rom).expect("apu_test ROMs are NROM");
    nes.set_audio_sample_rate(0.0);
    let mut reset_at = None;
    for frame in 0..MAX_FRAMES {
        if let Err(e) = nes.run_frame() {
            return Outcome::CpuError(e.to_string());
        }
        let signature = [
            nes.bus.peek(0x6001),
            nes.bus.peek(0x6002),
            nes.bus.peek(0x6003),
        ];
        if signature != [0xDE, 0xB0, 0x61] {
            continue;
        }
        match nes.bus.peek(0x6000) {
            0x80 => {}
            0x81 => match reset_at {
                None => reset_at = Some(frame + RESET_DELAY_FRAMES),
                Some(at) if frame >= at => {
                    nes.reset();
                    reset_at = None;
                }
                Some(_) => {}
            },
            0 => return Outcome::Passed,
            code => return Outcome::Failed(code, message(&nes)),
        }
    }
    Outcome::Timeout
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
fn blargg_apu_test() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apu_test");
    if !dir.is_dir() {
        skip(&format!(
            "skipping apu_test: {} not found (run scripts/fetch-nes-testdata.sh apu_test)",
            dir.display()
        ));
        return;
    }
    let mut unexpected = Vec::new();
    for name in ALL {
        let path = dir.join(format!("{name}.nes"));
        let Ok(rom) = fs::read(&path) else {
            eprintln!("{name}: missing, skipped");
            continue;
        };
        let outcome = run(&rom);
        let passed = matches!(outcome, Outcome::Passed);
        match outcome {
            Outcome::Passed => eprintln!("{name}: passed"),
            Outcome::Failed(code, text) => eprintln!("{name}: failed #{code}: {text}"),
            Outcome::Timeout => eprintln!("{name}: no result after {MAX_FRAMES} frames"),
            Outcome::CpuError(e) => eprintln!("{name}: {e}"),
        }
        if !passed && EXPECTED_PASS.contains(name) {
            unexpected.push(*name);
        }
    }
    assert!(unexpected.is_empty(), "expected to pass: {unexpected:?}");
}
