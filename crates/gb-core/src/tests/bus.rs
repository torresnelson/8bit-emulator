//! Memory map, interrupts, speed switch, OAM DMA and HDMA via `GbBus`.

use super::{fix_checksum, mooneye_rom, rom_image};
use crate::*;

pub(crate) fn dmg_bus() -> GbBus {
    GbBus::from_rom(&rom_image(0x03, 2, 3)).unwrap()
}

pub(crate) fn cgb_bus() -> GbBus {
    let mut rom = rom_image(0x1B, 2, 3);
    rom[0x0143] = 0xC0;
    fix_checksum(&mut rom);
    GbBus::from_rom(&rom).unwrap()
}

#[test]
fn model_follows_header() {
    assert_eq!(dmg_bus().model(), Model::Dmg);
    assert!(!dmg_bus().cgb_mode());
    let cgb = cgb_bus();
    assert_eq!(cgb.model(), Model::Cgb);
    assert!(cgb.cgb_mode());
    // A DMG-only cartridge on a CGB runs in DMG mode.
    let cart = Cartridge::from_rom(&rom_image(0, 0, 0)).unwrap();
    let bus = GbBus::with_model(cart, Model::Cgb);
    assert_eq!(bus.model(), Model::Cgb);
    assert!(!bus.cgb_mode());
}

#[test]
fn rom_and_cartridge_ram_through_bus() {
    let mut bus = dmg_bus();
    assert_eq!(bus.read(0x4000), 1);
    bus.write(0x2000, 3);
    assert_eq!(bus.read(0x4000), 3);
    bus.write(0x0000, 0x0A);
    bus.write(0xA010, 0x5C);
    assert_eq!(bus.read(0xA010), 0x5C);
}

#[test]
fn wram_echo_hram_ie_and_unusable() {
    let mut bus = dmg_bus();
    bus.write(0xC123, 0x11);
    assert_eq!(bus.read(0xE123), 0x11);
    bus.write(0xFDFF, 0x22);
    assert_eq!(bus.read(0xDDFF), 0x22);
    bus.write(0xFF80, 0x33);
    bus.write(0xFFFE, 0x44);
    assert_eq!((bus.read(0xFF80), bus.read(0xFFFE)), (0x33, 0x44));
    bus.write(0xFFFF, 0xFF);
    assert_eq!(bus.read(0xFFFF), 0xFF);
    assert_eq!(bus.interrupt_enable(), 0xFF);
    bus.write(0xFEA0, 0x55);
    assert_eq!(bus.read(0xFEA0), 0x00);
    assert_eq!(bus.read(0xFF03), 0xFF, "unmapped I/O");
}

#[test]
fn vram_and_oam_through_bus() {
    let mut bus = dmg_bus();
    // LCD off: the PPU does not block VRAM or OAM.
    bus.write(0xFF40, 0x00);
    bus.write(0x8000, 0x12);
    bus.write(0x9FFF, 0x34);
    bus.write(0xFE00, 0x56);
    bus.write(0xFE9F, 0x78);
    assert_eq!(bus.read(0x8000), 0x12);
    assert_eq!(bus.read(0x9FFF), 0x34);
    assert_eq!(bus.read(0xFE00), 0x56);
    assert_eq!(bus.read(0xFE9F), 0x78);
}

#[test]
fn ppu_blocks_cpu_vram_and_oam_access() {
    let mut bus = dmg_bus();
    bus.write(0xFF40, 0x00);
    bus.write(0x8000, 0x12);
    bus.write(0xFE00, 0x34);
    bus.write(0xFF40, 0x91);
    // LCD-on line 0: mode 3 from dot 79, mode 0 from dot 251.
    bus.tick(19);
    assert_eq!((bus.read(0x8000), bus.read(0xFE00)), (0x12, 0x34));
    bus.tick(1);
    assert_eq!((bus.read(0x8000), bus.read(0xFE00)), (0xFF, 0xFF));
    bus.write(0x8000, 0x56);
    bus.write(0xFE00, 0x78);
    bus.tick(43);
    assert_eq!((bus.read(0x8000), bus.read(0xFE00)), (0x12, 0x34));
}

#[test]
fn dmg_ignores_cgb_registers() {
    let mut bus = dmg_bus();
    bus.write(0xFF70, 3);
    bus.write(0xD000, 0x77);
    bus.write(0xFF70, 1);
    assert_eq!(bus.read(0xD000), 0x77, "always bank 1 on DMG");
    for addr in [0xFF4D, 0xFF4F, 0xFF55, 0xFF68, 0xFF69, 0xFF70] {
        assert_eq!(bus.read(addr), 0xFF, "{addr:04X}");
    }
    bus.write(0xFF4D, 1);
    assert!(!bus.speed_switch());
}

#[test]
fn cgb_wram_banks() {
    let mut bus = cgb_bus();
    assert_eq!(bus.read(0xFF70), 0xF9);
    for bank in 1..8u8 {
        bus.write(0xFF70, bank);
        bus.write(0xD000, bank * 0x10);
    }
    bus.write(0xFF70, 0);
    assert_eq!(bus.read(0xFF70), 0xF8);
    assert_eq!(bus.read(0xD000), 0x10, "bank 0 selects bank 1");
    for bank in 2..8u8 {
        bus.write(0xFF70, bank);
        assert_eq!(bus.read(0xD000), bank * 0x10);
        assert_eq!(bus.read(0xF000), bank * 0x10, "echo follows SVBK");
    }
}

#[test]
fn cgb_vram_banks() {
    let mut bus = cgb_bus();
    bus.write(0x8000, 0xAA);
    bus.write(0xFF4F, 1);
    assert_eq!(bus.read(0xFF4F), 0xFF);
    assert_eq!(bus.read(0x8000), 0x00);
    bus.write(0x8000, 0xBB);
    bus.write(0xFF4F, 0);
    assert_eq!(bus.read(0xFF4F), 0xFE);
    assert_eq!(bus.read(0x8000), 0xAA);
    assert_eq!(bus.ppu.vram()[0x2000], 0xBB);
}

#[test]
fn post_boot_div_phase() {
    // DIV reads $AB at $0100 and steps to $AC 14 M-cycles later
    // (Mooneye `boot_div-dmgABCmgb`).
    let mut bus = dmg_bus();
    assert_eq!(bus.timer.counter(), POST_BOOT_DMG_COUNTER);
    assert_eq!(bus.read(0xFF04), 0xAB);
    bus.tick(13);
    assert_eq!(bus.read(0xFF04), 0xAB);
    bus.tick(1);
    assert_eq!(bus.read(0xFF04), 0xAC);
    assert_eq!(cgb_bus().timer.counter(), POST_BOOT_CGB_COUNTER);
}

#[test]
fn cgb_post_boot_div_per_revision_and_mode() {
    // Gambatte's CGB-mode tests have old licensee `$00`, Mooneye's
    // `$33` with new licensee `"ZZ"`.
    let dmg_cart = mooneye_rom();
    let mut cgb_cart = rom_image(0, 0, 0);
    cgb_cart[0x0143] = 0x80;
    fix_checksum(&mut cgb_cart);
    let counter = |model, rom: &[u8]| model_bus(model, rom).timer.counter();
    // Compatibility mode: DIV $26 (Mooneye `boot_div-cgbABCDE`), and
    // the CGB0 boot ROM ends 131 M-cycles later (`boot_div-cgb0`).
    assert_eq!(counter(Model::Cgb, &dmg_cart), POST_BOOT_CGB_COMPAT_COUNTER);
    // Old licensee `$00` takes the boot ROM's licensee check one
    // M-cycle longer before the LCD is on (20 vs 19): DIV only.
    let zero = rom_image(0, 0, 0);
    assert_eq!(counter(Model::Cgb, &zero), POST_BOOT_CGB_COMPAT_COUNTER + 4);
    let at = |rom: &[u8]| {
        let bus = model_bus(Model::Cgb, rom);
        (bus.ppu.line(), bus.ppu.dot())
    };
    assert_eq!(at(&zero), at(&dmg_cart));
    assert_eq!(model_bus(Model::Cgb, &dmg_cart).read(0xFF04), 0x26);
    assert_eq!(
        counter(Model::Cgb0, &dmg_cart),
        POST_BOOT_CGB_COMPAT_COUNTER + POST_BOOT_CGB0_EXTRA
    );
    assert_eq!(POST_BOOT_CGB0_EXTRA % 4, 0, "whole M-cycles");
    assert_eq!(counter(Model::Cgb, &cgb_cart), POST_BOOT_CGB_COUNTER);
    assert_eq!(
        counter(Model::Cgb0, &cgb_cart),
        POST_BOOT_CGB_COUNTER + POST_BOOT_CGB0_EXTRA
    );
    let cgb0 = model_bus(Model::Cgb0, &cgb_cart);
    assert!(Model::Cgb0.is_cgb() && cgb0.cgb_mode());
}

fn model_bus(model: Model, rom: &[u8]) -> GbBus {
    GbBus::with_model(Cartridge::from_rom(rom).unwrap(), model)
}

#[test]
fn post_boot_state_per_model() {
    let rom = rom_image(0, 0, 0);
    // DMG-ABC and MGB share the boot timing.
    for model in [Model::Dmg, Model::Mgb] {
        let mut bus = model_bus(model, &rom);
        assert_eq!(bus.timer.counter(), POST_BOOT_DMG_COUNTER, "{model:?}");
        // Gambatte `display_startstate/`: line 153 in VBlank, LY 0.
        assert_eq!((bus.ppu.line(), bus.ppu.dot()), (153, 399), "{model:?}");
        assert_eq!(bus.read(0xFF44), 0x00, "{model:?}");
        // VBlank with the LY = LYC (0) flag set, no STAT source enabled.
        assert_eq!(bus.read(0xFF41), 0x85, "{model:?}");
        assert_eq!(bus.read(0xFF0F), 0xE1, "{model:?}");
        // Crossing into line 0 keeps LY = LYC high, so the STAT line
        // sees no edge: no interrupt besides the post-boot VBlank flag.
        bus.tick(14);
        assert_eq!((bus.ppu.line(), bus.ppu.dot()), (153, 455), "{model:?}");
        assert_eq!(bus.read(0xFF41), 0x85, "{model:?}");
        bus.tick(1);
        assert_eq!((bus.ppu.line(), bus.ppu.dot()), (0, 3), "{model:?}");
        assert_eq!(bus.read(0xFF41), 0x84, "{model:?}");
        assert_eq!(bus.read(0xFF0F), 0xE1, "{model:?}");
        // Mooneye `boot_hwio-dmgABCmgb`.
        assert_eq!(bus.read(0xFF00), 0xCF, "{model:?}");
        assert_eq!(bus.read(0xFF26), 0xF1, "{model:?}");
    }
    // DMG0 (Pan Docs): DIV $18, LY $91 in VBlank, P1 $CF, NR52 $F1.
    let mut dmg0 = model_bus(Model::Dmg0, &rom);
    assert_eq!(dmg0.timer.counter(), POST_BOOT_DMG0_COUNTER);
    assert_eq!(dmg0.read(0xFF04), 0x18);
    assert_eq!(dmg0.read(0xFF44), 0x91);
    assert_eq!(dmg0.read(0xFF41), 0x81);
    assert_eq!(dmg0.read(0xFF00), 0xCF);
    assert_eq!(dmg0.read(0xFF26), 0xF1);
    assert_eq!(dmg0.read(0xFF0F), 0xE1);
    // SGB: VBlank on line 144, no chime, P1 lines unselected.
    for model in [Model::Sgb, Model::Sgb2] {
        let mut sgb = model_bus(model, &rom);
        assert!(model.is_sgb());
        assert_eq!(sgb.read(0xFF04), 0xD8, "{model:?}");
        assert_eq!(sgb.read(0xFF44), 144, "{model:?}");
        assert_eq!(sgb.ppu.mode(), crate::ppu::Mode::VBlank, "{model:?}");
        assert_eq!(sgb.read(0xFF00), 0xFF, "{model:?}");
        assert_eq!(sgb.read(0xFF26), 0xF0, "{model:?}");
        assert_eq!(sgb.read(0xFF0F), 0xE1, "{model:?}");
    }
    assert!(!Model::Dmg.is_sgb());
}

#[test]
fn agb_runs_as_a_cgb_one_mcycle_later() {
    // The AGB boot ROM is the CGB's plus one `INC B`: DIV and the PPU
    // are one M-cycle further along (Mooneye `boot_div-A` vs
    // `boot_div-cgbABCDE`).
    assert!(Model::Agb.is_cgb() && Model::Cgb.is_cgb());
    assert!(!Model::Dmg.is_cgb() && !Model::Sgb.is_cgb());
    let mut cgb_rom = rom_image(0, 0, 0);
    cgb_rom[0x0143] = 0x80;
    for (rom, cgb_mode) in [(rom_image(0, 0, 0), false), (cgb_rom, true)] {
        let cgb = model_bus(Model::Cgb, &rom);
        let agb = model_bus(Model::Agb, &rom);
        assert_eq!(agb.model(), Model::Agb);
        assert_eq!(agb.cgb_mode(), cgb_mode);
        assert_eq!(agb.timer.counter(), cgb.timer.counter() + 4);
        assert_eq!(agb.ppu.line(), cgb.ppu.line());
        assert_eq!(agb.ppu.dot(), cgb.ppu.dot() + 4);
        assert_eq!(agb.apu.model(), gb_apu::Model::Cgb);
    }
}

#[test]
fn cgb_mode_post_boot_div_and_ppu() {
    // Gambatte hwtests (CPU CGB C, CGB mode), counting M-cycles from
    // `$0100` with the access in the last one: `div/start_inc_*` read
    // DIV `$1E` in the 24th and `$1F` in the 25th;
    // `display_startstate/ly*` reads LY = 144 in the 11th, `stat_*`
    // read STAT `$87` (mode 3, LY = LYC = 0) in the 1162nd and `$84`
    // (mode 0) in the 1163rd.
    let mut rom = rom_image(0, 0, 0);
    rom[0x0143] = 0xC0;
    let bus = model_bus(Model::Cgb, &rom);
    assert_eq!(bus.timer.counter(), POST_BOOT_CGB_COUNTER);
    assert_eq!((bus.ppu.line(), bus.ppu.dot()), (144, 167));
    assert_eq!(bus.ppu.mode(), crate::ppu::Mode::VBlank);
    let after = |mcycles, addr| {
        let mut bus = model_bus(Model::Cgb, &rom);
        bus.tick(mcycles);
        bus.read(addr)
    };
    assert_eq!(after(0, 0xFF44), 144);
    assert_eq!(after(24, 0xFF04), 0x1E);
    assert_eq!(after(25, 0xFF04), 0x1F);
    assert_eq!(after(11, 0xFF44), 144);
    assert_eq!(after(1162, 0xFF41), 0x87);
    assert_eq!(after(1163, 0xFF41), 0x84);
    assert_eq!(after(0, 0xFF0F), 0xE1);
    // The CGB0 hands over later but keeps the CGB's PPU position: its
    // extra code all runs before the LCD is turned on.
    let cgb0 = model_bus(Model::Cgb0, &rom);
    assert_eq!((cgb0.ppu.line(), cgb0.ppu.dot()), (144, 167));
}

#[test]
fn cgb_compat_mode_post_boot_ppu() {
    use crate::buttons::{A, RIGHT, UP};
    // A DMG cartridge: the boot ROM's DMG tail runs 279 + 8 * N
    // M-cycles past the CGB one (N the palette triplet, 28 by
    // default), counted on ISSOtm's `src/cgb.asm` and phased by the
    // DIV values Mooneye and Gambatte verify on hardware. 503 M-cycles
    // = 2012 dots after line 144 dot 167: line 148 dot 355 (dot 352
    // from Gambatte's line start), in VBlank.
    let rom = mooneye_rom();
    assert_eq!(crate::compat::boot_entry(&rom, 0) & 0x1F, 28);
    for model in [Model::Cgb, Model::Cgb0] {
        let mut bus = model_bus(model, &rom);
        assert!(!bus.cgb_mode());
        assert_eq!((bus.ppu.line(), bus.ppu.dot()), (148, 355), "{model:?}");
        assert_eq!(bus.read(0xFF44), 148, "{model:?}");
        // VBlank, LY != LYC (0), no STAT source enabled.
        assert_eq!(bus.read(0xFF41), 0x81, "{model:?}");
        assert_eq!(bus.read(0xFF0F), 0xE1, "{model:?}");
    }
    // The default path keeps the Mooneye-fitted DIV.
    assert_eq!(
        model_bus(Model::Cgb, &rom).timer.counter(),
        POST_BOOT_CGB_COMPAT_COUNTER
    );
    let at = |rom: &[u8], buttons| {
        let cart = Cartridge::from_rom(rom).unwrap();
        let bus = GbBus::with_model_and_boot_buttons(cart, Model::Cgb, buttons);
        (bus.ppu.line(), bus.ppu.dot(), bus.timer.counter())
    };
    let (line, dot, counter) = at(&rom, 0);
    let dots = |line: u8, dot: u32| u32::from(line) * DOTS_PER_LINE + dot;
    // Up selects triplet 18 (`$12`): 80 M-cycles sooner, but finding
    // the combination in the first animation step moves the IF poll
    // phase one M-cycle later: 79 M-cycles = 316 dots sooner, and DIV
    // moves with the PPU. Right + A selects triplet 28 again: only
    // the phase, 1 M-cycle later.
    let (l, d, c) = at(&rom, UP);
    assert_eq!(dots(line, dot) - dots(l, d), 4 * (80 - 1));
    assert_eq!(counter - c, 4 * (80 - 1));
    let (l, d, c) = at(&rom, RIGHT | A);
    assert_eq!(dots(l, d) - dots(line, dot), 4);
    assert_eq!(c - counter, 4);
    // A Nintendo title summing to `$58` (ID 12, triplet 22) rewrites
    // the logo tilemap: 279 + 8 * 22 + 350 = 805 M-cycles = 3220 dots
    // after line 144 dot 167: line 151 dot 195. `$43` (ID 42, triplet
    // 15) gives 279 + 120 + 360 = 759 = 3036 dots: line 151 dot 11.
    let rom_58 = titled_rom(b"X", 0x01);
    assert_eq!(crate::system::compat_b(&rom_58), 0x58);
    assert_eq!(crate::compat::boot_entry(&rom_58, 0) & 0x1F, 22);
    let (l, d, c) = at(&rom_58, 0);
    assert_eq!((l, d), (151, 195));
    // Before the LCD is on, the header lookup also takes longer, which
    // moves DIV alone: 19 (licensee `$01`) + 153 + 12 * 12 (index 12)
    // + 30 * 55 (shuffle flags `%000`) = 1966 M-cycles against
    // Mooneye's 19 + 2 + 30 * 43 = 1311: 655 more.
    assert_eq!(c - counter, 4 * (805 - 503) + 4 * 655);
    let rom_43 = titled_rom(b"C", 0x01);
    assert_eq!(crate::system::compat_b(&rom_43), 0x43);
    assert_eq!(crate::compat::boot_entry(&rom_43, 0) & 0x1F, 15);
    let (l, d, _) = at(&rom_43, 0);
    assert_eq!((l, d), (151, 11));
}

#[test]
fn cgb_mode_post_boot_sc() {
    // Pan Docs, "Power Up Sequence": SC reads `$7F` on a CGB or AGB in
    // CGB mode; bit 1 stays writable there.
    let mut rom = rom_image(0, 0, 0);
    rom[0x0143] = 0x80;
    for model in [Model::Cgb, Model::Cgb0, Model::Agb] {
        let mut bus = model_bus(model, &rom);
        assert!(bus.cgb_mode());
        assert_eq!(bus.read(0xFF02), 0x7F, "{model:?}");
        bus.write(0xFF02, 0x00);
        assert_eq!(bus.read(0xFF02), 0x7C, "{model:?}");
        bus.write(0xFF02, 0x02);
        assert_eq!(bus.read(0xFF02), 0x7E, "{model:?}");
    }
    assert_eq!(dmg_bus().read(0xFF02), 0x7E);
}

#[test]
fn cgb_compatibility_mode_io() {
    // Mooneye `boot_hwio-C` and `bits/unused_hwio-C`: a CGB running a
    // DMG cartridge.
    let mut bus = model_bus(Model::Cgb, &rom_image(0, 0, 0));
    assert!(!bus.cgb_mode());
    let post_boot = [
        (0xFF02, 0x7E),
        (0xFF26, 0xF1),
        (0xFF4D, 0xFF),
        (0xFF4F, 0xFE),
        (0xFF68, 0xC8),
        (0xFF69, 0xFF),
        (0xFF6A, 0xD0),
        (0xFF6B, 0xFF),
        (0xFF6C, 0xFF),
        (0xFF70, 0xFF),
        (0xFF72, 0x00),
        (0xFF73, 0x00),
        (0xFF74, 0xFF),
        (0xFF75, 0x8F),
        (0xFF76, 0x00),
        (0xFF77, 0x00),
    ];
    for (addr, value) in post_boot {
        assert_eq!(bus.read(addr), value, "${addr:04X}");
    }
    // SC bit 1 (fast clock) and VBK are CGB mode only; the palette
    // index registers and `$FF72/$FF73/$FF75` work in both modes.
    let writes = [
        (0xFF02, 0x00, 0x7E),
        (0xFF4F, 0x01, 0xFE),
        (0xFF68, 0x00, 0x40),
        (0xFF6A, 0xBF, 0xFF),
        (0xFF72, 0xA5, 0xA5),
        (0xFF73, 0x5A, 0x5A),
        (0xFF74, 0x00, 0xFF),
        (0xFF75, 0x00, 0x8F),
        (0xFF75, 0xFF, 0xFF),
    ];
    for (addr, value, read) in writes {
        bus.write(addr, value);
        assert_eq!(
            bus.read(addr),
            read,
            "${addr:04X} after writing ${value:02X}"
        );
    }
    // A DMG has none of them.
    let mut dmg = dmg_bus();
    for addr in [0xFF4F, 0xFF68, 0xFF6A, 0xFF72, 0xFF73, 0xFF74, 0xFF75] {
        dmg.write(addr, 0x00);
        assert_eq!(dmg.read(addr), 0xFF, "${addr:04X}");
    }
    // In CGB mode `$FF74` is a plain register too.
    let mut cgb = cgb_bus();
    cgb.write(0xFF74, 0x00);
    assert_eq!(cgb.read(0xFF74), 0x00);
}

#[test]
fn sgb_boot_time_follows_header_zero_bits() {
    // Each 0 bit sent to the SNES costs one M-cycle, modulo the boot
    // ROM's 8 M-cycle LY polling loop.
    let mut rom = rom_image(0, 0, 0);
    rom[0x014E] = 0xFF;
    rom[0x014F] = 0xFF;
    let base = model_bus(Model::Sgb, &rom);
    rom[0x014F] = 0xF0;
    let four_more = model_bus(Model::Sgb, &rom);
    assert_eq!(four_more.timer.counter(), base.timer.counter() + 16);
    assert_eq!(four_more.ppu.dot(), base.ppu.dot() + 16);
    rom[0x014E] = 0xF0;
    let eight_more = model_bus(Model::Sgb, &rom);
    assert_eq!(eight_more.timer.counter(), base.timer.counter());
    // Outside the header: no effect.
    rom[0x0150] = 0x00;
    assert_eq!(
        model_bus(Model::Sgb, &rom).timer.counter(),
        eight_more.timer.counter()
    );
}

// ---- Interrupts ----

#[test]
fn if_ie_registers_and_pending() {
    let mut bus = dmg_bus();
    assert_eq!(bus.read(0xFF0F), 0xE1, "post-boot VBlank flag");
    bus.write(0xFF0F, 0xFF);
    assert_eq!(bus.interrupt_flag(), 0x1F);
    assert_eq!(bus.read(0xFF0F), 0xFF);
    bus.write(0xFF0F, 0x00);
    bus.request_interrupt(interrupt::TIMER | interrupt::SERIAL);
    assert_eq!(bus.pending_interrupts(), 0);
    bus.write(0xFFFF, interrupt::TIMER);
    assert_eq!(bus.pending_interrupts(), interrupt::TIMER);
    bus.acknowledge_interrupt(interrupt::TIMER);
    assert_eq!(bus.read(0xFF0F), 0xE0 | interrupt::SERIAL);
    assert_eq!(bus.pending_interrupts(), 0);
}

#[test]
fn interrupt_vectors() {
    assert_eq!(interrupt::vector(interrupt::VBLANK), Some(0x40));
    assert_eq!(interrupt::vector(interrupt::STAT), Some(0x48));
    assert_eq!(interrupt::vector(interrupt::TIMER), Some(0x50));
    assert_eq!(interrupt::vector(interrupt::SERIAL), Some(0x58));
    assert_eq!(interrupt::vector(interrupt::JOYPAD), Some(0x60));
    assert_eq!(interrupt::vector(0x03), None);
    assert_eq!(interrupt::vector(0x20), None);
}

#[test]
fn timer_interrupt_through_bus_tick() {
    let mut bus = dmg_bus();
    bus.write(0xFF0F, 0);
    bus.write(0xFF04, 0);
    bus.write(0xFF05, 0xFE);
    bus.write(0xFF07, 0x05);
    bus.tick(8);
    assert_eq!(bus.interrupt_flag() & interrupt::TIMER, 0);
    bus.tick(1);
    assert_ne!(bus.interrupt_flag() & interrupt::TIMER, 0);
    assert_eq!(bus.read(0xFF05), 0x00, "reloaded from TMA = 0");
}

#[test]
fn joypad_interrupt_through_bus() {
    let mut bus = dmg_bus();
    bus.write(0xFF0F, 0);
    bus.write(0xFF00, 0x10);
    bus.set_buttons(buttons::START);
    assert_ne!(bus.interrupt_flag() & interrupt::JOYPAD, 0);
    assert_eq!(bus.read(0xFF00), 0xD7);
}

#[test]
fn serial_through_bus() {
    let mut bus = dmg_bus();
    bus.write(0xFF0F, 0);
    for &b in b"ok" {
        bus.write(0xFF01, b);
        bus.write(0xFF02, 0x81);
        bus.tick(1024);
    }
    assert_eq!(bus.serial.output(), b"ok");
    assert_ne!(bus.interrupt_flag() & interrupt::SERIAL, 0);
}

// ---- Speed switch ----

#[test]
fn cgb_speed_switch_halves_ppu_rate() {
    let mut bus = cgb_bus();
    assert_eq!(bus.read(0xFF4D), 0x7E);
    assert!(!bus.speed_switch(), "not armed");
    bus.write(0xFF4D, 0x01);
    assert_eq!(bus.read(0xFF4D), 0x7F);
    assert!(bus.speed_switch());
    assert!(bus.double_speed());
    assert_eq!(bus.read(0xFF4D), 0xFE);
    assert_eq!(bus.read(0xFF04), 0, "DIV reset");

    // One line is 114 M-cycles at normal speed, 228 at double speed.
    bus.write(0xFF40, 0x00);
    bus.write(0xFF40, 0x91);
    bus.tick(114);
    assert_eq!(bus.read(0xFF44), 0);
    bus.tick(114);
    assert_eq!(bus.read(0xFF44), 1);
    // DIV still counts CPU cycles: 64 M-cycles per DIV step.
    bus.write(0xFF04, 0);
    bus.tick(64);
    assert_eq!(bus.read(0xFF04), 1);

    bus.write(0xFF4D, 0x01);
    assert!(bus.speed_switch());
    assert!(!bus.double_speed());
}

#[test]
fn ly_advances_once_per_114_mcycles_at_normal_speed() {
    let mut bus = dmg_bus();
    bus.write(0xFF40, 0x00);
    assert_eq!(bus.read(0xFF44), 0);
    bus.write(0xFF40, 0x91);
    // Line 0 after LCD-on is 449 dots; LY changes 3 dots into a line.
    bus.tick(112);
    assert_eq!(bus.read(0xFF44), 0);
    bus.tick(1);
    assert_eq!(bus.read(0xFF44), 1);
    bus.tick(113);
    assert_eq!(bus.read(0xFF44), 1);
    bus.tick(1);
    assert_eq!(bus.read(0xFF44), 2);
}

#[test]
fn halt_sampling_sees_the_middle_of_the_m_cycle_on_dmg() {
    let mut bus = dmg_bus();
    bus.set_interrupt_enable(interrupt::STAT);
    bus.write(0xFF41, stat::MODE0_INT);
    bus.write(0xFF40, 0x00);
    bus.write(0xFF40, 0x91);
    // LCD-on line 0: the mode 0 interrupt fires at dot 252, in the
    // second half of M-cycle 63 (dots 249-252).
    bus.tick(62);
    bus.set_interrupt_flag(0);
    bus.tick(1);
    assert_eq!(bus.pending_interrupts(), interrupt::STAT);
    assert_eq!(bus.halt_pending_interrupts(), 0);
    bus.tick(1);
    assert_eq!(bus.halt_pending_interrupts(), interrupt::STAT);
}

#[test]
fn halt_sampling_sees_the_start_of_the_m_cycle_on_cgb() {
    let mut bus = cgb_bus();
    bus.set_interrupt_enable(interrupt::STAT);
    bus.write(0xFF41, stat::MODE0_INT);
    bus.write(0xFF40, 0x00);
    bus.write(0xFF40, 0x91);
    bus.tick(62);
    bus.set_interrupt_flag(0);
    bus.tick(1);
    assert_eq!(bus.halt_pending_interrupts(), 0);
    bus.tick(1);
    assert_eq!(bus.halt_pending_interrupts(), interrupt::STAT);
}

// ---- OAM DMA ----

#[test]
fn oam_dma_copies_160_bytes_and_blocks_oam() {
    let mut bus = dmg_bus();
    bus.write(0xFF40, 0x00);
    for i in 0..0xA0u16 {
        bus.write(0xC100 + i, i as u8 ^ 0x5A);
    }
    bus.write(0xFF46, 0xC1);
    assert_eq!(bus.read(0xFF46), 0xC1);
    assert!(bus.oam_dma_active());
    // Mooneye `oam_dma_start`: OAM is still free in the start-up cycle.
    bus.tick(1);
    assert_eq!(bus.read(0xFE00), 0x00, "start-up cycle");
    bus.tick(1);
    assert_eq!(bus.read(0xFE00), 0xFF, "OAM blocked during DMA");
    // Mooneye `oam_dma_timing`: still blocked in the last transfer cycle.
    bus.tick(OAM_DMA_MCYCLES - 1);
    assert!(bus.oam_dma_active());
    assert_eq!(bus.read(0xFE00), 0xFF, "last transfer cycle");
    bus.tick(1);
    assert!(!bus.oam_dma_active());
    for i in 0..0xA0u16 {
        assert_eq!(bus.read(0xFE00 + i), i as u8 ^ 0x5A);
    }
}

#[test]
fn oam_dma_from_rom_and_echo_source() {
    let mut bus = dmg_bus();
    bus.write(0xFF46, 0x40);
    bus.tick(OAM_DMA_MCYCLES + 1);
    assert_eq!(bus.ppu.oam()[0], 1, "bank 1 fill");
    bus.write(0xC010, 0x99);
    bus.write(0xFF46, 0xE0);
    bus.tick(OAM_DMA_MCYCLES + 1);
    assert_eq!(bus.ppu.oam()[0x10], 0x99, "$E0xx reads WRAM");
}

// ---- HDMA ----

fn set_hdma(bus: &mut GbBus, src: u16, dst: u16) {
    bus.write(0xFF51, (src >> 8) as u8);
    bus.write(0xFF52, src as u8);
    bus.write(0xFF53, (dst >> 8) as u8);
    bus.write(0xFF54, dst as u8);
}

#[test]
fn general_purpose_hdma_copies_now_and_stalls() {
    let mut bus = cgb_bus();
    for i in 0..0x40u16 {
        bus.write(0xC200 + i, i as u8 + 1);
    }
    // Low nibbles are ignored: $C20F -> $C200, $8105 -> $8100.
    set_hdma(&mut bus, 0xC20F, 0x8105);
    bus.write(0xFF55, 0x03);
    assert_eq!(bus.read(0xFF55), 0xFF, "done");
    for i in 0..0x40u16 {
        assert_eq!(bus.read(0x8100 + i), i as u8 + 1);
    }
    assert_eq!(bus.take_stall(), 4 * HDMA_BLOCK_MCYCLES);
    assert_eq!(bus.take_stall(), 0);
}

#[test]
fn hdma_destination_uses_current_vram_bank() {
    let mut bus = cgb_bus();
    bus.write(0xC000, 0x42);
    bus.write(0xFF4F, 1);
    set_hdma(&mut bus, 0xC000, 0x9000);
    bus.write(0xFF55, 0x00);
    assert_eq!(bus.ppu.vram()[0x3000], 0x42);
}

#[test]
fn hblank_hdma_moves_one_block_per_hblank() {
    let mut bus = cgb_bus();
    for i in 0..0x30u16 {
        bus.write(0xC000 + i, 0x80 | i as u8);
    }
    // Start at the beginning of line 0.
    bus.write(0xFF40, 0x00);
    // The boot logo tile at `$8010`, untouched until the second block.
    let tile_1 = bus.read(0x8010);
    bus.write(0xFF40, 0x91);
    set_hdma(&mut bus, 0xC000, 0x8000);
    bus.write(0xFF55, 0x82);
    assert_eq!(bus.read(0xFF55), 0x02, "active, 3 blocks left");
    assert_eq!(bus.read(0x8000), 0x00);
    bus.tick(114);
    assert_eq!(bus.read(0xFF55), 0x01);
    assert_eq!(bus.read(0x800F), 0x8F);
    assert_eq!(bus.read(0x8010), tile_1);
    assert_eq!(bus.take_stall(), HDMA_BLOCK_MCYCLES);
    // Cancel: bit 7 set, remaining length kept.
    bus.write(0xFF55, 0x00);
    assert_eq!(bus.read(0xFF55), 0x81);
    bus.tick(114);
    assert_eq!(bus.read(0x8010), tile_1, "stopped");
    // Restart and finish.
    bus.write(0xFF55, 0x81);
    bus.tick(114 * 2);
    assert_eq!(bus.read(0xFF55), 0xFF);
    assert_eq!(bus.read(0x801F), 0x9F);
    assert_eq!(bus.read(0x802F), 0xAF);
}

#[test]
fn hblank_hdma_with_lcd_off_moves_first_block_at_once() {
    let mut bus = cgb_bus();
    bus.write(0xC000, 0x11);
    bus.write(0xFF40, 0x00);
    set_hdma(&mut bus, 0xC000, 0x8000);
    bus.write(0xFF55, 0x81);
    assert_eq!(bus.read(0x8000), 0x11);
    assert_eq!(bus.read(0xFF55), 0x00, "one block left");
}

/// Bitplane-0 rows (`$8010`, `$8014`, ...) of the first two logo tiles
/// the DMG boot ROM leaves for the standard header logo, from Gambatte's
/// `even_numbered_8010_to_81a0_dump` (every other entry, as each row is
/// written twice).
const DMG_LOGO_TILE_1_2: [u8; 8] = [0xF0, 0xFC, 0xFC, 0xF3, 0x3C, 0x3C, 0x3C, 0x3C];

/// Checks the logo VRAM a monochrome or SGB boot ROM leaves for the
/// standard header logo, with or without the (R) tile 25 and its map
/// entry.
fn assert_logo_boot_vram(model: Model, trademark: bool) {
    let bus = model_bus(model, &rom_image(0, 0, 0));
    let vram = bus.ppu.vram();
    assert!(vram[..0x10].iter().all(|&b| b == 0), "{model:?}");
    for (i, &row) in DMG_LOGO_TILE_1_2.iter().enumerate() {
        assert_eq!(vram[0x10 + 4 * i], row, "{model:?} row {i}");
        assert_eq!(vram[0x12 + 4 * i], row, "{model:?} row {i}");
    }
    // Bitplane 1 stays clear in every logo and (R) tile.
    assert!((0x11..0x1A0).step_by(2).all(|i| vram[i] == 0));
    // The (R) tile.
    let tm: [u8; 8] = core::array::from_fn(|i| vram[0x190 + 2 * i]);
    let want = if trademark {
        [0x3C, 0x42, 0xB9, 0xA5, 0xB9, 0xA5, 0x42, 0x3C]
    } else {
        [0; 8]
    };
    assert_eq!(tm, want, "{model:?}");
    assert!(vram[0x1A0..0x1800].iter().all(|&b| b == 0));
    // Tile map: two rows of 12 logo tiles and the (R) after row one.
    let mut map = [0u8; 0x400];
    for i in 0..12 {
        map[0x104 + i] = 1 + i as u8;
        map[0x124 + i] = 13 + i as u8;
    }
    if trademark {
        map[0x110] = 0x19;
    }
    assert_eq!(&vram[0x1800..0x1C00], &map[..], "{model:?}");
    assert!(vram[0x1C00..].iter().all(|&b| b == 0));
}

#[test]
fn dmg_boot_vram_holds_the_logo() {
    assert_logo_boot_vram(Model::Dmg, true);
    assert_logo_boot_vram(Model::Mgb, true);
}

#[test]
fn sgb_boot_vram_holds_the_logo() {
    // ISSOtm's `gb-bootroms` `src/sgb.asm`: same decompression, (R)
    // tile and map as the DMG boot ROM, without the scroll.
    assert_logo_boot_vram(Model::Sgb, true);
    assert_logo_boot_vram(Model::Sgb2, true);
}

#[test]
fn dmg0_boot_vram_has_no_trademark() {
    // The DMG0 boot ROM maps `$01-$18` the same way but has no (R).
    assert_logo_boot_vram(Model::Dmg0, false);
}

#[test]
fn dmg_boot_vram_uses_the_cartridge_logo() {
    // The boot ROM decompresses the header bytes, whatever they are.
    let mut rom = rom_image(0, 0, 0);
    rom[0x0104] = 0x5A; // %0101 -> %00110011, %1010 -> %11001100
    rom[0x0133] = 0x0F;
    for model in [Model::Dmg, Model::Sgb, Model::Dmg0] {
        let bus = model_bus(model, &rom);
        let vram = bus.ppu.vram();
        assert_eq!(&vram[0x10..0x18], &[0x33, 0, 0x33, 0, 0xCC, 0, 0xCC, 0]);
        // The last byte fills the bottom half of tile 24.
        assert_eq!(&vram[0x188..0x190], &[0x00, 0, 0x00, 0, 0xFF, 0, 0xFF, 0]);
    }
}

/// Checks the bank 0 logo tiles 1-24 and (R) tile 25 for the standard
/// header logo, with every other tile byte clear.
fn assert_boot_logo_tiles(vram: &[u8], what: &str) {
    assert!(vram[..0x10].iter().all(|&b| b == 0), "{what}");
    for (i, &row) in DMG_LOGO_TILE_1_2.iter().enumerate() {
        assert_eq!(vram[0x10 + 4 * i], row, "{what} row {i}");
        assert_eq!(vram[0x12 + 4 * i], row, "{what} row {i}");
    }
    assert!((0x11..0x1A0).step_by(2).all(|i| vram[i] == 0), "{what}");
    let tm: [u8; 8] = core::array::from_fn(|i| vram[0x190 + 2 * i]);
    assert_eq!(tm, [0x3C, 0x42, 0xB9, 0xA5, 0xB9, 0xA5, 0x42, 0x3C]);
    assert!(vram[0x1A0..0x1800].iter().all(|&b| b == 0), "{what}");
}

/// A DMG-only cartridge with `title` and old licensee `licensee`.
fn titled_rom(title: &[u8], licensee: u8) -> alloc::vec::Vec<u8> {
    let mut rom = rom_image(0, 0, 0);
    rom[0x0134..0x0144].fill(0);
    rom[0x0134..0x0134 + title.len()].copy_from_slice(title);
    rom[0x014B] = licensee;
    fix_checksum(&mut rom);
    rom
}

#[test]
fn cgb_boot_vram_holds_the_logo_tiles_only() {
    let mut cgb_rom = rom_image(0, 0, 0);
    cgb_rom[0x0143] = 0x80;
    fix_checksum(&mut cgb_rom);
    let compat_rom = rom_image(0, 0, 0);
    for model in [Model::Cgb, Model::Cgb0, Model::Agb] {
        for (rom, cgb_mode) in [(&cgb_rom, true), (&compat_rom, false)] {
            let bus = model_bus(model, rom);
            assert_eq!(bus.cgb_mode(), cgb_mode);
            let what = alloc::format!("{model:?} cgb_mode {cgb_mode}");
            let vram = bus.ppu.vram();
            // Gambatte `setInitialVram` with `cgb`: the `$8010` dump,
            // no map, bank 1 (tiles and attribute map) clear.
            assert_boot_logo_tiles(vram, &what);
            assert!(vram[0x1800..].iter().all(|&b| b == 0), "{what}");
        }
    }
}

#[test]
fn cgb_boot_vram_uses_the_cartridge_logo() {
    let mut rom = rom_image(0, 0, 0);
    rom[0x0104] = 0x5A;
    let bus = model_bus(Model::Cgb, &rom);
    let vram = bus.ppu.vram();
    assert_eq!(&vram[0x10..0x18], &[0x33, 0, 0x33, 0, 0xCC, 0, 0xCC, 0]);
}

#[test]
fn cgb_compat_boot_writes_the_dmg_map_for_ids_43_and_58() {
    // Title sums `$43` and `$58`; Nintendo licensee `$01` or `$33`
    // with "01".
    let mut new_licensee = titled_rom(b"C", 0x33);
    new_licensee[0x0144..0x0146].copy_from_slice(b"01");
    fix_checksum(&mut new_licensee);
    let mut map = [0u8; 0x400];
    for i in 0..12 {
        map[0x104 + i] = 1 + i as u8;
        map[0x124 + i] = 13 + i as u8;
    }
    map[0x110] = 0x19;
    for rom in [titled_rom(b"X", 0x01), new_licensee] {
        for model in [Model::Cgb, Model::Cgb0, Model::Agb] {
            let bus = model_bus(model, &rom);
            let vram = bus.ppu.vram();
            assert_boot_logo_tiles(vram, &alloc::format!("{model:?}"));
            assert_eq!(&vram[0x1800..0x1C00], &map[..], "{model:?}");
            assert!(vram[0x1C00..].iter().all(|&b| b == 0), "{model:?}");
        }
    }
    // Same sums without the Nintendo licensee, another sum, or a CGB
    // cartridge: no map.
    let mut cgb_x = titled_rom(b"X", 0x01);
    cgb_x[0x0143] = 0x80;
    fix_checksum(&mut cgb_x);
    for rom in [titled_rom(b"X", 0x00), titled_rom(b"Y", 0x01), cgb_x] {
        let bus = model_bus(Model::Cgb, &rom);
        assert!(bus.ppu.vram()[0x1800..].iter().all(|&b| b == 0));
    }
}

/// The M-cycle, counted from `$0100`'s fetch (1), in which a read of
/// IF first sees the next VBlank, IF cleared at `$0100`.
fn first_vblank_read(rom: &[u8], buttons: u8) -> u32 {
    let cart = Cartridge::from_rom(rom).unwrap();
    let mut bus = GbBus::with_model_and_boot_buttons(cart, Model::Cgb, buttons);
    bus.write(0xFF0F, 0);
    (1..=17556)
        .find(|_| {
            bus.tick(1);
            bus.read(0xFF0F) & 1 != 0
        })
        .unwrap()
}

#[test]
fn cgb_boot_last_vblank_poll_phase() {
    use crate::buttons::{A, RIGHT, START, UP};
    // The boot ROM's last `WaitVBlank` reads IF every 6 M-cycles; the
    // read that sees the flag is `tail` M-cycles before `$0100`'s
    // fetch, so `17557 - tail` M-cycles after it one frame on. That
    // read must see the flag and the one 6 earlier must not; how
    // late it is tells how far the phase can move.
    let late = |rom: &[u8], buttons, tail: u32| {
        let read = 17557 - tail;
        let first = first_vblank_read(rom, buttons);
        assert!(first <= read && read - first < 6, "{first} {read}");
        read - first
    };
    // CGB mode: 36 M-cycles of tail, 5 late (the latest possible).
    let mut cgb = rom_image(0, 0, 0);
    cgb[0x0143] = 0x80;
    fix_checksum(&mut cgb);
    assert_eq!(late(&cgb, 0, 36), 5);
    // Compatibility mode, triplet 28: `36 + 281 + 8 * 28 = 541`
    // M-cycles from the read, which comes 2 M-cycles earlier in the
    // phase: 3 late. A poll one M-cycle later (a button combination)
    // still misses the flag 5 M-cycles before; one 3 later (a held
    // mask that matches no combination) would see it with no delay
    // in this model, a case the hardware values leave open.
    let rom = mooneye_rom();
    assert_eq!(late(&rom, 0, 541), 3);
    // Up (triplet 18) and Right + A (triplet 28): one M-cycle later in
    // the phase, 4 late.
    assert_eq!(late(&rom, UP, 36 + 281 + 8 * 18), 4);
    assert_eq!(late(&rom, RIGHT | A, 541), 4);
    assert_eq!(late(&rom, START, 541), 3);
}
