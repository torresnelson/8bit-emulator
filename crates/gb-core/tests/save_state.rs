//! Save states: a saved and reloaded machine replays exactly the same
//! frames, audio and serial output, and bad data is rejected without
//! touching the machine. Synthetic ROMs run without test data; the
//! test-ROM variant skips when `testdata/` is missing.

mod common;

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::Hasher;

use gb_core::{GameBoy, Model, STATE_VERSION, StateError};

/// A 32 KiB MBC5 + RAM + battery ROM running `program` at `$0150`.
fn rom(cgb_flag: u8, program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]);
    rom[0x0143] = cgb_flag;
    rom[0x0147] = 0x1B;
    rom[0x0149] = 0x02;
    rom[0x150..0x150 + program.len()].copy_from_slice(program);
    rom
}

/// Plays a square note, then loops forever: DIV -> VRAM (wrapping at
/// `$9800`), NR23 (pitch) and cartridge RAM. On CGB it first switches
/// to double speed. Exercises the CPU, PPU, timer, APU, MBC and RAM.
fn program(cgb: bool) -> Vec<u8> {
    let mut p = Vec::new();
    if cgb {
        // LD A,1; LDH ($4D),A; STOP
        p.extend([0x3E, 0x01, 0xE0, 0x4D, 0x10, 0x00]);
    }
    p.extend([
        0x3E, 0xF0, 0xE0, 0x17, // NR22 = $F0 (volume 15)
        0x3E, 0x80, 0xE0, 0x16, // NR21 = $80 (50% duty)
        0x3E, 0x87, 0xE0, 0x19, // NR24 = $87 (trigger)
        0x3E, 0x0A, 0xEA, 0x00, 0x00, // enable cartridge RAM
        0x21, 0x00, 0x80, // LD HL,$8000
        // loop:
        0xF0, 0x04, // LDH A,(DIV)
        0x22, // LD (HL+),A
        0xE0, 0x18, // LDH (NR23),A
        0xEA, 0x00, 0xA0, // LD ($A000),A
        0x7C, 0xFE, 0x98, // LD A,H; CP $98
        0x20, 0x02, // JR NZ,+2
        0x26, 0x80, // LD H,$80
        0x18, 0xEF, // JR loop
    ]);
    p
}

fn synthetic(cgb: bool) -> Vec<u8> {
    rom(if cgb { 0x80 } else { 0x00 }, &program(cgb))
}

/// Runs `frames` frames and hashes every frame buffer, the stereo audio
/// and the serial output.
fn run(gb: &mut GameBoy, frames: usize) -> u64 {
    let mut h = DefaultHasher::new();
    let mut audio = Vec::new();
    let mut serial = Vec::new();
    for _ in 0..frames {
        // Test ROMs may hit an illegal opcode when done; that is part of
        // the deterministic behavior too.
        let ok = gb.run_frame().is_ok();
        h.write_u8(u8::from(ok));
        for &p in gb.framebuffer() {
            h.write_u32(p);
        }
        audio.clear();
        gb.take_stereo_audio(&mut audio);
        h.write_usize(audio.len());
        for s in &audio {
            h.write_u32(s.to_bits());
        }
        serial.clear();
        gb.take_serial_output(&mut serial);
        h.write(&serial);
    }
    h.finish()
}

/// Saves mid-frame, runs, reloads, reruns: frames, audio, serial and
/// the final state must match, also when loaded into a fresh machine.
fn check_replay(rom: &[u8], model: Option<Model>, warmup: usize, frames: usize) {
    let new = || match model {
        Some(m) => GameBoy::with_model(rom, m).unwrap(),
        None => GameBoy::new(rom).unwrap(),
    };
    let mut gb = new();
    gb.set_audio_sample_rate(48_000.0);
    run(&mut gb, warmup);
    // Stop off a frame boundary, in the middle of a line.
    for _ in 0..1234 {
        let _ = gb.step();
    }
    // Host-side output buffers are not part of the state: drain them.
    gb.take_stereo_audio(&mut Vec::new());
    gb.take_serial_output(&mut Vec::new());
    let state = gb.save_state();
    let first = run(&mut gb, frames);
    let end = gb.save_state();

    gb.load_state(&state).unwrap();
    assert_eq!(gb.save_state(), state, "save after load is identical");
    assert_eq!(run(&mut gb, frames), first, "replay after load");
    assert_eq!(gb.save_state(), end);

    let mut fresh = new();
    fresh.set_audio_sample_rate(48_000.0);
    fresh.load_state(&state).unwrap();
    assert_eq!(fresh.model(), gb.model());
    assert_eq!(run(&mut fresh, frames), first, "replay on a fresh machine");
    assert_eq!(fresh.save_state(), end);
}

#[test]
fn replay_is_identical_dmg() {
    check_replay(&synthetic(false), None, 5, 20);
}

#[test]
fn replay_is_identical_cgb_double_speed() {
    let rom = synthetic(true);
    let mut gb = GameBoy::new(&rom).unwrap();
    gb.run_frame().unwrap();
    assert_eq!(gb.model(), Model::Cgb);
    assert!(gb.bus.double_speed());
    check_replay(&rom, None, 5, 20);
}

#[test]
fn replay_is_identical_cgb_running_dmg_cartridge() {
    check_replay(&synthetic(false), Some(Model::Cgb), 5, 20);
}

#[test]
fn replay_is_identical_on_other_models() {
    for model in [
        Model::Dmg0,
        Model::Mgb,
        Model::Sgb,
        Model::Sgb2,
        Model::Cgb0,
    ] {
        check_replay(&synthetic(false), Some(model), 2, 5);
    }
}

#[test]
fn replay_is_identical_on_agb() {
    check_replay(&synthetic(false), Some(Model::Agb), 2, 5);
    check_replay(&synthetic(true), Some(Model::Agb), 2, 5);
}

#[test]
fn state_keeps_undocumented_cgb_registers() {
    let mut gb = GameBoy::new(&synthetic(true)).unwrap();
    for (addr, value) in [
        (0xFF72, 0x12),
        (0xFF73, 0x34),
        (0xFF74, 0x56),
        (0xFF75, 0xFF),
    ] {
        gb.bus.write(addr, value);
    }
    let state = gb.save_state();
    for addr in 0xFF72..=0xFF75 {
        gb.bus.write(addr, 0);
    }
    gb.load_state(&state).unwrap();
    let regs: Vec<u8> = (0xFF72..=0xFF75).map(|a| gb.bus.peek(a)).collect();
    assert_eq!(regs, [0x12, 0x34, 0x56, 0xFF]);
}

#[test]
fn version_1_states_still_load() {
    // Version 1 is version 2 without `$FF72-$FF75`, the last 4 bytes.
    let mut gb = GameBoy::new(&synthetic(true)).unwrap();
    gb.run_frame().unwrap();
    gb.bus.write(0xFF72, 0x12);
    let state = gb.save_state();
    let mut v1 = state[..state.len() - 4].to_vec();
    v1[8..10].copy_from_slice(&1u16.to_le_bytes());
    gb.run_frame().unwrap();
    gb.load_state(&v1).unwrap();
    assert_eq!(gb.bus.peek(0xFF72), 0x00);
    gb.bus.write(0xFF72, 0x12);
    assert_eq!(gb.save_state(), state);
}

#[test]
fn state_restores_memory_and_registers() {
    let mut gb = GameBoy::new(&synthetic(false)).unwrap();
    gb.run_frame().unwrap();
    // The synthetic program does make sound.
    let mut audio = Vec::new();
    gb.take_audio(&mut audio);
    assert!(audio.iter().any(|&s| s.abs() > 0.01));
    let state = gb.save_state();
    let (pc, ram, ly) = (
        gb.cpu.pc,
        gb.bus.cartridge.ram().to_vec(),
        gb.bus.peek(0xFF44),
    );
    for _ in 0..10 {
        gb.run_frame().unwrap();
    }
    gb.bus.write(0xC000, 0x5A);
    gb.load_state(&state).unwrap();
    assert_eq!(gb.cpu.pc, pc);
    assert_eq!(gb.bus.cartridge.ram(), &ram[..]);
    assert_eq!(gb.bus.peek(0xFF44), ly);
    assert_eq!(gb.bus.peek(0xC000), 0x00);
}

/// Every rejected load must leave the machine exactly as it was.
fn assert_rejected(gb: &mut GameBoy, data: &[u8], expected: Option<StateError>) {
    let before = gb.save_state();
    let err = gb.load_state(data).expect_err("load must fail");
    if let Some(e) = expected {
        assert_eq!(err, e);
    }
    assert!(!err.to_string().is_empty());
    assert_eq!(gb.save_state(), before, "failed load changed the machine");
}

#[test]
fn wrong_rom_is_rejected() {
    let mut gb = GameBoy::new(&synthetic(false)).unwrap();
    gb.run_frame().unwrap();
    let state = gb.save_state();
    let mut other_rom = synthetic(false);
    other_rom[0x7FFF] = 1;
    let mut other = GameBoy::new(&other_rom).unwrap();
    assert!(matches!(
        other.load_state(&state),
        Err(StateError::RomMismatch { .. })
    ));
    assert_rejected(&mut other, &state, None);
}

#[test]
fn truncated_and_garbage_states_are_rejected() {
    let mut gb = GameBoy::new(&synthetic(true)).unwrap();
    gb.run_frame().unwrap();
    let state = gb.save_state();
    gb.run_frame().unwrap();

    for cut in [0, 3, 10, 13, 14, 40, state.len() / 2, state.len() - 1] {
        let expected = if cut < 4 {
            None
        } else {
            Some(StateError::Truncated)
        };
        assert_rejected(&mut gb, &state[..cut], expected);
    }
    assert_rejected(&mut gb, b"not a save state", Some(StateError::BadMagic));

    let mut bad = state.clone();
    bad[4..8].copy_from_slice(b"NES\0");
    assert_rejected(&mut gb, &bad, None);
    assert!(matches!(
        gb.load_state(&bad),
        Err(StateError::WrongSystem { .. })
    ));

    let mut bad = state.clone();
    bad[8..10].copy_from_slice(&(STATE_VERSION + 1).to_le_bytes());
    assert_rejected(&mut gb, &bad, None);

    let mut bad = state.clone();
    bad.push(0);
    assert_rejected(&mut gb, &bad, None);

    // Header (14) + A..L (8) + SP, PC (4): IME, a bool.
    let mut bad = state.clone();
    bad[26] = 2;
    assert_rejected(&mut gb, &bad, None);

    // F with low bits set.
    let mut bad = state.clone();
    bad[15] |= 0x0F;
    assert_rejected(&mut gb, &bad, None);

    gb.load_state(&state).unwrap();
}

/// Corrupting single bytes anywhere must never panic, neither while
/// loading nor while running the loaded state.
#[test]
fn corrupt_states_never_panic() {
    for cgb in [false, true] {
        let mut gb = GameBoy::new(&synthetic(cgb)).unwrap();
        gb.run_frame().unwrap();
        let state = gb.save_state();
        for i in (14..state.len()).step_by(173) {
            for v in [0xFF, 0x80] {
                let mut bad = state.clone();
                bad[i] = v;
                let mut copy = gb.clone();
                if copy.load_state(&bad).is_ok() {
                    let _ = copy.run_frame();
                }
            }
        }
    }
}

/// The same replay check on real test ROMs (MBC1, CGB, sound).
#[test]
fn replay_is_identical_on_test_roms() {
    let roms = [
        "gb-blargg/cpu_instrs.gb",
        "acid2/dmg-acid2.gb",
        "acid2/cgb-acid2.gbc",
        "gb-sound/dmg/03-trigger.gb",
        "gb-sound/cgb/03-trigger.gb",
    ];
    let mut ran = 0;
    for name in roms {
        let path = common::testdata(name);
        let Ok(data) = fs::read(&path) else {
            continue;
        };
        eprintln!("save state replay: {name}");
        check_replay(&data, None, 30, 60);
        ran += 1;
    }
    if ran == 0 {
        common::skip("skipping save state ROM replay: no ROMs (run scripts/fetch-gb-testdata.sh)");
    }
}
