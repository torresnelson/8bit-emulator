//! Super FX integration: a synthetic GSU-2 cartridge whose 65816 program
//! copies a WRAM routine, starts a GSU program by writing R15 and waits
//! for the GSU IRQ, plus save states taken while the GSU runs.

use retro_state::{HEADER_SIZE, Snapshot, StateWriter};
use snes_core::{Cartridge, Coprocessor, RunState, Snes, StateError, WRAM_SIZE};

/// Size of the synthetic image (64K, LoROM layout).
const ROM_SIZE: usize = 0x1_0000;
/// Game Pak RAM declared in the header (`$FFBD` = 5: 32K).
const RAM_SIZE: usize = 0x8000;
/// GSU loop count; long enough for the SNES to look at the buses while
/// the GSU runs (4096 passes of 3 cached opcodes, 4 bytes).
const LOOPS: u16 = 0x1000;
/// Byte at `$00:FFEE` in the ROM (the unused native IRQ vector).
const ROM_FFEE: u8 = 0x34;

/// The 65816 side (`$8000`): copy the WRAM routine with `MVN` and jump
/// there. The GSU must be started from WRAM: once `GO` is set, ROM
/// reads return the dummy vectors.
#[rustfmt::skip]
const SNES_MAIN: &[u8] = &[
    0x78,                   // SEI
    0x18, 0xFB,             // CLC; XCE
    0xC2, 0x30,             // REP #$30
    0xA2, 0x00, 0xA0,       // LDX #$A000
    0xA0, 0x00, 0x01,       // LDY #$0100
    0xA9, 0x7F, 0x00,       // LDA #$007F
    0x54, 0x00, 0x00,       // MVN $00,$00
    0xE2, 0x30,             // SEP #$30
    0x5C, 0x00, 0x01, 0x00, // JML $000100
];

/// Offset of the `CLSR` value in [`SNES_WRAM`].
const CLSR_OPERAND: usize = 1;

/// The WRAM routine (`$0100`, from ROM `$A000`): set `CLSR` and `SCMR`
/// (RON, RAN), R15 = `$9000` (writing `$301F` sets `GO`; `PBR` is 0
/// from power-on), sample ROM, RAM and `SFR` while the GSU runs, `WAI`
/// for its IRQ (I is set, so the CPU just resumes), read `SFR` high
/// (clears the IRQ) and the buses again.
#[rustfmt::skip]
const SNES_WRAM: &[u8] = &[
    0xA9, 0x00,             // LDA #$00     (CLSR: 10.74 MHz)
    0x8D, 0x39, 0x30,       // STA $3039
    0xA9, 0x18,             // LDA #$18
    0x8D, 0x3A, 0x30,       // STA $303A    (SCMR: RON | RAN)
    0x9C, 0x1E, 0x30,       // STZ $301E    (R15 low)
    0xA9, 0x90,             // LDA #$90
    0x8D, 0x1F, 0x30,       // STA $301F    (R15 high, GO)
    0xAD, 0xEE, 0xFF,       // LDA $FFEE    -> $0C (dummy vector)
    0x8D, 0x00, 0x02,       // STA $0200
    0xAF, 0x10, 0x00, 0x70, // LDA $700010  -> open bus ($70)
    0x8D, 0x01, 0x02,       // STA $0201
    0xAD, 0x30, 0x30,       // LDA $3030    -> GO set
    0x8D, 0x02, 0x02,       // STA $0202
    0xCB,                   // WAI
    0xAD, 0x31, 0x30,       // LDA $3031    -> IRQ set
    0x8D, 0x03, 0x02,       // STA $0203
    0xAD, 0xEE, 0xFF,       // LDA $FFEE    -> ROM byte
    0x8D, 0x04, 0x02,       // STA $0204
    0xAF, 0x10, 0x00, 0x70, // LDA $700010  -> GSU result
    0x8D, 0x05, 0x02,       // STA $0205
    0xAF, 0x11, 0x00, 0x70, // LDA $700011
    0x8D, 0x06, 0x02,       // STA $0206
    0xAD, 0x31, 0x30,       // LDA $3031    -> IRQ clear
    0x8D, 0x07, 0x02,       // STA $0207
    0xDB,                   // STP
];

/// The GSU side (`$00:9000`): run from the code cache, count R3 down
/// from [`LOOPS`], then store R1 = `$0142` at RAM `$0010` and `STOP`.
#[rustfmt::skip]
const GSU_PROGRAM: &[u8] = &[
    0x02,                   // CACHE (CBR = $9000)
    0xF3, LOOPS as u8, (LOOPS >> 8) as u8, // IWT R3,#LOOPS
    0xE3,                   // loop: DEC R3
    0x08, 0xFD,             // BNE loop
    0x01,                   // NOP (delay slot)
    0xF1, 0x42, 0x01,       // IWT R1,#$0142
    0xF2, 0x10, 0x00,       // IWT R2,#$0010
    0xB1,                   // FROM R1
    0x32,                   // STW (R2)
    0x00,                   // STOP
    0x01,                   // NOP
    0x01, 0x01,
];

fn superfx_rom() -> Vec<u8> {
    let mut rom = vec![0u8; ROM_SIZE];
    rom[..SNES_MAIN.len()].copy_from_slice(SNES_MAIN);
    rom[0x1000..0x1000 + GSU_PROGRAM.len()].copy_from_slice(GSU_PROGRAM);
    rom[0x2000..0x2000 + SNES_WRAM.len()].copy_from_slice(SNES_WRAM);
    let hdr = 0x7FC0;
    rom[hdr..hdr + 21].copy_from_slice(b"SUPER FX TEST        ");
    rom[hdr - 3] = 0x05; // $FFBD: 32K expansion (Game Pak) RAM
    rom[hdr + 0x15] = 0x20;
    rom[hdr + 0x16] = 0x15; // GSU + RAM + battery
    rom[hdr + 0x17] = 0x06;
    rom[hdr + 0x19] = 0x01;
    rom[hdr + 0x1A] = 0x33; // extended header present
    let checksum: u16 = 0x1234;
    rom[hdr + 0x1C..hdr + 0x1E].copy_from_slice(&(!checksum).to_le_bytes());
    rom[hdr + 0x1E..hdr + 0x20].copy_from_slice(&checksum.to_le_bytes());
    rom[0x7FEE] = ROM_FFEE;
    rom[0x7FFC..0x7FFE].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn gsu(snes: &Snes) -> &snes_core::Gsu {
    &snes.bus.superfx.as_ref().expect("Super FX board").gsu
}

/// Steps until the GSU has been started.
fn run_until_go(snes: &mut Snes) {
    for _ in 0..10_000 {
        snes.step();
        if gsu(snes).running() {
            return;
        }
    }
    panic!("the SNES never started the GSU");
}

/// Steps until the 65816 executes `STP`.
fn run_until_stp(snes: &mut Snes) {
    for _ in 0..100_000 {
        if snes.run_state() == RunState::Stopped {
            return;
        }
        snes.step();
    }
    panic!("the SNES never reached STP");
}

#[test]
fn header_selects_superfx_board_and_ram_size() {
    let cart = Cartridge::from_bytes(&superfx_rom()).unwrap();
    assert_eq!(cart.header.coprocessor, Some(Coprocessor::SuperFx));
    assert_eq!(cart.header.expansion_ram_size, RAM_SIZE);
    assert!(cart.has_superfx());
    assert!(cart.require_supported().is_ok());
    assert_eq!(cart.sram().len(), RAM_SIZE);
    let snes = Snes::new(&superfx_rom()).unwrap();
    assert!(!gsu(&snes).running());
}

#[test]
fn snes_starts_gsu_program_and_gets_its_irq() {
    let mut snes = Snes::new(&superfx_rom()).unwrap();
    run_until_go(&mut snes);
    let started = snes.bus.master_clock();
    assert!(!snes.bus.irq_line());
    run_until_stp(&mut snes);
    let w = &snes.bus.wram;
    assert_eq!(w[0x200], 0x0C, "ROM reads give the dummy vectors (RON)");
    assert_eq!(w[0x201], 0x70, "RAM reads are open bus (RAN)");
    assert_eq!(w[0x202] & 0x20, 0x20, "GO while running");
    assert_eq!(w[0x203] & 0x80, 0x80, "STOP raised the IRQ flag");
    assert_eq!(w[0x204], ROM_FFEE, "ROM back after STOP");
    assert_eq!([w[0x205], w[0x206]], [0x42, 0x01], "GSU result via SNES");
    assert_eq!(w[0x207] & 0x80, 0, "reading SFR cleared the IRQ");
    assert_eq!(&snes.sram()[0x10..0x12], &[0x42, 0x01]);
    assert!(!gsu(&snes).running());
    assert!(!snes.bus.irq_line());
    // The loop took real time on the GSU clock (10.74 MHz: 2 master
    // cycles per cached opcode byte, 4 bytes per pass).
    let took = snes.bus.master_clock() - started;
    assert!(took > 6 * u64::from(LOOPS), "GSU ran for {took} cycles");
}

#[test]
fn fast_clock_finishes_sooner() {
    let mut rom = superfx_rom();
    rom[0x2000 + CLSR_OPERAND] = 1; // CLSR = 1: 21.48 MHz
    let time = |rom: &[u8]| {
        let mut snes = Snes::new(rom).unwrap();
        run_until_go(&mut snes);
        let start = snes.bus.master_clock();
        run_until_stp(&mut snes);
        assert_eq!(&snes.sram()[0x10..0x12], &[0x42, 0x01]);
        snes.bus.master_clock() - start
    };
    let slow = time(&superfx_rom());
    let fast = time(&rom);
    assert!(fast * 3 < slow * 2, "fast {fast} vs slow {slow}");
}

#[test]
fn pal_console_keeps_the_gsu_on_its_own_clock() {
    let mut pal = superfx_rom();
    pal[0x7FC0 + 0x19] = 0x02; // Europe
    let time = |rom: &[u8]| {
        let mut snes = Snes::new(rom).unwrap();
        run_until_go(&mut snes);
        let start = snes.bus.master_clock();
        run_until_stp(&mut snes);
        assert_eq!(&snes.sram()[0x10..0x12], &[0x42, 0x01]);
        snes.bus.master_clock() - start
    };
    let ntsc = time(&superfx_rom());
    let pal = time(&pal);
    // The 21.477 MHz GSU gets more done per (slower) PAL master cycle:
    // about 0.9% of the 32K-cycle loop.
    assert!(pal + 200 < ntsc, "PAL {pal} vs NTSC {ntsc}");
}

#[test]
fn irq_wakes_the_cpu_only_when_not_masked() {
    let mut snes = Snes::new(&superfx_rom()).unwrap();
    run_until_go(&mut snes);
    // CFGR bit 7 masks the IRQ: STOP leaves the line low and the CPU
    // stays in WAI.
    snes.bus.write(0x00_3037, 0x80);
    for _ in 0..20_000 {
        snes.step();
    }
    assert!(!gsu(&snes).running());
    assert_eq!(&snes.sram()[0x10..0x12], &[0x42, 0x01]);
    assert!(!snes.bus.irq_line());
    assert_eq!(snes.run_state(), RunState::Waiting);
}

#[test]
fn save_state_mid_program_replays_identically() {
    let mut snes = Snes::new(&superfx_rom()).unwrap();
    run_until_go(&mut snes);
    for _ in 0..200 {
        snes.step();
    }
    assert!(gsu(&snes).running(), "still mid-program");
    let state = snes.save_state();

    let mut fresh = Snes::new(&superfx_rom()).unwrap();
    fresh.load_state(&state).unwrap();
    assert_eq!(fresh.save_state(), state);
    assert!(gsu(&fresh).running());
    assert_eq!(gsu(&fresh).reg(15), gsu(&snes).reg(15));

    run_until_stp(&mut snes);
    run_until_stp(&mut fresh);
    assert_eq!(fresh.save_state(), snes.save_state());
    assert_eq!(&fresh.sram()[0x10..0x12], &[0x42, 0x01]);
    assert_eq!(fresh.bus.wram[0x200..0x208], snes.bus.wram[0x200..0x208]);

    // A plain board does not take a Super FX state.
    let mut plain = superfx_rom();
    plain[0x7FC0 + 0x16] = 0x02;
    let mut other = Snes::new(&plain).unwrap();
    assert!(matches!(
        other.load_state(&state),
        Err(StateError::RomMismatch { .. })
    ));
}

#[test]
fn damaged_gsu_state_is_rejected_without_panicking() {
    let mut snes = Snes::new(&superfx_rom()).unwrap();
    run_until_go(&mut snes);
    for _ in 0..200 {
        snes.step();
    }
    let state = snes.save_state();
    // The GSU follows the header, the 65816 (27 bytes), WRAM, the
    // length-prefixed Game Pak RAM and the DSP-1 presence flag.
    let gsu_at = HEADER_SIZE + 27 + WRAM_SIZE + 4 + RAM_SIZE + 1;
    let mut w = StateWriter::new();
    gsu(&snes).save(&mut w);
    let gsu_bytes = w.finish();
    assert_eq!(&state[gsu_at..gsu_at + gsu_bytes.len()], &gsu_bytes[..]);
    let clock_at = gsu_at + gsu_bytes.len();

    let before = snes.save_state();
    let check_unchanged = |snes: &Snes| assert_eq!(snes.save_state(), before);

    // Truncated inside the GSU or its clock.
    for len in gsu_at..clock_at + 8 {
        assert_eq!(snes.load_state(&state[..len]), Err(StateError::Truncated));
    }
    check_unchanged(&snes);

    // A GSU clock ahead of the master clock.
    let mut bad = state.clone();
    bad[clock_at..clock_at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(
        snes.load_state(&bad),
        Err(StateError::Invalid("GSU clock position"))
    );
    check_unchanged(&snes);

    // Any byte of the GSU set to $FF loads or fails, never panics, and
    // a loaded machine keeps running.
    for i in gsu_at..clock_at {
        let mut bad = state.clone();
        bad[i] = 0xFF;
        let mut probe = snes.clone();
        if probe.load_state(&bad).is_ok() {
            for _ in 0..2_000 {
                probe.step();
            }
        } else {
            check_unchanged(&probe);
        }
    }
}
