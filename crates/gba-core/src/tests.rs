use alloc::vec;
use alloc::vec::Vec;

use super::*;

/// A `size`-byte image with title `TESTROM`, code `ATST` and a valid
/// header checksum; the rest is zero.
fn make_rom(size: usize) -> Vec<u8> {
    let mut rom = vec![0u8; size];
    rom[0..4].copy_from_slice(&0xEA00_002Eu32.to_le_bytes());
    rom[0xA0..0xA7].copy_from_slice(b"TESTROM");
    rom[0xAC..0xB0].copy_from_slice(b"ATST");
    rom[0xB0..0xB2].copy_from_slice(b"01");
    rom[0xB2] = 0x96;
    rom[0xBD] = header_checksum(&rom);
    rom
}

fn bus_with(rom: &[u8]) -> Bus {
    Bus::new(Cartridge::from_bytes(rom).unwrap())
}

fn bus() -> Bus {
    bus_with(&make_rom(0x1000))
}

// ---- Cartridge -------------------------------------------------------

#[test]
fn parses_header() {
    let cart = Cartridge::from_bytes(&make_rom(0x400)).unwrap();
    let h = &cart.header;
    assert_eq!(h.title(), "TESTROM");
    assert_eq!(h.game_code(), "ATST");
    assert_eq!(h.maker_code(), "01");
    assert_eq!(h.fixed, 0x96);
    assert_eq!(h.entry, 0xEA00_002E);
    assert!(h.checksum_ok());
    assert_eq!(cart.save_type, SaveType::None);
}

#[test]
fn rejects_bad_images_without_panicking() {
    assert_eq!(
        Cartridge::from_bytes(&[]).unwrap_err(),
        Error::RomTooSmall { size: 0 }
    );
    assert_eq!(
        Cartridge::from_bytes(&[0xFF; HEADER_SIZE - 1]).unwrap_err(),
        Error::RomTooSmall {
            size: HEADER_SIZE - 1
        }
    );
    let mut rom = make_rom(0x400);
    rom[0xBD] ^= 1;
    let err = Cartridge::from_bytes(&rom).unwrap_err();
    assert!(matches!(err, Error::BadHeaderChecksum { .. }));
    // Lenient load accepts it and reports the mismatch.
    let cart = Cartridge::from_bytes_lenient(&rom).unwrap();
    assert!(!cart.header.checksum_ok());
    // Garbage header bytes: non-ASCII title is reported empty.
    let mut junk = vec![0xFFu8; 0x200];
    junk[0xBD] = header_checksum(&junk);
    let cart = Cartridge::from_bytes(&junk).unwrap();
    assert_eq!(cart.header.title(), "");
}

#[test]
fn rejects_oversized_rom() {
    let rom = vec![0u8; MAX_ROM_SIZE + 1];
    assert_eq!(
        Cartridge::from_bytes(&rom).unwrap_err(),
        Error::RomTooLarge {
            size: MAX_ROM_SIZE + 1
        }
    );
}

#[test]
fn bad_logo_is_accepted() {
    let mut rom = make_rom(0x400);
    rom[0x04..0xA0].fill(0x55);
    assert!(Cartridge::from_bytes(&rom).is_ok());
}

#[test]
fn detects_save_types() {
    let cases: [(&[u8], SaveType); 7] = [
        (b"EEPROM_V124", SaveType::EepromUnknownSize),
        (b"SRAM_V113", SaveType::Sram32K),
        (b"SRAM_F_V100", SaveType::Sram32K),
        (b"FLASH_V126", SaveType::Flash64K),
        (b"FLASH512_V131", SaveType::Flash64K),
        (b"FLASH1M_V103", SaveType::Flash128K),
        (b"FLASH1M", SaveType::None),
    ];
    for (id, want) in cases {
        let mut rom = make_rom(0x1000);
        rom[0x801..0x801 + id.len()].copy_from_slice(id);
        assert_eq!(detect_save_type(&rom), want, "{id:?}");
        let mut rom = make_rom(0x1000);
        let end = rom.len();
        rom[end - id.len()..].copy_from_slice(id);
        assert_eq!(detect_save_type(&rom), want, "{id:?} at end");
    }
}

#[test]
fn rom_mirrors_and_open_bus() {
    let mut rom = make_rom(0x1000);
    rom[0x200..0x204].copy_from_slice(&[0x11, 0x22, 0x33, 0x44]);
    let mut bus = bus_with(&rom);
    for base in [0x0800_0000, 0x0A00_0000, 0x0C00_0000] {
        assert_eq!(bus.read32(base + 0x200), 0x4433_2211);
        assert_eq!(bus.read16(base + 0x202), 0x4433);
        assert_eq!(bus.read8(base + 0x201), 0x22);
        // Upper half of each 32 MiB window mirrors nothing past the ROM.
        assert_eq!(bus.read16(base + 0x0100_0200), 0x0100);
    }
    // Past the end: halfword = (addr / 2) & 0xFFFF.
    assert_eq!(bus.read16(0x0800_1000), 0x0800);
    assert_eq!(bus.read16(0x0812_3456), (0x0812_3456u32 >> 1) as u16);
    assert_eq!(bus.read32(0x0800_2000), 0x1001_1000);
    assert_eq!(bus.read8(0x0800_2001), 0x10);
    // Writes to ROM are ignored.
    bus.write16(0x0800_0200, 0xBEEF);
    assert_eq!(bus.read16(0x0800_0200), 0x2211);
}

#[test]
fn odd_sized_rom_last_byte_reads() {
    let mut rom = make_rom(0x401);
    rom[0x400] = 0xAB;
    let mut bus = bus_with(&rom);
    assert_eq!(bus.read8(0x0800_0400), 0xAB);
}

// ---- Memory regions --------------------------------------------------

#[test]
fn bios_without_image_returns_latch() {
    let mut bus = bus();
    assert!(!bus.has_bios());
    assert_eq!(bus.read32(0x0000_0000), DEFAULT_BIOS_LATCH);
    assert_eq!(bus.read16(0x0000_0102), (DEFAULT_BIOS_LATCH >> 16) as u16);
    assert_eq!(bus.read8(0x0000_0001), (DEFAULT_BIOS_LATCH >> 8) as u8);
    // Past 16 KiB is open bus.
    bus.set_open_bus(0xCAFE_BABE);
    assert_eq!(bus.read32(0x0000_4000), 0xCAFE_BABE);
    assert_eq!(bus.read32(0x0100_0000), 0xCAFE_BABE);
    assert_eq!(bus.read16(0x1000_0002), 0xCAFE);
}

#[test]
fn bios_read_protection() {
    let mut bus = bus();
    assert_eq!(
        bus.load_bios(&[0; 10]),
        Err(Error::BadBiosSize { size: 10 })
    );
    let bios: Vec<u8> = (0..BIOS_SIZE).map(|i| i as u8).collect();
    bus.load_bios(&bios).unwrap();
    bus.set_pc(0x0000_0100);
    assert_eq!(bus.read32(0x0000_0010), 0x1312_1110);
    assert_eq!(bus.read8(0x0000_0021), 0x21);
    // From outside the BIOS: the last word the BIOS read.
    bus.set_pc(0x0800_0000);
    assert_eq!(bus.read32(0x0000_0040), 0x2322_2120);
    // BIOS writes are ignored.
    bus.set_pc(0x0000_0100);
    bus.write32(0x0000_0010, 0);
    assert_eq!(bus.read32(0x0000_0010), 0x1312_1110);
}

#[test]
fn ewram_and_iwram_mirror() {
    let mut bus = bus();
    bus.write32(0x0200_0010, 0x1234_5678);
    assert_eq!(bus.read32(0x0204_0010), 0x1234_5678);
    assert_eq!(bus.read32(0x02FC_0010), 0x1234_5678);
    bus.write8(0x0207_FFFF, 0xAA);
    assert_eq!(bus.read8(0x0203_FFFF), 0xAA);
    bus.write16(0x0300_7FFE, 0xBEEF);
    assert_eq!(bus.read16(0x0300_FFFE), 0xBEEF);
    assert_eq!(bus.read16(0x03FF_FFFE), 0xBEEF);
    bus.write8(0x0300_0001, 0x42);
    assert_eq!(bus.read16(0x0300_0000), 0x4200);
    assert_eq!(bus.iwram()[1], 0x42);
}

#[test]
fn accesses_are_force_aligned() {
    let mut bus = bus();
    bus.write32(0x0300_0103, 0xAABB_CCDD);
    assert_eq!(bus.read32(0x0300_0100), 0xAABB_CCDD);
    assert_eq!(bus.read32(0x0300_0102), 0xAABB_CCDD);
    assert_eq!(bus.read16(0x0300_0103), 0xAABB);
    bus.write16(0x0300_0201, 0x1122);
    assert_eq!(bus.read16(0x0300_0200), 0x1122);
}

#[test]
fn palette_byte_write_fills_halfword() {
    let mut bus = bus();
    bus.write8(0x0500_0003, 0x7C);
    assert_eq!(bus.read16(0x0500_0002), 0x7C7C);
    bus.write16(0x0500_0400, 0x1234);
    assert_eq!(bus.palette()[0..2], [0x34, 0x12]);
    assert_eq!(bus.read16(0x05FF_FC00), 0x1234);
}

#[test]
fn vram_mirror_quirk() {
    let mut bus = bus();
    bus.write16(0x0601_0000, 0x1111);
    assert_eq!(bus.read16(0x0601_8000), 0x1111);
    bus.write16(0x0601_FFFE, 0x2222);
    assert_eq!(bus.read16(0x0601_7FFE), 0x2222);
    bus.write16(0x0600_0000, 0x3333);
    assert_eq!(bus.read16(0x0602_0000), 0x3333);
    assert_eq!(vram_offset(0x0603_8000), 0x1_0000);
    assert_eq!(vram_offset(0x0601_7FFF), 0x1_7FFF);
}

#[test]
fn vram_byte_writes_bg_vs_obj() {
    let mut bus = bus();
    // Tile modes: BG area is 0x00000-0x0FFFF.
    bus.write8(0x0600_FFFF, 0x12);
    assert_eq!(bus.read16(0x0600_FFFE), 0x1212);
    bus.write8(0x0601_0000, 0x34);
    assert_eq!(bus.read16(0x0601_0000), 0);
    bus.write8(0x0601_4000, 0x34);
    assert_eq!(bus.read16(0x0601_4000), 0);
    // Bitmap modes 3-5: BG area grows to 0x13FFF.
    bus.write16(0x0400_0000, 3);
    bus.write8(0x0601_3FFF, 0x56);
    assert_eq!(bus.read16(0x0601_3FFE), 0x5656);
    bus.write8(0x0601_4000, 0x78);
    assert_eq!(bus.read16(0x0601_4000), 0);
}

#[test]
fn oam_ignores_byte_writes() {
    let mut bus = bus();
    bus.write16(0x0700_0010, 0xABCD);
    bus.write8(0x0700_0010, 0x00);
    assert_eq!(bus.read16(0x0700_0010), 0xABCD);
    bus.write32(0x0700_0400, 0x1122_3344);
    assert_eq!(bus.read32(0x0700_0000), 0x1122_3344);
    assert_eq!(bus.oam()[0], 0x44);
}

/// A bus whose ROM carries the save library ID string `id`.
fn bus_with_save(id: &[u8]) -> Bus {
    let mut rom = make_rom(0x1000);
    rom[0x200..0x200 + id.len()].copy_from_slice(id);
    bus_with(&rom)
}

#[test]
fn sram_is_8bit_and_mirrored() {
    let mut bus = bus_with_save(b"SRAM_V113");
    assert_eq!(bus.save_type(), SaveType::Sram32K);
    assert_eq!(bus.read8(0x0E00_0000), 0xFF);
    bus.write8(0x0E00_0005, 0x5A);
    assert_eq!(bus.read8(0x0E00_8005), 0x5A);
    assert_eq!(bus.read8(0x0F00_0005), 0x5A);
    assert_eq!(bus.read16(0x0E00_0005), 0x5A5A);
    assert_eq!(bus.read32(0x0E00_0005), 0x5A5A_5A5A);
    // Wide writes store the byte lane picked by the address.
    bus.write16(0x0E00_0011, 0xAABB);
    assert_eq!(bus.read8(0x0E00_0011), 0xAA);
    bus.write32(0x0E00_0022, 0x1122_3344);
    assert_eq!(bus.read8(0x0E00_0022), 0x22);
    assert_eq!(bus.save().data()[0x22], 0x22);
    assert!(bus.save().dirty());
    let mut image = bus.save().data().to_vec();
    image[0] = 7;
    bus.save_mut().load(&image).unwrap();
    assert_eq!(bus.read8(0x0E00_0000), 7);
}

#[test]
fn no_save_chip_reads_ff() {
    let mut bus = bus();
    assert_eq!(bus.save_type(), SaveType::None);
    bus.write8(0x0E00_0000, 0x12);
    assert_eq!(bus.read8(0x0E00_0000), 0xFF);
}

#[test]
fn flash_chip_answers_id_mode() {
    let mut bus = bus_with_save(b"FLASH1M_V103");
    for (addr, v) in [(0x5555, 0xAA), (0x2AAA, 0x55), (0x5555, 0x90)] {
        bus.write8(0x0E00_0000 + addr, v);
    }
    // Sanyo 128K, the gba-save default for FLASH1M.
    assert_eq!(bus.read8(0x0E00_0000), 0x62);
    assert_eq!(bus.read8(0x0E00_0001), 0x13);
}

/// Sends `bits` (MSB first) to the EEPROM with a DMA3 transfer from
/// EWRAM, as games do.
fn eeprom_dma_send(bus: &mut Bus, bits: &[u8]) {
    for (i, &b) in bits.iter().enumerate() {
        bus.write16(0x0200_0000 + 2 * i as u32, u16::from(b));
    }
    dma_regs(bus, 3, 0x0200_0000, 0x0D00_0000, bits.len() as u16, 0x8000);
    bus.run_pending_dma();
}

#[test]
fn eeprom_in_rom_space_via_dma3() {
    let mut bus = bus_with_save(b"EEPROM_V124");
    assert_eq!(bus.save_type(), SaveType::EepromUnknownSize);
    // Write request with a 6-bit address (73 bits): the DMA length
    // makes it a 512-byte chip.
    let mut bits = vec![1, 0, 0, 0, 0, 0, 1, 0];
    let data = 0x0123_4567_89AB_CDEFu64;
    bits.extend((0..64).rev().map(|i| ((data >> i) & 1) as u8));
    bits.push(0);
    eeprom_dma_send(&mut bus, &bits);
    assert_eq!(bus.save_type(), SaveType::Eeprom512B);
    assert_eq!(bus.read16(0x0D00_0000) & 1, 1, "ready after the write");
    // Read request for block 2 (9 bits), then 68 bits back.
    eeprom_dma_send(&mut bus, &[1, 1, 0, 0, 0, 0, 1, 0, 0]);
    let mut got = 0u64;
    for i in 0..68 {
        let bit = u64::from(bus.read16(0x0DFF_FF00) & 1);
        if i >= 4 {
            got = (got << 1) | bit;
        }
    }
    assert_eq!(got, data);
    // Plain ROM below 0x0D still reads the image.
    assert_eq!(bus.read16(0x0800_0000), 0x002E);
}

#[test]
fn io_space_and_unused_regions() {
    let mut bus = bus();
    bus.set_open_bus(0x1234_5678);
    assert_eq!(bus.read32(0x0400_0400), 0x1234_5678);
    // Display registers go to the PPU, sound registers to the APU.
    bus.write16(0x0400_0008, 0x1F83);
    assert_eq!(bus.read16(0x0400_0008), 0x1F83);
    assert_eq!(bus.ppu().read_io(0x08), 0x1F83);
    bus.write8(0x0400_0009, 0x0C);
    assert_eq!(bus.ppu().read_io(0x08), 0x0C83);
    // Write-only scroll registers read 0.
    bus.write16(0x0400_0010, 5);
    assert_eq!(bus.read16(0x0400_0010), 0);
    bus.write8(0x0400_0083, 0x03);
    assert_eq!(bus.read16(0x0400_0082) & 0xFF00, 0x0300);
    bus.write32(0x0400_00A0, 0xDDCC_BBAA);
    assert_eq!(bus.apu().fifo_len(gba_apu::FifoChannel::A), 4);
    bus.set_io_reg(0x134, 100);
    assert_eq!(bus.read16(0x0400_0134), 100);
}

// ---- Waitstates ------------------------------------------------------

#[test]
fn waitstate_costs() {
    let mut bus = bus();
    assert_eq!(bus.access_cycles(0x0300_0000, Width::Word, false), 1);
    assert_eq!(bus.access_cycles(0x0200_0000, Width::Half, false), 3);
    assert_eq!(bus.access_cycles(0x0200_0000, Width::Word, true), 6);
    assert_eq!(bus.access_cycles(0x0600_0000, Width::Word, false), 2);
    assert_eq!(bus.access_cycles(0x0700_0000, Width::Word, false), 1);
    // WAITCNT = 0: WS0 4/2, WS1 4/4, WS2 4/8, SRAM 4.
    assert_eq!(bus.access_cycles(0x0800_0100, Width::Half, false), 5);
    assert_eq!(bus.access_cycles(0x0800_0100, Width::Half, true), 3);
    assert_eq!(bus.access_cycles(0x0800_0100, Width::Word, false), 8);
    assert_eq!(bus.access_cycles(0x0800_0100, Width::Word, true), 6);
    assert_eq!(bus.access_cycles(0x0A00_0100, Width::Half, true), 5);
    assert_eq!(bus.access_cycles(0x0C00_0100, Width::Half, true), 9);
    assert_eq!(bus.access_cycles(0x0E00_0000, Width::Byte, false), 5);
    // 128 KiB boundary is always non-sequential.
    assert_eq!(bus.access_cycles(0x0802_0000, Width::Half, true), 5);
    // The usual game setting 0x4317: SRAM 8, WS0 3/1, prefetch on.
    bus.write16(0x0400_0204, 0x4317);
    assert_eq!(bus.waitcnt(), 0x4317);
    assert_eq!(bus.read16(0x0400_0204), 0x4317);
    assert_eq!(bus.access_cycles(0x0800_0000, Width::Half, false), 4);
    assert_eq!(bus.access_cycles(0x0800_0002, Width::Half, true), 2);
    assert_eq!(bus.access_cycles(0x0800_0000, Width::Word, false), 6);
    assert_eq!(bus.access_cycles(0x0E00_0000, Width::Byte, false), 9);
    // Bit 15 (Game Pak type) is read-only.
    bus.write16(0x0400_0204, 0xFFFF);
    assert_eq!(bus.waitcnt(), 0x5FFF);
}

// ---- Interrupts ------------------------------------------------------

#[test]
fn if_write_one_clears() {
    let mut bus = bus();
    bus.request_irq(irq::VBLANK | irq::HBLANK | irq::timer(2) | irq::dma(3));
    assert_eq!(bus.read16(0x0400_0202), 0x0823);
    bus.write16(0x0400_0202, irq::HBLANK);
    assert_eq!(bus.if_flags(), 0x0821);
    // Byte write to the high byte only clears high bits.
    bus.write8(0x0400_0203, 0x08);
    assert_eq!(bus.if_flags(), 0x0021);
    // 32-bit write to IE/IF: IE set, IF cleared.
    bus.write32(0x0400_0200, 0x0001_FFFF);
    assert_eq!(bus.ie(), 0x3FFF);
    assert_eq!(bus.if_flags(), 0x0020);
}

#[test]
fn ime_ie_if_gate_irq() {
    let mut bus = bus();
    bus.request_irq(irq::VBLANK);
    assert!(!bus.irq_pending());
    bus.write16(0x0400_0200, irq::VBLANK);
    assert!(bus.halt_wakeup());
    assert!(!bus.irq_pending());
    bus.write16(0x0400_0208, 0xFFFF);
    assert_eq!(bus.read16(0x0400_0208), 1);
    assert!(bus.irq_pending());
    bus.write16(0x0400_0202, irq::VBLANK);
    assert!(!bus.irq_pending());
}

#[test]
fn haltcnt_and_postflg() {
    let mut bus = bus();
    assert_eq!(bus.take_halt(), None);
    bus.write8(0x0400_0300, 1);
    assert_eq!(bus.read8(0x0400_0300), 1);
    assert_eq!(bus.take_halt(), None);
    bus.write8(0x0400_0301, 0x00);
    assert_eq!(bus.take_halt(), Some(HaltMode::Halt));
    assert_eq!(bus.take_halt(), None);
    bus.write8(0x0400_0301, 0x80);
    assert_eq!(bus.take_halt(), Some(HaltMode::Stop));
}

// ---- Keypad ----------------------------------------------------------

#[test]
fn keyinput_is_active_low() {
    let mut bus = bus();
    assert_eq!(bus.read16(0x0400_0130), 0x03FF);
    bus.set_keys(keypad::A | keypad::START | keypad::L | 0x8000);
    assert_eq!(bus.read16(0x0400_0130), 0x03FF & !(1 | 8 | 0x200));
    bus.write16(0x0400_0130, 0);
    assert_eq!(bus.read16(0x0400_0130), 0x03FF & !(1 | 8 | 0x200));
}

#[test]
fn keycnt_or_and_conditions() {
    let mut bus = bus();
    // OR: any of A/B.
    bus.write16(0x0400_0132, keypad::KEYCNT_IRQ | keypad::A | keypad::B);
    assert_eq!(bus.if_flags(), 0);
    bus.set_keys(keypad::B);
    assert_eq!(bus.if_flags(), irq::KEYPAD);
    bus.write16(0x0400_0202, irq::KEYPAD);
    // AND: all of A/B.
    bus.set_keys(0);
    bus.write16(
        0x0400_0132,
        keypad::KEYCNT_IRQ | keypad::KEYCNT_AND | keypad::A | keypad::B,
    );
    bus.set_keys(keypad::A);
    assert_eq!(bus.if_flags(), 0);
    bus.set_keys(keypad::A | keypad::B);
    assert_eq!(bus.if_flags(), irq::KEYPAD);
    // Without bit 14 nothing fires.
    bus.write16(0x0400_0202, irq::KEYPAD);
    bus.write16(0x0400_0132, keypad::A);
    bus.set_keys(keypad::A);
    assert_eq!(bus.if_flags(), 0);
}

// ---- Timers ----------------------------------------------------------

#[test]
fn timer_prescalers() {
    for (sel, div) in [(0u16, 1u32), (1, 64), (2, 256), (3, 1024)] {
        let mut bus = bus();
        bus.write16(0x0400_0100, 0);
        bus.write16(0x0400_0102, 0x80 | sel);
        bus.step_timers(div * 10 - 1);
        assert_eq!(bus.read16(0x0400_0100), 9, "prescaler {div}");
        bus.step_timers(1);
        assert_eq!(bus.read16(0x0400_0100), 10, "prescaler {div}");
    }
}

#[test]
fn timer_overflow_reloads_and_raises_irq() {
    let mut bus = bus();
    bus.write16(0x0400_0104, 0xFFF0);
    bus.write16(0x0400_0106, 0xC0);
    assert_eq!(bus.read16(0x0400_0104), 0xFFF0);
    let ov = bus.step_timers(0x10);
    assert_eq!(ov, [0, 1, 0, 0]);
    assert_eq!(bus.read16(0x0400_0104), 0xFFF0);
    assert_eq!(bus.if_flags(), irq::timer(1));
    // Several overflows in one step.
    let ov = bus.step_timers(0x10 * 3 + 5);
    assert_eq!(ov[1], 3);
    assert_eq!(bus.read16(0x0400_0104), 0xFFF5);
}

#[test]
fn timer_start_latches_reload_and_stop_freezes() {
    let mut bus = bus();
    bus.write16(0x0400_0108, 0x1000);
    bus.step_timers(100);
    assert_eq!(bus.read16(0x0400_0108), 0);
    bus.write16(0x0400_010A, 0x80);
    assert_eq!(bus.read16(0x0400_0108), 0x1000);
    bus.step_timers(5);
    // Reload writes while running do not touch the counter.
    bus.write16(0x0400_0108, 0x2000);
    assert_eq!(bus.read16(0x0400_0108), 0x1005);
    bus.write16(0x0400_010A, 0x00);
    bus.step_timers(50);
    assert_eq!(bus.read16(0x0400_0108), 0x1005);
    // Rewriting control while running does not restart it.
    bus.write16(0x0400_010A, 0x80);
    assert_eq!(bus.read16(0x0400_0108), 0x2000);
    bus.write16(0x0400_010A, 0x81);
    assert_eq!(bus.read16(0x0400_0108), 0x2000);
    assert_eq!(bus.timer(2).control, 0x81);
}

#[test]
fn timer_cascade() {
    let mut bus = bus();
    bus.write16(0x0400_0100, 0xFFFE);
    bus.write16(0x0400_0104, 0xFFFF);
    bus.write16(0x0400_0108, 0);
    bus.write16(0x0400_0106, 0x84 | 0x40);
    bus.write16(0x0400_010A, 0x84);
    bus.write16(0x0400_0102, 0x80);
    // Timer 0 overflows every 2 cycles, timer 1 every overflow of 0.
    let ov = bus.step_timers(2);
    assert_eq!(ov, [1, 1, 0, 0]);
    let ov = bus.step_timers(6);
    assert_eq!(ov, [3, 3, 0, 0]);
    // Timer 2 counted the four overflows of timer 1.
    assert_eq!(bus.read16(0x0400_0108), 4);
    assert_eq!(bus.if_flags(), irq::timer(1));
    // A cascade timer does not count cycles on its own.
    let mut bus2 = self::bus();
    bus2.write16(0x0400_0106, 0x84);
    bus2.step_timers(1000);
    assert_eq!(bus2.read16(0x0400_0104), 0);
    // Count-up on timer 0 is ignored.
    bus2.write16(0x0400_0102, 0x84);
    bus2.step_timers(7);
    assert_eq!(bus2.read16(0x0400_0100), 7);
}

#[test]
fn timer_cascade_counts_each_overflow() {
    let mut bus = bus();
    bus.write16(0x0400_0100, 0xFFFF);
    bus.write16(0x0400_0106, 0x84);
    bus.write16(0x0400_0102, 0x80);
    bus.step_timers(5);
    assert_eq!(bus.read16(0x0400_0104), 5);
}

// ---- DMA -------------------------------------------------------------

fn dma_regs(bus: &mut Bus, n: u32, src: u32, dst: u32, count: u16, control: u16) {
    let base = 0x0400_00B0 + 12 * n;
    bus.write32(base, src);
    bus.write32(base + 4, dst);
    bus.write32(base + 8, u32::from(count) | (u32::from(control) << 16));
}

#[test]
fn dma_immediate_16bit_increment() {
    let mut bus = bus();
    for i in 0..8u32 {
        bus.write16(0x0200_0000 + i * 2, 0x100 + i as u16);
    }
    dma_regs(&mut bus, 3, 0x0200_0000, 0x0300_0000, 8, 0x8000);
    assert!(bus.dma_pending());
    let cycles = bus.run_pending_dma();
    assert!(cycles > 0);
    for i in 0..8u32 {
        assert_eq!(bus.read16(0x0300_0000 + i * 2), 0x100 + i as u16);
    }
    assert_eq!(bus.read16(0x0300_0010), 0);
    // Immediate without repeat clears enable.
    assert_eq!(bus.read16(0x0400_00DE) & 0x8000, 0);
    assert!(!bus.dma_pending());
    // Registers other than CNT_H read as zero.
    assert_eq!(bus.read32(0x0400_00D4), 0);
}

#[test]
fn dma_32bit_decrement_and_fixed() {
    let mut bus = bus();
    bus.write32(0x0300_0000, 0x1111_1111);
    bus.write32(0x0300_0004, 0x2222_2222);
    bus.write32(0x0300_0008, 0x3333_3333);
    // Source decrement, destination increment, 32-bit.
    dma_regs(
        &mut bus,
        0,
        0x0300_0008,
        0x0200_0000,
        3,
        0x8000 | 0x0400 | 0x80,
    );
    bus.run_pending_dma();
    assert_eq!(bus.read32(0x0200_0000), 0x3333_3333);
    assert_eq!(bus.read32(0x0200_0004), 0x2222_2222);
    assert_eq!(bus.read32(0x0200_0008), 0x1111_1111);
    // Source fixed: fill.
    dma_regs(
        &mut bus,
        1,
        0x0300_0000,
        0x0200_0100,
        4,
        0x8000 | 0x0400 | 0x100,
    );
    bus.run_pending_dma();
    for i in 0..4 {
        assert_eq!(bus.read32(0x0200_0100 + 4 * i), 0x1111_1111);
    }
    // Destination fixed: last value wins.
    dma_regs(
        &mut bus,
        2,
        0x0300_0000,
        0x0200_0200,
        3,
        0x8000 | 0x0400 | 0x40,
    );
    bus.run_pending_dma();
    assert_eq!(bus.read32(0x0200_0200), 0x3333_3333);
    assert_eq!(bus.read32(0x0200_0204), 0);
}

#[test]
fn dma_word_count_masks() {
    let mut bus = bus();
    // Count 0 on DMA0-2 means 0x4000; bit 14+ ignored.
    dma_regs(&mut bus, 0, 0x0300_0000, 0x0200_0000, 0, 0x8000 | 0x1000);
    assert_eq!(bus.dma_channel(0).remaining, 0x4000);
    dma_regs(
        &mut bus,
        1,
        0x0300_0000,
        0x0200_0000,
        0xC005,
        0x8000 | 0x1000,
    );
    assert_eq!(bus.dma_channel(1).remaining, 5);
    // DMA3: 16 bits, 0 means 0x10000.
    dma_regs(&mut bus, 3, 0x0300_0000, 0x0200_0000, 0, 0x8000 | 0x1000);
    assert_eq!(bus.dma_channel(3).remaining, 0x1_0000);
    dma_regs(&mut bus, 3, 0x0300_0000, 0x0200_0000, 0xC005, 0x1000);
    dma_regs(
        &mut bus,
        3,
        0x0300_0000,
        0x0200_0000,
        0xC005,
        0x8000 | 0x1000,
    );
    assert_eq!(bus.dma_channel(3).remaining, 0xC005);
    // Address masks: DMA0 source 27 bits, DMA3 dest 28 bits.
    dma_regs(&mut bus, 0, 0xFFFF_FFFF, 0xFFFF_FFFF, 1, 0);
    dma_regs(&mut bus, 0, 0xFFFF_FFFF, 0xFFFF_FFFF, 1, 0x9000);
    assert_eq!(bus.dma_channel(0).src, 0x07FF_FFFF);
    assert_eq!(bus.dma_channel(0).dst, 0x07FF_FFFF);
    dma_regs(&mut bus, 3, 0xFFFF_FFFF, 0xFFFF_FFFF, 1, 0);
    dma_regs(&mut bus, 3, 0xFFFF_FFFF, 0xFFFF_FFFF, 1, 0x9000);
    assert_eq!(bus.dma_channel(3).src, 0x0FFF_FFFF);
    assert_eq!(bus.dma_channel(3).dst, 0x0FFF_FFFF);
}

#[test]
fn dma_vblank_repeat_and_reload() {
    let mut bus = bus();
    bus.write16(0x0300_0000, 0xAAAA);
    bus.write16(0x0300_0002, 0xBBBB);
    // VBlank, repeat, dest increment/reload, IRQ.
    let control = 0x8000 | 0x4000 | 0x1000 | 0x0200 | 0x60;
    dma_regs(&mut bus, 1, 0x0300_0000, 0x0200_0000, 2, control);
    assert!(!bus.dma_pending());
    bus.dma_trigger(DmaTrigger::HBlank);
    assert!(!bus.dma_pending());
    bus.dma_trigger(DmaTrigger::VBlank);
    bus.run_pending_dma();
    assert_eq!(bus.read32(0x0200_0000), 0xBBBB_AAAA);
    assert_eq!(bus.if_flags(), irq::dma(1));
    let ch = bus.dma_channel(1);
    assert!(ch.enabled());
    // Source keeps going, destination reloaded, count reloaded.
    assert_eq!(ch.src, 0x0300_0004);
    assert_eq!(ch.dst, 0x0200_0000);
    assert_eq!(ch.remaining, 2);
    bus.write32(0x0300_0004, 0x1234_5678);
    bus.dma_trigger(DmaTrigger::VBlank);
    bus.run_pending_dma();
    assert_eq!(bus.read32(0x0200_0000), 0x1234_5678);
}

#[test]
fn dma_hblank_without_repeat_runs_once() {
    let mut bus = bus();
    bus.write16(0x0300_0000, 0x5555);
    dma_regs(&mut bus, 2, 0x0300_0000, 0x0200_0000, 1, 0x8000 | 0x2000);
    bus.dma_trigger(DmaTrigger::HBlank);
    bus.run_pending_dma();
    assert_eq!(bus.read16(0x0200_0000), 0x5555);
    assert!(!bus.dma_channel(2).enabled());
    bus.dma_trigger(DmaTrigger::HBlank);
    assert!(!bus.dma_pending());
}

#[test]
fn dma_sound_fifo_mode() {
    let mut bus = bus();
    for i in 0..8u32 {
        bus.write32(0x0200_0000 + 4 * i, 0x1000 + i);
    }
    // Special timing, repeat, 16-bit and dest increment requested: FIFO
    // mode forces 4 words to a fixed destination anyway.
    dma_regs(
        &mut bus,
        1,
        0x0200_0000,
        0x0400_00A0,
        1,
        0x8000 | 0x3000 | 0x0200,
    );
    bus.dma_trigger(DmaTrigger::FifoB);
    assert!(!bus.dma_pending());
    bus.dma_trigger(DmaTrigger::FifoA);
    bus.run_pending_dma();
    assert_eq!(bus.apu().fifo_len(gba_apu::FifoChannel::A), 16);
    assert_eq!(bus.dma_channel(1).src, 0x0200_0010);
    assert_eq!(bus.dma_channel(1).dst, 0x0400_00A0);
    assert!(bus.dma_channel(1).enabled());
    bus.dma_trigger(DmaTrigger::FifoA);
    bus.run_pending_dma();
    assert_eq!(bus.apu().fifo_len(gba_apu::FifoChannel::A), 32);
    // DMA2 on FIFO B.
    dma_regs(
        &mut bus,
        2,
        0x0200_0000,
        0x0400_00A4,
        0,
        0x8000 | 0x3000 | 0x0200,
    );
    bus.dma_trigger(DmaTrigger::FifoB);
    bus.run_pending_dma();
    assert_eq!(bus.apu().fifo_len(gba_apu::FifoChannel::B), 16);
}

#[test]
fn dma_priority_and_disable() {
    let mut bus = bus();
    bus.write16(0x0300_0000, 1);
    bus.write16(0x0300_0002, 2);
    // Both target the same address on VBlank: DMA0 runs first, DMA3
    // last, so DMA3's value stays.
    dma_regs(&mut bus, 3, 0x0300_0002, 0x0200_0000, 1, 0x9000);
    dma_regs(&mut bus, 0, 0x0300_0000, 0x0200_0000, 1, 0x9000);
    bus.dma_trigger(DmaTrigger::VBlank);
    bus.run_pending_dma();
    assert_eq!(bus.read16(0x0200_0000), 2);
    // Disabling a pending channel cancels it.
    dma_regs(&mut bus, 3, 0x0300_0000, 0x0200_0010, 1, 0x8000);
    bus.write16(0x0400_00DE, 0);
    assert!(!bus.dma_pending());
    assert_eq!(bus.run_pending_dma(), 0);
}

#[test]
fn dma_from_rom_always_increments() {
    let mut rom = make_rom(0x1000);
    rom[0x200..0x204].copy_from_slice(&[1, 0, 2, 0]);
    let mut bus = bus_with(&rom);
    // Source decrement requested on the Game Pak.
    dma_regs(&mut bus, 3, 0x0800_0200, 0x0300_0000, 2, 0x8000 | 0x80);
    bus.run_pending_dma();
    assert_eq!(bus.read32(0x0300_0000), 0x0002_0001);
}

#[test]
fn dma_video_capture_stub() {
    let mut bus = bus();
    dma_regs(
        &mut bus,
        3,
        0x0300_0000,
        0x0200_0000,
        4,
        0x8000 | 0x3000 | 0x0200,
    );
    bus.dma_trigger(DmaTrigger::FifoA);
    assert!(!bus.dma_pending());
    bus.dma_trigger(DmaTrigger::VideoCapture);
    assert!(bus.dma_pending());
    bus.run_pending_dma();
    assert!(bus.dma_channel(3).enabled());
}

// ---- System: BIOS HLE --------------------------------------------------

/// A ROM with ARM words `code` at `0xC0` (where the header branch
/// lands) and `extra` words at `at`.
fn program_rom(code: &[u32], extra: &[(usize, &[u32])]) -> Vec<u8> {
    let mut rom = make_rom(0x1000);
    let mut put = |at: usize, words: &[u32]| {
        for (i, w) in words.iter().enumerate() {
            rom[at + 4 * i..at + 4 * i + 4].copy_from_slice(&w.to_le_bytes());
        }
    };
    put(0xC0, code);
    for &(at, words) in extra {
        put(at, words);
    }
    rom
}

/// A bus and CPU for calling BIOS functions directly.
fn hle() -> (arm7tdmi::Cpu, Bus) {
    let mut cpu = arm7tdmi::Cpu::new();
    cpu.skip_bios();
    (cpu, bus())
}

fn call(cpu: &mut arm7tdmi::Cpu, bus: &mut Bus, n: u8, args: &[u32]) {
    for (i, &a) in args.iter().enumerate() {
        cpu.set_reg(i, a);
    }
    crate::bios::call(cpu, bus, n);
}

fn write_bytes(bus: &mut Bus, addr: u32, data: &[u8]) {
    for (i, &b) in data.iter().enumerate() {
        bus.write8(addr + i as u32, b);
    }
}

fn read_bytes(bus: &mut Bus, addr: u32, len: usize) -> Vec<u8> {
    (0..len as u32).map(|i| bus.read8(addr + i)).collect()
}

#[test]
fn hle_math() {
    use crate::bios::{arctan, arctan2, isqrt, midi_key_to_freq};
    let (mut cpu, mut bus) = hle();
    call(&mut cpu, &mut bus, 0x06, &[(-7i32) as u32, 2]);
    assert_eq!(
        (cpu.reg(0) as i32, cpu.reg(1) as i32, cpu.reg(3)),
        (-3, -1, 3)
    );
    call(&mut cpu, &mut bus, 0x07, &[2, 100]);
    assert_eq!((cpu.reg(0), cpu.reg(1)), (50, 0));
    // Division by zero must not panic.
    call(&mut cpu, &mut bus, 0x06, &[5, 0]);
    call(&mut cpu, &mut bus, 0x06, &[i32::MIN as u32, (-1i32) as u32]);
    for (v, r) in [(0, 0), (1, 1), (15, 3), (16, 4), (u32::MAX, 0xFFFF)] {
        assert_eq!(isqrt(v), r, "sqrt {v}");
    }
    call(&mut cpu, &mut bus, 0x08, &[1_000_000]);
    assert_eq!(cpu.reg(0), 1000);
    assert_eq!(arctan(0).0, 0);
    assert!((arctan(0x4000).0 - 0x2000).abs() < 8, "atan(1) = 45 deg");
    assert_eq!(arctan2(1, 0), 0);
    assert_eq!(arctan2(0, 1), 0x4000);
    assert_eq!(arctan2(-1, 0), 0x8000);
    assert_eq!(arctan2(0, -1), 0xC000);
    for (x, y, want) in [
        (100, 100, 0x2000),
        (-100, 100, 0x6000),
        (-100, -100, 0xA000),
        (100, -100, 0xE000),
    ] {
        let got = i32::from(arctan2(x, y));
        assert!((got - want).abs() < 16, "atan2({x}, {y}) = {got:#x}");
    }
    assert_eq!(midi_key_to_freq(0x0100_0000, 180, 0), 0x0100_0000);
    assert_eq!(midi_key_to_freq(0x0100_0000, 168, 0), 0x0080_0000);
    assert_eq!(midi_key_to_freq(0x0100_0000, 156, 0), 0x0040_0000);
    let semitone = midi_key_to_freq(0x0100_0000, 179, 0);
    assert!((f64::from(semitone) / 16_777_216.0 - 0.943_874).abs() < 1e-4);
}

#[test]
fn hle_cpu_set_and_fast_set() {
    let (mut cpu, mut bus) = hle();
    bus.write32(0x0200_0000, 0xDEAD_BEEF);
    // Word fill of 3.
    call(
        &mut cpu,
        &mut bus,
        0x0B,
        &[0x0200_0000, 0x0300_0000, 3 | 1 << 24 | 1 << 26],
    );
    assert_eq!(bus.read32(0x0300_0008), 0xDEAD_BEEF);
    assert_eq!(bus.read32(0x0300_000C), 0);
    // Halfword copy of 2.
    call(&mut cpu, &mut bus, 0x0B, &[0x0200_0000, 0x0300_0100, 2]);
    assert_eq!(bus.read32(0x0300_0100), 0xDEAD_BEEF);
    // Fast set rounds up to 8 words.
    call(
        &mut cpu,
        &mut bus,
        0x0C,
        &[0x0200_0000, 0x0300_0200, 1 | 1 << 24],
    );
    assert_eq!(bus.read32(0x0300_021C), 0xDEAD_BEEF);
    assert_eq!(bus.read32(0x0300_0220), 0);
    // A source in the BIOS is refused.
    call(&mut cpu, &mut bus, 0x0C, &[0x0000_0000, 0x0300_0300, 8]);
    assert_eq!(bus.read32(0x0300_0300), 0);
}

#[test]
fn hle_affine_sets() {
    let (mut cpu, mut bus) = hle();
    // BgAffineSet: center (16.0, 8.0) in the texture, screen center
    // (0, 0), scale 1, angle 90 degrees.
    bus.write32(0x0200_0000, 0x1000);
    bus.write32(0x0200_0004, 0x0800);
    bus.write16(0x0200_0008, 0);
    bus.write16(0x0200_000A, 0);
    bus.write16(0x0200_000C, 0x100);
    bus.write16(0x0200_000E, 0x100);
    bus.write16(0x0200_0010, 0x4000);
    call(&mut cpu, &mut bus, 0x0E, &[0x0200_0000, 0x0300_0000, 1]);
    let p: Vec<u16> = (0..4).map(|i| bus.read16(0x0300_0000 + 2 * i)).collect();
    assert_eq!(p, [0, 0xFF00, 0x100, 0]);
    assert_eq!(bus.read32(0x0300_0008), 0x1000);
    assert_eq!(bus.read32(0x0300_000C), 0x0800);
    // ObjAffineSet into OAM spacing (stride 8): scale 2 (0x80), angle 0.
    bus.write16(0x0200_0020, 0x80);
    bus.write16(0x0200_0022, 0x80);
    bus.write16(0x0200_0024, 0);
    call(&mut cpu, &mut bus, 0x0F, &[0x0200_0020, 0x0700_0006, 1, 8]);
    let p: Vec<u16> = (0..4).map(|i| bus.read16(0x0700_0006 + 8 * i)).collect();
    assert_eq!(p, [0x80, 0, 0, 0x80]);
}

#[test]
fn hle_bit_unpack() {
    let (mut cpu, mut bus) = hle();
    bus.write8(0x0200_0000, 0b1110_0100);
    // Info: 1 source byte, 2 -> 8 bits, add 0x10 to non-zero units.
    bus.write16(0x0200_0010, 1);
    bus.write8(0x0200_0012, 2);
    bus.write8(0x0200_0013, 8);
    bus.write32(0x0200_0014, 0x10);
    call(
        &mut cpu,
        &mut bus,
        0x10,
        &[0x0200_0000, 0x0300_0000, 0x0200_0010],
    );
    assert_eq!(bus.read32(0x0300_0000), 0x1312_1100);
}

#[test]
fn hle_decompressors() {
    let (mut cpu, mut bus) = hle();
    // LZ77: "AB" then a back-reference of 6 bytes at distance 2.
    write_bytes(
        &mut bus,
        0x0200_0000,
        &[0x10, 8, 0, 0, 0x20, b'A', b'B', 0x30, 0x01],
    );
    call(&mut cpu, &mut bus, 0x11, &[0x0200_0000, 0x0300_0000]);
    assert_eq!(read_bytes(&mut bus, 0x0300_0000, 9), b"ABABABAB\0");
    call(&mut cpu, &mut bus, 0x12, &[0x0200_0000, 0x0600_0000]);
    assert_eq!(read_bytes(&mut bus, 0x0600_0000, 8), b"ABABABAB");
    // Run length: 4 x 'x', then 3 literals.
    write_bytes(
        &mut bus,
        0x0200_0100,
        &[0x30, 7, 0, 0, 0x81, b'x', 0x02, b'a', b'b', b'c'],
    );
    call(&mut cpu, &mut bus, 0x14, &[0x0200_0100, 0x0300_0100]);
    assert_eq!(read_bytes(&mut bus, 0x0300_0100, 7), b"xxxxabc");
    call(&mut cpu, &mut bus, 0x15, &[0x0200_0100, 0x0600_0100]);
    assert_eq!(read_bytes(&mut bus, 0x0600_0100, 7), b"xxxxabc");
    // Huffman, 8-bit symbols: root with two leaves P (0) and Q (1),
    // bit stream 0110.
    write_bytes(&mut bus, 0x0200_0200, &[0x28, 4, 0, 0, 1, 0xC0, b'P', b'Q']);
    bus.write32(0x0200_0208, 0x6000_0000);
    call(&mut cpu, &mut bus, 0x13, &[0x0200_0200, 0x0300_0200]);
    assert_eq!(read_bytes(&mut bus, 0x0300_0200, 4), b"PQQP");
    // Diff filters.
    write_bytes(&mut bus, 0x0200_0300, &[0x81, 4, 0, 0, 1, 1, 1, 0xFF]);
    call(&mut cpu, &mut bus, 0x16, &[0x0200_0300, 0x0300_0300]);
    assert_eq!(read_bytes(&mut bus, 0x0300_0300, 4), [1, 2, 3, 2]);
    write_bytes(
        &mut bus,
        0x0200_0400,
        &[0x82, 4, 0, 0, 0x00, 0x01, 0x02, 0x00],
    );
    call(&mut cpu, &mut bus, 0x18, &[0x0200_0400, 0x0300_0400]);
    assert_eq!(bus.read16(0x0300_0400), 0x0100);
    assert_eq!(bus.read16(0x0300_0402), 0x0102);
    // Garbage headers must not panic.
    write_bytes(&mut bus, 0x0200_0500, &[0x13, 0xFF, 0x0F, 0x00]);
    for n in 0x11..=0x18 {
        call(&mut cpu, &mut bus, n, &[0x0200_0500, 0x0300_0500]);
    }
}

#[test]
fn hle_register_ram_reset() {
    let (mut cpu, mut bus) = hle();
    bus.write32(0x0200_0000, 1);
    bus.write32(0x0300_7FF0, 2);
    bus.write16(0x0500_0000, 3);
    bus.write16(0x0400_0008, 0x1234);
    call(&mut cpu, &mut bus, 0x01, &[0xFF]);
    assert_eq!(bus.read32(0x0200_0000), 0);
    assert_eq!(bus.read32(0x0300_7FF0), 2, "top of IWRAM kept");
    assert_eq!(bus.read16(0x0500_0000), 0);
    assert_eq!(bus.read16(0x0400_0008), 0);
    assert_eq!(bus.read16(0x0400_0000), 0x0080);
}

/// Runs `n` system steps.
fn steps(gba: &mut crate::Gba, n: usize) {
    for _ in 0..n {
        gba.step();
    }
}

#[test]
fn swi_from_thumb_returns_to_the_caller() {
    let rom = program_rom(
        &[
            0xE3A0_0064, // mov r0, #100
            0xE3A0_1007, // mov r1, #7
            0xE28F_2001, // add r2, pc, #1 (Thumb code at 0xD0)
            0xE12F_FF12, // bx r2
            0xE7FE_DF06, // swi 6 (Div); b .
        ],
        &[],
    );
    let mut gba = crate::Gba::new(&rom).unwrap();
    steps(&mut gba, 20);
    let cpu = gba.cpu();
    assert_eq!((cpu.reg(0), cpu.reg(1), cpu.reg(3)), (14, 2, 14));
    assert!(cpu.thumb());
    assert_eq!(cpu.mode(), Some(arm7tdmi::Mode::System));
    assert_eq!(cpu.next_pc(), 0x0800_00D2, "parked on b .");
    // After a BIOS call, BIOS reads see the SWI return latch.
    assert_eq!(gba.bus_mut().read32(0), 0xE3A0_2004);
}

/// Sets the VBlank handler, enables the VBlank IRQ and counts
/// `VBlankIntrWait` returns in r5. The handler acknowledges IF and sets
/// the BIOS flags at 0x03007FF8.
fn vblank_rom() -> Vec<u8> {
    program_rom(
        &[
            0xE3A0_0301, // mov r0, #0x04000000
            0xE3A0_1302, // mov r1, #0x08000000
            0xE281_1C02, // add r1, r1, #0x200
            0xE3A0_2403, // mov r2, #0x03000000
            0xE282_2C7F, // add r2, r2, #0x7F00
            0xE282_20FC, // add r2, r2, #0xFC
            0xE582_1000, // str r1, [r2]
            0xE3A0_1008, // mov r1, #8
            0xE1C0_10B4, // strh r1, [r0, #4] (DISPSTAT VBlank IRQ)
            0xE280_3C02, // add r3, r0, #0x200
            0xE3A0_1001, // mov r1, #1
            0xE1C3_10B0, // strh r1, [r3] (IE)
            0xE1C3_10B8, // strh r1, [r3, #8] (IME)
            0xE3A0_5000, // mov r5, #0
            0xEF05_0000, // loop: swi 0x05 (VBlankIntrWait)
            0xE285_5001, // add r5, r5, #1
            0xEAFF_FFFC, // b loop
        ],
        &[(
            0x200,
            &[
                0xE3A0_0301, // mov r0, #0x04000000
                0xE280_0C02, // add r0, r0, #0x200
                0xE1D0_10B2, // ldrh r1, [r0, #2]
                0xE1C0_10B2, // strh r1, [r0, #2]
                0xE3A0_2403, // mov r2, #0x03000000
                0xE282_2C7F, // add r2, r2, #0x7F00
                0xE282_20F8, // add r2, r2, #0xF8
                0xE1D2_30B0, // ldrh r3, [r2]
                0xE183_3001, // orr r3, r3, r1
                0xE1C2_30B0, // strh r3, [r2]
                0xE12F_FF1E, // bx lr
            ],
        )],
    )
}

#[test]
fn vblank_intr_wait_through_the_stub_irq_handler() {
    let mut gba = crate::Gba::new(&vblank_rom()).unwrap();
    for _ in 0..10 {
        gba.run_frame();
    }
    let r5 = gba.cpu().reg(5);
    assert!((9..=10).contains(&r5), "VBlankIntrWait returned {r5} times");
    assert_eq!(gba.frame_count(), 10);
    // Most of the frame is spent halted: few steps per frame.
    let mut n = 0;
    let target = gba.frame_count() + 1;
    while gba.frame_count() < target {
        gba.step();
        n += 1;
    }
    assert!(n < 1000, "{n} steps for an idle frame");
}

#[test]
fn halt_waits_for_an_enabled_interrupt() {
    // HALTCNT write with the VBlank IRQ enabled in IE but IME off: the
    // CPU sleeps until VBlank, then continues without taking the IRQ.
    let rom = program_rom(
        &[
            0xE3A0_0301, // mov r0, #0x04000000
            0xE280_0C03, // add r0, r0, #0x300
            0xE3A0_1000, // mov r1, #0
            0xE5C0_1001, // strb r1, [r0, #1] (HALTCNT)
            0xE3A0_4001, // mov r4, #1
            0xEAFF_FFFE, // b .
        ],
        &[],
    );
    let mut gba = crate::Gba::new(&rom).unwrap();
    gba.bus_mut().write16(0x0400_0004, 8);
    gba.bus_mut().write16(0x0400_0200, 1);
    steps(&mut gba, 6);
    assert!(gba.cpu().is_halted());
    gba.run_frame();
    steps(&mut gba, 3);
    assert!(!gba.cpu().is_halted());
    assert_eq!(gba.cpu().reg(4), 1);
}

#[test]
fn sound_fifo_dma_follows_the_timer() {
    let rom = program_rom(&[0xEAFF_FFFE], &[]);
    let mut gba = crate::Gba::new(&rom).unwrap();
    let bus = gba.bus_mut();
    for i in 0..64u32 {
        bus.write32(0x0200_0000 + 4 * i, 0x0101_0101 * (i & 0x7F));
    }
    bus.write16(0x0400_0084, 0x0080); // master enable
    bus.write16(0x0400_0082, 0x0B04); // FIFO A 100%, both sides, timer 0
    bus.write32(0x0400_00BC, 0x0200_0000);
    bus.write32(0x0400_00C0, 0x0400_00A0);
    bus.write32(0x0400_00C4, 0xB600_0000); // DMA1 special, repeat, word
    bus.write16(0x0400_0100, 0xFF00); // 256 cycles per sample
    bus.write16(0x0400_0102, 0x0080);
    steps(&mut gba, 2_000);
    // 2000 iterations of `b .` take thousands of cycles: dozens of
    // samples played, so the DMA refilled the FIFO.
    let src = gba.bus().dma_channel(1).src;
    assert!(src >= 0x0200_0020, "DMA1 source {src:#x}");
    assert!(gba.bus().dma_channel(1).enabled());
}

// ---- System: frames, buttons, save states ----------------------------

#[test]
fn frames_and_buttons() {
    let rom = program_rom(&[0xEAFF_FFFE], &[]);
    let mut gba = crate::Gba::new(&rom).unwrap();
    assert_eq!(
        gba.framebuffer().len(),
        crate::Gba::WIDTH * crate::Gba::HEIGHT
    );
    gba.run_frame();
    let before = gba.cycles();
    gba.run_frame();
    let per_frame = gba.cycles() - before;
    let frame = u64::from(gba_ppu::CYCLES_PER_FRAME);
    assert!(per_frame.abs_diff(frame) < 16, "{per_frame} cycles");
    // Forced blank after the BIOS: white.
    assert!(gba.framebuffer().iter().all(|&p| p == 0x00FF_FFFF));
    gba.set_buttons(keypad::START | keypad::A);
    assert_eq!(gba.bus_mut().read16(0x0400_0130), 0x03F6);
    assert_eq!(crate::bgr555_to_rgb(0x7FFF), 0x00FF_FFFF);
    assert_eq!(crate::bgr555_to_rgb(0x001F), 0x00FF_0000);
}

#[test]
fn save_state_round_trip() {
    let mut gba = crate::Gba::new(&vblank_rom()).unwrap();
    for _ in 0..5 {
        gba.run_frame();
    }
    let state = gba.save_state();
    let mut copy = crate::Gba::new(&vblank_rom()).unwrap();
    copy.load_state(&state).unwrap();
    for _ in 0..5 {
        gba.run_frame();
        copy.run_frame();
    }
    assert_eq!(copy.cpu().reg(5), gba.cpu().reg(5));
    assert_eq!(copy.cycles(), gba.cycles());
    assert_eq!(copy.save_state(), gba.save_state());

    // Another game's state is rejected and leaves the machine alone.
    let other = crate::Gba::new(&program_rom(&[0xEAFF_FFFE], &[])).unwrap();
    let before = copy.save_state();
    assert!(matches!(
        copy.load_state(&other.save_state()),
        Err(retro_state::StateError::RomMismatch { .. })
    ));
    assert_eq!(
        copy.load_state(&state[..state.len() - 1]),
        Err(retro_state::StateError::Truncated)
    );
    assert_eq!(copy.save_state(), before);

    // A state saved right after a BIOS call (pipeline empty) works too.
    let mut gba = crate::Gba::new(&vblank_rom()).unwrap();
    gba.run_frame();
    while !gba.cpu_flush_pending {
        gba.step();
    }
    let state = gba.save_state();
    let mut copy = crate::Gba::new(&vblank_rom()).unwrap();
    copy.load_state(&state).unwrap();
    assert_eq!(
        copy.save_state(),
        state,
        "round-trips with the pipeline empty"
    );
    for _ in 0..3 {
        gba.run_frame();
        copy.run_frame();
    }
    assert_eq!(copy.save_state(), gba.save_state());
}

#[test]
fn battery_save_api() {
    let mut rom = program_rom(&[0xEAFF_FFFE], &[]);
    rom[0x400..0x40B].copy_from_slice(b"EEPROM_V124");
    let mut gba = crate::Gba::new(&rom).unwrap();
    assert_eq!(gba.save_type(), SaveType::EepromUnknownSize);
    assert!(!gba.save_dirty());
    let sav = vec![0x5A; 512];
    gba.load_save_data(&sav).unwrap();
    assert_eq!(gba.save_type(), SaveType::Eeprom512B);
    assert_eq!(gba.save_data(), &sav[..]);
    gba.reset();
    assert_eq!(gba.save_data(), &sav[..], "reset keeps the save");
    assert!(gba.load_save_data(&[0; 100]).is_err());
}
