use alloc::vec;
use alloc::vec::Vec;

use super::*;

/// Builds a synthetic image of `size` bytes with a valid header for
/// `mode` (title "TEST", reset vector `$8000` pointing at `SEI`).
pub(crate) fn make_rom(mode: MapMode, size: usize, sram_exp: u8, country: u8) -> Vec<u8> {
    let mut rom = vec![0u8; size];
    let (hdr, map, reset_target) = match mode {
        MapMode::LoRom => (LOROM_HEADER, 0x20, 0x0000),
        MapMode::HiRom => (HIROM_HEADER, 0x21, 0x8000),
        MapMode::ExHiRom => (EXHIROM_HEADER, 0x25, 0x40_8000),
    };
    rom[hdr..hdr + 21].copy_from_slice(b"TEST                 ");
    rom[hdr + 0x15] = map;
    rom[hdr + 0x16] = 0x02;
    rom[hdr + 0x17] = 0x08;
    rom[hdr + 0x18] = sram_exp;
    rom[hdr + 0x19] = country;
    rom[hdr + 0x1B] = 1;
    let checksum: u16 = 0x1234;
    rom[hdr + 0x1C..hdr + 0x1E].copy_from_slice(&(!checksum).to_le_bytes());
    rom[hdr + 0x1E..hdr + 0x20].copy_from_slice(&checksum.to_le_bytes());
    rom[hdr + 0x3C..hdr + 0x3E].copy_from_slice(&0x8000u16.to_le_bytes());
    rom[reset_target] = 0x78;
    rom
}

fn lorom_bus() -> SnesBus {
    let cart = Cartridge::from_bytes(&make_rom(MapMode::LoRom, 0x40000, 3, 1)).unwrap();
    SnesBus::new(cart)
}

// ---- Cartridge ----------------------------------------------------------

#[test]
fn detects_lorom_header() {
    let cart = Cartridge::from_bytes(&make_rom(MapMode::LoRom, 0x40000, 3, 1)).unwrap();
    let h = &cart.header;
    assert_eq!(h.map_mode, MapMode::LoRom);
    assert_eq!(h.offset, LOROM_HEADER);
    assert_eq!(h.title_str(), "TEST");
    assert_eq!(h.region, Region::Ntsc);
    assert_eq!(h.rom_size, 256 * 1024);
    assert_eq!(h.sram_size, 8 * 1024);
    assert!(h.battery);
    assert_eq!(h.coprocessor, None);
    assert_eq!(cart.sram().len(), 8 * 1024);
    assert!(cart.require_supported().is_ok());
}

#[test]
fn detects_hirom_header() {
    let cart = Cartridge::from_bytes(&make_rom(MapMode::HiRom, 0x40000, 0, 2)).unwrap();
    assert_eq!(cart.header.map_mode, MapMode::HiRom);
    assert_eq!(cart.header.offset, HIROM_HEADER);
    assert_eq!(cart.header.region, Region::Pal);
    assert_eq!(cart.header.sram_size, 0);
}

#[test]
fn detects_exhirom_header() {
    let rom = make_rom(MapMode::ExHiRom, 0x60_0000, 0, 1);
    let cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.header.map_mode, MapMode::ExHiRom);
    // Bank $00:$8000 is the reset target at image offset $408000.
    assert_eq!(cart.read(0x00_8000), Some(0x78));
    // Bank $C0 is the start of the image.
    assert_eq!(cart.decode(0xC0_0000), CartAddr::Rom(0));
}

#[test]
fn strips_copier_header() {
    let mut data = vec![0xEE; COPIER_HEADER_SIZE];
    data.extend(make_rom(MapMode::HiRom, 0x20000, 0, 1));
    let cart = Cartridge::from_bytes(&data).unwrap();
    assert_eq!(cart.header.map_mode, MapMode::HiRom);
    assert_eq!(cart.rom().len(), 0x20000);
}

#[test]
fn flags_coprocessor_without_panicking() {
    let mut rom = make_rom(MapMode::LoRom, 0x40000, 0, 1);
    rom[LOROM_HEADER + 0x16] = 0x15; // Super FX + RAM + battery
    let cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.header.coprocessor, Some(Coprocessor::SuperFx));
    assert!(cart.require_supported().is_ok());
    rom[LOROM_HEADER + 0x16] = 0x35;
    let cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.header.coprocessor, Some(Coprocessor::Sa1));
    assert_eq!(
        cart.require_supported(),
        Err(Error::UnsupportedCoprocessor(Coprocessor::Sa1))
    );
}

#[test]
fn rejects_tiny_and_garbage_images() {
    assert_eq!(
        Cartridge::from_bytes(&[0; 100]).unwrap_err(),
        Error::RomTooSmall { size: 100 }
    );
    // Garbage still loads (as LoROM) without panicking.
    let junk: Vec<u8> = (0..0x8000u32).map(|i| (i * 7 + 3) as u8).collect();
    assert!(Cartridge::from_bytes(&junk).is_ok());
}

#[test]
fn mirror_handles_non_power_of_two_sizes() {
    // 3M image = 2M + 1M; the 1M part repeats in the upper 2M.
    let size = 0x30_0000;
    assert_eq!(mirror(0x10_0000, size), 0x10_0000);
    assert_eq!(mirror(0x20_0000, size), 0x20_0000);
    assert_eq!(mirror(0x30_0000, size), 0x20_0000);
    assert_eq!(mirror(0x38_0000, size), 0x28_0000);
    assert_eq!(mirror(0x40_0000, 0x10_0000), 0);
    assert_eq!(mirror(5, 0), 0);
}

#[test]
fn lorom_mapping_and_sram() {
    let mut rom = make_rom(MapMode::LoRom, 0x40000, 3, 1);
    rom[0x8000] = 0xAB; // bank $01:$8000
    let mut cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.read(0x01_8000), Some(0xAB));
    assert_eq!(cart.read(0x81_8000), Some(0xAB));
    assert_eq!(cart.read(0x41_0000), Some(0xAB));
    assert_eq!(cart.read(0x00_8000), Some(0x78));
    // 256K mirrors every 8 banks.
    assert_eq!(cart.read(0x09_8000), Some(0xAB));
    assert_eq!(cart.read(0x00_6000), None);
    cart.write(0x70_0002, 0x5A);
    assert_eq!(cart.read(0x70_0002), Some(0x5A));
    assert_eq!(cart.read(0xF0_0002), Some(0x5A));
    // 8K SRAM mirrors within the bank.
    assert_eq!(cart.read(0x70_2002), Some(0x5A));
    assert_eq!(cart.sram()[2], 0x5A);
    cart.load_sram(&[1, 2, 3]);
    assert_eq!(cart.read(0x70_0001), Some(2));
    // ROM is not writable.
    cart.write(0x01_8000, 0);
    assert_eq!(cart.read(0x01_8000), Some(0xAB));
}

#[test]
fn hirom_mapping_and_sram() {
    let mut rom = make_rom(MapMode::HiRom, 0x40000, 3, 1);
    rom[0x1_2345] = 0xCD;
    let mut cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.read(0xC1_2345), Some(0xCD));
    assert_eq!(cart.read(0x41_2345), Some(0xCD));
    assert_eq!(cart.read(0x01_2345), None);
    assert_eq!(cart.read(0x00_8000), Some(0x78));
    assert_eq!(cart.read(0x00_6000), None);
    cart.write(0x20_6001, 0x42);
    assert_eq!(cart.read(0xA0_6001), Some(0x42));
    assert_eq!(cart.sram()[1], 0x42);
}

// ---- Super FX -----------------------------------------------------------

/// A 1M Super FX image (chipset `$15`) with the given expansion RAM
/// size byte (`$FFBD`, used when `$FFDA` is `$33`) and SRAM byte.
fn superfx_rom(exp: Option<u8>, sram_exp: u8) -> Vec<u8> {
    let mut rom = make_rom(MapMode::LoRom, 0x10_0000, sram_exp, 1);
    rom[LOROM_HEADER + 0x16] = 0x15;
    if let Some(e) = exp {
        rom[LOROM_HEADER + 0x1A] = 0x33;
        rom[LOROM_HEADER - 3] = e;
    }
    rom
}

#[test]
fn superfx_game_pak_ram_size_from_header() {
    // Yoshi's Island: $FFD8 = 0, $FFBD = 5 (32K).
    let cart = Cartridge::from_bytes(&superfx_rom(Some(5), 0)).unwrap();
    assert_eq!(cart.header.expansion_ram_size, 0x8000);
    assert_eq!(cart.sram().len(), 0x8000);
    // `$FFBD` without the `$33` marker is not a size.
    let mut rom = superfx_rom(Some(5), 0);
    rom[LOROM_HEADER + 0x1A] = 0x01;
    let cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.header.expansion_ram_size, 0);
    assert_eq!(cart.sram().len(), DEFAULT_SUPERFX_RAM_SIZE);
    // SRAM byte, and the 128K cap.
    let cart = Cartridge::from_bytes(&superfx_rom(None, 6)).unwrap();
    assert_eq!(cart.sram().len(), 0x1_0000);
    let cart = Cartridge::from_bytes(&superfx_rom(Some(9), 0)).unwrap();
    assert_eq!(cart.sram().len(), MAX_SUPERFX_RAM_SIZE);
    // Plain boards ignore the expansion size.
    let mut rom = superfx_rom(Some(5), 0);
    rom[LOROM_HEADER + 0x16] = 0x02;
    let cart = Cartridge::from_bytes(&rom).unwrap();
    assert!(!cart.has_superfx());
    assert!(cart.sram().is_empty());
}

#[test]
fn superfx_memory_map() {
    let mut rom = superfx_rom(Some(5), 0);
    rom[0x1_8000 + 0x1234] = 0xAB; // LoROM $03:$9234, linear $41:$9234
    let mut cart = Cartridge::from_bytes(&rom).unwrap();
    assert_eq!(cart.read(0x03_9234), Some(0xAB));
    assert_eq!(cart.read(0x83_9234), Some(0xAB));
    assert_eq!(cart.read(0x41_9234), Some(0xAB));
    assert_eq!(cart.read(0xC1_9234), Some(0xAB));
    // Game Pak RAM at $70-$71 (32K mirrors), first 8K at $6000.
    cart.write(0x70_1001, 0x11);
    assert_eq!(cart.read(0x00_7001), Some(0x11));
    assert_eq!(cart.read(0xBF_7001), Some(0x11));
    assert_eq!(cart.read(0xF0_1001), Some(0x11));
    assert_eq!(cart.read(0x71_9001), Some(0x11));
    cart.write(0x20_6002, 0x22);
    assert_eq!(cart.sram()[2], 0x22);
    // Nothing at $00-$3F:$0000-$5FFF, $60-$6F, $72-$7D.
    assert_eq!(cart.decode(0x00_4000), CartAddr::None);
    assert_eq!(cart.decode(0x60_0000), CartAddr::None);
    assert_eq!(cart.decode(0x72_0000), CartAddr::None);
}

#[test]
fn superfx_registers_and_bus_arbitration() {
    let mut rom = superfx_rom(Some(5), 0);
    rom[0x7FEE] = 0x34;
    let mut bus = SnesBus::new(Cartridge::from_bytes(&rom).unwrap());
    assert!(bus.dsp1.is_none());
    // R0 through both register windows; nothing in bank $40.
    bus.write(0x00_3000, 0x12);
    bus.write(0x80_3001, 0x34);
    assert_eq!(bus.superfx.as_ref().unwrap().gsu.reg(0), 0x3412);
    assert_eq!(bus.read(0xBF_3000), 0x12);
    assert_eq!(bus.peek(0x00_3001), 0x34);
    // Cache RAM window.
    bus.write(0x00_3100, 0x5A);
    assert_eq!(bus.read(0x00_3100), 0x5A);
    bus.write(0x70_0000, 0x77);
    assert_eq!(bus.read(0x00_FFEE), 0x34);
    assert_eq!(bus.read(0x70_0000), 0x77);

    // Start the GSU at R15 = $8000 with RON and RAN. The bus clock does
    // not move in this test, so it stays running.
    bus.write(0x00_303A, 0x18);
    bus.write(0x00_301E, 0x00);
    bus.write(0x00_301F, 0x80);
    let fx = bus.superfx.as_ref().unwrap();
    assert!(fx.gsu.running() && fx.gsu.rom_owned() && fx.gsu.ram_owned());
    assert_eq!(bus.read(0x00_FFEE), 0x0C, "dummy IRQ vector");
    assert_eq!(bus.read(0x40_FFEA), 0x08, "dummy NMI vector");
    assert_eq!(bus.peek(0x00_FFEE), 0x0C);
    bus.mdr = 0x99;
    assert_eq!(bus.read(0x70_0000), 0x99, "RAM is open bus");
    bus.write(0x70_0000, 0x55);
    assert_eq!(bus.cart.sram()[0], 0x77, "RAM writes dropped");

    // The console reset stops the GSU and hands the buses back.
    bus.reset_io();
    assert!(!bus.superfx.as_ref().unwrap().gsu.running());
    assert_eq!(bus.read(0x00_FFEE), 0x34);
    assert_eq!(bus.read(0x70_0000), 0x77);
}

// ---- Bus memory map ----------------------------------------------------

// ---- DSP-1 ------------------------------------------------------------

/// A DSP board image (chipset `$03`) with the given title.
fn dsp_rom(mode: MapMode, size: usize, title: &[u8]) -> Vec<u8> {
    let mut rom = make_rom(mode, size, 0, 1);
    let hdr = if mode == MapMode::LoRom {
        LOROM_HEADER
    } else {
        HIROM_HEADER
    };
    rom[hdr..hdr + 21].fill(b' ');
    rom[hdr..hdr + title.len()].copy_from_slice(title);
    rom[hdr + 0x16] = 0x03;
    rom
}

fn dsp_bus(mode: MapMode, size: usize) -> SnesBus {
    let cart = Cartridge::from_bytes(&dsp_rom(mode, size, b"SUPER MARIO KART")).unwrap();
    SnesBus::new(cart)
}

#[test]
fn dsp1_boards_load_but_dsp2_3_4_titles_do_not() {
    let cart = Cartridge::from_bytes(&dsp_rom(MapMode::LoRom, 0x8_0000, b"PILOTWINGS")).unwrap();
    assert_eq!(cart.header.coprocessor, Some(Coprocessor::Dsp));
    assert_eq!(cart.dsp1_map(), Some(Dsp1Map::LoRom));
    assert!(cart.require_supported().is_ok());
    let cart =
        Cartridge::from_bytes(&dsp_rom(MapMode::HiRom, 0x8_0000, b"SUZUKA 8 HOURS")).unwrap();
    assert_eq!(cart.dsp1_map(), Some(Dsp1Map::HiRom));

    let titles: [&[u8]; 3] = [
        b"DUNGEON MASTER",
        b"TOP GEAR 3000",
        b"SD\x83K\x83\x93\x83_\x83\x80GX",
    ];
    for title in titles {
        let cart = Cartridge::from_bytes(&dsp_rom(MapMode::LoRom, 0x8_0000, title)).unwrap();
        assert_eq!(cart.dsp1_map(), None, "{}", cart.header.title_str());
        assert_eq!(
            cart.require_supported(),
            Err(Error::UnsupportedCoprocessor(Coprocessor::Dsp))
        );
    }
    // No DSP-1 on a plain board.
    let cart = Cartridge::from_bytes(&make_rom(MapMode::LoRom, 0x8_0000, 0, 1)).unwrap();
    assert_eq!(cart.dsp1_map(), None);
    assert!(SnesBus::new(cart).dsp1.is_none());
}

/// Multiplies `$4000 * $2000` through DR at `dr`, checking SR at `sr`.
fn dsp1_multiply(bus: &mut SnesBus, dr: u32, sr: u32) {
    assert_eq!(bus.read(sr), 0x84, "RQM | DRC when idle");
    for b in [0x00, 0x00, 0x40, 0x00, 0x20] {
        bus.write(dr, b);
    }
    assert_eq!(bus.peek(sr), 0x80);
    assert_eq!([bus.read(dr), bus.read(dr)], [0x00, 0x10]);
    assert_eq!(bus.read(sr), 0x84);
    assert_eq!(bus.read(dr), 0x80);
}

#[test]
fn dsp1_lorom_ports() {
    let mut bus = dsp_bus(MapMode::LoRom, 0x8_0000);
    dsp1_multiply(&mut bus, 0x30_8000, 0x30_C000);
    dsp1_multiply(&mut bus, 0xBF_BFFF, 0xBF_FFFF);
    // ROM is still below bank $30 and the SR write is ignored.
    assert_eq!(bus.read(0x00_8000), 0x78);
    bus.write(0x30_C000, 0x00);
    assert_eq!(bus.read(0x30_C000), 0x84);

    // Above 1M the chip moves to banks $60-$6F.
    let mut bus = dsp_bus(MapMode::LoRom, 0x20_0000);
    dsp1_multiply(&mut bus, 0x60_0000, 0x60_4000);
    dsp1_multiply(&mut bus, 0xEF_3FFF, 0xEF_7FFF);
}

#[test]
fn dsp1_hirom_ports() {
    let mut bus = dsp_bus(MapMode::HiRom, 0x8_0000);
    dsp1_multiply(&mut bus, 0x00_6000, 0x00_7000);
    dsp1_multiply(&mut bus, 0x9F_6FFF, 0x9F_7FFF);
    assert_eq!(bus.peek(0x20_6000), bus.mdr, "no SRAM, no DSP at $20");
}

#[test]
fn dsp1_resets_with_the_console() {
    let mut bus = dsp_bus(MapMode::LoRom, 0x8_0000);
    bus.write(0x30_8000, 0x00);
    assert_eq!(bus.read(0x30_C000), 0x80);
    bus.reset_io();
    assert_eq!(bus.read(0x30_C000), 0x84);
}

#[test]
fn wram_mirrors() {
    let mut bus = lorom_bus();
    bus.write(0x00_0123, 0x11);
    assert_eq!(bus.read(0x7E_0123), 0x11);
    assert_eq!(bus.read(0x3F_0123), 0x11);
    assert_eq!(bus.read(0x80_1123 - 0x1000), 0x11);
    bus.write(0x7F_FFFF, 0x22);
    assert_eq!(bus.wram[WRAM_SIZE - 1], 0x22);
    // $2000-$7FFF of bank $7E is plain WRAM, not mirrored low.
    bus.write(0x7E_2000, 0x33);
    assert_eq!(bus.read(0x00_2000), 0x33, "open bus repeats last value");
    bus.write(0x00_0000, 0);
    assert_eq!(bus.read(0x00_2000), 0, "unmapped reads open bus");
    assert_eq!(bus.read(0x7E_2000), 0x33);
}

#[test]
fn wram_port() {
    let mut bus = lorom_bus();
    bus.write(0x00_2181, 0xFF);
    bus.write(0x00_2182, 0xFF);
    bus.write(0x00_2183, 0x00);
    bus.write(0x00_2180, 0xA1);
    bus.write(0x00_2180, 0xA2);
    assert_eq!(bus.wram[0xFFFF], 0xA1);
    assert_eq!(bus.wram[0x10000], 0xA2);
    bus.write(0x00_2181, 0xFF);
    bus.write(0x00_2182, 0xFF);
    bus.write(0x00_2183, 0x00);
    assert_eq!(bus.read(0x00_2180), 0xA1);
    assert_eq!(bus.read(0x00_2180), 0xA2);
}

#[test]
fn open_bus_upper_bits() {
    let mut bus = lorom_bus();
    bus.write(0x00_0000, 0xE0);
    let _ = bus.read(0x00_0000);
    assert_eq!(bus.read(0x00_4211) & 0x7F, 0x60);
    assert_eq!(bus.read(0x00_4017) & 0x1C, 0x1C);
}

#[test]
fn apu_port_latches() {
    let mut bus = lorom_bus();
    assert_eq!(bus.read(0x00_2140), 0xAA);
    assert_eq!(bus.read(0x00_2141), 0xBB);
    bus.write(0x00_2142, 0x77);
    assert_eq!(bus.apu.apu_read(2), 0x77);
    bus.apu.apu_write(3, 0x99);
    // $217F mirrors port 3.
    assert_eq!(bus.read(0x00_217F), 0x99);
}

#[test]
fn memory_speed_regions() {
    let mut bus = lorom_bus();
    assert_eq!(bus.memory_speed(0x00_0000), 8);
    assert_eq!(bus.memory_speed(0x00_2100), 6);
    assert_eq!(bus.memory_speed(0x00_4016), 12);
    assert_eq!(bus.memory_speed(0x00_4200), 6);
    assert_eq!(bus.memory_speed(0x00_6000), 8);
    assert_eq!(bus.memory_speed(0x00_8000), 8);
    assert_eq!(bus.memory_speed(0x80_8000), 8);
    assert_eq!(bus.memory_speed(0x7E_0000), 8);
    assert_eq!(bus.memory_speed(0xC0_0000), 8);
    bus.write(0x00_420D, 1);
    assert_eq!(bus.memory_speed(0x80_8000), 6);
    assert_eq!(bus.memory_speed(0xC0_0000), 6);
    assert_eq!(bus.memory_speed(0x00_8000), 8);
    assert_eq!(bus.memory_speed(0x40_0000), 8);
    assert_eq!(bus.memory_speed(0x80_0000), 8);
}

// ---- CPU I/O registers ---------------------------------------------------

#[test]
fn multiply_unit() {
    let mut bus = lorom_bus();
    bus.write(0x00_4202, 200);
    bus.write(0x00_4203, 250);
    let r = u16::from(bus.read(0x00_4216)) | (u16::from(bus.read(0x00_4217)) << 8);
    assert_eq!(r, 50_000);
    assert_eq!(bus.read(0x00_4214), 250);
    assert_eq!(bus.read(0x00_4215), 0);
}

#[test]
fn divide_unit_and_divide_by_zero() {
    let mut bus = lorom_bus();
    bus.write(0x00_4204, 0x39);
    bus.write(0x00_4205, 0x30); // 12345
    bus.write(0x00_4206, 100);
    let q = u16::from(bus.read(0x00_4214)) | (u16::from(bus.read(0x00_4215)) << 8);
    let r = u16::from(bus.read(0x00_4216)) | (u16::from(bus.read(0x00_4217)) << 8);
    assert_eq!((q, r), (123, 45));
    bus.write(0x00_4206, 0);
    let q = u16::from(bus.read(0x00_4214)) | (u16::from(bus.read(0x00_4215)) << 8);
    let r = u16::from(bus.read(0x00_4216)) | (u16::from(bus.read(0x00_4217)) << 8);
    assert_eq!((q, r), (0xFFFF, 12345));
}

#[test]
fn dma_registers_read_back() {
    let mut bus = lorom_bus();
    for (i, off) in (0x4320..=0x432B).enumerate() {
        bus.write(off, i as u8 + 1);
    }
    bus.write(0x00_432F, 0x5C);
    let c = bus.dma[2];
    assert_eq!(c.dmap, 1);
    assert_eq!(c.bbad, 2);
    assert_eq!(c.a1t, 0x0403);
    assert_eq!(c.a1b, 5);
    assert_eq!(c.das, 0x0706);
    assert_eq!(c.dasb, 8);
    assert_eq!(c.a2a, 0x0A09);
    assert_eq!(c.ntrl, 11);
    assert_eq!(c.unused, 0x5C);
    assert_eq!(bus.read(0x00_432B), 0x5C);
    assert_eq!(bus.read(0x00_4323), 4);
}

// ---- Timing --------------------------------------------------------------

fn step_to(bus: &mut SnesBus, v: u16, hm: u32) {
    // Bounded: at most two frames.
    for _ in 0..(2 * 312 * 1364) {
        if bus.v_counter() == v && bus.h_master() == hm {
            return;
        }
        bus.step(1);
    }
    panic!("never reached V={v} hm={hm}");
}

#[test]
fn dot_counter_has_two_long_dots() {
    assert_eq!(dot_at(0), 0);
    assert_eq!(dot_at(1291), 322);
    assert_eq!(dot_at(1292), 323);
    assert_eq!(dot_at(1297), 323);
    assert_eq!(dot_at(1298), 324);
    assert_eq!(dot_at(1310), 327);
    assert_eq!(dot_at(1316), 328);
    assert_eq!(dot_at(1363), 339);
}

#[test]
fn frame_length_ntsc_and_pal() {
    let mut bus = lorom_bus();
    // First frame: field toggles at V=0 of frame 2, so frame 1 (field
    // false) is full length.
    bus.step(1364 * 262);
    assert_eq!((bus.v_counter(), bus.h_master()), (0, 0));
    assert_eq!(bus.master_clock(), 1364 * 262);
    // Odd field: line 240 is 4 cycles short.
    bus.step(1364 * 262 - 4);
    assert_eq!((bus.v_counter(), bus.h_master()), (0, 0));

    let cart = Cartridge::from_bytes(&make_rom(MapMode::LoRom, 0x40000, 0, 2)).unwrap();
    let mut pal = SnesBus::new(cart);
    assert_eq!(pal.lines_per_frame(), 312);
    pal.step(1364 * 312);
    assert_eq!((pal.v_counter(), pal.h_master()), (0, 0));
    assert_eq!(pal.read(0x00_213F) & 0x10, 0x10);
}

#[test]
fn vblank_nmi_and_rdnmi() {
    let mut bus = lorom_bus();
    bus.write(0x00_4200, nmitimen::NMI);
    step_to(&mut bus, 225, 0);
    assert!(!bus.take_nmi());
    assert_eq!(bus.read(0x00_4212) & 0x80, 0);
    bus.step(2);
    assert!(bus.take_nmi());
    assert!(!bus.take_nmi(), "edge, not level");
    assert!(bus.ppu.frame_ready());
    assert_eq!(bus.read(0x00_4212) & 0x80, 0x80);
    assert_eq!(bus.read(0x00_4210) & 0x80, 0x80);
    assert_eq!(bus.read(0x00_4210) & 0x80, 0, "read clears");
    assert_eq!(bus.read(0x00_4210) & 0x0F, 2, "CPU version");
    step_to(&mut bus, 0, 0);
    assert_eq!(bus.read(0x00_4212) & 0x80, 0);
}

#[test]
fn enabling_nmi_inside_vblank_fires() {
    let mut bus = lorom_bus();
    step_to(&mut bus, 230, 0);
    assert!(!bus.take_nmi());
    bus.write(0x00_4200, nmitimen::NMI);
    assert!(bus.take_nmi());
}

#[test]
fn overscan_moves_vblank() {
    let mut bus = lorom_bus();
    bus.write(0x00_2133, 0x04);
    step_to(&mut bus, 226, 0);
    assert!(!bus.in_vblank());
    step_to(&mut bus, 240, 3);
    assert!(bus.in_vblank());
}

#[test]
fn v_irq_fires_on_vtime() {
    let mut bus = lorom_bus();
    bus.write(0x00_4209, 100);
    bus.write(0x00_420A, 0);
    bus.write(0x00_4200, nmitimen::V_IRQ);
    step_to(&mut bus, 100, 10);
    assert!(bus.irq_line());
    assert_eq!(bus.read(0x00_4211) & 0x80, 0x80);
    assert!(!bus.irq_line(), "TIMEUP read acknowledges");
    step_to(&mut bus, 101, 0);
    assert!(!bus.irq_line());
}

#[test]
fn h_irq_fires_every_line_and_hv_once() {
    let mut bus = lorom_bus();
    bus.write(0x00_4207, 50);
    bus.write(0x00_4208, 0);
    bus.write(0x00_4200, nmitimen::H_IRQ);
    let pos = 50 * 4 + 14;
    step_to(&mut bus, 3, pos - 1);
    assert!(bus.irq_line(), "lines 0-2 already fired");
    let _ = bus.read(0x00_4211);
    assert!(!bus.irq_line());
    bus.step(1);
    assert!(bus.irq_line());
    let _ = bus.read(0x00_4211);
    step_to(&mut bus, 4, pos);
    assert!(bus.irq_line());
    // H+V: only on line VTIME.
    bus.write(0x00_4209, 10);
    bus.write(0x00_420A, 0);
    let _ = bus.read(0x00_4211);
    bus.write(0x00_4200, nmitimen::H_IRQ | nmitimen::V_IRQ);
    step_to(&mut bus, 9, pos);
    assert!(!bus.irq_line());
    step_to(&mut bus, 10, pos);
    assert!(bus.irq_line());
    // Disabling both clears the line.
    bus.write(0x00_4200, 0);
    assert!(!bus.irq_line());
}

#[test]
fn hblank_flag() {
    let mut bus = lorom_bus();
    step_to(&mut bus, 5, 1000);
    assert_eq!(bus.read(0x00_4212) & 0x40, 0);
    step_to(&mut bus, 5, 1100);
    assert_eq!(bus.read(0x00_4212) & 0x40, 0x40);
}

#[test]
fn counter_latch_via_2137() {
    let mut bus = lorom_bus();
    step_to(&mut bus, 77, 400);
    let _ = bus.read(0x00_2137);
    assert_eq!(bus.read(0x00_213C), 100);
    assert_eq!(bus.read(0x00_213C) & 1, 0);
    assert_eq!(bus.read(0x00_213D), 77);
    assert_eq!(bus.read(0x00_213F) & 0x40, 0x40);
    assert_eq!(bus.read(0x00_213F) & 0x40, 0);
}

// ---- Joypads -------------------------------------------------------------

#[test]
fn auto_joypad_read() {
    let mut bus = lorom_bus();
    bus.set_buttons(0, buttons::B | buttons::START | buttons::A | buttons::R);
    bus.set_buttons(1, buttons::LEFT);
    bus.write(0x00_4200, nmitimen::AUTO_JOYPAD);
    step_to(&mut bus, 225, 131);
    assert_eq!(bus.read(0x00_4212) & 1, 1, "busy");
    assert_eq!(bus.read(0x00_4218), 0x90);
    assert_eq!(bus.read(0x00_4219), 0x90);
    assert_eq!(bus.read(0x00_421A), 0x00);
    assert_eq!(bus.read(0x00_421B), 0x02);
    bus.step(AUTO_JOYPAD_CYCLES as u32);
    assert_eq!(bus.read(0x00_4212) & 1, 0, "done");
}

#[test]
fn serial_joypad_read() {
    let mut bus = lorom_bus();
    bus.set_buttons(0, buttons::B | buttons::A);
    bus.write(0x00_4016, 1);
    bus.write(0x00_4016, 0);
    let bits: Vec<u8> = (0..17).map(|_| bus.read(0x00_4016) & 1).collect();
    assert_eq!(bits[0], 1, "B first");
    assert_eq!(bits[8], 1, "A ninth");
    assert_eq!(bits[1..8].iter().sum::<u8>(), 0);
    assert_eq!(bits[16], 1, "1 after 16 reads");
}

// ---- DMA -----------------------------------------------------------------

fn setup_dma(bus: &mut SnesBus, ch: u16, dmap: u8, bbad: u8, a: u32, count: u16) {
    let base = 0x4300 + ch * 0x10;
    bus.write(u32::from(base), dmap);
    bus.write(u32::from(base + 1), bbad);
    bus.write(u32::from(base + 2), a as u8);
    bus.write(u32::from(base + 3), (a >> 8) as u8);
    bus.write(u32::from(base + 4), (a >> 16) as u8);
    bus.write(u32::from(base + 5), count as u8);
    bus.write(u32::from(base + 6), (count >> 8) as u8);
}

#[test]
fn dma_mode1_to_vram() {
    let mut bus = lorom_bus();
    for i in 0..8 {
        bus.wram[0x100 + i] = 0x10 + i as u8;
    }
    bus.write(0x00_2115, 0x80);
    bus.write(0x00_2116, 0x00);
    bus.write(0x00_2117, 0x10);
    setup_dma(&mut bus, 0, 0x01, 0x18, 0x7E_0100, 8);
    bus.write(0x00_420B, 0x01);
    assert!(bus.dma_pending());
    let start = bus.master_clock();
    let cycles = bus.run_pending_dma();
    assert_eq!(cycles, 8 + 8 + 8 * 8);
    assert_eq!(bus.master_clock() - start, u64::from(cycles));
    assert!(!bus.dma_pending());
    assert_eq!(bus.ppu.vram[0x1000], 0x1110);
    assert_eq!(bus.ppu.vram[0x1003], 0x1716);
    assert_eq!(bus.dma[0].das, 0);
    assert_eq!(bus.dma[0].a1t, 0x0108);
}

#[test]
fn dma_fixed_and_decrement() {
    let mut bus = lorom_bus();
    bus.wram[0x200] = 0x42;
    // Fixed source, mode 0 to WRAM port: fills 4 bytes.
    bus.write(0x00_2181, 0x00);
    bus.write(0x00_2182, 0x30);
    bus.write(0x00_2183, 0x00);
    setup_dma(&mut bus, 1, 0x08, 0x80, 0x00_0200, 4);
    bus.write(0x00_420B, 0x02);
    bus.run_pending_dma();
    assert_eq!(&bus.wram[0x3000..0x3005], &[0x42, 0x42, 0x42, 0x42, 0]);
    // Decrement: bytes land in reverse order.
    bus.wram[0x300..0x303].copy_from_slice(&[1, 2, 3]);
    setup_dma(&mut bus, 1, 0x10, 0x80, 0x00_0302, 3);
    bus.write(0x00_420B, 0x02);
    bus.run_pending_dma();
    assert_eq!(&bus.wram[0x3004..0x3007], &[3, 2, 1]);
    assert_eq!(bus.dma[1].a1t, 0x02FF);
}

#[test]
fn dma_b_to_a_reads_vram() {
    let mut bus = lorom_bus();
    bus.ppu.vram[0x20] = 0xBBAA;
    bus.ppu.vram[0x21] = 0xDDCC;
    bus.write(0x00_2115, 0x80);
    bus.write(0x00_2116, 0x20);
    bus.write(0x00_2117, 0x00);
    // VMDATAREAD reloads its latch before incrementing, so the first
    // read after setting VMADD is repeated: do the usual dummy read.
    let _ = bus.read(0x00_2139);
    let _ = bus.read(0x00_213A);
    // Mode 1 from $2139/$213A into WRAM.
    setup_dma(&mut bus, 3, 0x81, 0x39, 0x7E_4000, 4);
    bus.write(0x00_420B, 0x08);
    bus.run_pending_dma();
    assert_eq!(&bus.wram[0x4000..0x4004], &[0xAA, 0xBB, 0xCC, 0xDD]);
}

#[test]
fn dma_all_transfer_modes_hit_the_right_registers() {
    // CGRAM writes through $2121/$2122 record the B-bus order: mode 4 to
    // $2120 writes $2120,$2121,$2122,$2123; check via the CGRAM latch.
    for (mode, expect) in [
        (0u8, [0u8, 0, 0, 0]),
        (1, [0, 1, 0, 1]),
        (2, [0, 0, 0, 0]),
        (3, [0, 0, 1, 1]),
        (4, [0, 1, 2, 3]),
        (5, [0, 1, 0, 1]),
        (6, [0, 0, 0, 0]),
        (7, [0, 0, 1, 1]),
    ] {
        assert_eq!(
            &TRANSFER_PATTERNS[usize::from(mode)].repeat(4)[..4],
            &expect
        );
    }
    // Mode 4 to the APU ports: each byte lands in its own port.
    let mut bus = lorom_bus();
    bus.wram[0x500..0x504].copy_from_slice(&[9, 8, 7, 6]);
    setup_dma(&mut bus, 7, 0x04, 0x40, 0x00_0500, 4);
    bus.write(0x00_420B, 0x80);
    bus.run_pending_dma();
    assert_eq!(bus.apu.to_apu, [9, 8, 7, 6]);
}

#[test]
fn dma_count_zero_means_65536() {
    let mut bus = lorom_bus();
    bus.write(0x00_2181, 0);
    bus.write(0x00_2182, 0);
    bus.write(0x00_2183, 1);
    setup_dma(&mut bus, 0, 0x08, 0x80, 0xC0_0000, 0);
    bus.write(0x00_420B, 1);
    let cycles = bus.run_pending_dma();
    assert_eq!(cycles, 16 + 8 * 65536);
}

#[test]
fn dma_cannot_read_b_bus_through_a_bus() {
    let mut bus = lorom_bus();
    bus.write(0x00_2181, 0);
    bus.write(0x00_2182, 0x60);
    bus.write(0x00_2183, 0);
    // A-bus source $2140 (APU port 0 = $AA) is blocked: open bus instead.
    bus.write(0x00_0000, 0x11);
    let _ = bus.read(0x00_0000);
    setup_dma(&mut bus, 0, 0x08, 0x80, 0x00_2140, 1);
    // setup_dma's last write left $00 (count high) on the bus.
    bus.write(0x00_420B, 1);
    bus.run_pending_dma();
    assert_ne!(bus.wram[0x6000], 0xAA);
}

// ---- HDMA ----------------------------------------------------------------

#[test]
fn hdma_direct_repeat_and_terminate() {
    let mut bus = lorom_bus();
    // Table at $7E:1000 -> mode 0 to $2132? Use the WRAM port instead:
    // each transferred byte appends to WRAM at $7E:8000.
    let table = [0x02, 0xA1, 0x83, 0xB1, 0xB2, 0xB3, 0x00];
    bus.wram[0x1000..0x1000 + table.len()].copy_from_slice(&table);
    bus.write(0x00_2181, 0x00);
    bus.write(0x00_2182, 0x80);
    bus.write(0x00_2183, 0x00);
    setup_dma(&mut bus, 2, 0x00, 0x80, 0x7E_1000, 0);
    bus.write(0x00_420C, 0x04);
    // Run a whole frame.
    bus.step(1364 * 262);
    // Line 0: A1 (counter 2, no repeat), line 1: nothing, line 2: B1, B2,
    // B3 on lines 2, 3, 4 (repeat 3), then terminate.
    assert_eq!(&bus.wram[0x8000..0x8005], &[0xA1, 0xB1, 0xB2, 0xB3, 0x00]);
    assert!(bus.dma[2].hdma_terminated);
    assert!(bus.take_stall_cycles() > 0);
}

#[test]
fn hdma_indirect_mode1() {
    let mut bus = lorom_bus();
    // Indirect table: 1 line, data at $7E:2000; 1 line, data at $7E:2010.
    let table = [0x01, 0x00, 0x20, 0x01, 0x10, 0x20, 0x00];
    bus.wram[0x1000..0x1000 + table.len()].copy_from_slice(&table);
    bus.wram[0x2000..0x2002].copy_from_slice(&[0x11, 0x22]);
    bus.wram[0x2010..0x2012].copy_from_slice(&[0x33, 0x44]);
    // Mode 1 to $2140/$2141 (APU ports, last write wins).
    setup_dma(&mut bus, 0, 0x41, 0x40, 0x7E_1000, 0);
    bus.write(0x00_4307, 0x7E);
    bus.write(0x00_420C, 0x01);
    step_to(&mut bus, 0, 1105);
    assert_eq!(&bus.apu.to_apu[..2], &[0x11, 0x22]);
    step_to(&mut bus, 1, 1105);
    assert_eq!(&bus.apu.to_apu[..2], &[0x33, 0x44]);
    step_to(&mut bus, 2, 1105);
    assert!(bus.dma[0].hdma_terminated);
}

#[test]
fn hdma_cancels_general_dma_on_same_channel() {
    let mut bus = lorom_bus();
    bus.wram[0x1000] = 0;
    setup_dma(&mut bus, 0, 0x00, 0x80, 0x7E_1000, 1);
    bus.write(0x00_420B, 1);
    bus.write(0x00_420C, 1);
    step_to(&mut bus, 0, 20);
    assert!(!bus.dma_pending());
}

// ---- Rendering through the bus ---------------------------------------------

#[test]
fn frame_renders_through_bus_with_hdma_backdrop_gradient() {
    let mut bus = lorom_bus();
    // Full brightness, backdrop only; HDMA mode 3 writes $2121, $2121,
    // $2122, $2122 each line: CGRAM color 0 = a red ramp.
    bus.write(0x00_2100, 0x0F);
    // Table: repeat 127 lines of 4-byte entries: index 0, 0, lo, hi.
    let mut table = vec![0xFF];
    for line in 0..127u16 {
        let color = line & 0x1F; // red ramp
        table.extend_from_slice(&[0, 0, color as u8, (color >> 8) as u8]);
    }
    table.push(0);
    bus.wram[0x1000..0x1000 + table.len()].copy_from_slice(&table);
    setup_dma(&mut bus, 0, 0x03, 0x21, 0x7E_1000, 0);
    bus.write(0x00_420C, 0x01);
    bus.step(1364 * 262);
    assert!(bus.ppu.take_frame_ready());
    let fb = bus.ppu.frame_buffer();
    // Display line V (row V - 1) renders before that line's HDMA, so
    // row r shows the entry written on line r.
    assert_eq!(fb[0], 0);
    let r5 = |v: u32| ((v << 3) | (v >> 2)) << 16;
    assert_eq!(fb[5 * SCREEN_WIDTH], r5(5));
    assert_eq!(fb[20 * SCREEN_WIDTH + 100], r5(20));
}
