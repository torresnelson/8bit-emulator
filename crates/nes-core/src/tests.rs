use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use super::*;

mod ppu_sprites;
mod save_state;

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
    let data = ines(2, 1, 0x50, 0x00); // MMC5
    assert_eq!(
        Cartridge::from_ines(&data).unwrap_err(),
        Error::UnsupportedMapper { mapper: 5 }
    );
    assert_eq!(
        alloc::format!("{}", Error::UnsupportedMapper { mapper: 5 }),
        "mapper 5 is not supported (supported: 0 NROM, 1 MMC1, 2 UxROM, 3 CNROM, 4 MMC3, 7 AxROM, 9 MMC2, 227 multicart 227)"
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
    assert_eq!(cart.mem.prg_rom.len(), PRG_UNIT);
    assert!(cart.mem.prg_rom.iter().all(|&b| b == 1));
    assert!(cart.mem.chr.iter().all(|&b| b == 0xCC));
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
fn apu_registers_and_open_bus() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    // APU writes do not reach RAM or ROM.
    nes.bus.write(0x4000, 0x80);
    nes.bus.write(0x4015, 0x0F);
    nes.bus.write(0x8000, 0x99);
    assert_eq!(nes.bus.ram, [0; RAM_SIZE]);
    assert_eq!(nes.bus.peek(0x8000), 1);
    // $4015 reads the APU status (no length counter loaded) with bit 5
    // from open bus; unmapped reads return the last value on the bus.
    nes.bus.write(0x0000, 0x3C);
    assert_eq!(nes.bus.read(0x4015), 0x20);
    nes.bus.write(0x0000, 0x3C);
    assert_eq!(nes.bus.read(0x4018), 0x3C);
    assert_eq!(nes.bus.read(0x4020), 0x3C);
    assert_eq!(nes.bus.read(0x5FFF), 0x3C);
}

#[test]
fn status_read_leaves_the_external_bus_alone() {
    // `LDX #$16; LDA $40FF,X`: the dummy read of `$4015` (status `$00`)
    // drives only the 2A03's internal bus, so the read of `$4115`
    // (open bus) still sees the operand's `$40` (AccuracyCoin "Open
    // Bus" error 7, "Internal Data Bus" error 3).
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xA2, 0x16, 0xBD, 0xFF, 0x40]);
    nes.step().unwrap();
    nes.step().unwrap();
    assert_eq!(nes.cpu.a, 0x40);
}

#[test]
fn status_bit_5_comes_from_the_last_bus_value() {
    // `LDA #$20; STA $2002; LDX #$25; LDA $3FF0,X`: the dummy read of
    // `$3F15` returns the PPU's I/O latch (`$20`), which then shows
    // in bit 5 of the `$4015` read (AccuracyCoin "Open Bus" error 9).
    let program = [0xA9, 0x20, 0x8D, 0x02, 0x20, 0xA2, 0x25, 0xBD, 0xF0, 0x3F];
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    for _ in 0..4 {
        nes.step().unwrap();
    }
    assert_eq!(nes.cpu.a, 0x20);
    assert_eq!(nes.bus.open_bus, 0x20, "the dummy read's value");
}

#[test]
fn prg_ram_is_mapped_at_6000() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    nes.bus.write(0x6000, 0x11);
    nes.bus.write(0x7FFF, 0x22);
    assert_eq!(nes.bus.read(0x6000), 0x11);
    assert_eq!(nes.bus.read(0x7FFF), 0x22);
    assert_eq!(nes.bus.cartridge.mem.prg_ram.len(), PRG_RAM_SIZE);
}

#[test]
fn ppu_registers_are_mirrored_to_3fff() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    // $3FF6 = PPUADDR, $2017 = PPUDATA.
    nes.bus.write(0x3FF6, 0x3F);
    nes.bus.write(0x3FF6, 0x01);
    // Bus accesses outside `Nes::step` do not clock the PPU.
    for _ in 0..3 {
        nes.bus.ppu.tick(&mut nes.bus.cartridge);
    }
    nes.bus.write(0x2017, 0x2A);
    assert_eq!(nes.bus.ppu.vram_read(0x3F01, &nes.bus.cartridge), 0x2A);
    assert_eq!(nes.bus.ppu.vram_addr(), 0x3F02);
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

// ---- Cartridge CHR ----

#[test]
fn chr_ram_when_header_has_no_chr_rom() {
    let mut cart = Cartridge::from_ines(&ines(1, 0, 0, 0)).unwrap();
    assert!(cart.mem.chr_is_ram);
    assert_eq!(cart.mem.chr.len(), CHR_RAM_SIZE);
    cart.chr_write(0x1234, 0x5A);
    assert_eq!(cart.chr_read(0x1234), 0x5A);
}

#[test]
fn chr_rom_ignores_writes() {
    let mut cart = Cartridge::from_ines(&ines(1, 1, 0, 0)).unwrap();
    assert!(!cart.mem.chr_is_ram);
    cart.chr_write(0x0010, 0x00);
    assert_eq!(cart.chr_read(0x0010), 0xCC);
}

// ---- Mappers ----

/// Mapper `mapper` image with `prg_banks` 16K banks (bank `n` filled with
/// `n + 1`) and `chr_banks` 8K banks (bank `n` filled with `$10 + n`).
fn mapper_image(mapper: u8, prg_banks: u8, chr_banks: u8, flags6: u8) -> Vec<u8> {
    let mut data = ines(prg_banks, chr_banks, (mapper << 4) | flags6, mapper & 0xF0);
    let chr_start = HEADER_SIZE + usize::from(prg_banks) * PRG_UNIT;
    for (i, byte) in data[chr_start..].iter_mut().enumerate() {
        *byte = 0x10 + (i / CHR_UNIT) as u8;
    }
    data
}

/// Marks `data` as NES 2.0 with `submapper`.
fn set_submapper(data: &mut [u8], submapper: u8) {
    data[7] = (data[7] & 0xF0) | 0x08;
    data[8] = submapper << 4;
}

#[test]
fn uxrom_switches_8000_and_fixes_last_bank() {
    let mut data = mapper_image(2, 4, 0, 0x01);
    // ROM byte $FF at $C100 so writes there see no bus conflict.
    data[prg_offset(3 * PRG_UNIT + 0x100)] = 0xFF;
    let mut cart = Cartridge::from_ines(&data).unwrap();
    assert_eq!(cart.cpu_read(0x8000), Some(1));
    assert_eq!(cart.cpu_read(0xBFFF), Some(1));
    assert_eq!(cart.cpu_read(0xC000), Some(4));
    cart.cpu_write(0xC100, 2);
    assert_eq!(cart.cpu_read(0x8000), Some(3));
    assert_eq!(cart.cpu_read(0xC000), Some(4));
    // Bank numbers wrap at the ROM size.
    cart.cpu_write(0xC100, 5);
    assert_eq!(cart.cpu_read(0x8000), Some(2));
}

#[test]
fn uxrom_has_chr_ram_hardwired_mirroring_and_no_prg_ram() {
    let mut cart = Cartridge::from_ines(&mapper_image(2, 2, 0, 0x01)).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    cart.chr_write(0x1ABC, 0x5A);
    assert_eq!(cart.chr_read(0x1ABC), 0x5A);
    cart.cpu_write(0x6000, 0x77);
    assert_eq!(cart.cpu_read(0x6000), None);
    let cart = Cartridge::from_ines(&mapper_image(2, 2, 0, 0x00)).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
}

#[test]
fn uxrom_bus_conflicts_and_submapper_1() {
    let mut data = mapper_image(2, 4, 0, 0);
    // ROM byte $01 at $C000 (bank 3 is filled with 4, overwrite it).
    data[prg_offset(3 * PRG_UNIT)] = 0x01;
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0xC000, 3); // 3 & 1 = bank 1
    assert_eq!(cart.cpu_read(0x8000), Some(2));

    set_submapper(&mut data, 1);
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0xC000, 3); // no conflicts: bank 3
    assert_eq!(cart.cpu_read(0x8001), Some(4));

    set_submapper(&mut data, 2);
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0xC000, 3);
    assert_eq!(cart.cpu_read(0x8001), Some(2));
}

#[test]
fn uxrom_runs_through_nes_bus() {
    // In the fixed bank (filled with 3) at $C000: LDA #$FF; STA $C010.
    // The ROM byte at $C010 is 3, so the register latches $FF & 3 = 3,
    // which wraps to bank 0 of 3; then STA $C010 with A = 1 => bank 1.
    let mut data = mapper_image(2, 3, 0, 0);
    let program = [0xA9, 0xFF, 0x8D, 0x10, 0xC0, 0xA9, 0x01, 0x8D, 0x10, 0xC0];
    let fixed = prg_offset(2 * PRG_UNIT);
    data[fixed..fixed + program.len()].copy_from_slice(&program);
    let vector = prg_offset(3 * PRG_UNIT - 4);
    data[vector..vector + 2].copy_from_slice(&0xC000u16.to_le_bytes());
    let mut nes = Nes::from_ines(&data).unwrap();
    assert_eq!(nes.bus.peek(0x8000), 1);
    nes.step().unwrap();
    nes.step().unwrap();
    assert_eq!(nes.bus.peek(0x8000), 1);
    nes.step().unwrap();
    nes.step().unwrap();
    assert_eq!(nes.bus.read(0x8000), 2);
    assert_eq!(nes.bus.read(0xFFFF), 3);
}

#[test]
fn cnrom_switches_chr_bank() {
    let mut data = mapper_image(3, 2, 4, 0);
    // ROM byte $FF at $8010 so writes there see no bus conflict.
    data[prg_offset(0x10)] = 0xFF;
    let mut cart = Cartridge::from_ines(&data).unwrap();
    assert_eq!(cart.chr_read(0x0000), 0x10);
    assert_eq!(cart.chr_read(0x1FFF), 0x10);
    cart.cpu_write(0x8010, 2);
    assert_eq!(cart.chr_read(0x0000), 0x12);
    assert_eq!(cart.chr_read(0x1FFF), 0x12);
    // Bank numbers wrap at the CHR size; CHR ROM ignores writes.
    cart.cpu_write(0x8010, 7);
    assert_eq!(cart.chr_read(0x0123), 0x13);
    cart.chr_write(0x0123, 0x00);
    assert_eq!(cart.chr_read(0x0123), 0x13);
    // PRG is fixed (32K here) and there is no PRG RAM.
    assert_eq!(cart.cpu_read(0x8000), Some(1));
    assert_eq!(cart.cpu_read(0xC000), Some(2));
    assert_eq!(cart.cpu_read(0x6000), None);
}

#[test]
fn cnrom_mirroring_and_16k_prg() {
    let cart = Cartridge::from_ines(&mapper_image(3, 1, 2, 0x01)).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    assert_eq!(cart.cpu_read(0xC000), Some(1));
    let cart = Cartridge::from_ines(&mapper_image(3, 1, 2, 0x00)).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    assert_eq!(
        Cartridge::from_ines(&mapper_image(3, 4, 2, 0)).unwrap_err(),
        Error::UnsupportedPrgSize { size: 4 * PRG_UNIT }
    );
}

#[test]
fn cnrom_bus_conflicts_and_submapper_1() {
    let mut data = mapper_image(3, 2, 4, 0);
    data[prg_offset(0)] = 0x01; // ROM byte at $8000
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0x8000, 3); // 3 & 1 = bank 1
    assert_eq!(cart.chr_read(0), 0x11);

    set_submapper(&mut data, 1);
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0x8000, 3);
    assert_eq!(cart.chr_read(0), 0x13);
}

#[test]
fn single_screen_mirroring_maps_all_nametables_to_one_page() {
    let cart_with = |mirroring| {
        let base = Cartridge::from_ines(&ines(1, 0, 0, 0)).unwrap();
        let mut mem = base.mem.clone();
        mem.mirroring = mirroring;
        Cartridge::with_mapper(base.header, mem, Box::new(mapper::Nrom))
    };
    let mut lower = cart_with(Mirroring::SingleScreenLower);
    let mut upper = cart_with(Mirroring::SingleScreenUpper);
    let mut ppu = Ppu::new();
    ppu.vram_write(0x2005, 0xAA, &mut lower);
    ppu.vram_write(0x2805, 0xBB, &mut upper);
    for nt in [0x2000u16, 0x2400, 0x2800, 0x2C00] {
        assert_eq!(ppu.vram_read(nt + 5, &lower), 0xAA);
        assert_eq!(ppu.vram_read(nt + 5, &upper), 0xBB);
    }
}

/// A board that raises IRQ on any `$8000` write with a nonzero value and
/// counts PPU A12 rising edges (no filter); `$5000/$5001` read the count.
#[derive(Debug, Clone, Default)]
struct ProbeMapper {
    irq: bool,
    a12_high: bool,
    a12_rises: u16,
}

impl mapper::Mapper for ProbeMapper {
    fn cpu_read(&self, mem: &mapper::CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x5000 => Some(self.a12_rises as u8),
            0x5001 => Some((self.a12_rises >> 8) as u8),
            0x8000..=0xFFFF => mem.prg_read(2 * PRG_UNIT, 0, addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, _mem: &mut mapper::CartMemory, addr: u16, value: u8) {
        if addr >= 0x8000 {
            self.irq = value != 0;
        }
    }

    fn irq_pending(&self) -> bool {
        self.irq
    }

    fn notify_ppu_a12(&mut self, addr: u16, _ppu_cycle: u64) {
        let high = addr & 0x1000 != 0;
        if high && !self.a12_high {
            self.a12_rises += 1;
        }
        self.a12_high = high;
    }
}

impl retro_state::Snapshot for ProbeMapper {
    fn save(&self, w: &mut retro_state::StateWriter) {
        w.write_bool(self.irq);
        w.write_bool(self.a12_high);
        w.write_u16(self.a12_rises);
    }

    fn load(&mut self, r: &mut retro_state::StateReader<'_>) -> Result<(), StateError> {
        self.irq = r.read_bool()?;
        self.a12_high = r.read_bool()?;
        self.a12_rises = r.read_u16()?;
        Ok(())
    }
}

fn probe_cart(data: &[u8]) -> Cartridge {
    let base = Cartridge::from_ines(data).unwrap();
    Cartridge::with_mapper(base.header, base.mem, Box::new(ProbeMapper::default()))
}

fn a12_rises(cart: &Cartridge) -> u16 {
    u16::from_le_bytes([
        cart.cpu_read(0x5000).unwrap(),
        cart.cpu_read(0x5001).unwrap(),
    ])
}

#[test]
fn ppu_reports_one_a12_rise_per_rendered_line() {
    // Background at $0000, sprites at $1000: A12 rises at each of the 8
    // sprite slot fetches of a line (garbage nametable fetches pull it low
    // in between; the MMC3 filter only counts the first), empty slots
    // included, on 240 visible lines plus the pre-render line.
    let mut cart = probe_cart(&ines(1, 1, 0, 0));
    let mut ppu = Ppu::new();
    ppu.write_register(0, ctrl::SPRITE_TABLE, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::SHOW_SPRITES, &mut cart);
    assert_eq!(frame_length(&mut ppu, &mut cart), 341 * 262);
    assert_eq!(a12_rises(&cart), 241 * 8);
    // Rendering off: the PPU drives no fetches.
    ppu.write_register(1, 0, &mut cart);
    frame_length(&mut ppu, &mut cart);
    assert_eq!(a12_rises(&cart), 241 * 8);
}

#[test]
fn ppuaddr_and_ppudata_report_a12() {
    let mut cart = probe_cart(&ines(1, 0, 0, 0));
    let mut ppu = Ppu::new();
    set_addr(&mut ppu, &mut cart, 0x1000);
    assert_eq!(a12_rises(&cart), 1);
    set_addr(&mut ppu, &mut cart, 0x0000);
    ppu.write_register(7, 0, &mut cart); // PPUDATA write at $0000
    ppu.read_register(7, &mut cart); // and a read at $0001
    set_addr(&mut ppu, &mut cart, 0x1FFF);
    assert_eq!(a12_rises(&cart), 2);
    // With rendering off `v` drives the bus, so the PPUDATA increment from
    // $0FFF to $1000 raises A12 (blargg mmc3_test_2 3-A12_clocking #5/#6).
    set_addr(&mut ppu, &mut cart, 0x0FFF);
    ppu.read_register(7, &mut cart);
    assert_eq!(a12_rises(&cart), 3);
    set_addr(&mut ppu, &mut cart, 0x0FFF);
    ppu.write_register(7, 0, &mut cart);
    assert_eq!(a12_rises(&cart), 4);
}

#[test]
fn sprite_fetch_a12_rise_is_at_dot_261() {
    // Background at $0000, sprites at $1000: the first sprite pattern
    // fetch (slot 0, dot 261) is the first A12 rise of the line.
    let mut cart = probe_cart(&ines(1, 1, 0, 0));
    let mut ppu = Ppu::new();
    ppu.write_register(0, ctrl::SPRITE_TABLE, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::SHOW_SPRITES, &mut cart);
    while !(ppu.scanline() == 0 && ppu.dot() == 261) {
        ppu.tick(&mut cart);
    }
    assert_eq!(a12_rises(&cart), 0);
    ppu.tick(&mut cart);
    assert_eq!(a12_rises(&cart), 1);
}

#[test]
fn mapper_irq_reaches_the_cpu() {
    // CLI; LDA #$01; STA $8000; NOP. IRQ vector => $9000.
    let mut data = ines(1, 1, 0, 0);
    let program = [0x58, 0xA9, 0x01, 0x8D, 0x00, 0x80, 0xEA];
    data[prg_offset(0)..prg_offset(program.len())].copy_from_slice(&program);
    let vectors = prg_offset(PRG_UNIT - 4);
    data[vectors..vectors + 4].copy_from_slice(&[0x00, 0x80, 0x00, 0x90]);
    let mut nes = Nes::new(probe_cart(&data));
    for _ in 0..3 {
        nes.step().unwrap();
    }
    assert_eq!(nes.cpu.registers().pc, 0x8006);
    // The STA raises IRQ on its last (write) cycle, after the CPU polled
    // interrupts on its penultimate cycle, so the NOP runs first.
    assert_eq!(nes.step().unwrap(), 2, "NOP");
    assert_eq!(nes.cpu.registers().pc, 0x8007);
    assert_eq!(nes.step().unwrap(), 7, "IRQ sequence");
    assert_eq!(nes.cpu.registers().pc, 0x9000);
}

// ---- PPU registers ----

/// A PPU plus a CHR RAM cartridge with the given `flags6` (bit 0 set =>
/// vertical mirroring).
fn ppu_with(flags6: u8) -> (Ppu, Cartridge) {
    (
        Ppu::new(),
        Cartridge::from_ines(&ines(1, 0, flags6, 0)).unwrap(),
    )
}

/// Writes `PPUADDR` twice and runs the 3 dots until `v` takes the
/// address (the CPU cannot access the PPU again sooner).
fn set_addr(ppu: &mut Ppu, cart: &mut Cartridge, addr: u16) {
    ppu.write_register(6, (addr >> 8) as u8, cart);
    ppu.write_register(6, addr as u8, cart);
    for _ in 0..3 {
        ppu.tick(cart);
    }
}

/// Ticks until the PPU is about to process `dot` of `scanline`. Returns
/// immediately when it already is.
fn tick_until(ppu: &mut Ppu, cart: &mut Cartridge, scanline: u16, dot: u16) {
    for _ in 0..2 * 341 * 262 {
        if ppu.scanline() == scanline && ppu.dot() == dot {
            return;
        }
        ppu.tick(cart);
    }
    panic!("PPU never reached scanline {scanline} dot {dot}");
}

#[test]
fn status_read_clears_vblank_and_write_toggle() {
    let (mut ppu, mut cart) = ppu_with(0);
    tick_until(&mut ppu, &mut cart, 241, 2);
    ppu.write_register(5, 0x10, &mut cart);
    assert!(ppu.write_toggle());
    let value = ppu.read_register(2, &mut cart);
    assert_eq!(value & 0x80, 0x80);
    assert!(!ppu.write_toggle());
    assert_eq!(ppu.read_register(2, &mut cart) & 0x80, 0);
}

#[test]
fn status_low_bits_come_from_io_latch() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(3, 0x1F, &mut cart);
    assert_eq!(ppu.read_register(2, &mut cart), 0x1F);
    // Write-only registers read back the latch.
    ppu.write_register(1, 0xA5, &mut cart);
    assert_eq!(ppu.read_register(0, &mut cart), 0xA5);
}

/// Runs the PPU until `frames` more vblanks have started.
fn tick_frames(ppu: &mut Ppu, cart: &mut Cartridge, frames: u64) {
    let target = ppu.frame_count() + frames;
    while ppu.frame_count() < target {
        ppu.tick(cart);
    }
}

#[test]
fn io_latch_bits_decay_unless_driven() {
    // blargg's `ppu_open_bus` readme: bits not refreshed decay to 0;
    // a `PPUSTATUS` read drives (refreshes) bits 5-7 only.
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(2, 0xFF, &mut cart);
    tick_frames(&mut ppu, &mut cart, ppu::IO_DECAY_FRAMES);
    assert_eq!(ppu.read_register(0, &mut cart), 0xFF, "not decayed yet");
    tick_frames(&mut ppu, &mut cart, 1);
    // The vblank flag is set: bit 7 driven 1, bits 5-6 driven 0, bits
    // 0-4 decayed.
    assert_eq!(ppu.read_register(2, &mut cart), 0x80);
    // Reads of write-only registers refresh nothing.
    ppu.write_register(2, 0xFF, &mut cart);
    tick_frames(&mut ppu, &mut cart, 2);
    assert_eq!(ppu.read_register(3, &mut cart), 0xFF);
    let flags = ppu.read_register(2, &mut cart) & 0xE0;
    tick_frames(&mut ppu, &mut cart, 2);
    // Bits 0-4 last driven by the write 4 frames ago: decayed.
    assert_eq!(ppu.read_register(0, &mut cart), flags, "bits 5-7 refreshed");
}

#[test]
fn palette_reads_refresh_only_their_six_bits() {
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x3F01);
    ppu.write_register(7, 0x3F, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x3F01);
    ppu.write_register(2, 0xC0, &mut cart);
    tick_frames(&mut ppu, &mut cart, 2);
    assert_eq!(ppu.read_register(7, &mut cart), 0xFF, "bits 6-7 open bus");
    tick_frames(&mut ppu, &mut cart, 2);
    // Bits 6-7 last driven by the write 4 frames ago: decayed.
    assert_eq!(ppu.read_register(0, &mut cart), 0x3F);
}

#[test]
fn loopy_register_sequence_from_nesdev_wiki() {
    // NESdev wiki "PPU scrolling", summary example.
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(0, 0x00, &mut cart);
    assert_eq!(ppu.temp_vram_addr() & 0x0C00, 0);
    ppu.read_register(2, &mut cart);
    assert!(!ppu.write_toggle());
    ppu.write_register(5, 0x7D, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x000F);
    assert_eq!(ppu.fine_x(), 0x05);
    assert!(ppu.write_toggle());
    ppu.write_register(5, 0x5E, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x616F);
    assert!(!ppu.write_toggle());
    ppu.write_register(6, 0x3D, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x3D6F);
    assert_eq!(
        ppu.vram_addr(),
        0x0000,
        "v only changes on the second write"
    );
    ppu.write_register(6, 0xF0, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x3DF0);
    // `v` takes `t` on the second dot after the write.
    ppu.tick(&mut cart);
    ppu.tick(&mut cart);
    assert_eq!(ppu.vram_addr(), 0x0000);
    ppu.tick(&mut cart);
    assert_eq!(ppu.vram_addr(), 0x3DF0);
    assert_eq!(ppu.fine_x(), 0x05);
}

#[test]
fn ppuctrl_sets_nametable_bits_of_t() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(0, 0x03, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x0C00);
    ppu.write_register(0, 0x01, &mut cart);
    assert_eq!(ppu.temp_vram_addr(), 0x0400);
}

#[test]
fn ppuaddr_first_write_clears_bit_14() {
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0xFFFF);
    assert_eq!(ppu.vram_addr(), 0x3FFF);
}

#[test]
fn ppudata_reads_are_buffered_below_palette() {
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x2400);
    for value in [0x11, 0x22, 0x33] {
        ppu.write_register(7, value, &mut cart);
    }
    set_addr(&mut ppu, &mut cart, 0x2400);
    assert_eq!(ppu.read_register(7, &mut cart), 0x00, "stale buffer first");
    assert_eq!(ppu.read_register(7, &mut cart), 0x11);
    assert_eq!(ppu.read_register(7, &mut cart), 0x22);
    assert_eq!(ppu.vram_addr(), 0x2403);
}

#[test]
fn ppudata_palette_reads_are_immediate_and_fill_buffer_from_nametable() {
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x2F05);
    ppu.write_register(7, 0x77, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x3F05);
    ppu.write_register(7, 0x2C, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x3F05);
    assert_eq!(ppu.read_register(7, &mut cart), 0x2C);
    // The buffer now holds the nametable byte under the palette ($2F05).
    assert_eq!(ppu.peek_register(7), 0x77);
}

#[test]
fn greyscale_masks_palette_reads_but_not_writes() {
    // AccuracyCoin "Palette RAM Quirks" errors 6 and 7: $5A stored at
    // $3F1C reads $10 with greyscale on; $16 written with greyscale on
    // reads back $16 with it off.
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x3F1C);
    ppu.write_register(7, 0x5A, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x3F1C);
    ppu.write_register(1, mask::GRAYSCALE, &mut cart);
    assert_eq!(ppu.read_register(7, &mut cart), 0x10);
    ppu.write_register(7, 0x16, &mut cart);
    ppu.write_register(1, 0, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x3F1D);
    assert_eq!(ppu.read_register(7, &mut cart), 0x16);
}

#[test]
fn ppudata_access_while_rendering_increments_coarse_x_and_y() {
    // NESdev wiki "PPU scrolling": a `PPUDATA` access on a rendered line
    // does a coarse X and a Y increment instead of +1/+32. AccuracyCoin
    // "$2007 read w/ rendering" sees it as v += $1001.
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    ppu.write_register(0, ctrl::INCREMENT_32, &mut cart);
    tick_until(&mut ppu, &mut cart, 5, 100);
    let v = ppu.vram_addr();
    assert_eq!(v & 0x73E0, 0x5000, "fine Y 5, coarse Y 0");
    assert!(v & 0x1F < 31);
    ppu.read_register(7, &mut cart);
    for _ in 0..6 {
        ppu.tick(&mut cart);
    }
    // Dot 104 also incremented coarse X.
    assert_eq!(ppu.vram_addr(), v + 0x1002);
    // In vblank the usual increment applies.
    tick_until(&mut ppu, &mut cart, 245, 0);
    let v = ppu.vram_addr();
    ppu.read_register(7, &mut cart);
    assert_eq!(ppu.vram_addr(), (v + 32) & 0x7FFF);
}

#[test]
fn ppudata_write_while_rendering_increments_v_on_its_tstep() {
    // The write's state machine steps the tile counters (TSTEP) on t4
    // after the CPU cycle ends, the dot a read strobes /RD on
    // (AccuracyCoin's `$2007 write` timeline, the Breaking NES PPU
    // simulator): 5 dots after the write lands. Dots 97-101 do no
    // coarse X increment of their own.
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    tick_until(&mut ppu, &mut cart, 5, 97);
    let v = ppu.vram_addr();
    ppu.write_register(7, 0x55, &mut cart);
    for _ in 0..4 {
        ppu.tick(&mut cart);
        assert_eq!(ppu.vram_addr(), v);
    }
    ppu.tick(&mut cart);
    assert_eq!(ppu.vram_addr(), v + 0x1001);
}

#[test]
fn ppudata_writes_while_rendering_each_increment_v() {
    // An RMW instruction writes `PPUDATA` twice, 3 dots apart: the first
    // write's increment is not lost to the second's.
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    tick_until(&mut ppu, &mut cart, 5, 97);
    let v = ppu.vram_addr();
    ppu.write_register(7, 0x55, &mut cart);
    tick_until(&mut ppu, &mut cart, 5, 100);
    ppu.write_register(7, 0x56, &mut cart);
    assert_eq!(ppu.vram_addr(), v + 0x1001);
    for _ in 0..5 {
        ppu.tick(&mut cart);
    }
    // Dot 104 also incremented coarse X.
    assert_eq!(ppu.vram_addr(), v + 0x2003);
}

#[test]
fn ppudata_read_while_rendering_fills_buffer_from_a_later_fetch() {
    // AccuracyCoin "$2007 Stress Test": the buffer is filled on the
    // read's /RD strobe, 5 dots after it lands, with the byte the
    // rendering fetch of that dot reads; `v` increments then.
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x2000);
    for i in 0..0x400 {
        ppu.write_register(7, if i < 0x3C0 { 0x11 } else { 0xAB }, &mut cart);
    }
    set_addr(&mut ppu, &mut cart, 0x2000);
    ppu.read_register(7, &mut cart);
    assert_eq!(ppu.peek_register(7), 0x11);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    // Dot 98 reads a nametable byte, dot 100 an attribute byte.
    tick_until(&mut ppu, &mut cart, 6, 95);
    assert_eq!(ppu.read_register(7, &mut cart), 0x11, "the old buffer");
    for _ in 0..5 {
        ppu.tick(&mut cart);
        assert_eq!(ppu.peek_register(7), 0x11);
    }
    let v = ppu.vram_addr();
    ppu.tick(&mut cart);
    assert_eq!(ppu.peek_register(7), 0xAB, "dot 100's attribute read");
    assert_eq!(ppu.vram_addr(), v + 0x1001);
}

/// A PPU with sprites on, OAM all `$F0` (off screen) but sprite 0 at
/// Y 4, tile `$12`, attributes `$01`, X `$34`.
fn ppu_with_one_sprite() -> (Ppu, Cartridge) {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(3, 0, &mut cart);
    for i in 0..256 {
        let value = [0x04, 0x12, 0x01, 0x34].get(i).copied().unwrap_or(0xF0);
        ppu.write_register(4, value, &mut cart);
    }
    ppu.write_register(1, mask::SHOW_SPRITES, &mut cart);
    (ppu, cart)
}

#[test]
fn oamdata_reads_while_rendering_follow_sprite_evaluation() {
    // NESdev wiki "PPU sprite evaluation" and AccuracyCoin "$2004
    // Stress Test". `dot()` is the next dot to run: a read sees the
    // state the previous dot left.
    let (mut ppu, mut cart) = ppu_with_one_sprite();
    tick_until(&mut ppu, &mut cart, 5, 2);
    assert_eq!(ppu.read_register(4, &mut cart), 0xFF, "secondary OAM clear");
    tick_until(&mut ppu, &mut cart, 5, 66);
    assert_eq!(ppu.read_register(4, &mut cart), 0x04, "dot 65 read Y");
    tick_until(&mut ppu, &mut cart, 5, 70);
    assert_eq!(ppu.read_register(4, &mut cart), 0x01, "attributes");
    tick_until(&mut ppu, &mut cart, 5, 74);
    assert_eq!(ppu.read_register(4, &mut cart), 0xF0, "sprite 1's Y");
    // Sprite loading reads Y, tile, attributes, then X 5 times.
    tick_until(&mut ppu, &mut cart, 5, 258);
    let mut loaded = Vec::new();
    for _ in 0..9 {
        loaded.push(ppu.read_register(4, &mut cart));
        ppu.tick(&mut cart);
    }
    assert_eq!(
        loaded,
        [0x04, 0x12, 0x01, 0x34, 0x34, 0x34, 0x34, 0x34, 0xF0]
    );
    assert_eq!(ppu.oam_addr(), 0, "OAMADDR is 0 on dots 257-320");
    // Outside rendering, the byte at OAMADDR.
    tick_until(&mut ppu, &mut cart, 245, 0);
    assert_eq!(ppu.read_register(4, &mut cart), 0x04);
}

#[test]
fn oamdata_writes_while_rendering_only_bump_oamaddr() {
    // NESdev wiki "PPU registers": the write is dropped and OAMADDR
    // bumped by 4; AccuracyCoin "Address $2004 behavior" test A: its
    // low 2 bits are cleared.
    let (mut ppu, mut cart) = ppu_with_one_sprite();
    tick_until(&mut ppu, &mut cart, PRE_RENDER_SCANLINE, 330);
    ppu.write_register(3, 1, &mut cart);
    ppu.write_register(4, 0x99, &mut cart);
    assert_eq!(ppu.oam_addr(), 4);
    assert!(!ppu.oam().contains(&0x99));
}

#[test]
fn ppudata_increment_32() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(0, ctrl::INCREMENT_32, &mut cart);
    set_addr(&mut ppu, &mut cart, 0x2000);
    ppu.write_register(7, 0x01, &mut cart);
    ppu.write_register(7, 0x02, &mut cart);
    assert_eq!(ppu.vram_addr(), 0x2040);
    assert_eq!(ppu.vram_read(0x2000, &cart), 0x01);
    assert_eq!(ppu.vram_read(0x2020, &cart), 0x02);
}

#[test]
fn palette_mirrors_sprite_backdrop_entries() {
    let (mut ppu, mut cart) = ppu_with(0);
    let pairs = [
        (0x3F10, 0x3F00),
        (0x3F14, 0x3F04),
        (0x3F18, 0x3F08),
        (0x3F1C, 0x3F0C),
    ];
    for (addr, mirror) in pairs {
        ppu.vram_write(addr, 0x15, &mut cart);
        assert_eq!(ppu.vram_read(mirror, &cart), 0x15, "{addr:04X}");
        ppu.vram_write(mirror, 0x20, &mut cart);
        assert_eq!(ppu.vram_read(addr, &cart), 0x20, "{mirror:04X}");
    }
    // $3F11 is its own entry, and the palette repeats every 32 bytes.
    ppu.vram_write(0x3F11, 0x05, &mut cart);
    assert_eq!(ppu.vram_read(0x3F01, &cart), 0x00);
    assert_eq!(ppu.vram_read(0x3FF1, &cart), 0x05);
    // Entries are 6 bits wide.
    ppu.vram_write(0x3F02, 0xFF, &mut cart);
    assert_eq!(ppu.vram_read(0x3F02, &cart), 0x3F);
}

#[test]
fn horizontal_mirroring() {
    let (mut ppu, mut cart) = ppu_with(0x00);
    ppu.vram_write(0x2001, 0xA1, &mut cart);
    ppu.vram_write(0x2802, 0xB2, &mut cart);
    assert_eq!(ppu.vram_read(0x2401, &cart), 0xA1);
    assert_eq!(ppu.vram_read(0x2C02, &cart), 0xB2);
    assert_eq!(ppu.vram_read(0x2801, &cart), 0x00);
    // $3000-$3EFF mirrors $2000-$2EFF.
    assert_eq!(ppu.vram_read(0x3001, &cart), 0xA1);
}

#[test]
fn vertical_mirroring() {
    let (mut ppu, mut cart) = ppu_with(0x01);
    ppu.vram_write(0x2001, 0xA1, &mut cart);
    ppu.vram_write(0x2402, 0xB2, &mut cart);
    assert_eq!(ppu.vram_read(0x2801, &cart), 0xA1);
    assert_eq!(ppu.vram_read(0x2C02, &cart), 0xB2);
    assert_eq!(ppu.vram_read(0x2401, &cart), 0x00);
}

#[test]
fn chr_ram_is_writable_through_ppudata() {
    let (mut ppu, mut cart) = ppu_with(0);
    set_addr(&mut ppu, &mut cart, 0x1FF0);
    ppu.write_register(7, 0x81, &mut cart);
    assert_eq!(cart.chr_read(0x1FF0), 0x81);
}

#[test]
fn oamdata_write_increments_read_does_not() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(3, 0xFF, &mut cart);
    ppu.write_register(4, 0x10, &mut cart);
    ppu.write_register(4, 0x30, &mut cart);
    assert_eq!(ppu.oam_addr(), 0x01, "OAMADDR wraps");
    assert_eq!(ppu.oam()[0xFF], 0x10);
    assert_eq!(ppu.oam()[0x00], 0x30);
    ppu.write_register(3, 0xFF, &mut cart);
    assert_eq!(ppu.read_register(4, &mut cart), 0x10);
    assert_eq!(ppu.read_register(4, &mut cart), 0x10);
    assert_eq!(ppu.oam_addr(), 0xFF);
    // Attribute bytes (offset 2) have no bits 2-4.
    ppu.write_register(3, 0x02, &mut cart);
    ppu.write_register(4, 0xFF, &mut cart);
    ppu.write_register(3, 0x02, &mut cart);
    assert_eq!(ppu.read_register(4, &mut cart), 0xE3);
}

#[test]
fn reset_clears_ctrl_mask_and_toggle() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(0, 0x80, &mut cart);
    ppu.write_register(1, 0x1E, &mut cart);
    ppu.write_register(5, 0x10, &mut cart);
    ppu.reset();
    assert_eq!((ppu.ctrl(), ppu.mask(), ppu.write_toggle()), (0, 0, false));
}

// ---- PPU timing ----

#[test]
fn vblank_flag_set_at_241_dot_1_and_cleared_at_pre_render_dot_1() {
    let (mut ppu, mut cart) = ppu_with(0);
    tick_until(&mut ppu, &mut cart, 241, 1);
    assert_eq!(ppu.status() & status::VBLANK, 0);
    assert_eq!(ppu.frame_count(), 0);
    ppu.tick(&mut cart);
    assert_eq!(ppu.status() & status::VBLANK, status::VBLANK);
    assert_eq!(ppu.frame_count(), 1);
    tick_until(&mut ppu, &mut cart, 261, 1);
    assert_ne!(ppu.status() & status::VBLANK, 0);
    ppu.tick(&mut cart);
    assert_eq!(ppu.status() & status::VBLANK, 0);
}

#[test]
fn nmi_only_when_enabled() {
    let (mut ppu, mut cart) = ppu_with(0);
    tick_until(&mut ppu, &mut cart, 241, 2);
    assert!(!ppu.nmi_line());
    tick_until(&mut ppu, &mut cart, 240, 0);
    ppu.write_register(0, ctrl::NMI_ENABLE, &mut cart);
    assert!(!ppu.nmi_line(), "no NMI outside vblank");
    tick_until(&mut ppu, &mut cart, 241, 1);
    assert!(!ppu.nmi_line());
    ppu.tick(&mut cart);
    assert!(ppu.nmi_line(), "raised with the vblank flag");
    tick_until(&mut ppu, &mut cart, PRE_RENDER_SCANLINE, 2);
    assert!(!ppu.nmi_line(), "released when vblank ends");
}

#[test]
fn status_read_just_before_vblank_suppresses_the_flag() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(0, ctrl::NMI_ENABLE, &mut cart);
    // One dot before the flag is set: reads clear, and the flag (and
    // the NMI) never come this frame.
    tick_until(&mut ppu, &mut cart, 241, 1);
    assert_eq!(ppu.read_register(2, &mut cart) & 0x80, 0);
    ppu.tick(&mut cart);
    assert_eq!(ppu.status() & status::VBLANK, 0);
    assert!(!ppu.nmi_line());
    // A read on any other dot leaves the next frame alone.
    ppu.read_register(2, &mut cart);
    tick_until(&mut ppu, &mut cart, 240, 0);
    tick_until(&mut ppu, &mut cart, 241, 2);
    assert_ne!(ppu.status() & status::VBLANK, 0);
    assert!(ppu.nmi_line());
}

#[test]
fn nmi_line_follows_enable_and_vblank_flag() {
    let (mut ppu, mut cart) = ppu_with(0);
    tick_until(&mut ppu, &mut cart, 250, 0);
    ppu.write_register(0, ctrl::NMI_ENABLE, &mut cart);
    assert!(ppu.nmi_line(), "enabling during vblank raises it");
    ppu.write_register(0, 0, &mut cart);
    assert!(!ppu.nmi_line());
    // Not after vblank was acknowledged through PPUSTATUS.
    ppu.write_register(0, ctrl::NMI_ENABLE, &mut cart);
    ppu.read_register(2, &mut cart);
    assert!(!ppu.nmi_line());
}

/// Ticks through the pre-render line to the start of the next frame.
fn next_frame(ppu: &mut Ppu, cart: &mut Cartridge) {
    ppu.tick(cart);
    tick_until(ppu, cart, 0, 0);
}

/// Dots from (0, 0) back to (0, 0).
fn frame_length(ppu: &mut Ppu, cart: &mut Cartridge) -> u32 {
    let mut dots = 0;
    loop {
        ppu.tick(cart);
        dots += 1;
        if ppu.scanline() == 0 && ppu.dot() == 0 {
            return dots;
        }
    }
}

#[test]
fn odd_frames_are_one_dot_shorter_when_rendering() {
    let (mut ppu, mut cart) = ppu_with(0);
    assert_eq!(frame_length(&mut ppu, &mut cart), 341 * 262);
    assert_eq!(
        frame_length(&mut ppu, &mut cart),
        341 * 262,
        "rendering off"
    );
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    assert_eq!(frame_length(&mut ppu, &mut cart), 341 * 262, "even frame");
    assert_eq!(
        frame_length(&mut ppu, &mut cart),
        341 * 262 - 1,
        "odd frame"
    );
    assert_eq!(frame_length(&mut ppu, &mut cart), 341 * 262);
}

#[test]
fn rendering_reloads_v_from_t() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    // Scroll: nametable 1, coarse X 3, coarse Y 5, fine Y 2.
    ppu.write_register(0, 0x01, &mut cart);
    ppu.write_register(5, 3 << 3, &mut cart);
    ppu.write_register(5, (5 << 3) | 2, &mut cart);
    let t = ppu.temp_vram_addr();
    assert_eq!(t, 0x0400 | (2 << 12) | (5 << 5) | 3);
    // After the pre-render line v holds t (vertical bits from dots
    // 280-304, horizontal from dot 257) plus the 2 prefetched tiles.
    next_frame(&mut ppu, &mut cart);
    assert_eq!(ppu.vram_addr(), t + 2);
    // After dot 257 of a visible line: fine Y incremented, X reloaded.
    tick_until(&mut ppu, &mut cart, 0, 258);
    assert_eq!(ppu.vram_addr(), t + 0x1000);
}

#[test]
fn coarse_x_wraps_into_next_nametable() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    // Coarse X 31: the second prefetched tile wraps to nametable 1.
    ppu.write_register(5, 31 << 3, &mut cart);
    ppu.write_register(5, 0, &mut cart);
    next_frame(&mut ppu, &mut cart);
    assert_eq!(ppu.vram_addr(), 0x0400 | 1);
}

#[test]
fn fine_y_wraps_at_row_29_into_next_nametable() {
    let (mut ppu, mut cart) = ppu_with(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    // Coarse Y 29, fine Y 7: the dot 256 increment moves to nametable 2,
    // row 0.
    ppu.write_register(5, 0, &mut cart);
    ppu.write_register(5, (29 << 3) | 7, &mut cart);
    next_frame(&mut ppu, &mut cart);
    tick_until(&mut ppu, &mut cart, 0, 258);
    assert_eq!(ppu.vram_addr(), 0x0800);
}

// ---- PPU rendering ----

const BLUE: u8 = 0x12;
const RED: u8 = 0x16;
const GREEN: u8 = 0x1A;
const BACKDROP: u8 = 0x0F;

/// CHR RAM with tile 1 = solid color 1, tile 2 = solid color 3, and a
/// palette with backdrop, background colors 1 and 3, and sprite color 1.
fn render_setup(flags6: u8) -> (Ppu, Cartridge) {
    let (mut ppu, mut cart) = ppu_with(flags6);
    for row in 0..8 {
        cart.chr_write(16 + row, 0xFF);
        cart.chr_write(32 + row, 0xFF);
        cart.chr_write(40 + row, 0xFF);
    }
    ppu.vram_write(0x3F00, BACKDROP, &mut cart);
    ppu.vram_write(0x3F01, BLUE, &mut cart);
    ppu.vram_write(0x3F03, GREEN, &mut cart);
    ppu.vram_write(0x3F11, RED, &mut cart);
    (ppu, cart)
}

/// Renders two full frames, so register changes made before the call
/// apply from the first pre-render line on. Stops just after vblank
/// starts, with the status flags of the last frame intact.
fn render(ppu: &mut Ppu, cart: &mut Cartridge) {
    let start = ppu.frame_count();
    while ppu.frame_count() < start + 2 {
        ppu.tick(cart);
    }
}

fn pixel(ppu: &Ppu, x: usize, y: usize) -> u8 {
    ppu.frame_buffer()[y * SCREEN_WIDTH + x]
}

fn set_sprite(ppu: &mut Ppu, cart: &mut Cartridge, n: u8, sprite: [u8; 4]) {
    ppu.write_register(3, n * 4, cart);
    for b in sprite {
        ppu.write_register(4, b, cart);
    }
}

/// Moves all 64 sprites below the screen.
fn hide_sprites(ppu: &mut Ppu, cart: &mut Cartridge) {
    for n in 0..64 {
        set_sprite(ppu, cart, n, [0xFF, 0, 0, 0]);
    }
}

const SHOW_ALL: u8 = mask::SHOW_BG | mask::SHOW_SPRITES | mask::BG_LEFT | mask::SPRITES_LEFT;

#[test]
fn rendering_disabled_shows_backdrop() {
    let (mut ppu, mut cart) = render_setup(0);
    render(&mut ppu, &mut cart);
    assert!(ppu.frame_buffer().iter().all(|&p| p == BACKDROP));
}

#[test]
fn skipped_reloads_show_the_shifters_serial_inputs() {
    // A blank nametable whose attributes all pick palette 3. Turning
    // rendering off for dots 104-121 skips the reloads at 105, 113 and
    // 121, leaving 14 shifts between the reloads at 97 and 129, so after
    // the one at 129 the high byte holds 6 of the constants shifted in:
    // pattern 0 => low plane, 1 => high plane, and the attribute
    // latches' palette 3 (NESdev wiki, "PPU rendering"; AccuracyCoin "BG
    // Serial In").
    let (mut ppu, mut cart) = render_setup(0);
    for addr in 0x23C0..0x2400 {
        ppu.vram_write(addr, 0xFF, &mut cart);
    }
    ppu.vram_write(0x3F0E, GREEN, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
    render(&mut ppu, &mut cart);
    // The background pipeline sees each write 2 dots after it lands.
    tick_until(&mut ppu, &mut cart, 10, 102);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 10, 120);
    ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
    tick_until(&mut ppu, &mut cart, 11, 0);
    let line: Vec<u8> = (128..138).map(|x| pixel(&ppu, x, 10)).collect();
    let mut expected = [BACKDROP; 10];
    expected[2..8].fill(GREEN);
    assert_eq!(line, expected);
}

#[test]
fn ppuaddr_write_between_fetch_dots_reads_a_hybrid_address() {
    // Scanline 4 fetches the nametable byte of tile column 25 from
    // $2019: ALE on dot 185 (the octal latch keeps $19), read on 186.
    // `v` = $2300 from dot 186 on makes the read use $23 from the new
    // `v` and $19 from the latch: $2319, tile 1 (AccuracyCoin "Hybrid
    // Addresses"). A write one dot earlier changes `v` before the ALE
    // dot and fetches $2300, blank.
    for (dot, color) in [(184, BLUE), (183, BACKDROP)] {
        let (mut ppu, mut cart) = render_setup(0);
        ppu.vram_write(0x2319, 1, &mut cart);
        ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
        render(&mut ppu, &mut cart);
        tick_until(&mut ppu, &mut cart, 4, 170);
        ppu.write_register(6, 0x23, &mut cart);
        tick_until(&mut ppu, &mut cart, 4, dot);
        ppu.write_register(6, 0x00, &mut cart);
        tick_until(&mut ppu, &mut cart, 5, 0);
        let line: Vec<u8> = (199..209).map(|x| pixel(&ppu, x, 4)).collect();
        let mut expected = [BACKDROP; 10];
        expected[1..9].fill(color);
        assert_eq!(line, expected, "write on dot {dot}");
    }
}

#[test]
fn ppudata_read_strobe_on_an_ale_dot_keeps_the_data_in_the_latch() {
    // Scanline 3 fetches tile column 30 (pixels 240-247) on dots
    // 225-232: attribute byte $FF read on dot 228, pattern low ALE on
    // 229. A `PPUDATA` read landing on dot 224 strobes /RD on 229, so
    // the latch keeps $FF from the data bus and the low plane comes from
    // $00FF instead of $0003 (AccuracyCoin "ALE + Read"). Landing on
    // dot 225 strobes on the read dot 230: no effect.
    for (dot, color) in [(224, GREEN), (225, BACKDROP)] {
        let (mut ppu, mut cart) = render_setup(0);
        cart.chr_write(0x00FF, 0xFF);
        ppu.vram_write(0x23C7, 0xFF, &mut cart);
        ppu.vram_write(0x3F0D, GREEN, &mut cart);
        ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
        render(&mut ppu, &mut cart);
        tick_until(&mut ppu, &mut cart, 3, dot);
        ppu.read_register(7, &mut cart);
        tick_until(&mut ppu, &mut cart, 4, 0);
        let line: Vec<u8> = (239..249).map(|x| pixel(&ppu, x, 3)).collect();
        let mut expected = [BACKDROP; 10];
        expected[1..9].fill(color);
        assert_eq!(line, expected, "read on dot {dot}");
    }
}

#[test]
fn ppumask_reaches_the_background_pipeline_two_dots_late() {
    // Coarse X increments at dot 8 (the tiles of dots 328 and 336 left
    // it at 2). A `PPUMASK` write landing on dot 6 stops it, one on dot
    // 7 does not.
    let (mut ppu, mut cart) = render_setup(0);
    ppu.write_register(1, mask::SHOW_BG, &mut cart);
    render(&mut ppu, &mut cart);
    for (line, dot, coarse_x) in [(10, 6, 2), (12, 7, 3)] {
        tick_until(&mut ppu, &mut cart, line, dot);
        ppu.write_register(1, 0, &mut cart);
        tick_until(&mut ppu, &mut cart, line, 20);
        assert_eq!(ppu.vram_addr() & 0x1F, coarse_x, "write on dot {dot}");
        ppu.write_register(1, mask::SHOW_BG, &mut cart);
    }
}

#[test]
fn background_tile_and_fine_scroll() {
    let (mut ppu, mut cart) = render_setup(0);
    // Tile 1 at column 2, row 3 => pixels x 16-23, y 24-31.
    ppu.vram_write(0x2000 + 3 * 32 + 2, 1, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 15, 24), BACKDROP);
    assert_eq!(pixel(&ppu, 16, 24), BLUE);
    assert_eq!(pixel(&ppu, 23, 31), BLUE);
    assert_eq!(pixel(&ppu, 24, 31), BACKDROP);
    assert_eq!(pixel(&ppu, 16, 32), BACKDROP);

    // Scroll right by 5 pixels and down by 3.
    ppu.read_register(2, &mut cart);
    ppu.write_register(5, 5, &mut cart);
    ppu.write_register(5, 3, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 10, 21), BACKDROP);
    assert_eq!(pixel(&ppu, 11, 21), BLUE);
    assert_eq!(pixel(&ppu, 18, 28), BLUE);
    assert_eq!(pixel(&ppu, 19, 28), BACKDROP);
    assert_eq!(pixel(&ppu, 11, 20), BACKDROP);
    assert_eq!(pixel(&ppu, 11, 29), BACKDROP);
}

#[test]
fn background_scrolls_into_neighbor_nametable() {
    // Vertical mirroring: $2400 is the right-hand screen.
    let (mut ppu, mut cart) = render_setup(0x01);
    ppu.vram_write(0x2400, 1, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
    ppu.write_register(5, 248, &mut cart);
    ppu.write_register(5, 0, &mut cart);
    render(&mut ppu, &mut cart);
    // Column 31 of screen 0 at x 0-7, then screen 1 from x 8.
    assert_eq!(pixel(&ppu, 7, 0), BACKDROP);
    assert_eq!(pixel(&ppu, 8, 0), BLUE);
    assert_eq!(pixel(&ppu, 15, 7), BLUE);
    assert_eq!(pixel(&ppu, 16, 0), BACKDROP);
}

#[test]
fn attribute_table_selects_palette() {
    let (mut ppu, mut cart) = render_setup(0);
    ppu.vram_write(0x3F05, RED, &mut cart);
    // Tile 1 at columns 0 and 2 of row 0. Attribute byte $23C0: top-left
    // quadrant (columns 0-1) palette 0, top-right (columns 2-3) palette 1.
    ppu.vram_write(0x2000, 1, &mut cart);
    ppu.vram_write(0x2002, 1, &mut cart);
    ppu.vram_write(0x23C0, 0b0000_0100, &mut cart);
    ppu.write_register(1, mask::SHOW_BG | mask::BG_LEFT, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 0, 0), BLUE);
    assert_eq!(pixel(&ppu, 16, 0), RED);
}

#[test]
fn left_column_masking() {
    let (mut ppu, mut cart) = render_setup(0);
    hide_sprites(&mut ppu, &mut cart);
    ppu.vram_write(0x2000, 1, &mut cart);
    // Sprite at x 0, top row 21.
    set_sprite(&mut ppu, &mut cart, 0, [20, 1, 0, 0]);
    ppu.write_register(1, mask::SHOW_BG | mask::SHOW_SPRITES, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 7, 0), BACKDROP, "background clipped");
    assert_eq!(pixel(&ppu, 7, 21), BACKDROP, "sprite clipped");
    assert_eq!(pixel(&ppu, 8, 0), BACKDROP, "tile 1 ends at x 7");
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 7, 0), BLUE);
    assert_eq!(pixel(&ppu, 7, 21), RED);
}

#[test]
fn sprite_appears_one_line_below_oam_y() {
    let (mut ppu, mut cart) = render_setup(0);
    hide_sprites(&mut ppu, &mut cart);
    set_sprite(&mut ppu, &mut cart, 0, [49, 1, 0, 100]);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 100, 49), BACKDROP);
    assert_eq!(pixel(&ppu, 100, 50), RED);
    assert_eq!(pixel(&ppu, 107, 57), RED);
    assert_eq!(pixel(&ppu, 108, 57), BACKDROP);
    assert_eq!(pixel(&ppu, 100, 58), BACKDROP);
    assert_eq!(pixel(&ppu, 99, 50), BACKDROP);
}

#[test]
fn sprite_flips() {
    let (mut ppu, mut cart) = render_setup(0);
    // Tile 3: only the top-left pixel set.
    cart.chr_write(48, 0x80);
    hide_sprites(&mut ppu, &mut cart);
    let cases = [(0x00, 0, 0), (0x40, 7, 0), (0x80, 0, 7), (0xC0, 7, 7)];
    for (attr, dx, dy) in cases {
        // OAM writes on a rendered line are dropped: write first (the
        // later frames stop in vblank).
        set_sprite(&mut ppu, &mut cart, 0, [39, 3, attr, 40]);
        ppu.write_register(1, SHOW_ALL, &mut cart);
        render(&mut ppu, &mut cart);
        for y in 40..48 {
            for x in 40..48 {
                let expected = if (x - 40, y - 40) == (dx, dy) {
                    RED
                } else {
                    BACKDROP
                };
                assert_eq!(pixel(&ppu, x, y), expected, "attr {attr:02X} at ({x},{y})");
            }
        }
    }
}

#[test]
fn sprites_8x16_use_tile_bit_0_for_table() {
    let (mut ppu, mut cart) = render_setup(0);
    // Tile index $03 => $1000 table, tiles 2 (top) and 3 (bottom).
    // Tile $102: top-left pixel; tile $103: bottom-right pixel.
    cart.chr_write(0x1020, 0x80);
    cart.chr_write(0x1037, 0x01);
    hide_sprites(&mut ppu, &mut cart);
    set_sprite(&mut ppu, &mut cart, 0, [9, 0x03, 0, 50]);
    ppu.write_register(0, ctrl::SPRITE_8X16, &mut cart);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 50, 10), RED);
    assert_eq!(pixel(&ppu, 57, 25), RED);
    assert_eq!(pixel(&ppu, 57, 17), BACKDROP);
    // Vertical flip swaps (and flips) the halves.
    set_sprite(&mut ppu, &mut cart, 0, [9, 0x03, 0x80, 50]);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 57, 10), RED);
    assert_eq!(pixel(&ppu, 50, 25), RED);
    assert_eq!(pixel(&ppu, 50, 10), BACKDROP);
}

#[test]
fn sprite_priority_and_ordering() {
    let (mut ppu, mut cart) = render_setup(0);
    ppu.vram_write(0x3F15, GREEN, &mut cart);
    // Background tile at column 10, row 5 (x 80-87, y 40-47).
    ppu.vram_write(0x2000 + 5 * 32 + 10, 1, &mut cart);
    hide_sprites(&mut ppu, &mut cart);
    // Sprite 0 (palette 0, behind background) on the tile; sprite 1
    // (palette 1, in front) overlapping it 4 pixels to the right.
    set_sprite(&mut ppu, &mut cart, 0, [39, 1, 0x20, 80]);
    set_sprite(&mut ppu, &mut cart, 1, [39, 1, 0x01, 84]);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    // Sprite 0 wins the overlap (lower OAM index) even though it is
    // behind the background, so the background shows through there.
    assert_eq!(pixel(&ppu, 80, 40), BLUE);
    assert_eq!(pixel(&ppu, 86, 40), BLUE);
    // Past the tile and sprite 0, sprite 1 shows over the backdrop.
    assert_eq!(pixel(&ppu, 89, 40), GREEN);
    set_sprite(&mut ppu, &mut cart, 0, [39, 1, 0x00, 80]);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 80, 40), RED, "front sprite over background");
}

#[test]
fn sprite_zero_hit() {
    let (mut ppu, mut cart) = render_setup(0);
    ppu.vram_write(0x2000 + 5 * 32 + 10, 1, &mut cart);
    hide_sprites(&mut ppu, &mut cart);
    // Sprite 0 away from the tile: no hit.
    set_sprite(&mut ppu, &mut cart, 0, [100, 1, 0, 80]);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(ppu.status() & status::SPRITE_ZERO_HIT, 0);

    // Overlapping the tile: the flag rises on the first overlapping pixel
    // (scanline 40, x 80 => dot 81) and is cleared on the pre-render line.
    set_sprite(&mut ppu, &mut cart, 0, [39, 1, 0, 80]);
    tick_until(&mut ppu, &mut cart, 40, 81);
    assert_eq!(ppu.status() & status::SPRITE_ZERO_HIT, 0);
    ppu.tick(&mut cart);
    assert_ne!(ppu.status() & status::SPRITE_ZERO_HIT, 0);
    tick_until(&mut ppu, &mut cart, 261, 2);
    assert_eq!(ppu.status() & status::SPRITE_ZERO_HIT, 0);

    // No hit when the overlap is in the clipped left column.
    ppu.vram_write(0x2000 + 5 * 32 + 10, 0, &mut cart);
    ppu.vram_write(0x2000 + 5 * 32, 1, &mut cart);
    set_sprite(&mut ppu, &mut cart, 0, [39, 1, 0, 0]);
    ppu.write_register(1, mask::SHOW_BG | mask::SHOW_SPRITES, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(ppu.status() & status::SPRITE_ZERO_HIT, 0);
}

#[test]
fn sprite_overflow_with_nine_sprites_on_a_line() {
    let (mut ppu, mut cart) = render_setup(0);
    hide_sprites(&mut ppu, &mut cart);
    for n in 0..8 {
        set_sprite(&mut ppu, &mut cart, n, [60, 1, 0, n * 10]);
    }
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(ppu.status() & status::SPRITE_OVERFLOW, 0, "8 is fine");
    // A 9th sprite on the line sets the flag and is not drawn.
    set_sprite(&mut ppu, &mut cart, 8, [60, 1, 0, 200]);
    render(&mut ppu, &mut cart);
    assert_ne!(ppu.status() & status::SPRITE_OVERFLOW, 0);
    assert_eq!(pixel(&ppu, 200, 62), BACKDROP);
    assert_eq!(pixel(&ppu, 70, 62), RED);
}

#[test]
fn grayscale_masks_color() {
    let (mut ppu, mut cart) = render_setup(0);
    ppu.write_register(1, mask::GRAYSCALE, &mut cart);
    ppu.vram_write(0x3F00, 0x27, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 0, 0), 0x20);
}

// ---- NES: DMA, controllers, NMI ----

#[test]
fn oam_dma_copies_page_from_oamaddr() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xEA]);
    for i in 0..256 {
        nes.bus.ram[0x200 + i] = i as u8;
    }
    nes.bus.write(0x2003, 0x10);
    nes.bus.write(0x4014, 0x02);
    // The copy runs when the next instruction reads, in Nes::step.
    assert_eq!(nes.bus.ppu.oam()[0x10], 0x00);
    nes.step().unwrap();
    let oam = nes.bus.ppu.oam();
    assert_eq!(oam[0x11], 0x01);
    assert_eq!(oam[0xFF], 0xEF);
    assert_eq!(oam[0x00], 0xF0);
    assert_eq!(oam[0x0F], 0xFF);
    assert_eq!(nes.bus.ppu.oam_addr(), 0x10);
}

#[test]
fn oam_dma_writes_fill_the_ppu_io_latch() {
    // Each OAM DMA put cycle is a `$2004` write on the bus (NESdev
    // wiki, "PPU registers": "Writing any value to any PPU port ...
    // will fill this latch"), so the latch ends with the last byte
    // copied and write-only registers read back as it.
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xEA]);
    for i in 0..256 {
        nes.bus.ram[0x200 + i] = 0x80 | i as u8 >> 1;
    }
    nes.bus.write(0x2002, 0x00);
    nes.bus.write(0x4014, 0x02);
    nes.step().unwrap();
    assert_eq!(nes.bus.ppu.io_latch(), 0xFF);
    assert_eq!(nes.bus.read(0x2000), 0xFF);
}

#[test]
fn oam_dma_stalls_513_or_514_cycles() {
    // The DMA halts the CPU on its next read, the following opcode
    // fetch; reads need an even ("get") cycle, so an even halt cycle
    // costs an alignment cycle. The stall counts in the step of the
    // halted instruction.
    let program = [
        0xA9, 0x02, // LDA #$02       cycles 7 -> 9
        0x8D, 0x14, 0x40, // STA $4014  -> 13
        0xEA, // NOP: halt on 13, +513 -> 528
        0x8D, 0x14, 0x40, // STA $4014  -> 532
        0xEA, // NOP: halt on 532, +514
    ];
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    assert_eq!(nes.step().unwrap(), 2);
    assert_eq!(nes.step().unwrap(), 4);
    assert_eq!(nes.step().unwrap(), 2 + 513, "DMA halting on an odd cycle");
    assert_eq!(nes.cpu.cycles, 15 + 513);
    assert_eq!(nes.step().unwrap(), 4);
    assert_eq!(nes.step().unwrap(), 2 + 514, "DMA halting on an even cycle");
    assert_eq!(nes.cpu.cycles, 534 + 514);
    // The PPU ran through the stall too.
    let dots = (nes.cpu.cycles * 3) as u32;
    let ppu = &nes.bus.ppu;
    assert_eq!(u32::from(ppu.scanline()) * 341 + u32::from(ppu.dot()), dots);
}

#[test]
fn dmc_dma_halts_a_ppudata_read_and_repeats_it() {
    // Starting the DMC requests its first byte in the second APU cycle
    // after the `$4015` write (cycle 12, even: 3 cycles later, on 15).
    // The DMA halts LDX $2007's read on cycle 16 (a get cycle): halt,
    // dummy on 17, fetch on 18. The halt cycle reads `$2007` too; the
    // dummy read right after it is ignored by the busy PPU, and the
    // real read on 19 returns the byte one read later.
    let program = [
        0xA9, 0x10, // LDA #$10      cycles 7-8
        0x8D, 0x15, 0x40, // STA $4015  9-12
        0xAE, 0x07, 0x20, // LDX $2007  13-16, +3 DMA
    ];
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    for (i, value) in [0x11, 0x22, 0x33].into_iter().enumerate() {
        nes.bus
            .ppu
            .vram_write(0x2000 + i as u16, value, &mut nes.bus.cartridge);
    }
    nes.bus.write(0x2006, 0x20);
    nes.bus.write(0x2006, 0x00);
    assert_eq!(nes.step().unwrap(), 2);
    assert_eq!(nes.step().unwrap(), 4);
    assert_eq!(nes.step().unwrap(), 4 + 3);
    // Reads: halt -> buffer ($00), dummy ignored, real -> $11.
    assert_eq!(nes.cpu.x, 0x11);
    assert_eq!(nes.bus.ppu.vram_addr(), 0x2002);
    assert_eq!(nes.bus.apu.peek_status() & 0x10, 0, "byte fetched");
}

#[test]
fn dmc_dma_halt_reads_controllers_once() {
    // As above with LDA $4016: of the halt and dummy reads, only the
    // halt cycle's clocks the controller (back-to-back reads of a port
    // are one read to it), so the real read sees the second button.
    let program = [
        0xA9, 0x10, // LDA #$10
        0x8D, 0x15, 0x40, // STA $4015
        0xAD, 0x16, 0x40, // LDA $4016
    ];
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    nes.set_buttons(0, buttons::B);
    latch_pads(&mut nes);
    for _ in 0..3 {
        nes.step().unwrap();
    }
    assert_eq!(nes.cpu.a & 1, 1, "B, the second button");
    assert_eq!(pad_bit(&mut nes, 0x4016), 0, "Select, the third");
}

/// A NES running `program` whose PRG bytes at `$C015-$C017` are
/// `byte`, with the APU frame IRQ flag set and both pads latched (pad
/// 1 holding A).
fn nes_for_dma_conflicts(byte: u8, program: &[u8]) -> Nes {
    let mut rom = ines(1, 1, 0, 0);
    let at = prg_offset(0x15);
    rom[at..at + 3].fill(byte);
    let mut nes = nes_with(rom, program);
    // The 4-step sequence sets the frame IRQ flag every 29830 cycles.
    for _ in 0..30_000 {
        nes.bus.apu.clock();
    }
    assert_ne!(nes.bus.apu.peek_status() & 0x40, 0);
    nes.set_buttons(0, buttons::A);
    latch_pads(&mut nes);
    nes
}

#[test]
fn dma_read_conflicting_with_4015_acks_the_frame_irq() {
    // CPU halted on `LDA $4000`: a DMC fetch from `$C015` also reads
    // `$4015`. The DMC gets its value, the bus keeps the ROM byte
    // (`$4015` reads drive only the internal bus).
    let mut nes = nes_for_dma_conflicts(0xA5, &[]);
    nes.bus.dma_last_read = 0x4000;
    let value = nes.bus.dma_read(0xC015, 0x4000);
    assert_eq!(value & 0x40, 0x40, "frame IRQ flag as read");
    // Acknowledged like a CPU read: the IRQ output drops at once and
    // the flag clears when the next get cycle (odd count) starts.
    assert!(!nes.bus.apu.irq(), "IRQ acknowledged");
    nes.bus.apu.clock();
    if nes.bus.apu.cycles() & 1 == 0 {
        nes.bus.apu.clock();
    }
    assert_eq!(nes.bus.apu.peek_status() & 0x40, 0, "flag cleared");
    assert_eq!(nes.bus.open_bus, 0xA5);
}

#[test]
fn dma_read_conflicting_with_4015_keeps_the_internal_bus() {
    // The ROM byte (`$A5`, bit 5 set) reaches the external bus only:
    // the CPU's `$4015` read after the DMA takes bit 5 from the
    // internal bus, still `$40` from `LDA $4015`'s operand
    // (AccuracyCoin "Internal Data Bus" error 2).
    let mut nes = nes_for_dma_conflicts(0xA5, &[]);
    nes.bus.write(0x0000, 0x40);
    nes.bus.dma_last_read = 0x4015;
    nes.bus.dma_read(0xC015, 0x4015);
    assert_eq!(nes.bus.open_bus, 0xA5);
    assert_eq!(nes.bus.internal_bus, 0x40);
    assert_eq!(
        nes.bus.read(0x4015) & 0x20,
        0,
        "bit 5 from the internal bus"
    );
    assert_eq!(
        nes.bus.open_bus, 0xA5,
        "the external bus keeps the ROM byte"
    );
}

#[test]
fn dma_read_conflicting_with_a_port_merges_its_bits() {
    // Bits 0-4 come from the port (clocked), bits 5-7 from the ROM.
    let mut nes = nes_for_dma_conflicts(0xFF, &[]);
    nes.bus.dma_last_read = 0x4000;
    assert_eq!(nes.bus.dma_read(0xC016, 0x4000), 0xE1, "A");
    assert_eq!(nes.bus.dma_read(0xC017, 0x4000), 0xE0, "pad 2");
    // Right after another read of port 1, it is not clocked again: it
    // still drives A.
    nes.bus.dma_last_read = 0x4016;
    nes.bus.open_bus = 0x41;
    assert_eq!(nes.bus.dma_read(0xC016, 0x4016), 0xE1);
    assert_eq!(pad_bit(&mut nes, 0x4016), 0, "B: one shift so far");
    let mut nes = nes_for_dma_conflicts(0x00, &[]);
    nes.bus.dma_last_read = 0x4000;
    assert_eq!(nes.bus.dma_read(0xC016, 0x4000), 0x01);
    assert_eq!(nes.bus.open_bus, 0x01);
}

#[test]
fn dma_read_without_conflict_ignores_internal_registers() {
    // The CPU is not on `$40xx`: a `$C015` fetch is a plain ROM read,
    // and a DMA read of `$4015-$4017` sees open bus, side effect free.
    let mut nes = nes_for_dma_conflicts(0xA5, &[]);
    assert_eq!(nes.bus.dma_read(0xC015, 0x8000), 0xA5);
    for addr in 0x4015..=0x4017 {
        assert_eq!(nes.bus.dma_read(addr, 0x8000), 0xA5);
    }
    assert_ne!(nes.bus.apu.peek_status() & 0x40, 0, "flag still set");
    assert_eq!(pad_bit(&mut nes, 0x4016), 1, "A: pad not clocked");
}

#[test]
fn oam_dma_from_page_40_reads_open_bus() {
    // The halt cycle repeats the NOP's opcode fetch, leaving `$EA` on
    // the bus; the copy reads it for every byte, `$4015-$4017`
    // included, without acknowledging the IRQ or clocking the pads.
    let program = [0xA9, 0x40, 0x8D, 0x14, 0x40, 0xEA];
    let mut nes = nes_for_dma_conflicts(0, &program);
    for _ in 0..3 {
        nes.step().unwrap();
    }
    assert!(nes.bus.ppu.oam().iter().all(|&b| b == 0xEA));
    assert_ne!(nes.bus.apu.peek_status() & 0x40, 0, "flag still set");
    assert_eq!(pad_bit(&mut nes, 0x4016), 1, "A: pad not clocked");
}

#[test]
fn oam_dma_writes_drive_the_data_bus() {
    // AccuracyCoin's "APU Register Activation" test 5: the CPU halts on
    // `$4001` (a `STA $4014` run from `$3FFE`), so the copy of page
    // `$50`, which nothing drives, reads `$4015-$4017` at every `$xx15-
    // $xx17`. Each OAM write puts the copied byte on the bus, and the
    // next open bus read or port read (bits 5-7) sees it: after the
    // second `$4015` read (`$00`, its frame IRQ flag acknowledged) the
    // bus is `$00`, not the `$40` left by the reads before it.
    let mut nes = nes_for_dma_conflicts(0, &[]);
    nes.bus.write(0x4015, 0x04);
    nes.bus.write(0x4008, 0xFF);
    nes.bus.write(0x400B, 0xF0);
    nes.bus.in_instruction = true;
    nes.bus.write(0x4014, 0x50);
    nes.bus.open_bus = 0x50;
    let mut cycles = 0;
    while nes.bus.dma_cycle(0x4001) {
        cycles += 1;
    }
    assert!((513..=514).contains(&cycles), "{cycles} cycles");
    let oam = nes.bus.ppu.oam();
    // Bits 2-4 of every attribute byte (`$xx02`) do not exist.
    let row = |r: usize| [oam[r], oam[r + 1], oam[r + 3]];
    assert_eq!(row(0x00), [0x50; 3]);
    assert_eq!(oam[0x15..0x18], [0x44, 0x41, 0x40], "status, A, pad 2");
    assert_eq!(row(0x18), [0x40; 3]);
    assert_eq!(oam[0x35..0x38], [0x04, 0x00, 0x00], "status, B, pad 2");
    assert_eq!(row(0x38), [0x00; 3]);
    assert_eq!(nes.bus.open_bus, 0x00, "a BRK at $4001");
}

/// CPU cycles at the end of a program that runs `setup`, waits
/// `lead` (at least 2) cycles, NOPs after an `LDA $00` when odd,
/// writes `value` to `$4015` with `LDA #value; STA $4015`, then runs
/// NOPs: the same number of NOPs in all, so the instructions take the
/// same cycles for every `lead` of one parity. Runs on CPU `revision`.
fn cycles_with_4015_write_on(revision: CpuRevision, setup: &[u8], lead: usize, value: u8) -> u64 {
    const NOPS: usize = 500;
    let mut program = setup.to_vec();
    if lead & 1 == 1 {
        program.extend([0xA5, 0x00]);
    }
    let nops = (lead - 3 * (lead & 1)) / 2;
    program.extend(core::iter::repeat_n(0xEA, nops));
    program.extend([0xA9, value, 0x8D, 0x15, 0x40]);
    program.extend(core::iter::repeat_n(0xEA, NOPS - nops));
    let end = 0x8000 + program.len() as u16;
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    nes.set_cpu_revision(revision);
    while nes.cpu.pc != end {
        nes.step().unwrap();
    }
    nes.cpu.cycles
}

/// Cycles stolen by DMA for each `lead` from 2 up to 990 of
/// [`cycles_with_4015_write_on`] on the default CPU, relative to `lead` 2 or 3 (later
/// writes leave too few NOPs for a DMA after them).
fn stolen_by_4015_write(setup: &[u8], value: u8) -> Vec<i64> {
    stolen_by_4015_write_on(CpuRevision::EarlyG, setup, value)
}

/// [`stolen_by_4015_write`] on CPU `revision`.
fn stolen_by_4015_write_on(revision: CpuRevision, setup: &[u8], value: u8) -> Vec<i64> {
    let cycles = |lead| cycles_with_4015_write_on(revision, setup, lead, value) as i64;
    let base = [2, 3].map(cycles);
    (2..990).map(|lead| cycles(lead) - base[lead & 1]).collect()
}

#[test]
fn dmc_stop_aborts_a_reload_dma_on_its_halt_cycle() {
    // The `$4015` write moves 1 cycle per `lead` against the first
    // reload DMA, which halts on a put cycle H and takes 4 cycles.
    // The stop takes effect 2 cycles after a write on a put cycle, 3
    // after one on a get, at the start of a put cycle (NESdev wiki,
    // "DMA"; Mesen 2's `_disableDelay`). By write cycle:
    // - up to H-4: the request never happens, 0 cycles;
    // - H-3 and H-2: it lands on the halt cycle, the DMA stops after
    //   it, 1 cycle;
    // - H-1: it lands after the halt, the whole DMA runs, 4;
    // - H: the write delays the halt to a get cycle, 3;
    // - later: the DMA ran before the write, 4.
    // AccuracyCoin's "Explicit DMA Abort" answer key, measured on an
    // RP2A03G, has the same sequence: 0 0 1 1 4 3 4 4. The sweep is
    // long because the first reload waits for the DMC timer's
    // power-on period (428 cycles) and 8 output bits.
    let start = [
        0xA9, 0x0F, 0x8D, 0x10, 0x40, // rate 54
        0xA9, 0x01, 0x8D, 0x13, 0x40, // 17 bytes
        0xA9, 0x10, 0x8D, 0x15, 0x40, // start
    ];
    let stolen = stolen_by_4015_write(&start, 0x00);
    let first = stolen.iter().position(|&s| s != 0).unwrap();
    assert!(first >= 2, "{stolen:?}");
    assert_eq!(stolen[first..first + 6], [1, 1, 4, 3, 4, 4], "{stolen:?}");
}

#[test]
fn dmc_one_byte_sample_ending_before_a_reload_aborts_its_dma() {
    // Starting a 1-byte sample that does not loop, with the buffer
    // empty, takes a 3-cycle load DMA. When the load ends the sample
    // on the APU cycle before the output unit empties the buffer
    // (the start write 8 or 9 cycles before that reload DMA would
    // halt), the reload DMA still starts and is aborted after its
    // halt cycle: 1 more cycle, for 2 neighbouring write cycles in
    // each output byte (NESdev wiki, "DMA"; Fiskbit's implicit stop
    // test; AccuracyCoin's "Implicit DMA Abort" keys 1 and 2, 0 then
    // 1 1 then 0). The first reload waits for the DMC timer's
    // power-on period (428 cycles) and 8 output bits, so the sweep
    // reaches one such window.
    let setup = [
        0xA9, 0x0F, 0x8D, 0x10, 0x40, // rate 54, no loop
        0xA9, 0x00, 0x8D, 0x13, 0x40, // 1 byte
    ];
    let stolen = stolen_by_4015_write(&setup, 0x10);
    let first = stolen.iter().position(|&s| s != 0).expect("no aborted DMA");
    assert_eq!(stolen[first..first + 3], [1, 1, 0], "{stolen:?}");
    assert!(
        stolen.iter().filter(|&&s| s != 0).count() == 2,
        "{stolen:?}"
    );

    // A looping sample never stops, so it never aborts a DMA.
    let looping = [
        0xA9, 0x4F, 0x8D, 0x10, 0x40, // rate 54, loop
        0xA9, 0x00, 0x8D, 0x13, 0x40, // 1 byte
    ];
    let stolen = stolen_by_4015_write(&looping, 0x10);
    assert!(stolen.iter().all(|&s| s != 1), "{stolen:?}");
}

/// Leads where [`stolen_by_4015_write_on`] gives a late CPU
/// ([`CpuRevision::LateGOrH`]) more cycles than an early one for a
/// 1-byte sample (looping when `looping`), asserting the extra is
/// always a whole 4-cycle DMA.
fn late_cpu_extra_dma_leads(looping: bool) -> Vec<usize> {
    let setup = [
        0xA9,
        0x0F | u8::from(looping) << 6,
        0x8D,
        0x10,
        0x40, // rate 54
        0xA9,
        0x00,
        0x8D,
        0x13,
        0x40, // 1 byte
    ];
    let early = stolen_by_4015_write_on(CpuRevision::EarlyG, &setup, 0x10);
    let late = stolen_by_4015_write_on(CpuRevision::LateGOrH, &setup, 0x10);
    let mut leads = Vec::new();
    for (i, (e, l)) in early.iter().zip(&late).enumerate() {
        assert!(l - e == 0 || l - e == 4, "{early:?}\n{late:?}");
        if l != e {
            leads.push(i);
        }
    }
    // Both write parities of one APU cycle, every time.
    assert!(!leads.is_empty(), "{late:?}");
    assert!(
        leads.chunks(2).all(|p| p.len() == 2 && p[0] + 1 == p[1]),
        "{leads:?}"
    );
    leads
}

#[test]
fn late_cpu_dmc_load_on_an_output_reload_takes_an_extra_reload_dma() {
    // On a late RP2A03G or an RP2A03H, a 1-byte sample whose load DMA
    // reads its byte on the cycle the output unit reloads (the start
    // write 6 or 7 cycles before a reload DMA would halt) is followed
    // by a full 4-cycle reload DMA of the same byte; an early CPU has
    // none. The 1-cycle abort for writes 8 and 9 cycles before is the
    // same on both, so late CPUs give 1 1 4 4 0 there (Fiskbit, NESdev
    // forum t=23543; NESdev wiki, "DMA", Bugs; AccuracyCoin's
    // "Implicit DMA Abort" post-1990 key).
    late_cpu_extra_dma_leads(false);
    let setup = [
        0xA9, 0x0F, 0x8D, 0x10, 0x40, // rate 54, no loop
        0xA9, 0x00, 0x8D, 0x13, 0x40, // 1 byte
    ];
    let stolen = stolen_by_4015_write_on(CpuRevision::LateGOrH, &setup, 0x10);
    let abort = stolen.iter().position(|&s| s == 1).expect("no aborted DMA");
    assert_eq!(stolen[abort..abort + 5], [1, 1, 4, 4, 0], "{stolen:?}");

    // A looping sample takes it too: AccuracyCoin's post-1990 key has
    // 4 cycles at the same two writes in its looping loop.
    late_cpu_extra_dma_leads(true);
}

#[test]
fn cpu_revision_defaults_to_early_g_and_survives_load_state() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    assert_eq!(nes.cpu_revision(), CpuRevision::EarlyG);
    let state = nes.save_state();
    nes.set_cpu_revision(CpuRevision::LateGOrH);
    nes.load_state(&state).unwrap();
    assert_eq!(nes.cpu_revision(), CpuRevision::LateGOrH);
}

/// Strobes both pads and latches their buttons through `$4016`. A
/// write reaches the pads at the start of the next put cycle, at most
/// two cycles later, and a put write followed by a get write is lost
/// (see [`NesBus::start_cycle`]): writing 1 twice raises the strobe
/// whatever the parity, and two RAM reads let the 0 through. A third
/// keeps the cycle count even: these direct bus accesses clock the APU
/// ahead of the CPU, and DMA tests depend on the parity of that lead.
fn latch_pads(nes: &mut Nes) {
    nes.bus.write(0x4016, 1);
    nes.bus.write(0x4016, 1);
    nes.bus.write(0x4016, 0);
    for _ in 0..3 {
        nes.bus.read(0x0000);
    }
    assert!(!nes.bus.controllers[0].strobe());
}

/// Bit 0 of a read of controller port `addr`, after a RAM read: two
/// back-to-back reads of a port clock it only once.
fn pad_bit(nes: &mut Nes, addr: u16) -> u8 {
    nes.bus.read(0x0000);
    nes.bus.read(addr) & 1
}

/// Runs a RAM read if needed so that the next cycle is a put cycle
/// (`put`) or a get cycle.
fn align_to(nes: &mut Nes, put: bool) {
    if (nes.bus.now() & 1 == 1) != put {
        nes.bus.read(0x0000);
    }
}

#[test]
fn strobe_write_reaches_pads_on_the_next_put_cycle() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    let pad = |nes: &Nes| nes.bus.controllers[0].strobe();
    // A write on a get cycle: the put cycle right after it.
    align_to(&mut nes, false);
    nes.bus.write(0x4016, 1);
    assert!(!pad(&nes));
    nes.bus.read(0x0000);
    assert!(pad(&nes));
    // A write on a put cycle: the put cycle after the next get.
    align_to(&mut nes, true);
    nes.bus.write(0x4016, 0);
    nes.bus.read(0x0000);
    assert!(pad(&nes), "not on the get cycle");
    nes.bus.read(0x0000);
    assert!(!pad(&nes));
}

#[test]
fn strobe_pulse_from_put_to_get_is_lost() {
    // AccuracyCoin's "Controller Strobing" errors 3 and 4: the two
    // writes of `DEC $4016` ($41, then $40) strobe the pads when the
    // first lands on a get cycle, and not when it lands on a put
    // cycle, as the second overwrites it before the pins update.
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    latch_pads(&mut nes);
    for _ in 0..8 {
        pad_bit(&mut nes, 0x4016);
    }
    // No button pressed: a reload would shift in 0s.
    for (put, reloaded) in [(true, false), (false, true)] {
        align_to(&mut nes, put);
        nes.bus.write(0x4016, 0x41);
        nes.bus.write(0x4016, 0x40);
        nes.bus.read(0x0000);
        nes.bus.read(0x0000);
        let bit = pad_bit(&mut nes, 0x4016);
        assert_eq!(bit == 0, reloaded, "first write on a put cycle: {put}");
    }
}

#[test]
fn back_to_back_port_reads_clock_the_pad_once() {
    // The pad shifts when `/OE` rises, at the end of a run of reads of
    // its port: both reads see A, the next one B. Reads of the other
    // port or of RAM end the run.
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    nes.set_buttons(0, buttons::A | buttons::SELECT);
    latch_pads(&mut nes);
    assert_eq!(nes.bus.read(0x4016) & 1, 1, "A");
    assert_eq!(nes.bus.read(0x4016) & 1, 1, "A again");
    nes.bus.read(0x4017);
    assert_eq!(nes.bus.read(0x4016) & 1, 0, "B");
    assert_eq!(pad_bit(&mut nes, 0x4016), 1, "Select");
}

#[test]
fn rmw_indexed_dummy_read_of_a_port_does_not_clock_it() {
    // AccuracyCoin's "Controller Clocking" error 4: `SLO $4016,X` reads
    // `$4016` twice in a row (the indexed dummy read, then the real
    // one), which is one read for an NES pad. B is 1, A is 0, so the
    // writes ($40, then $80) keep the strobe low.
    let program = [
        0xA2, 0x00, // LDX #$00
        0x1F, 0x16, 0x40, // SLO $4016,X
        0xAD, 0x16, 0x40, // LDA $4016
    ];
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    nes.set_buttons(0, buttons::B);
    latch_pads(&mut nes);
    for _ in 0..3 {
        nes.step().unwrap();
    }
    assert_eq!(nes.cpu.a & 1, 1, "B, the second button");
}

#[test]
fn controller_shifts_buttons_in_order() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    nes.set_buttons(0, buttons::A | buttons::START | buttons::LEFT);
    nes.set_buttons(1, buttons::B | buttons::RIGHT);
    latch_pads(&mut nes);
    let read = |nes: &mut Nes, addr: u16| {
        let mut bits = [0; 10];
        for b in &mut bits {
            *b = pad_bit(nes, addr);
        }
        bits
    };
    // A, B, Select, Start, Up, Down, Left, Right, then 1s.
    assert_eq!(read(&mut nes, 0x4016), [1, 0, 0, 1, 0, 0, 1, 0, 1, 1]);
    assert_eq!(read(&mut nes, 0x4017), [0, 1, 0, 0, 0, 0, 0, 1, 1, 1]);
}

#[test]
fn controller_strobe_high_returns_a_repeatedly() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[]);
    nes.set_buttons(0, buttons::A);
    nes.bus.write(0x4016, 1);
    nes.bus.write(0x4016, 1);
    for _ in 0..10 {
        assert_eq!(pad_bit(&mut nes, 0x4016), 1);
    }
    // Changes while strobe is high are latched when it goes low.
    nes.set_buttons(0, buttons::B);
    nes.bus.write(0x4016, 0);
    nes.bus.read(0x0000);
    nes.bus.read(0x0000);
    assert_eq!(pad_bit(&mut nes, 0x4016), 0);
    assert_eq!(pad_bit(&mut nes, 0x4016), 1);
    // Changes while strobe is low do not affect the shift register.
    nes.set_buttons(0, buttons::A | buttons::B | buttons::SELECT);
    assert_eq!(pad_bit(&mut nes, 0x4016), 0);
}

#[test]
fn controller_read_keeps_open_bus_high_bits() {
    // LDA $4016 leaves $40 (the address high byte) on the bus.
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xAD, 0x16, 0x40]);
    nes.set_buttons(0, buttons::A);
    latch_pads(&mut nes);
    nes.step().unwrap();
    assert_eq!(nes.cpu.a, 0x41);
}

#[test]
fn ppu_runs_three_dots_per_cpu_cycle() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0xEA, 0xEA]);
    // The 7-cycle reset leaves the PPU at scanline 0, dot 21, as in
    // nestest.log.
    assert_eq!((nes.bus.ppu.scanline(), nes.bus.ppu.dot()), (0, 21));
    nes.step().unwrap();
    assert_eq!((nes.bus.ppu.scanline(), nes.bus.ppu.dot()), (0, 27));
}

#[test]
fn vblank_nmi_reaches_the_cpu() {
    // Reset: LDA #$80; STA $2000; loop: JMP loop. NMI handler at $8100:
    // INC $10; RTI.
    let mut data = ines(1, 1, 0, 0);
    let mut program = vec![0xA9, 0x80, 0x8D, 0x00, 0x20, 0x4C, 0x05, 0x80];
    program.resize(0x100, 0xEA);
    program.extend_from_slice(&[0xE6, 0x10, 0x40]);
    let nmi_vector = prg_offset(PRG_UNIT - 6);
    data[nmi_vector..nmi_vector + 2].copy_from_slice(&0x8100u16.to_le_bytes());
    let mut nes = nes_with(data, &program);

    nes.run_frame().unwrap();
    assert_eq!(nes.bus.ppu.frame_count(), 1);
    // The NMI is serviced at the next instruction boundary.
    nes.step().unwrap();
    assert_eq!(nes.cpu.pc, 0x8100);
    nes.step().unwrap();
    nes.step().unwrap();
    assert_eq!(nes.bus.ram[0x10], 1);
    assert_eq!(nes.cpu.pc, 0x8005);

    for _ in 0..2 {
        nes.run_frame().unwrap();
    }
    for _ in 0..3 {
        nes.step().unwrap();
    }
    assert_eq!(nes.bus.ram[0x10], 3);
}

/// Dots from the PPU's position to the vblank flag being set (the tick at
/// scanline 241, dot 1), within the current frame.
fn dots_to_vblank(nes: &Nes) -> i64 {
    let at = |line: u16, dot: u16| i64::from(line) * i64::from(DOTS_PER_SCANLINE) + i64::from(dot);
    at(241, 1) - at(nes.bus.ppu.scanline(), nes.bus.ppu.dot())
}

#[test]
fn status_read_sees_the_ppu_on_its_own_cycle() {
    // A NOP sled brings the PPU to 3-8 dots before vblank starts, then
    // `BIT $2002` runs from RAM. Its read is the 4th cycle, 9 dots after
    // the instruction starts, so it must see the flag set during its
    // first three cycles (it used to see the PPU as of the instruction
    // start, and the flag only after the NMI handler had cleared it).
    let mut program = vec![0xEA; 0x3000];
    program.extend_from_slice(&[0x4C, 0x00, 0x80]);
    let mut nes = nes_with(ines(1, 1, 0, 0), &program);
    nes.bus.ram[0x200..0x203].copy_from_slice(&[0x2C, 0x02, 0x20]);
    nes.run_frame().unwrap();
    while !(3..=8).contains(&dots_to_vblank(&nes)) {
        nes.step().unwrap();
    }
    assert_eq!(nes.bus.ppu.status() & 0x80, 0);
    nes.cpu.pc = 0x0200;
    assert_eq!(nes.step().unwrap(), 4);
    assert_ne!(nes.cpu.p & mos6502::flags::NEGATIVE, 0, "BIT missed vblank");
    assert_eq!(nes.bus.ppu.status() & 0x80, 0, "the read clears vblank");
}

#[test]
fn vblank_poll_loop_wins_some_races_against_the_nmi() {
    // Reset: LDA #$80; STA $2000; loop: BIT $2002; BPL loop; INC $11;
    // JMP loop. NMI handler at $8100: LDA $2002; INC $10; RTI. Like
    // Baseball Stars 2, the main loop waits on PPUSTATUS while the NMI
    // handler also reads it; the loop sees vblank whenever the flag is
    // set during the first three cycles of its `BIT`, or late in the
    // taken `BPL` before it (the branch delays the NMI past the `BIT`).
    // A read within a dot of the flag being set also cancels that
    // frame's NMI, so a few frames go without one.
    let mut data = ines(1, 1, 0, 0);
    let mut program = vec![
        0xA9, 0x80, 0x8D, 0x00, 0x20, 0x2C, 0x02, 0x20, 0x10, 0xFB, 0xE6, 0x11, 0x4C, 0x05, 0x80,
    ];
    program.resize(0x100, 0xEA);
    program.extend_from_slice(&[0xAD, 0x02, 0x20, 0xE6, 0x10, 0x40]);
    let nmi_vector = prg_offset(PRG_UNIT - 6);
    data[nmi_vector..nmi_vector + 2].copy_from_slice(&0x8100u16.to_le_bytes());
    let mut nes = nes_with(data, &program);

    for _ in 0..30 {
        nes.run_frame().unwrap();
    }
    let (nmis, polls) = (nes.bus.ram[0x10], nes.bus.ram[0x11]);
    assert!((24..30).contains(&nmis), "{nmis} NMIs, {polls} polls");
    assert!(polls > 0, "the poll loop never saw vblank");
    assert!(polls < nmis, "{polls} polls vs {nmis} NMIs");
}

#[test]
fn run_frame_takes_one_frame_of_cpu_time() {
    let mut nes = nes_with(ines(1, 1, 0, 0), &[0x4C, 0x00, 0x80]);
    nes.run_frame().unwrap();
    let start = nes.cpu.cycles;
    nes.run_frame().unwrap();
    // 89342 dots / 3 = 29780.67 CPU cycles, within one instruction.
    let elapsed = nes.cpu.cycles - start;
    assert!((29778..=29784).contains(&elapsed), "{elapsed}");
}

// ---- AxROM ----

/// AxROM image with `banks32` 32K banks; 32K bank `n` is filled with
/// `n + 1`.
fn axrom_image(banks32: u8) -> Vec<u8> {
    let mut data = ines(banks32 * 2, 0, 0x70, 0);
    for (i, byte) in data[HEADER_SIZE..].iter_mut().enumerate() {
        *byte = 1 + (i / (2 * PRG_UNIT)) as u8;
    }
    data
}

#[test]
fn axrom_switches_32k_bank_and_wraps() {
    let mut cart = Cartridge::from_ines(&axrom_image(4)).unwrap();
    assert_eq!(cart.cpu_read(0x8000), Some(1));
    assert_eq!(cart.cpu_read(0xFFFF), Some(1));
    cart.cpu_write(0x8000, 2);
    assert_eq!(cart.cpu_read(0x8000), Some(3));
    assert_eq!(cart.cpu_read(0xFFFF), Some(3));
    // Only bits 0-2 select the bank, wrapping at the ROM size.
    cart.cpu_write(0xC123, 0x05);
    assert_eq!(cart.cpu_read(0xA000), Some(2));
    cart.cpu_write(0x8000, 0xE3);
    assert_eq!(cart.cpu_read(0x8000), Some(4));
    assert_eq!(cart.cpu_read(0x6000), None);
}

#[test]
fn axrom_toggles_single_screen_mirroring() {
    let mut cart = Cartridge::from_ines(&axrom_image(2)).unwrap();
    assert_eq!(cart.mirroring(), Mirroring::SingleScreenLower);
    cart.cpu_write(0x8000, 0x10);
    assert_eq!(cart.mirroring(), Mirroring::SingleScreenUpper);
    cart.cpu_write(0x8000, 0x01);
    assert_eq!(cart.mirroring(), Mirroring::SingleScreenLower);
    assert_eq!(cart.cpu_read(0x8000), Some(2));
}

#[test]
fn axrom_has_chr_ram_and_rejects_bad_prg_size() {
    let mut cart = Cartridge::from_ines(&axrom_image(1)).unwrap();
    cart.chr_write(0x1ABC, 0x5A);
    assert_eq!(cart.chr_read(0x1ABC), 0x5A);
    assert_eq!(
        Cartridge::from_ines(&ines(1, 0, 0x70, 0)).unwrap_err(),
        Error::UnsupportedPrgSize { size: PRG_UNIT }
    );
}

#[test]
fn axrom_bus_conflicts_only_for_submapper_2() {
    let mut data = axrom_image(4);
    data[prg_offset(0)] = 0x01; // ROM byte at $8000
    // iNES default and submapper 1: no conflict, bank 2 and upper screen.
    for submapper in [None, Some(1)] {
        let mut d = data.clone();
        if let Some(s) = submapper {
            set_submapper(&mut d, s);
        }
        let mut cart = Cartridge::from_ines(&d).unwrap();
        cart.cpu_write(0x8000, 0x12);
        assert_eq!(cart.cpu_read(0x8001), Some(3));
        assert_eq!(cart.mirroring(), Mirroring::SingleScreenUpper);
    }
    // Submapper 2 (AOROM): $12 & $01 = 0 => bank 0, lower screen.
    set_submapper(&mut data, 2);
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(0x8000, 0x12);
    assert_eq!(cart.cpu_read(0x8001), Some(1));
    assert_eq!(cart.mirroring(), Mirroring::SingleScreenLower);
}

#[test]
fn axrom_runs_through_nes_bus() {
    // LDA #$12; STA $8010 (bank 2, upper screen); the program lives in
    // every bank at the same place, so copy it into bank 0 only and
    // check the switch from the bus side.
    let mut data = axrom_image(4);
    let program = [0xA9, 0x12, 0x8D, 0x10, 0x80];
    let start = prg_offset(0x100);
    data[start..start + program.len()].copy_from_slice(&program);
    let vector = prg_offset(0x7FFC);
    data[vector..vector + 2].copy_from_slice(&0x8100u16.to_le_bytes());
    let mut nes = Nes::from_ines(&data).unwrap();
    assert_eq!(nes.bus.peek(0x9000), 1);
    nes.step().unwrap();
    nes.step().unwrap();
    assert_eq!(nes.bus.read(0x9000), 3);
    assert_eq!(nes.bus.read(0xFFFF), 3);
}

// ---- Mapper 227 (multicart address latch) ----

/// Mapper 227 latch address: 16K bank `bank` (PRG A19-A14) plus the
/// control bits `S`/`M`/`O`/`L` passed in `flags`.
fn m227_addr(bank: u16, flags: u16) -> u16 {
    let inner = (bank & 0x07) << 2;
    let outer = ((bank >> 3) & 0x03) << 5 | ((bank >> 5) & 0x01) << 8;
    0x8000 | inner | outer | flags
}

const M227_S: u16 = 0x001;
const M227_M: u16 = 0x002;
const M227_O: u16 = 0x080;
const M227_L: u16 = 0x200;

#[test]
fn m227_powers_on_with_bank_0_in_both_halves() {
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0x01)).unwrap();
    assert_eq!(cart.cpu_read(0x8000), Some(1));
    assert_eq!(cart.cpu_read(0xC000), Some(1));
    assert_eq!(cart.cpu_read(0xFFFF), Some(1));
    // Mirroring comes from the latch (A1 = 0: vertical), not the header.
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    // No battery: no PRG RAM, CHR RAM writable in the UNROM-like mode.
    cart.cpu_write(0x6000, 0x55);
    assert_eq!(cart.cpu_read(0x6000), None);
    cart.chr_write(0x0123, 0x5A);
    assert_eq!(cart.chr_read(0x0123), 0x5A);
}

#[test]
fn m227_latches_address_and_ignores_data() {
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    // NROM-128, bank 21 (outer 2, inner 5) in both halves.
    let addr = m227_addr(21, M227_O);
    assert_eq!(addr, 0x80D4);
    for value in [0x00, 0xFF] {
        cart.cpu_write(addr, value);
        assert_eq!(cart.cpu_read(0x8000), Some(22));
        assert_eq!(cart.cpu_read(0xC000), Some(22));
    }
    // The same latch through a different mirror of the register.
    cart.cpu_write(addr | 0x7800, 0x00);
    assert_eq!(cart.cpu_read(0xBFFF), Some(22));
    // Writes below $8000 leave the latch alone.
    cart.cpu_write(0x6000, 0x00);
    assert_eq!(cart.cpu_read(0x8000), Some(22));
}

#[test]
fn m227_nrom_256_uses_cpu_a14() {
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    for bank in [8, 9] {
        cart.cpu_write(m227_addr(bank, M227_O | M227_S), 0);
        assert_eq!(cart.cpu_read(0x8000), Some(9));
        assert_eq!(cart.cpu_read(0xC000), Some(10));
    }
}

#[test]
fn m227_unrom_modes_fix_c000_to_inner_bank_7_or_0() {
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    // L = 1: switchable bank 25 at $8000, last bank of outer 3 (31).
    cart.cpu_write(m227_addr(25, M227_L), 0);
    assert_eq!(cart.cpu_read(0x8000), Some(26));
    assert_eq!(cart.cpu_read(0xC000), Some(32));
    // L = 0: first bank of outer 3 (24) at $C000.
    cart.cpu_write(m227_addr(25, 0), 0);
    assert_eq!(cart.cpu_read(0x8000), Some(26));
    assert_eq!(cart.cpu_read(0xC000), Some(25));
    // S = 1 in UNROM mode only reaches even banks at $8000.
    cart.cpu_write(m227_addr(27, M227_L | M227_S), 0);
    assert_eq!(cart.cpu_read(0x8000), Some(27));
    assert_eq!(cart.cpu_read(0xC000), Some(32));
}

#[test]
fn m227_outer_bank_a19_and_wrapping() {
    // 1M image: A8 selects PRG A19 (banks 32-63).
    let mut cart = Cartridge::from_ines(&mapper_image(227, 64, 0, 0)).unwrap();
    cart.cpu_write(m227_addr(37, M227_O), 0);
    assert_eq!(cart.cpu_read(0x8000), Some(38));
    // 512K image: the same latch wraps to bank 5.
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    cart.cpu_write(m227_addr(37, M227_O), 0);
    assert_eq!(cart.cpu_read(0x8000), Some(6));
}

#[test]
fn m227_mirroring_from_a1() {
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    cart.cpu_write(m227_addr(0, M227_M), 0);
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    cart.cpu_write(m227_addr(0, 0), 0xFF);
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
}

#[test]
fn m227_chr_ram_write_protect_in_nrom_modes() {
    // Multicart (no battery): protected while O = 1.
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    cart.chr_write(0x0010, 0x11);
    cart.cpu_write(m227_addr(3, M227_O), 0);
    cart.chr_write(0x0010, 0x22);
    assert_eq!(cart.chr_read(0x0010), 0x11);
    cart.cpu_write(m227_addr(3, 0), 0);
    cart.chr_write(0x0010, 0x33);
    assert_eq!(cart.chr_read(0x0010), 0x33);

    // Battery (Chinese RPG board): CHR RAM always writable, PRG RAM at
    // $6000; NES 2.0 submapper 1 protects again.
    let mut cart = Cartridge::from_ines(&mapper_image(227, 32, 0, 0x02)).unwrap();
    cart.cpu_write(m227_addr(3, M227_O), 0);
    cart.chr_write(0x0010, 0x44);
    assert_eq!(cart.chr_read(0x0010), 0x44);
    cart.cpu_write(0x6000, 0x55);
    assert_eq!(cart.cpu_read(0x6000), Some(0x55));
    assert_eq!(cart.cpu_read(0x8000), Some(4));

    let mut data = mapper_image(227, 32, 0, 0x02);
    set_submapper(&mut data, 1);
    let mut cart = Cartridge::from_ines(&data).unwrap();
    cart.cpu_write(m227_addr(3, M227_O), 0);
    cart.chr_write(0x0010, 0x66);
    assert_eq!(cart.chr_read(0x0010), 0x00);
}

#[test]
fn m227_reset_button_returns_to_menu_bank() {
    let mut nes = Nes::from_ines(&mapper_image(227, 32, 0, 0)).unwrap();
    nes.bus.write(m227_addr(21, M227_O | M227_M), 0);
    assert_eq!(nes.bus.peek(0x8000), 22);
    assert_eq!(nes.bus.cartridge.mirroring(), Mirroring::Horizontal);
    nes.reset();
    assert_eq!(nes.bus.peek(0x8000), 1);
    assert_eq!(nes.bus.peek(0xC000), 1);
    assert_eq!(nes.bus.cartridge.mirroring(), Mirroring::Vertical);
}
