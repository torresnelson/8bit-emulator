//! `Snes::save_state` / `Snes::load_state`: determinism after a
//! restore (frame buffer and audio identical to the uninterrupted run)
//! and rejection of states that do not belong to the loaded ROM or are
//! damaged, without touching the machine.
//!
//! The synthetic ROM tests need no data. The others use Peter Lemon's
//! ROMs from `testdata/snes-peterlemon/` (`scripts/fetch-snes-testdata.sh`)
//! and skip when they are missing.

use std::path::PathBuf;

use retro_state::HEADER_SIZE;
use snes_core::{STATE_VERSION, Snes, StateError, buttons};

/// A 32K LoROM DSP-1 board with 2K of battery SRAM. The program turns
/// the display on, enables NMI and auto-joypad, then loops: a WRAM
/// counter is written to CGRAM (so the backdrop changes during the
/// frame), APU port 0 and SRAM, and port 0 is read back. The NMI
/// handler counts frames and stores the auto-read pad.
fn synthetic_rom(title: &[u8; 21]) -> Vec<u8> {
    #[rustfmt::skip]
    let program = [
        0x78,                   // SEI
        0x18, 0xFB,             // CLC; XCE
        0xA9, 0x0F,             // LDA #$0F
        0x8D, 0x00, 0x21,       // STA $2100
        0xA9, 0x81,             // LDA #$81
        0x8D, 0x00, 0x42,       // STA $4200
        // loop ($800D):
        0xE6, 0x10,             // INC $10
        0xA5, 0x10,             // LDA $10
        0x8D, 0x22, 0x21,       // STA $2122
        0x8D, 0x22, 0x21,       // STA $2122
        0x8D, 0x22, 0x21,       // STA $2122 (odd: colors drift)
        0x8D, 0x40, 0x21,       // STA $2140
        0xAD, 0x40, 0x21,       // LDA $2140
        0x85, 0x12,             // STA $12
        0x8F, 0x00, 0x00, 0x70, // STA $700000
        0x80, 0xE5,             // BRA loop
    ];
    #[rustfmt::skip]
    let nmi = [
        0xE6, 0x11,             // INC $11
        0xAD, 0x18, 0x42,       // LDA $4218
        0x85, 0x13,             // STA $13
        0xAD, 0x10, 0x42,       // LDA $4210
        0x40,                   // RTI
    ];
    let mut rom = vec![0u8; 0x8000];
    rom[..program.len()].copy_from_slice(&program);
    rom[0x1000..0x1000 + nmi.len()].copy_from_slice(&nmi);
    let hdr = 0x7FC0;
    rom[hdr..hdr + 21].copy_from_slice(title);
    rom[hdr + 0x15] = 0x20;
    rom[hdr + 0x16] = 0x05; // ROM + DSP + RAM + battery
    rom[hdr + 0x17] = 0x08;
    rom[hdr + 0x18] = 0x01; // 2K SRAM
    rom[hdr + 0x19] = 0x01;
    let checksum: u16 = 0x1234;
    rom[hdr + 0x1C..hdr + 0x1E].copy_from_slice(&(!checksum).to_le_bytes());
    rom[hdr + 0x1E..hdr + 0x20].copy_from_slice(&checksum.to_le_bytes());
    for vector in [0x7FEA, 0x7FFA] {
        rom[vector..vector + 2].copy_from_slice(&0x9000u16.to_le_bytes());
    }
    rom[0x7FFC..0x7FFE].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn rom() -> Vec<u8> {
    synthetic_rom(b"SAVE STATE TEST      ")
}

fn fnv1a(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x0100_0000_01B3);
    }
}

/// Per frame: frame size, frame buffer hash, audio sample count and
/// audio hash. Pad 0 gets a different button mask every frame.
fn record(snes: &mut Snes, frames: u32) -> Vec<(usize, usize, u64, usize, u64)> {
    let mut out = Vec::new();
    let mut samples = Vec::new();
    for f in 0..frames {
        snes.set_buttons(0, (f as u16).wrapping_mul(0x1230) & buttons::ALL);
        snes.run_frame();
        let mut video = 0xCBF2_9CE4_8422_2325;
        for p in snes.framebuffer() {
            fnv1a(&mut video, &p.to_le_bytes());
        }
        samples.clear();
        snes.take_samples(&mut samples);
        let mut audio = 0xCBF2_9CE4_8422_2325;
        for s in &samples {
            fnv1a(&mut audio, &s.to_bits().to_le_bytes());
        }
        out.push((snes.width(), snes.height(), video, samples.len(), audio));
    }
    out
}

fn new_snes(rom: &[u8]) -> Snes {
    let mut snes = Snes::new(rom).unwrap();
    snes.set_sample_rate(48_000.0);
    snes
}

/// Runs `warmup` frames plus a few hundred instructions (so the state
/// is taken mid-frame), saves, records `frames` frames, then checks
/// that loading the state into the same machine and into a fresh one
/// replays exactly the same frames and audio. Returns the recording.
fn assert_replays(rom: &[u8], warmup: u32, frames: u32) -> Vec<(usize, usize, u64, usize, u64)> {
    let mut snes = new_snes(rom);
    record(&mut snes, warmup);
    for _ in 0..300 {
        snes.step();
    }
    snes.take_samples(&mut Vec::new());
    let state = snes.save_state();
    let expected = record(&mut snes, frames);

    snes.load_state(&state).unwrap();
    assert_eq!(
        snes.save_state(),
        state,
        "a loaded state saves back identically"
    );
    assert_eq!(record(&mut snes, frames), expected, "same machine");

    let mut fresh = new_snes(rom);
    fresh.load_state(&state).unwrap();
    assert_eq!(record(&mut fresh, frames), expected, "fresh machine");
    expected
}

#[test]
fn synthetic_rom_replays_identically() {
    let rec = assert_replays(&rom(), 5, 10);
    // The frames differ from each other, so the comparison means something.
    assert!(rec.windows(2).any(|w| w[0].2 != w[1].2));
    assert!(rec.iter().all(|r| r.3 > 0), "audio flows every frame");
}

#[test]
fn state_keeps_sram_wram_and_cpu() {
    let rom = rom();
    let mut snes = new_snes(&rom);
    for _ in 0..3 {
        snes.run_frame();
    }
    let state = snes.save_state();
    let mut fresh = new_snes(&rom);
    fresh.load_state(&state).unwrap();
    assert_eq!(fresh.sram(), snes.sram());
    assert_ne!(fresh.sram()[0], 0);
    assert_eq!(fresh.bus.wram, snes.bus.wram);
    // The third VBlank NMI is latched but not yet taken.
    assert_eq!(fresh.bus.wram[0x11], 2);
    assert!(fresh.bus.nmi_pending());
    assert_eq!(fresh.cpu.pc, snes.cpu.pc);
    assert_eq!(fresh.bus.master_clock(), snes.bus.master_clock());
    assert_eq!(fresh.bus.ppu.frame_count(), snes.bus.ppu.frame_count());
    assert_eq!(fresh.framebuffer(), snes.framebuffer());
    assert_eq!(fresh.audio().cycles(), snes.audio().cycles());
}

/// Loads `data` and checks it fails with `expected` and leaves the
/// machine as it was.
fn assert_rejected(snes: &mut Snes, data: &[u8], expected: StateError) {
    let before = snes.save_state();
    assert_eq!(snes.load_state(data), Err(expected));
    assert_eq!(
        snes.save_state(),
        before,
        "machine unchanged after {expected:?}"
    );
}

#[test]
fn rejects_other_roms_and_damaged_states() {
    let rom = rom();
    let mut snes = new_snes(&rom);
    snes.run_frame();
    let state = snes.save_state();
    snes.run_frame();

    // Another game.
    let mut other = new_snes(&synthetic_rom(b"ANOTHER GAME         "));
    let StateError::RomMismatch { expected, found } = other.load_state(&state).unwrap_err() else {
        panic!("expected a ROM mismatch");
    };
    assert_eq!(found, snes.rom_fingerprint());
    assert_eq!(expected, other.rom_fingerprint());
    assert_ne!(expected, found);
    let msg = StateError::RomMismatch { expected, found }.to_string();
    assert!(msg.contains("another ROM"), "{msg}");

    // Truncated anywhere.
    for len in [0, 3, HEADER_SIZE, HEADER_SIZE + 5, 100_000, state.len() - 1] {
        assert_rejected(&mut snes, &state[..len], StateError::Truncated);
    }

    // Garbage and other systems or versions.
    assert_rejected(
        &mut snes,
        b"this is not a save state at all",
        StateError::BadMagic,
    );
    let mut nes = state.clone();
    nes[4..8].copy_from_slice(b"NES\0");
    assert_rejected(
        &mut snes,
        &nes,
        StateError::WrongSystem {
            expected: *b"SNES",
            found: *b"NES\0",
        },
    );
    let mut newer = state.clone();
    newer[8..10].copy_from_slice(&(STATE_VERSION + 1).to_le_bytes());
    assert_rejected(
        &mut snes,
        &newer,
        StateError::UnsupportedVersion {
            found: STATE_VERSION + 1,
            supported: STATE_VERSION,
        },
    );

    // Trailing bytes and impossible values.
    let mut longer = state.clone();
    longer.push(0);
    assert_rejected(&mut snes, &longer, StateError::Invalid("trailing data"));
    // The 65816 `E` flag: header, six 16-bit registers, DBR, PBR, P.
    let mut bad_bool = state.clone();
    bad_bool[HEADER_SIZE + 15] = 2;
    assert_rejected(
        &mut snes,
        &bad_bool,
        StateError::Invalid("bool is not 0 or 1"),
    );
    // The 65816 run state, after `E` and the cycle counter.
    let mut bad_run = state.clone();
    bad_run[HEADER_SIZE + 24] = 3;
    assert_rejected(&mut snes, &bad_run, StateError::Invalid("65816 run state"));

    // The good state still loads.
    snes.load_state(&state).unwrap();
    assert_eq!(snes.save_state(), state);
}

// ---- Peter Lemon's ROMs (skip when missing) ----

fn peterlemon(path: &str) -> Option<Vec<u8>> {
    let dir = std::env::var_os("SNES_TESTDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/snes-peterlemon")
        });
    match std::fs::read(dir.join(path)) {
        Ok(rom) => Some(rom),
        Err(_) => {
            // Missing data skips, except in the CI suite job.
            let msg = format!("skipping: {path} not found (run scripts/fetch-snes-testdata.sh)");
            let required = std::env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
            assert!(
                !required,
                "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
            );
            eprintln!("{msg}");
            None
        }
    }
}

#[test]
fn music_rom_replays_identically() {
    let Some(rom) = peterlemon("SPC700/Twinkle/Twinkle.sfc") else {
        return;
    };
    let mut snes = new_snes(&rom);
    record(&mut snes, 60);
    let mut samples = Vec::new();
    snes.run_frame();
    snes.take_samples(&mut samples);
    assert!(samples.iter().any(|&s| s != 0.0), "the song is playing");
    assert_replays(&rom, 60, 60);
}

#[test]
fn hdma_rom_replays_identically() {
    let Some(rom) = peterlemon("PPU/HDMA/WaveHDMA/WaveHDMA.sfc") else {
        return;
    };
    let rec = assert_replays(&rom, 20, 20);
    assert!(
        rec.windows(2).any(|w| w[0].2 != w[1].2),
        "the picture moves"
    );
}

#[test]
fn interlace_rom_replays_identically() {
    let Some(rom) = peterlemon("PPU/Interlace/InterlaceScroll/InterlaceScroll.sfc") else {
        return;
    };
    let rec = assert_replays(&rom, 20, 10);
    assert!(rec.iter().any(|r| r.1 > 239), "interlaced frames");
}
