//! Save-state determinism on real ROMs: save after some frames, run on
//! while recording every frame and audio sample, then load the state
//! (into the same machine and into a freshly booted one) and check the
//! replay is identical.
//!
//! Data (not committed, see README): `testdata/nestest/nestest.nes`
//! (NROM), `testdata/mmc3_test_2/4-scanline_timing.nes` (MMC3 IRQs) and
//! `testdata/apu_test/4-jitter.nes` (APU frame IRQ). Missing files print
//! a skip message and pass, unless `REQUIRE_TESTDATA=1`.

use std::fs;
use std::path::PathBuf;

use nes_core::{Nes, StateError, buttons};

const ROMS: &[(&str, u64)] = &[
    ("nestest/nestest.nes", 60),
    ("mmc3_test_2/4-scanline_timing.nes", 20),
    ("apu_test/4-jitter.nes", 10),
];

/// Frames recorded after the save.
const REPLAY_FRAMES: u64 = 40;

fn skip(msg: &str) {
    let required = std::env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
}

fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

/// Input for `frame`: Start held on a few frames (nestest runs its tests).
fn pad(frame: u64) -> u8 {
    if (5..8).contains(&frame) {
        buttons::START
    } else {
        0
    }
}

/// Frame hashes and audio sample bits of `frames` frames.
fn record(nes: &mut Nes, frames: u64) -> (Vec<u64>, Vec<u32>) {
    let mut hashes = Vec::new();
    let mut audio = Vec::new();
    let mut samples = Vec::new();
    for frame in 0..frames {
        nes.set_buttons(0, pad(frame));
        nes.run_frame().expect("emulation error");
        hashes.push(fnv1a(nes.frame_buffer()));
        nes.take_audio(&mut samples);
        audio.extend(samples.drain(..).map(f32::to_bits));
    }
    (hashes, audio)
}

#[test]
fn save_states_replay_identically() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    for &(name, warmup) in ROMS {
        let path = root.join(name);
        let Ok(rom) = fs::read(&path) else {
            skip(&format!(
                "skipping save state test: {} not found (see README to download)",
                path.display()
            ));
            continue;
        };
        let mut nes = Nes::from_ines(&rom).expect("ROM should load");
        for _ in 0..warmup {
            nes.run_frame().expect("emulation error");
        }
        // Save mid-frame, so the PPU position and latches matter.
        for _ in 0..3000 {
            nes.step().expect("emulation error");
        }
        nes.take_audio(&mut Vec::new());
        let state = nes.save_state();

        let original = record(&mut nes, REPLAY_FRAMES);
        assert!(!original.1.is_empty(), "{name}: no audio");

        nes.load_state(&state).expect("load into the same machine");
        assert_eq!(nes.save_state(), state, "{name}: load/save differs");
        assert!(
            record(&mut nes, REPLAY_FRAMES) == original,
            "{name}: replay differs"
        );

        let mut fresh = Nes::from_ines(&rom).unwrap();
        fresh.load_state(&state).expect("load into a fresh machine");
        assert!(
            record(&mut fresh, REPLAY_FRAMES) == original,
            "{name}: replay in a fresh machine differs"
        );
        eprintln!(
            "{name}: {} byte state, {REPLAY_FRAMES} frames and {} samples replayed",
            state.len(),
            original.1.len()
        );
    }
}

#[test]
fn states_do_not_load_into_another_game() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
    let roms: Vec<Vec<u8>> = ROMS
        .iter()
        .filter_map(|(name, _)| fs::read(root.join(name)).ok())
        .collect();
    if roms.len() < 2 {
        skip("skipping save state ROM mismatch test: fewer than 2 ROMs in testdata");
        return;
    }
    let a = Nes::from_ines(&roms[0]).unwrap();
    let mut b = Nes::from_ines(&roms[1]).unwrap();
    let before = b.save_state();
    assert!(matches!(
        b.load_state(&a.save_state()),
        Err(StateError::RomMismatch { .. })
    ));
    assert_eq!(b.save_state(), before, "failed load changed the machine");
}
