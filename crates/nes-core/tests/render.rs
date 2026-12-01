//! Headless rendering of `nestest.nes` from its reset vector (the
//! interactive mode, which needs the PPU, NMI and controller 1).
//!
//! Data (not committed, see README): `testdata/nestest/nestest.nes`. When
//! it is missing the tests print a skip message and pass.
//!
//! The run is deterministic, so each checkpoint is compared against a
//! recorded FNV-1a hash of the 256x240 palette-index frame buffer. The
//! hashes were recorded after checking the pictures by eye with
//! the `nes-screenshot` example, which prints the same hash:
//!
//! ```sh
//! cargo run --release -p nes-core --example nes-screenshot -- \
//!     testdata/nestest/nestest.nes 60 menu.ppm
//! cargo run --release -p nes-core --example nes-screenshot -- \
//!     testdata/nestest/nestest.nes 300 ok.ppm start@61-63
//! ```
//!
//! The first shows the test menu, the second every line reading "OK". If
//! a rendering change is intended, re-check the pictures and update the
//! hashes.

use std::fs;
use std::path::PathBuf;

use nes_core::{Nes, SCREEN_HEIGHT, SCREEN_WIDTH, buttons};

/// Menu ("Run all tests", "Branch tests", ...), frame 60.
const MENU_HASH: u64 = 0x1783_cf08_98b5_8e81;
/// All tests reported "OK" after holding Start on frames 61-63, frame 300.
const ALL_OK_HASH: u64 = 0x996c_39af_8842_43c1;

fn rom() -> Option<Vec<u8>> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/nestest/nestest.nes");
    match fs::read(&path) {
        Ok(rom) => Some(rom),
        Err(_) => {
            skip(&format!(
                "skipping render test: {} not found (see README to download)",
                path.display()
            ));
            None
        }
    }
}

/// FNV-1a, the same hash the `nes-screenshot` example prints.
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Runs `frames`, holding `pressed` on controller 1 for frames
/// in `hold`.
fn run_frames(
    nes: &mut Nes,
    frames: std::ops::Range<u64>,
    hold: std::ops::Range<u64>,
    pressed: u8,
) {
    for frame in frames {
        nes.set_buttons(0, if hold.contains(&frame) { pressed } else { 0 });
        nes.run_frame()
            .unwrap_or_else(|e| panic!("emulation stopped in frame {frame}: {e}"));
    }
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
fn nestest_menu_and_all_tests_pass_on_screen() {
    let Some(rom) = rom() else { return };
    let mut nes = Nes::from_ines(&rom).expect("nestest.nes should load");

    run_frames(&mut nes, 0..60, 0..0, 0);
    let frame = nes.frame_buffer();
    assert_eq!(frame.len(), SCREEN_WIDTH * SCREEN_HEIGHT);
    assert!(
        frame.iter().any(|&p| p != frame[0]),
        "frame 60 is blank (one color)"
    );
    let menu = fnv1a(frame);

    // The menu is static: the next frame is identical.
    run_frames(&mut nes, 60..61, 0..0, 0);
    assert_eq!(fnv1a(nes.frame_buffer()), menu, "menu is not stable");
    assert_eq!(menu, MENU_HASH, "menu frame hash {menu:016x}");

    // Start runs all tests; the menu then shows "OK" on every line.
    run_frames(&mut nes, 61..300, 61..64, buttons::START);
    let result = fnv1a(nes.frame_buffer());
    assert_ne!(result, menu, "pressing Start did not change the screen");
    assert_eq!(result, ALL_OK_HASH, "result frame hash {result:016x}");
    // nestest also leaves its error codes at $02/$03 (0 = no failure).
    assert_eq!((nes.bus.peek(0x02), nes.bus.peek(0x03)), (0, 0));
}
