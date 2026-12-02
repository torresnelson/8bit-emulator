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

use gb_core::{DMG_GREEN, DMG_GREY, GameBoy, Model, rgb555_to_rgb888};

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

/// dmg-acid2 on a CGB in DMG compatibility mode. Its reference image
/// is for a DMG, so this checks colors instead: every pixel comes from
/// the boot ROM's compatibility palettes (BG palette 0, OBJ palettes 0
/// and 1), none is a DMG shade, and the lines drawn with LCDC bit 0
/// clear (8-15) show BG color 0 through BGP, as SameBoy and Gambatte
/// draw them. The whole frame is pinned by hash.
#[test]
fn dmg_acid2_cgb_compat() {
    let dir = common::testdata("acid2");
    let Ok(data) = fs::read(dir.join("dmg-acid2.gb")) else {
        common::skip(&format!(
            "skipping dmg-acid2 compat: missing in {} (run scripts/fetch-gb-testdata.sh acid2)",
            dir.display()
        ));
        return;
    };
    let mut gb = GameBoy::with_model(&data, Model::Cgb).expect("load ROM");
    for _ in 0..FRAMES {
        gb.run_frame().expect("run frame");
    }
    let ppu = &gb.bus.ppu;
    let color = |ram: &[u8; 64], i: usize| {
        rgb555_to_rgb888(u16::from(ram[i * 2]) | u16::from(ram[i * 2 + 1]) << 8)
    };
    let bg: Vec<u32> = (0..4).map(|i| color(ppu.bg_palette_ram(), i)).collect();
    let obj: Vec<u32> = (0..8).map(|i| color(ppu.obj_palette_ram(), i)).collect();
    let frame = gb.framebuffer();
    let w = GameBoy::WIDTH;
    for (i, &px) in frame.iter().enumerate() {
        assert!(
            bg.contains(&px) || obj.contains(&px),
            "pixel ({}, {}) is {px:06X}, not a compat palette color (DMG shade: {})",
            i % w,
            i / w,
            DMG_GREEN.contains(&px)
        );
    }
    // BGP is $FC on those lines: color 0 -> shade 0 -> BG palette 0
    // color 0.
    for (i, &px) in frame[8 * w..16 * w].iter().enumerate() {
        assert_eq!(px, bg[0], "blank BG pixel ({}, {})", i % w, 8 + i / w);
    }
    let hash = frame.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &px| {
        (h ^ u64::from(px)).wrapping_mul(0x0000_0100_0000_01B3)
    });
    eprintln!("dmg-acid2 compat: bg {bg:06X?}, frame hash {hash:016X}");
    assert_eq!(hash, 0xDB84_0213_9240_A606, "dmg-acid2 compat frame hash");
}
