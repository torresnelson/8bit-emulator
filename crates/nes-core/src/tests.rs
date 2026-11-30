use alloc::vec;
use alloc::vec::Vec;

use super::*;

/// Builds an iNES image. PRG bank `n` is filled with byte `n + 1`, CHR
/// with `$CC`; the last PRG bank holds the reset vector `$8000` unless
/// overwritten by the caller.
fn ines(prg_banks: u8, chr_banks: u8, flags6: u8, flags7: u8) -> Vec<u8> {
    let mut data = vec![0u8; HEADER_SIZE];
    data[0..4].copy_from_slice(b"NES\x1A");
    data[4] = prg_banks;
    data[5] = chr_banks;
    data[6] = flags6;
    data[7] = flags7;
    if flags6 & 0x04 != 0 {
        data.extend_from_slice(&[0xEE; TRAINER_SIZE]);
    }
    for bank in 0..prg_banks {
        data.extend(core::iter::repeat_n(bank + 1, PRG_UNIT));
    }
    data.extend(core::iter::repeat_n(
        0xCC,
        usize::from(chr_banks) * CHR_UNIT,
    ));
    data
}

/// Offset of the PRG ROM in an image built by [`ines`] without trainer.
fn prg_offset(addr_in_prg: usize) -> usize {
    HEADER_SIZE + addr_in_prg
}

// ---- Header parsing ----

#[test]
fn parses_nrom_128_header() {
    let h = Header::parse(&ines(1, 1, 0x00, 0x00)).unwrap();
    assert_eq!(h.format, Format::INes);
    assert_eq!(h.mapper, 0);
    assert_eq!(h.prg_rom_size, 16 * 1024);
    assert_eq!(h.chr_rom_size, 8 * 1024);
    assert_eq!(h.mirroring, Mirroring::Horizontal);
    assert!(!h.battery && !h.trainer);
}

#[test]
fn parses_mirroring_and_flags() {
    let h = Header::parse(&ines(1, 0, 0x03, 0x00)).unwrap();
    assert_eq!(h.mirroring, Mirroring::Vertical);
    assert!(h.battery);
    assert_eq!(h.chr_rom_size, 0);
    let h = Header::parse(&ines(1, 0, 0x09, 0x00)).unwrap();
    assert_eq!(h.mirroring, Mirroring::FourScreen);
}

#[test]
fn parses_mapper_number() {
    // Mapper 0x42: low nibble in flags 6, high nibble in flags 7.
    let h = Header::parse(&ines(1, 1, 0x20, 0x40)).unwrap();
    assert_eq!(h.mapper, 0x42);
}

#[test]
fn detects_nes2_header() {
    let mut data = ines(2, 1, 0x10, 0x28);
    data[8] = 0x31; // submapper 3, mapper bits 8-11 = 1
    let h = Header::parse(&data).unwrap();
    assert_eq!(h.format, Format::Nes2);
    assert_eq!(h.mapper, 0x121);
    assert_eq!(h.submapper, 3);
    assert_eq!(h.prg_rom_size, 32 * 1024);
}

#[test]
fn nes2_size_msb_and_exponent_notation() {
    let mut data = ines(1, 0, 0x00, 0x08);
    data[9] = 0x01; // PRG units = $101
    assert_eq!(Header::parse(&data).unwrap().prg_rom_size, 0x101 * PRG_UNIT);
    data[9] = 0x0F;
    assert_eq!(Header::parse(&data), Err(Error::UnsupportedSizeEncoding));
}

#[test]
fn archaic_ines_ignores_flags7_mapper_nibble() {
    let mut data = ines(1, 1, 0x00, 0x40);
    data[12..16].copy_from_slice(b"Disk");
    assert_eq!(Header::parse(&data).unwrap().mapper, 0);
}

#[test]
fn rejects_bad_magic() {
    let mut data = ines(1, 1, 0, 0);
    data[3] = 0x00;
    assert_eq!(Header::parse(&data), Err(Error::BadMagic));
    assert_eq!(Cartridge::from_ines(&data).unwrap_err(), Error::BadMagic);
}

#[test]
fn rejects_short_header() {
    assert_eq!(
        Header::parse(b"NES\x1A"),
        Err(Error::Truncated {
            expected: 16,
            actual: 4
        })
    );
}

#[test]
fn rejects_truncated_rom() {
    let mut data = ines(2, 1, 0, 0);
    data.truncate(HEADER_SIZE + PRG_UNIT);
    assert_eq!(
        Cartridge::from_ines(&data).unwrap_err(),
        Error::Truncated {
            expected: HEADER_SIZE + 2 * PRG_UNIT + CHR_UNIT,
            actual: HEADER_SIZE + PRG_UNIT
        }
    );
}

#[test]
fn rejects_unsupported_mapper() {
    let data = ines(2, 1, 0x10, 0x00); // MMC1
    assert_eq!(
        Cartridge::from_ines(&data).unwrap_err(),
        Error::UnsupportedMapper { mapper: 1 }
    );
}

#[test]
fn rejects_bad_nrom_prg_size() {
    let data = ines(4, 1, 0, 0);
    assert_eq!(
        Cartridge::from_ines(&data).unwrap_err(),
        Error::UnsupportedPrgSize { size: 4 * PRG_UNIT }
    );
    let data = ines(0, 1, 0, 0);
    assert_eq!(
        Cartridge::from_ines(&data).unwrap_err(),
        Error::UnsupportedPrgSize { size: 0 }
    );
}

#[test]
fn skips_trainer() {
    let cart = Cartridge::from_ines(&ines(1, 1, 0x04, 0)).unwrap();
    assert!(cart.header.trainer);
    assert_eq!(cart.prg_rom.len(), PRG_UNIT);
    assert!(cart.prg_rom.iter().all(|&b| b == 1));
    assert!(cart.chr_rom.iter().all(|&b| b == 0xCC));
}

// ---- Memory map ----

fn nes_with(mut data: Vec<u8>, program: &[u8]) -> Nes {
    // Program at $8000 (start of PRG), reset vector at the end of PRG.
    let prg_len = usize::from(data[4]) * PRG_UNIT;
    let start = prg_offset(0);
    data[start..start + program.len()].copy_from_slice(program);
    let vector = prg_offset(prg_len - 4);
    data[vector..vector + 2].copy_from_slice(&0x8000u16.to_le_bytes());
    Nes::from_ines(&data).unwrap()
}

#[test]
fn nrom_128_is_mirrored_at_c000() {
    let nes = nes_with(ines(1, 1, 0, 0), &[0xA9, 0x42]);
    assert_eq!(nes.bus.peek(0x8000), 0xA9);
    assert_eq!(nes.bus.peek(0xC000), 0xA9);
    assert_eq!(nes.bus.peek(0x8123), nes.bus.peek(0xC123));
    assert_eq!(nes.bus.peek(0xFFFC), 0x00);
    assert_eq!(nes.bus.peek(0xFFFD), 0x80);
}

#[test]
fn nrom_256_maps_both_banks() {
    let nes = nes_with(ines(2, 1, 0, 0), &[0xEA]);
    assert_eq!(nes.bus.peek(0x8000), 0xEA);
    assert_eq!(nes.bus.peek(0x8001), 1);
    assert_eq!(nes.bus.peek(0xC000), 2);
}

#[test]
fn power_on_state() {
    let nes = nes_with(ines(1, 1, 0, 0), &[]);
    let r = nes.cpu.registers();
    assert_eq!((r.pc, r.sp, r.p, r.cycles), (0x8000, 0xFD, 0x24, 7));
    assert!(!nes.cpu.config.decimal_mode);
}

#[test]
fn ram_is_mirrored_to_1fff() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    nes.bus.write(0x0001, 0x5A);
    for mirror in [0x0001, 0x0801, 0x1001, 0x1801] {
        assert_eq!(nes.bus.read(mirror), 0x5A);
    }
    nes.bus.write(0x1FFF, 0x77);
    assert_eq!(nes.bus.read(0x07FF), 0x77);
}

#[test]
fn ppu_and_apu_registers_are_stubbed() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    // Writes are ignored and do not reach RAM or ROM.
    nes.bus.write(0x2000, 0x80);
    nes.bus.write(0x4014, 0x02);
    nes.bus.write(0x8000, 0x99);
    assert_eq!(nes.bus.ram, [0; RAM_SIZE]);
    assert_eq!(nes.bus.peek(0x8000), 1);
    // Reads return open bus: the last value on the data bus.
    nes.bus.write(0x0000, 0x3C);
    assert_eq!(nes.bus.read(0x2002), 0x3C);
    assert_eq!(nes.bus.read(0x3FFF), 0x3C);
    assert_eq!(nes.bus.read(0x4016), 0x3C);
    assert_eq!(nes.bus.read(0x6000), 0x3C);
}

#[test]
fn runs_a_program_from_rom() {
    // LDA #$42; STA $0802 (mirror of $0002); JAM
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xA9, 0x42, 0x8D, 0x02, 0x08, 0x02]);
    assert_eq!(nes.step().unwrap(), 2);
    assert_eq!(nes.step().unwrap(), 4);
    assert_eq!(nes.bus.ram[2], 0x42);
    assert_eq!(nes.cpu.cycles, 13);
    assert_eq!(
        nes.step().unwrap_err(),
        Error::Cpu(mos6502::Error::IllegalOpcode {
            opcode: 0x02,
            addr: 0x8005
        })
    );
}

#[test]
fn decimal_flag_is_ignored() {
    // SED; LDA #$15; CLC; ADC #$27
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xF8, 0xA9, 0x15, 0x18, 0x69, 0x27]);
    for _ in 0..4 {
        nes.step().unwrap();
    }
    assert_eq!(nes.cpu.a, 0x3C);
}
