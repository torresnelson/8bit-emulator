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
//! The screenshot tests hash the frame buffer (FNV-1a over the
//! little-endian pixels, as printed by the `snes-screenshot` example)
//! after a fixed number of frames, for ROMs whose output was checked by
//! eye.
//!
//! `SNES_FILTER=<substring>` limits the runners to matching paths.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use snes_core::{RunState, Snes, buttons};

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

/// FNV-1a over the frame, the same hash as the `snes-screenshot` example.
fn frame_hash(pixels: &[u32]) -> u64 {
    pixels
        .iter()
        .flat_map(|p| p.to_le_bytes())
        .fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
        })
}

/// A ROM (path under the testdata folder), frames to run from power on
/// and the expected frame size and hash. To update an entry, run
/// `cargo run --release -p snes-core --example snes-screenshot -- <rom>
/// out.png <frames>` and look at `out.png` first.
struct Golden {
    rom: &'static str,
    frames: u32,
    size: (usize, usize),
    hash: u64,
}

const GOLDEN: &[Golden] = &[
    Golden {
        rom: "HelloWorld/HelloWorld.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0xe910_bab2_b552_873c,
    },
    Golden {
        rom: "PPU/BGMAP/8x8/4BPP/8x8BGMap4BPP32x328PAL/8x8BGMap4BPP32x328PAL.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0x4b3b_269d_3b75_2927,
    },
    Golden {
        rom: "PPU/Blend/HiColor/HiColor575Myst/HiColor575Myst.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0x96e3_efa3_a3ea_7854,
    },
    Golden {
        rom: "PPU/HDMA/RedSpaceHDMA/RedSpaceHDMA.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0xa284_bd44_a5e9_a325,
    },
    Golden {
        rom: "PPU/Window/WindowHDMA/WindowHDMA.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0xc076_aa9f_6834_4779,
    },
    Golden {
        rom: "PPU/Rings/Rings.sfc",
        frames: 120,
        size: (256, 224),
        hash: 0xae03_868a_749d_be0f,
    },
    // Pseudo hi-res (`SETINI` bit 3): 512 wide.
    Golden {
        rom: "PPU/HDMA/HiColor64PerTileRowPseudoHiRes/HiColor64PerTileRowPseudoHiRes.sfc",
        frames: 120,
        size: (512, 224),
        hash: 0x8c90_0947_aa77_6615,
    },
    Golden {
        rom: "PPU/HDMA/HiColor64PerTileRowPseudoHiRes/TEST/RGB_24bits_palette_color_test_chart64PerTileRowHiRes.sfc",
        frames: 120,
        size: (512, 224),
        hash: 0xa6f8_2172_fad9_4a3d,
    },
    // Mode 5 interlace: 512x448, both fields woven.
    Golden {
        rom: "PPU/Interlace/InterlaceFont/InterlaceFont.sfc",
        frames: 120,
        size: (512, 448),
        hash: 0x2817_0854_7acf_816c,
    },
    Golden {
        rom: "PPU/Interlace/InterlaceMystHDMA/InterlaceMystHDMA.sfc",
        frames: 120,
        size: (512, 448),
        hash: 0x96e0_14f3_7c5f_b841,
    },
    Golden {
        rom: "PPU/Interlace/InterlaceSimpsonsHDMA/InterlaceSimpsonsHDMA.sfc",
        frames: 120,
        size: (512, 448),
        hash: 0xb5c3_760a_779a_2fcb,
    },
    // OBJ interlace sprite over a mode 5 interlaced map.
    Golden {
        rom: "PPU/Interlace/InterlaceRPG/InterlaceRPG.sfc",
        frames: 120,
        size: (512, 448),
        hash: 0xba7d_3f20_8b77_af58,
    },
];

#[test]
fn screenshot_hashes() {
    let root = testdata();
    let filter = env::var("SNES_FILTER").unwrap_or_default();
    let mut failed = Vec::new();
    let mut ran = 0;
    for golden in GOLDEN.iter().filter(|g| g.rom.contains(&filter)) {
        let Ok(data) = fs::read(root.join(golden.rom)) else {
            eprintln!("skipping {}: not fetched", golden.rom);
            continue;
        };
        let mut snes = Snes::new(&data).expect("load ROM");
        for _ in 0..golden.frames {
            snes.run_frame();
        }
        ran += 1;
        let size = (snes.width(), snes.height());
        let hash = frame_hash(snes.framebuffer());
        if (size, hash) != (golden.size, golden.hash) {
            eprintln!(
                "{}: got {}x{} {hash:016x}, want {}x{} {:016x}",
                golden.rom, size.0, size.1, golden.size.0, golden.size.1, golden.hash
            );
            failed.push(golden.rom);
        }
    }
    eprintln!("screenshots: {ran} of {} ROMs checked", GOLDEN.len());
    assert!(failed.is_empty(), "frames changed: {failed:?}");
}

/// `ControllerLatency` shows a white screen while any button is held
/// and a black one otherwise (so a black screen without input is
/// right). The pad is read by auto-joypad at VBlank.
#[test]
fn controller_latency_follows_pad() {
    let path = testdata().join("INPUT/ControllerLatency/ControllerLatency.sfc");
    let Ok(data) = fs::read(path) else {
        eprintln!("skipping: ControllerLatency not fetched");
        return;
    };
    let mut snes = Snes::new(&data).expect("load ROM");
    let solid = |snes: &Snes, rgb: u32| snes.framebuffer().iter().all(|&p| p == rgb);
    for _ in 0..30 {
        snes.run_frame();
    }
    assert!(solid(&snes, 0), "black without input");
    snes.set_buttons(0, buttons::A);
    snes.run_frame();
    assert!(solid(&snes, 0xFF_FFFF), "white on the frame A is pressed");
    snes.set_buttons(0, 0);
    snes.run_frame();
    assert!(solid(&snes, 0), "black again once released");
}
