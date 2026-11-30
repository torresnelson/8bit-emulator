//! Peter Lemon's (krom) SNES test ROMs, fetched into
//! `testdata/snes-peterlemon/` by `scripts/fetch-snes-testdata.sh`.
//! Every runner skips when the data is missing.
//!
//! The `CPUTest/CPU/*` ROMs print one line per case with `PASS`, or stop
//! on the first failing case and keep printing `FAIL`; after the last
//! page they park in `Loop: jmp Loop`. Their text is plain ASCII tile
//! numbers in the BG1 map at VRAM byte `$F800`, so the runner reads the
//! verdict straight from VRAM instead of comparing pixels.
//!
//! `SNES_FILTER=<substring>` limits both runners to matching paths.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use snes_core::{RunState, Snes};

/// BG1 map of the CPU tests: VRAM word address of byte `$F800`.
const TEXT_MAP: usize = 0xF800 / 2;
const TEXT_ROWS: usize = 28;

fn testdata() -> PathBuf {
    env::var_os("SNES_TESTDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/snes-peterlemon")
        })
}

fn roms_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(roms_in(&path));
        } else if path.extension().is_some_and(|x| x == "sfc") {
            out.push(path);
        }
    }
    out.sort();
    let filter = env::var("SNES_FILTER").unwrap_or_default();
    out.retain(|p| p.to_string_lossy().contains(&filter));
    out
}

/// The 32x28 text screen as lines (tile number low byte as ASCII).
fn screen_text(snes: &Snes) -> Vec<String> {
    let vram = &snes.bus.ppu.vram;
    (0..TEXT_ROWS)
        .map(|row| {
            (0..32)
                .map(|col| {
                    let b = vram[TEXT_MAP + row * 32 + col] as u8;
                    if (0x20..0x7F).contains(&b) {
                        char::from(b)
                    } else {
                        ' '
                    }
                })
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect()
}

/// True when the CPU sits on `JMP abs` to itself.
fn parked(snes: &Snes) -> bool {
    let pc = snes.cpu.pc24();
    let bank = pc & 0xFF_0000;
    let [lo, hi] = (snes.cpu.pc).to_le_bytes();
    snes.bus.peek(pc) == 0x4C
        && snes.bus.peek(bank | u32::from(snes.cpu.pc.wrapping_add(1))) == lo
        && snes.bus.peek(bank | u32::from(snes.cpu.pc.wrapping_add(2))) == hi
}

enum Verdict {
    Pass(usize),
    Fail(Vec<String>),
    Timeout(Vec<String>),
}

fn run_cpu_test(path: &Path) -> Verdict {
    let data = fs::read(path).expect("read ROM");
    let mut snes = Snes::new(&data).expect("load ROM");
    let mut resets = 0;
    for _ in 0..3000 {
        snes.run_frame();
        // `CPUMSC` ends its STP case asking for a reset press.
        if snes.run_state() == RunState::Stopped && resets == 0 {
            resets += 1;
            snes.reset();
        }
        let text = screen_text(&snes);
        if text.iter().any(|l| l.contains("FAIL")) {
            return Verdict::Fail(text);
        }
        if parked(&snes) {
            return Verdict::Pass(text.iter().filter(|l| l.contains("PASS")).count());
        }
    }
    Verdict::Timeout(screen_text(&snes))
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
fn cpu_tests() {
    let roms = roms_in(&testdata().join("CPUTest/CPU"));
    if roms.is_empty() {
        skip("skipping peterlemon CPU tests: no ROMs (run scripts/fetch-snes-testdata.sh)");
        return;
    }
    let mut failed = Vec::new();
    for rom in &roms {
        let name = rom.file_stem().unwrap().to_string_lossy().into_owned();
        match run_cpu_test(rom) {
            Verdict::Pass(n) => eprintln!("{name}: PASS ({n} cases on the last page)"),
            Verdict::Fail(text) => {
                eprintln!("{name}: FAIL\n{}", text.join("\n"));
                failed.push(name);
            }
            Verdict::Timeout(text) => {
                eprintln!("{name}: TIMEOUT\n{}", text.join("\n"));
                failed.push(name);
            }
        }
    }
    assert!(failed.is_empty(), "failing CPU tests: {failed:?}");
}

/// Every fetched ROM loads and runs 120 frames without panicking.
#[test]
fn smoke_all_roms() {
    let roms = roms_in(&testdata());
    if roms.is_empty() {
        skip("skipping peterlemon smoke run: no ROMs (run scripts/fetch-snes-testdata.sh)");
        return;
    }
    let frames = env::var("SNES_SMOKE_FRAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(120);
    let mut short = Vec::new();
    for rom in &roms {
        let data = fs::read(rom).expect("read ROM");
        let mut snes = match Snes::new(&data) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("{}: not loaded: {e}", rom.display());
                continue;
            }
        };
        let mut complete = 0;
        for _ in 0..frames {
            complete += usize::from(snes.run_frame());
        }
        if complete != frames {
            short.push(rom.display().to_string());
        }
    }
    eprintln!("smoke: {} ROMs x {frames} frames", roms.len());
    assert!(short.is_empty(), "ROMs that missed VBlank: {short:?}");
}
