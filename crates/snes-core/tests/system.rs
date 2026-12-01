//! `Snes` system tests on hand-assembled 32K LoROM images: CPU timing
//! through the bus, NMI delivery, DMA, `STP` and reset, the APU ports
//! and the frame API.

use snes_core::{Coprocessor, Error, FRAME_RATE_NTSC, FRAME_RATE_PAL, RunState, Snes};

/// A 32K LoROM image: `program` at `$00:8000` (the reset vector), the
/// native and emulation NMI vectors pointing at `nmi` (placed at
/// `$00:9000`), the given chipset and country bytes.
fn rom_with(program: &[u8], nmi: &[u8], chipset: u8, country: u8) -> Vec<u8> {
    let mut rom = vec![0u8; 0x8000];
    rom[..program.len()].copy_from_slice(program);
    rom[0x1000..0x1000 + nmi.len()].copy_from_slice(nmi);
    let hdr = 0x7FC0;
    rom[hdr..hdr + 21].copy_from_slice(b"SYSTEM TEST          ");
    rom[hdr + 0x15] = 0x20;
    rom[hdr + 0x16] = chipset;
    rom[hdr + 0x17] = 0x08;
    rom[hdr + 0x19] = country;
    let checksum: u16 = 0x1234;
    rom[hdr + 0x1C..hdr + 0x1E].copy_from_slice(&(!checksum).to_le_bytes());
    rom[hdr + 0x1E..hdr + 0x20].copy_from_slice(&checksum.to_le_bytes());
    for vector in [0x7FEA, 0x7FFA] {
        rom[vector..vector + 2].copy_from_slice(&0x9000u16.to_le_bytes());
    }
    rom[0x7FFC..0x7FFE].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn rom(program: &[u8]) -> Vec<u8> {
    rom_with(program, &[0x40], 0x00, 0x01)
}

#[test]
fn rejects_coprocessor_boards() {
    // Chipset $35: SA-1 with RAM and battery.
    let err = Snes::new(&rom_with(&[0x78], &[0x40], 0x35, 0x01)).unwrap_err();
    assert_eq!(err, Error::UnsupportedCoprocessor(Coprocessor::Sa1));
    assert!(err.to_string().contains("Sa1"));
    // Chipset $13: Super FX with RAM (emulated).
    assert!(Snes::new(&rom_with(&[0x78], &[0x40], 0x13, 0x01)).is_ok());
    // Chipset $03: DSP (DSP-1, emulated).
    assert!(Snes::new(&rom_with(&[0x78], &[0x40], 0x03, 0x01)).is_ok());
    assert!(matches!(
        Snes::new(&[0; 100]),
        Err(Error::RomTooSmall { .. })
    ));
}

#[test]
fn runs_code_and_stops() {
    // SEI; LDA #$AB; STA $7E0010; STA $0011; STP
    let mut snes = Snes::new(&rom(&[
        0x78, 0xA9, 0xAB, 0x8F, 0x10, 0x00, 0x7E, 0x8D, 0x11, 0x00, 0xDB,
    ]))
    .unwrap();
    assert!(snes.run_frame());
    assert_eq!(snes.run_state(), RunState::Stopped);
    assert_eq!(snes.bus.wram[0x10], 0xAB);
    assert_eq!(snes.bus.wram[0x11], 0xAB);
    // Stopped, the clock still runs and frames still complete.
    assert!(snes.run_frame());
}

#[test]
fn charges_master_cycles_per_bus_cycle() {
    // NOP at $00:8000 (slow ROM): one 8-cycle fetch, one 6-cycle idle.
    let mut snes = Snes::new(&rom(&[0xEA, 0xEA])).unwrap();
    assert_eq!(snes.step(), 14);
    // LDA $00 (WRAM, 8): opcode 8 + operand 8 + data 8.
    let mut snes = Snes::new(&rom(&[0xA5, 0x00])).unwrap();
    assert_eq!(snes.step(), 24);
    // LDA $2100 (fast I/O, 6): 8 + 8 + 8 + 6.
    let mut snes = Snes::new(&rom(&[0xAD, 0x00, 0x21])).unwrap();
    assert_eq!(snes.step(), 30);
    // LDA $4016 (joypad port, 12): 8 + 8 + 8 + 12.
    let mut snes = Snes::new(&rom(&[0xAD, 0x16, 0x40])).unwrap();
    assert_eq!(snes.step(), 36);
}

#[test]
fn delivers_vblank_nmi() {
    // LDA #$80; STA $4200; loop: WAI; BRA loop
    // NMI: INC $20; RTI  (emulation mode, 8-bit)
    let program = [0xA9, 0x80, 0x8D, 0x00, 0x42, 0xCB, 0x80, 0xFD];
    let nmi = [0xE6, 0x20, 0x40];
    let mut snes = Snes::new(&rom_with(&program, &nmi, 0, 1)).unwrap();
    for _ in 0..5 {
        assert!(snes.run_frame());
    }
    // One NMI per VBlank; the fifth fires as `run_frame` returns.
    let n = snes.bus.wram[0x20];
    assert!((4..=5).contains(&n), "NMI count {n}");
}

#[test]
fn runs_general_dma() {
    // Copies 4 ROM bytes at $00:8100 to WRAM $0040 through $2180.
    #[rustfmt::skip]
    let mut program = vec![
        0xA9, 0x40, 0x8D, 0x81, 0x21, // LDA #$40; STA $2181
        0x9C, 0x82, 0x21,             // STZ $2182
        0x9C, 0x83, 0x21,             // STZ $2183
        0x9C, 0x00, 0x43,             // STZ $4300 (A -> B, mode 0)
        0xA9, 0x80, 0x8D, 0x01, 0x43, // LDA #$80; STA $4301 (BBAD = $80)
        0x9C, 0x02, 0x43,             // STZ $4302
        0xA9, 0x81, 0x8D, 0x03, 0x43, // LDA #$81; STA $4303 (A1T = $8100)
        0x9C, 0x04, 0x43,             // STZ $4304 (bank 0)
        0xA9, 0x04, 0x8D, 0x05, 0x43, // LDA #$04; STA $4305
        0x9C, 0x06, 0x43,             // STZ $4306 (4 bytes)
        0xA9, 0x01, 0x8D, 0x0B, 0x42, // LDA #$01; STA $420B
        0xDB,                         // STP
    ];
    program.resize(0x100, 0);
    program.extend_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    let mut snes = Snes::new(&rom(&program)).unwrap();
    snes.run_frame();
    assert_eq!(&snes.bus.wram[0x40..0x44], &[0xDE, 0xAD, 0xBE, 0xEF]);
}

#[test]
fn reset_keeps_wram_and_leaves_stp() {
    // LDA $30; INC A; STA $30; STP
    let mut snes = Snes::new(&rom(&[0xA5, 0x30, 0x1A, 0x85, 0x30, 0xDB])).unwrap();
    snes.bus.wram[0x30] = 0;
    snes.run_frame();
    assert_eq!(snes.run_state(), RunState::Stopped);
    snes.reset();
    assert_eq!(snes.run_state(), RunState::Running);
    snes.run_frame();
    let count = snes.bus.wram[0x30];
    snes.power_cycle();
    snes.run_frame();
    assert_eq!((count, snes.bus.wram[0x30]), (2, 1));
}

#[test]
fn apu_ports_show_ipl_signature() {
    // Spin, then read the ports from the test.
    let mut snes = Snes::new(&rom(&[0x80, 0xFE])).unwrap();
    snes.run_frame();
    assert_eq!(snes.bus.read(0x2140), 0xAA);
    assert_eq!(snes.bus.read(0x2141), 0xBB);
}

#[test]
fn frame_geometry_and_rate() {
    let ntsc = Snes::new(&rom(&[0x80, 0xFE])).unwrap();
    assert_eq!((ntsc.width(), ntsc.height()), (256, 224));
    assert_eq!(ntsc.framebuffer().len(), 256 * 224);
    assert!((ntsc.frame_rate() - 60.0988).abs() < 1e-3);
    assert!((FRAME_RATE_NTSC - 60.0988).abs() < 1e-3);
    // Country $02 (Europe) is PAL.
    let pal = Snes::new(&rom_with(&[0x80, 0xFE], &[0x40], 0, 0x02)).unwrap();
    assert!((pal.frame_rate() - 50.007).abs() < 1e-3);
    assert!((FRAME_RATE_PAL - 50.007).abs() < 1e-3);
}

#[test]
fn frame_size_follows_hires_and_interlace() {
    // LDA #$05; STA $2105 (mode 5); LDA #$01; STA $2133 (interlace);
    // LDA #$0F; STA $2100 (display on); BRA *
    let mut snes = Snes::new(&rom(&[
        0xA9, 0x05, 0x8D, 0x05, 0x21, 0xA9, 0x01, 0x8D, 0x33, 0x21, 0xA9, 0x0F, 0x8D, 0x00, 0x21,
        0x80, 0xFE,
    ]))
    .unwrap();
    // Interlace is latched at the start of a frame, hi-res per line.
    assert!(snes.run_frame());
    assert_eq!((snes.width(), snes.height()), (512, 224));
    assert!(snes.run_frame());
    assert_eq!((snes.width(), snes.height()), (512, 448));
    assert_eq!(snes.framebuffer().len(), 512 * 448);
}

#[test]
fn produces_audio_samples() {
    let mut snes = Snes::new(&rom(&[0x80, 0xFE])).unwrap();
    snes.set_sample_rate(32_000.0);
    for _ in 0..10 {
        snes.run_frame();
    }
    let mut out = Vec::new();
    snes.take_samples(&mut out);
    // About 10 / 60 s of stereo at 32 kHz.
    assert!((10_000..11_400).contains(&out.len()), "{}", out.len());
}
