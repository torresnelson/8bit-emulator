//! Julian Smolka's gba-tests (https://github.com/jsmolka/gba-tests,
//! MIT): each ROM runs its tests, prints "All tests passed" or "Failed
//! test N" in bitmap mode 4, and parks in a `b idle` loop with the
//! failed test number (0 for success) in `r12` (`r7` for the Thumb ROM,
//! whose tests run in Thumb state).
//!
//! The runner boots each ROM without a BIOS (HLE), runs until the CPU
//! sits on the idle branch, and checks that register. Every final frame
//! is written to `target/gba-shots/jsmolka-<name>.png`.
//!
//! Data (not committed): `scripts/fetch-gba-testdata.sh` puts the ROMs
//! in `testdata/gba-tests/`. Missing data is skipped with a message
//! (a failure with `REQUIRE_TESTDATA=1`).

mod common;

use std::fs;

use gba_core::Gba;

/// ARM `b .`, the idle loop every ROM ends in.
const B_SELF: u32 = 0xEAFF_FFFE;
/// Frames before giving up (the ROMs finish within a few).
const MAX_FRAMES: u32 = 120;

/// Runs `rom` (relative to `testdata/gba-tests`) and returns the value
/// of `result_reg` once the ROM idles, or `None` if it never does.
fn run(rom: &str, result_reg: usize) -> Option<Option<u32>> {
    let path = common::testdata("gba-tests").join(rom);
    let Ok(data) = fs::read(&path) else {
        common::skip(&format!(
            "skipping {rom}: missing {} (run scripts/fetch-gba-testdata.sh)",
            path.display()
        ));
        return None;
    };
    let mut gba = Gba::new(&data).expect("load ROM");
    let mut idle_frames = 0;
    let mut result = None;
    for _ in 0..MAX_FRAMES {
        gba.run_frame();
        let pc = gba.cpu().next_pc();
        let op = gba.bus_mut().read32(pc);
        if !gba.cpu().thumb() && op == B_SELF {
            idle_frames += 1;
            if idle_frames >= 2 {
                result = Some(gba.cpu().reg(result_reg));
                break;
            }
        }
    }
    let name = rom.replace('/', "-").replace(".gba", ".png");
    let shot = common::target_file(&format!("jsmolka-{name}"));
    let _ = fs::write(
        &shot,
        common::encode_png(Gba::WIDTH, Gba::HEIGHT, gba.framebuffer()),
    );
    Some(result)
}

fn check(rom: &str, result_reg: usize) {
    let Some(result) = run(rom, result_reg) else {
        return;
    };
    match result {
        Some(0) => eprintln!("{rom}: all tests passed"),
        Some(n) => panic!("{rom}: failed test {n}"),
        None => panic!("{rom}: never reached the idle loop in {MAX_FRAMES} frames"),
    }
}

#[test]
fn arm() {
    check("arm/arm.gba", 12);
}

#[test]
fn thumb() {
    check("thumb/thumb.gba", 7);
}

#[test]
fn memory() {
    check("memory/memory.gba", 12);
}

#[test]
fn bios() {
    check("bios/bios.gba", 12);
}

#[test]
fn nes() {
    check("nes/nes.gba", 12);
}

#[test]
fn save_none() {
    check("save/none.gba", 12);
}

#[test]
fn save_sram() {
    check("save/sram.gba", 12);
}

#[test]
fn save_flash64() {
    check("save/flash64.gba", 12);
}

#[test]
fn save_flash128() {
    check("save/flash128.gba", 12);
}

/// The PPU ROMs have no pass/fail value: they draw a picture (a greeting,
/// color shades, stripes). Check that something is drawn; the frames in
/// `target/gba-shots/` are for looking at.
#[test]
fn ppu_pictures() {
    for rom in ["ppu/hello.gba", "ppu/shades.gba", "ppu/stripes.gba"] {
        let path = common::testdata("gba-tests").join(rom);
        let Ok(data) = fs::read(&path) else {
            common::skip(&format!(
                "skipping {rom}: missing {} (run scripts/fetch-gba-testdata.sh)",
                path.display()
            ));
            continue;
        };
        let mut gba = Gba::new(&data).expect("load ROM");
        for _ in 0..30 {
            gba.run_frame();
        }
        let name = rom.replace('/', "-").replace(".gba", ".png");
        let shot = common::target_file(&format!("jsmolka-{name}"));
        let _ = fs::write(
            &shot,
            common::encode_png(Gba::WIDTH, Gba::HEIGHT, gba.framebuffer()),
        );
        let colors = common::distinct_colors(gba.framebuffer());
        assert!(colors > 1, "{rom}: uniform frame ({})", shot.display());
        eprintln!("{rom}: {colors} colors, frame in {}", shot.display());
    }
}
