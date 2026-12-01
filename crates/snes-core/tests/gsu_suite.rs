//! Peter Lemon's (krom) Super FX (GSU) test ROMs, fetched into
//! `testdata/snes-peterlemon/CHIP/GSU/` by
//! `scripts/fetch-snes-testdata.sh`. Every runner skips when the data
//! is missing (and fails instead under `REQUIRE_TESTDATA=1`).
//!
//! `GSUTest/*` run one GSU program per case (start with a write to
//! `R15`, wait for `SFR.GO` to clear, then read `Rn` and `SFR`) and
//! print `PASS` per case, or stop on the first failing case and keep
//! printing `FAIL`. The text sits in the BG1 map at VRAM byte `$F800`,
//! the same layout as the 65816 `CPUTest` ROMs; longer tests clear the
//! map between pages. When done the CPU parks on `BRA` to itself
//! (`Loop: bra Loop`, in WRAM for every test but `CACHEINJECT`, which
//! stays in ROM and runs its GSU program from the cache).
//!
//! The `2BPP`/`4BPP`/`8BPP` `PlotPixel`, `PlotLine` and `FillPoly`
//! demos draw once with the GSU into Game Pak RAM, then the CPU DMAs
//! the bitmap to VRAM every frame. They are checked by frame hash
//! (FNV-1a, as printed by the `snes-screenshot` example) after a fixed
//! number of frames.
//!
//! `SNES_FILTER=<substring>` limits the runners to matching paths.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use snes_core::Snes;

/// BG1 map of the test ROMs: VRAM word address of byte `$F800`.
const TEXT_MAP: usize = 0xF800 / 2;
const TEXT_ROWS: usize = 28;
/// Frames before a test counts as hung (each case takes about one).
const MAX_FRAMES: usize = 600;

/// Tests expected to fail, with the reason. A listed test that passes
/// also fails the run, so the list cannot go stale.
const KNOWN_FAILURES: &[(&str, &str)] = &[];

fn testdata() -> PathBuf {
    env::var_os("SNES_TESTDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/snes-peterlemon")
        })
        .join("CHIP/GSU")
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

/// Reports missing test data: prints `msg` and lets the caller skip, or
/// fails the test when `REQUIRE_TESTDATA=1` (set by the CI suite job,
/// which fetches the data first).
fn skip(msg: &str) {
    let required = env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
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

/// True when the CPU sits on `BRA` to itself (`80 FE`).
fn parked(snes: &Snes) -> bool {
    let pc = snes.cpu.pc24();
    let next = (pc & 0xFF_0000) | u32::from(snes.cpu.pc.wrapping_add(1));
    snes.bus.peek(pc) == 0x80 && snes.bus.peek(next) == 0xFE
}

enum Verdict {
    /// Passed, with the number of `PASS` lines over all pages.
    Pass(usize),
    Fail,
    Timeout,
    NotLoaded,
}

fn run_test(path: &Path) -> (Verdict, Vec<String>) {
    let data = fs::read(path).expect("read ROM");
    let mut snes = match Snes::new(&data) {
        Ok(snes) => snes,
        Err(e) => return (Verdict::NotLoaded, vec![format!("load error: {e}")]),
    };
    // Pages are cleared between groups of cases: sum the most `PASS`
    // lines seen on each page.
    let (mut done, mut page) = (0, 0);
    for _ in 0..MAX_FRAMES {
        snes.run_frame();
        let text = screen_text(&snes);
        if text.iter().any(|l| l.contains("FAIL")) {
            return (Verdict::Fail, text);
        }
        let shown = text.iter().filter(|l| l.contains("PASS")).count();
        if shown < page {
            done += page;
        }
        page = shown;
        if parked(&snes) {
            return (Verdict::Pass(done + page), text);
        }
    }
    (Verdict::Timeout, screen_text(&snes))
}

#[test]
fn gsu_tests() {
    let roms = roms_in(&testdata().join("GSUTest"));
    if roms.is_empty() {
        skip("skipping GSU tests: no ROMs (run scripts/fetch-snes-testdata.sh)");
        return;
    }
    let mut unexpected = Vec::new();
    for rom in &roms {
        let name = rom.file_stem().unwrap().to_string_lossy().into_owned();
        let known = KNOWN_FAILURES.iter().find(|(n, _)| *n == name);
        let (verdict, text) = run_test(rom);
        let status = match verdict {
            Verdict::Pass(n) => format!("PASS ({n} cases)"),
            Verdict::Fail => "FAIL".to_string(),
            Verdict::Timeout => "TIMEOUT".to_string(),
            Verdict::NotLoaded => "NOT LOADED".to_string(),
        };
        let passed = matches!(verdict, Verdict::Pass(_));
        match (passed, known) {
            (true, None) => eprintln!("{name}: {status}"),
            (false, Some((_, why))) => eprintln!("{name}: {status} (known: {why})"),
            (true, Some(_)) => {
                eprintln!("{name}: {status}, but listed in KNOWN_FAILURES: remove it");
                unexpected.push(name);
            }
            (false, None) => {
                eprintln!("{name}: {status}\n{}", text.join("\n"));
                unexpected.push(name);
            }
        }
    }
    assert!(
        unexpected.is_empty(),
        "unexpected GSU results: {unexpected:?}"
    );
}

/// FNV-1a over the frame, the same hash as the `snes-screenshot` example.
fn frame_hash(pixels: &[u32]) -> u64 {
    pixels
        .iter()
        .flat_map(|p| p.to_le_bytes())
        .fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
        })
}

/// Frames to run the demos: the GSU finishes drawing well before.
const DEMO_FRAMES: u32 = 120;

/// Demo kinds and screen heights with their frame hash after
/// `DEMO_FRAMES` frames at 256x224. Every color depth draws color 1
/// (white) on color 0 (blue), so the 2, 4 and 8 BPP builds of a demo
/// give the same frame. All 27 frames match the PNGs next to the
/// sources upstream pixel for pixel, except `256x192/PlotPixel`: its
/// upstream PNG shows two more lines (17 and 18) than the
/// `256x192/FillPoly` and `PlotLine` PNGs although the three ROMs share
/// the same CPU and HDMA code; ours agrees with the latter two.
///
/// To update an entry, run `cargo run --release -p snes-core
/// --example snes-screenshot -- <rom> out.png 120`, compare `out.png` with the
/// upstream PNG, and only then copy the printed hash.
const DEMOS: &[(&str, &str, u64)] = &[
    ("FillPoly", "256x128", 0x1fc9_6aff_8ce6_38a7),
    ("FillPoly", "256x160", 0xc00e_d39d_40c1_38a7),
    ("FillPoly", "256x192", 0xde2e_9ea3_4daf_c0a7),
    ("PlotLine", "256x128", 0xd5b5_53be_0a30_d325),
    ("PlotLine", "256x160", 0x03f6_487c_6e89_d325),
    ("PlotLine", "256x192", 0x67d1_e010_4a6b_2387),
    ("PlotPixel", "256x128", 0x51c8_0bc4_380d_84a7),
    ("PlotPixel", "256x160", 0xf20d_7461_ebe8_84a7),
    ("PlotPixel", "256x192", 0x102d_3f67_f8d7_0ca7),
];
const DEPTHS: [&str; 3] = ["2BPP", "4BPP", "8BPP"];

#[test]
fn gsu_demo_hashes() {
    let root = testdata();
    if roms_in(&root).is_empty() {
        skip("skipping GSU demos: no ROMs (run scripts/fetch-snes-testdata.sh)");
        return;
    }
    let filter = env::var("SNES_FILTER").unwrap_or_default();
    let demos = DEPTHS.iter().flat_map(|bpp| {
        DEMOS.iter().map(move |(kind, size, hash)| {
            (
                format!("{bpp}/{kind}/{size}/GSU{bpp}{size}{kind}.sfc"),
                *hash,
            )
        })
    });
    let mut failed = Vec::new();
    let mut ran = 0;
    for (rom, hash) in demos.filter(|(r, _)| r.contains(&filter)) {
        let Ok(data) = fs::read(root.join(&rom)) else {
            skip(&format!("skipping {rom}: not fetched"));
            continue;
        };
        let mut snes = Snes::new(&data).expect("load ROM");
        for _ in 0..DEMO_FRAMES {
            snes.run_frame();
        }
        ran += 1;
        let size = (snes.width(), snes.height());
        let got = frame_hash(snes.framebuffer());
        if (size, got) != ((256, 224), hash) {
            eprintln!(
                "{rom}: got {}x{} {got:016x}, want 256x224 {hash:016x}",
                size.0, size.1
            );
            failed.push(rom);
        }
    }
    eprintln!(
        "GSU demos: {ran} of {} ROMs checked",
        DEMOS.len() * DEPTHS.len()
    );
    assert!(failed.is_empty(), "frames changed: {failed:?}");
}
