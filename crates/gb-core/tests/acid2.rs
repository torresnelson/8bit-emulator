//! Matt Currie's dmg-acid2 and cgb-acid2 PPU tests: render the test
//! screen and compare it pixel by pixel with the reference image shipped
//! with each test.
//!
//! Data (not committed): `scripts/fetch-gb-testdata.sh acid2` puts the
//! ROMs and reference PNGs in `testdata/acid2/`. Missing data is skipped
//! with a message. On a mismatch the rendered frame is written to
//! `target/acid2-<rom>.png` for inspection.

mod common;

use std::fs;
use std::path::PathBuf;

use gb_core::{DMG_GREY, GameBoy};

/// cgb-acid2 shows a blank screen for more than 10 frames first.
const FRAMES: u32 = 60;

fn check(rom: &str, reference: &str, grey: bool) {
    let dir = common::testdata("acid2");
    let (Ok(data), Ok(png)) = (fs::read(dir.join(rom)), fs::read(dir.join(reference))) else {
        common::skip(&format!(
            "skipping {rom}: missing in {} (run scripts/fetch-gb-testdata.sh acid2)",
            dir.display()
        ));
        return;
    };
    let (w, h, expected) = common::decode_png(&png).expect("reference PNG");
    assert_eq!((w, h), (GameBoy::WIDTH, GameBoy::HEIGHT));

    let mut gb = GameBoy::new(&data).expect("load ROM");
    if grey {
        gb.bus.ppu.set_dmg_shades(DMG_GREY);
    }
    for _ in 0..FRAMES {
        gb.run_frame().expect("run frame");
    }
    let frame = gb.framebuffer();
    let diffs: Vec<usize> = (0..frame.len())
        .filter(|&i| frame[i] != expected[i])
        .collect();
    if let Some(&first) = diffs.first() {
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("acid2-{rom}.png"));
        let _ = fs::write(&out, common::encode_png(w, h, frame));
        panic!(
            "{rom}: {} pixels differ; first at ({}, {}): got {:06X}, want {:06X}; \
             frame written to {}",
            diffs.len(),
            first % w,
            first / w,
            frame[first],
            expected[first],
            out.display()
        );
    }
    eprintln!("{rom}: matches {reference} pixel for pixel");
}

#[test]
fn dmg_acid2() {
    check("dmg-acid2.gb", "dmg-acid2-reference.png", true);
}

#[test]
fn cgb_acid2() {
    check("cgb-acid2.gbc", "cgb-acid2-reference.png", false);
}
