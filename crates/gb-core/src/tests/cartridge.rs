use alloc::vec;

use super::{fix_checksum, rom_image};
use crate::mbc::{CLOCK_HZ, Rtc};
use crate::*;

// ---- Header ----

#[test]
fn parses_header_fields() {
    let mut rom = rom_image(0x03, 2, 3);
    rom[0x0143] = 0x80;
    rom[0x0146] = 0x03;
    fix_checksum(&mut rom);
    let h = Header::parse(&rom).unwrap();
    assert_eq!(h.title(), b"TEST");
    assert_eq!(h.cgb, CgbSupport::CgbCompatible);
    assert!(h.sgb);
    assert_eq!(h.cart_type.mbc, MbcKind::Mbc1);
    assert!(h.cart_type.ram && h.cart_type.battery && !h.cart_type.rtc);
    assert_eq!(h.rom_size, 128 * 1024);
    assert_eq!(h.ram_size, 32 * 1024);
    assert!(h.checksum_ok());
}

#[test]
fn cgb_flag_values() {
    for (flag, want) in [
        (0x00, CgbSupport::DmgOnly),
        (0x80, CgbSupport::CgbCompatible),
        (0xC0, CgbSupport::CgbOnly),
        (0x42, CgbSupport::DmgOnly),
    ] {
        let mut rom = rom_image(0, 0, 0);
        rom[0x0143] = flag;
        assert_eq!(Header::parse(&rom).unwrap().cgb, want, "flag {flag:02X}");
    }
}

#[test]
fn dmg_title_uses_16_bytes_cgb_title_15() {
    let mut rom = rom_image(0, 0, 0);
    rom[0x0134..0x0144].copy_from_slice(b"ABCDEFGHIJKLMNOP");
    assert_eq!(Header::parse(&rom).unwrap().title(), b"ABCDEFGHIJKLMNOP");
    rom[0x0143] = 0xC0;
    assert_eq!(Header::parse(&rom).unwrap().title(), b"ABCDEFGHIJKLMNO");
}

#[test]
fn detects_bad_header_checksum() {
    let mut rom = rom_image(0, 0, 0);
    rom[0x014D] ^= 0xFF;
    let h = Header::parse(&rom).unwrap();
    assert!(!h.checksum_ok());
    // Loading still works: only the boot ROM would refuse.
    assert!(Cartridge::from_rom(&rom).is_ok());
}

#[test]
fn rejects_bad_input() {
    assert_eq!(
        Header::parse(&[0; 0x14F]).unwrap_err(),
        Error::Truncated {
            expected: 0x150,
            actual: 0x14F
        }
    );
    let rom = rom_image(0x22, 0, 0);
    assert_eq!(
        Cartridge::from_rom(&rom).unwrap_err(),
        Error::UnsupportedCartType { code: 0x22 }
    );
    let mut rom = rom_image(0, 0, 0);
    rom[0x0148] = 0x52;
    assert_eq!(
        Cartridge::from_rom(&rom).unwrap_err(),
        Error::UnsupportedRomSize { code: 0x52 }
    );
    let mut rom = rom_image(0x03, 0, 0);
    rom[0x0149] = 6;
    assert_eq!(
        Cartridge::from_rom(&rom).unwrap_err(),
        Error::UnsupportedRamSize { code: 6 }
    );
    // Header says 64 KiB, file has 32 KiB.
    let mut rom = rom_image(0x01, 0, 0);
    rom[0x0148] = 1;
    assert_eq!(
        Cartridge::from_rom(&rom).unwrap_err(),
        Error::Truncated {
            expected: 64 * 1024,
            actual: 32 * 1024
        }
    );
}

#[test]
fn error_messages_render() {
    use alloc::string::ToString;
    let msg = Error::UnsupportedCartType { code: 0xFC }.to_string();
    assert!(msg.contains("$FC"), "{msg}");
}

// ---- ROM only ----

#[test]
fn rom_only_maps_32k_and_ignores_writes() {
    let mut cart = Cartridge::from_rom(&rom_image(0x00, 0, 0)).unwrap();
    assert_eq!(cart.read(0x0000), 0);
    assert_eq!(cart.read(0x4000), 1);
    cart.write(0x2000, 5);
    assert_eq!(cart.read(0x7FFF), 1);
    assert_eq!(cart.read(0xA000), 0xFF);
    cart.write(0xA000, 0x12);
    assert_eq!(cart.read(0xA000), 0xFF);
    assert!(cart.battery_ram().is_none());
}

#[test]
fn rom_ram_battery_is_always_enabled() {
    let mut cart = Cartridge::from_rom(&rom_image(0x09, 0, 2)).unwrap();
    cart.write(0xA123, 0x5A);
    assert_eq!(cart.read(0xA123), 0x5A);
    assert_eq!(cart.battery_ram().unwrap()[0x123], 0x5A);
}

// ---- MBC1 ----

#[test]
fn mbc1_bank_0_selects_bank_1() {
    let mut cart = Cartridge::from_rom(&rom_image(0x01, 2, 0)).unwrap();
    assert_eq!(cart.read(0x4000), 1);
    cart.write(0x2000, 0x00);
    assert_eq!(cart.read(0x4000), 1);
    cart.write(0x2000, 0x05);
    assert_eq!(cart.read(0x4000), 5);
    cart.write(0x3FFF, 0x07);
    assert_eq!(cart.read(0x7FFF), 7);
}

#[test]
fn mbc1_zero_check_uses_five_bits_before_masking() {
    // 256 KiB = 16 banks: writing $10 is not zero, wraps to bank 0.
    let mut cart = Cartridge::from_rom(&rom_image(0x01, 3, 0)).unwrap();
    cart.write(0x2000, 0x10);
    assert_eq!(cart.read(0x4000), 0);
    // $20 has zero low 5 bits: becomes 1.
    cart.write(0x2000, 0x20);
    assert_eq!(cart.read(0x4000), 1);
}

#[test]
fn mbc1_upper_bits_and_mode_1() {
    // 2 MiB = 128 banks.
    let mut cart = Cartridge::from_rom(&rom_image(0x01, 6, 0)).unwrap();
    cart.write(0x4000, 0x02);
    cart.write(0x2000, 0x00);
    assert_eq!(cart.read(0x4000), 0x41);
    // Mode 0: bank 0 area stays bank 0.
    assert_eq!(cart.read(0x0000), 0x00);
    cart.write(0x6000, 0x01);
    assert_eq!(cart.read(0x0000), 0x40);
    assert_eq!(cart.mbc().rom_bank(), 0x41);
}

#[test]
fn mbc1_ram_enable_and_banking() {
    let mut cart = Cartridge::from_rom(&rom_image(0x03, 0, 3)).unwrap();
    assert_eq!(cart.read(0xA000), 0xFF, "disabled at power on");
    cart.write(0xA000, 0x11);
    cart.write(0x0000, 0x0A);
    cart.write(0xA000, 0x11);
    // Mode 0: BANK2 ignored for RAM.
    cart.write(0x4000, 0x02);
    assert_eq!(cart.read(0xA000), 0x11);
    cart.write(0x6000, 0x01);
    assert_eq!(cart.read(0xA000), 0x00);
    cart.write(0xA000, 0x22);
    assert_eq!(cart.ram()[2 * 0x2000], 0x22);
    // Any low nibble $A enables; anything else disables.
    cart.write(0x1FFF, 0xFA);
    assert_eq!(cart.read(0xA000), 0x22);
    cart.write(0x0000, 0x00);
    assert_eq!(cart.read(0xA000), 0xFF);
}

#[test]
fn mbc1_multicart_detection_and_wiring() {
    let mut rom = rom_image(0x01, 5, 0);
    assert!(!crate::mbc::is_mbc1_multicart(&rom));
    rom[0x4_0104..0x4_0134].copy_from_slice(&crate::mbc::NINTENDO_LOGO);
    assert!(crate::mbc::is_mbc1_multicart(&rom));
    let mut cart = Cartridge::from_rom(&rom).unwrap();
    // BANK2 = 1 selects game 1 (bank $10); BANK1 uses 4 bits.
    cart.write(0x4000, 0x01);
    cart.write(0x2000, 0x12);
    assert_eq!(cart.read(0x4000), 0x12);
    cart.write(0x6000, 0x01);
    assert_eq!(cart.read(0x0000), 0x10);
}

// ---- MBC2 ----

#[test]
fn mbc2_register_select_by_address_bit_8() {
    let mut cart = Cartridge::from_rom(&rom_image(0x06, 3, 0)).unwrap();
    cart.write(0x2100, 0x03);
    assert_eq!(cart.read(0x4000), 3);
    cart.write(0x0100, 0x00);
    assert_eq!(cart.read(0x4000), 1, "bank 0 -> 1");
    // Bit 8 clear: RAM enable, not a bank write.
    cart.write(0x2000, 0x0A);
    assert_eq!(cart.read(0x4000), 1);
    assert_eq!(cart.read(0xA000), 0xF0, "upper nibble reads 1");
}

#[test]
fn mbc2_ram_is_512_nibbles_mirrored() {
    let mut cart = Cartridge::from_rom(&rom_image(0x06, 1, 0)).unwrap();
    assert_eq!(cart.ram().len(), 512);
    cart.write(0x0000, 0x0A);
    cart.write(0xA005, 0xAB);
    assert_eq!(cart.read(0xA005), 0xFB);
    assert_eq!(cart.read(0xA205), 0xFB, "mirrored every 512 bytes");
    assert_eq!(cart.read(0xBE05), 0xFB);
    assert_eq!(cart.battery_ram().unwrap()[5], 0x0B);
}

// ---- MBC3 ----

#[test]
fn mbc3_rom_and_ram_banks() {
    let mut cart = Cartridge::from_rom(&rom_image(0x13, 6, 3)).unwrap();
    cart.write(0x2000, 0x00);
    assert_eq!(cart.read(0x4000), 1);
    cart.write(0x2000, 0x7F);
    assert_eq!(cart.read(0x4000), 0x7F);
    cart.write(0x0000, 0x0A);
    for bank in 0..4u8 {
        cart.write(0x4000, bank);
        cart.write(0xA000, 0x30 + bank);
    }
    for bank in 0..4u8 {
        cart.write(0x4000, bank);
        assert_eq!(cart.read(0xA000), 0x30 + bank);
    }
}

fn mbc3_rtc_cart() -> Cartridge {
    let mut cart = Cartridge::from_rom(&rom_image(0x10, 1, 3)).unwrap();
    cart.write(0x0000, 0x0A);
    cart
}

fn latch(cart: &mut Cartridge) {
    cart.write(0x6000, 0x00);
    cart.write(0x6000, 0x01);
}

fn read_rtc(cart: &mut Cartridge, reg: u8) -> u8 {
    cart.write(0x4000, reg);
    cart.read(0xA000)
}

#[test]
fn mbc3_rtc_counts_from_ticks_and_latches() {
    let mut cart = mbc3_rtc_cart();
    cart.tick(CLOCK_HZ * 61);
    assert_eq!(read_rtc(&mut cart, 0x08), 0, "not latched yet");
    latch(&mut cart);
    assert_eq!(read_rtc(&mut cart, 0x08), 1);
    assert_eq!(read_rtc(&mut cart, 0x09), 1);
    // The latch holds while the clock runs on.
    cart.tick(CLOCK_HZ);
    assert_eq!(read_rtc(&mut cart, 0x08), 1);
    // Writing $01 again without $00 first does not latch.
    cart.write(0x6000, 0x01);
    assert_eq!(read_rtc(&mut cart, 0x08), 1);
    latch(&mut cart);
    assert_eq!(read_rtc(&mut cart, 0x08), 2);
}

#[test]
fn mbc3_rtc_day_carry_and_halt() {
    let mut cart = mbc3_rtc_cart();
    // 511 days, 23:59:59, then one second.
    cart.write(0x4000, 0x08);
    cart.write(0xA000, 59);
    cart.write(0x4000, 0x09);
    cart.write(0xA000, 59);
    cart.write(0x4000, 0x0A);
    cart.write(0xA000, 23);
    cart.write(0x4000, 0x0B);
    cart.write(0xA000, 0xFF);
    cart.write(0x4000, 0x0C);
    cart.write(0xA000, 0x01);
    cart.tick(CLOCK_HZ);
    latch(&mut cart);
    assert_eq!(read_rtc(&mut cart, 0x0B), 0);
    assert_eq!(
        read_rtc(&mut cart, 0x0C),
        0x80,
        "day carry, day bit 8 clear"
    );
    // Halt stops the clock.
    cart.write(0x4000, 0x0C);
    cart.write(0xA000, 0x40);
    cart.tick(CLOCK_HZ * 5);
    latch(&mut cart);
    assert_eq!(read_rtc(&mut cart, 0x08), 0);
    assert_eq!(read_rtc(&mut cart, 0x0C), 0x40);
}

#[test]
fn rtc_out_of_range_seconds_wrap_without_carry() {
    let mut rtc = Rtc {
        seconds: 63,
        ..Rtc::default()
    };
    rtc.advance_second();
    assert_eq!((rtc.seconds, rtc.minutes), (0, 0));
}

#[test]
fn mbc3_rtc_state_is_readable_for_saves() {
    let mut cart = mbc3_rtc_cart();
    cart.tick(CLOCK_HZ * 3 + CLOCK_HZ / 2);
    assert_eq!(cart.mbc().rtc().unwrap().seconds, 3);
    let plain = Cartridge::from_rom(&rom_image(0x01, 1, 0)).unwrap();
    assert!(plain.mbc().rtc().is_none());
}

// ---- RTC .sav footer ----

const T0: u64 = 1_700_000_000;

/// Little-endian `u32` word `i` of a footer.
fn footer_word(f: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([f[4 * i], f[4 * i + 1], f[4 * i + 2], f[4 * i + 3]])
}

/// A footer with live clock `live` (S, M, H, DL, DH), latched all zero.
fn footer(live: [u32; 5], saved: u64) -> [u8; 48] {
    let mut f = [0u8; 48];
    for (i, v) in live.iter().enumerate() {
        f[4 * i..4 * i + 4].copy_from_slice(&v.to_le_bytes());
    }
    f[40..].copy_from_slice(&saved.to_le_bytes());
    f
}

fn live_words(gb: &GameBoy, now: u64) -> [u32; 5] {
    let f = gb.rtc_footer(now).unwrap();
    core::array::from_fn(|i| footer_word(&f, i))
}

#[test]
fn rtc_footer_round_trips_live_latched_and_time() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    assert!(gb.has_rtc());
    // Live 1d 02:03:04 with day bit 8 set, latched 00:00:09.
    let mut f = footer([4, 3, 2, 1, 0x01], T0);
    f[20..24].copy_from_slice(&9u32.to_le_bytes());
    gb.load_rtc_footer(&f, T0).unwrap();
    assert_eq!(gb.rtc_footer(T0).unwrap(), f);
    let mut other = GameBoy::new(&rom_image(0x0F, 1, 0)).unwrap();
    assert!(other.has_rtc());
    other
        .load_rtc_footer(&gb.rtc_footer(T0 + 5).unwrap(), T0 + 5)
        .unwrap();
    assert_eq!(other.rtc_footer(T0 + 5), gb.rtc_footer(T0 + 5));
    // The CPU reads the latched copy.
    let mut cart = mbc3_rtc_cart();
    cart.load_rtc_footer(&f, T0).unwrap();
    assert_eq!(read_rtc(&mut cart, 0x08), 9);
    latch(&mut cart);
    assert_eq!(read_rtc(&mut cart, 0x08), 4);
    assert_eq!(read_rtc(&mut cart, 0x0C), 0x01);
}

#[test]
fn rtc_footer_advances_by_host_time_with_carries() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    // 0d 23:59:58 + 3 s -> 1d 00:00:01.
    gb.load_rtc_footer(&footer([58, 59, 23, 0, 0], T0), T0 + 3)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [1, 0, 0, 1, 0]);
    // 255d 23:00:00 + 1 h 1 min 1 s -> day 256 (DH bit 0).
    gb.load_rtc_footer(&footer([0, 0, 23, 255, 0], T0), T0 + 3661)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [1, 1, 0, 0, 0x01]);
    // 511d 23:59:59 + 2 s -> day 0 with the carry flag (DH bit 7).
    gb.load_rtc_footer(&footer([59, 59, 23, 255, 0x01], T0), T0 + 2)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [1, 0, 0, 0, 0x80]);
    // Ten years away: wraps, carry set, time of day still exact.
    let gap = 3650 * 86_400 + 7;
    gb.load_rtc_footer(&footer([0, 0, 0, 0, 0], T0), T0 + gap)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [7, 0, 0, 66, 0x80]);
    // A save from the future does not run the clock backwards.
    gb.load_rtc_footer(&footer([5, 0, 0, 0, 0], T0), T0 - 100)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [5, 0, 0, 0, 0]);
}

#[test]
fn rtc_advance_seconds_matches_single_steps() {
    // Out-of-range counters wrap without carry before the fast path.
    for start in [
        Rtc {
            seconds: 62,
            minutes: 59,
            hours: 23,
            days: 0x1FF,
            ..Rtc::default()
        },
        Rtc {
            minutes: 61,
            hours: 31,
            ..Rtc::default()
        },
        Rtc {
            seconds: 30,
            minutes: 30,
            hours: 12,
            days: 7,
            ..Rtc::default()
        },
    ] {
        for n in [1u64, 59, 61, 3600, 86_399, 90_000, 100_000] {
            let mut fast = start;
            fast.advance_seconds(n);
            let mut slow = start;
            for _ in 0..n {
                slow.advance_second();
            }
            assert_eq!(fast, slow, "{start:?} + {n}");
        }
    }
}

#[test]
fn rtc_footer_halted_clock_does_not_advance() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    gb.load_rtc_footer(&footer([10, 20, 3, 4, 0x40], T0), T0 + 86_400)
        .unwrap();
    assert_eq!(live_words(&gb, T0), [10, 20, 3, 4, 0x40]);
}

#[test]
fn reset_keeps_the_rtc_running() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    let cart = &mut gb.bus.cartridge;
    cart.write(0x0000, 0x0A);
    // Live clock 4 days 03:20:10 with the day carry set; latch it,
    // then run 2.25 s so live and latched differ and a second is part
    // way through.
    for (reg, value) in [(0x08, 10), (0x09, 20), (0x0A, 3), (0x0B, 4), (0x0C, 0x80)] {
        cart.write(0x4000, reg);
        cart.write(0xA000, value);
    }
    latch(cart);
    cart.tick(CLOCK_HZ * 2 + CLOCK_HZ / 4);
    let (live, latched) = (cart.mbc().rtc(), cart.mbc().rtc_latched());
    assert_eq!(live.unwrap().seconds, 12);
    assert_eq!(cart.mbc().rtc_phase(), CLOCK_HZ / 4);

    gb.reset();
    let cart = &mut gb.bus.cartridge;
    assert_eq!(cart.mbc().rtc(), live);
    assert_eq!(cart.mbc().rtc_latched(), latched);
    assert_eq!(cart.mbc().rtc_phase(), CLOCK_HZ / 4);
    assert!(cart.mbc().rtc().unwrap().carry);
    // Banking and RAM enable start over; the clock keeps the phase.
    assert_eq!(cart.read(0xA000), 0xFF);
    cart.tick(CLOCK_HZ * 3 / 4 - 1);
    assert_eq!(cart.mbc().rtc().unwrap().seconds, 12);
    cart.tick(1);
    assert_eq!(cart.mbc().rtc().unwrap().seconds, 13);

    // A halted clock stays halted across the reset.
    cart.write(0x0000, 0x0A);
    cart.write(0x4000, 0x0C);
    cart.write(0xA000, 0x40);
    gb.reset();
    let cart = &mut gb.bus.cartridge;
    assert!(cart.mbc().rtc().unwrap().halt);
    cart.tick(CLOCK_HZ * 5);
    assert_eq!(cart.mbc().rtc().unwrap().seconds, 13);
}

#[test]
fn reset_leaves_boards_without_a_clock_alone() {
    let mut gb = GameBoy::new(&rom_image(0x03, 1, 3)).unwrap();
    gb.reset();
    assert!(gb.bus.cartridge.mbc().rtc().is_none());
    assert_eq!(gb.bus.cartridge.mbc().rtc_phase(), 0);
}

#[test]
fn rtc_footer_accepts_32_bit_timestamp_variant() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    let f = footer([0, 0, 0, 0, 0], T0);
    let mut short = [0u8; 44];
    short[..40].copy_from_slice(&f[..40]);
    short[40..].copy_from_slice(&(T0 as u32).to_le_bytes());
    gb.load_rtc_footer(&short, T0 + 125).unwrap();
    assert_eq!(live_words(&gb, T0), [5, 2, 0, 0, 0]);
    // Saving always writes the 48-byte form.
    assert_eq!(&gb.rtc_footer(T0).unwrap()[40..], &T0.to_le_bytes());
}

#[test]
fn rtc_footer_rejects_bad_lengths_and_carts_without_clock() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    let before = gb.rtc_footer(T0);
    for len in [0, 40, 43, 45, 47, 49, 96] {
        assert_eq!(
            gb.load_rtc_footer(&vec![0x11; len], T0),
            Err(Error::RtcFooterSize { actual: len })
        );
    }
    assert_eq!(gb.rtc_footer(T0), before, "unchanged after errors");
    // MBC3 without a clock ($13), and MBC1.
    for cart_type in [0x13, 0x03] {
        let mut plain = GameBoy::new(&rom_image(cart_type, 1, 3)).unwrap();
        assert!(!plain.has_rtc());
        assert_eq!(plain.rtc_footer(T0), None);
        assert_eq!(plain.load_rtc_footer(&[0; 48], T0), Err(Error::NoRtc));
    }
}

// ---- MBC5 ----

#[test]
fn mbc5_bank_0_allowed_and_9_bit_bank() {
    // 8 MiB = 512 banks.
    let mut cart = Cartridge::from_rom(&rom_image(0x19, 8, 0)).unwrap();
    assert_eq!(cart.read(0x4000), 1);
    cart.write(0x2000, 0x00);
    assert_eq!(cart.read(0x4000), 0, "bank 0 maps at $4000");
    cart.write(0x2000, 0x05);
    cart.write(0x3000, 0x01);
    assert_eq!(cart.mbc().rom_bank(), 0x105);
    assert_eq!(cart.read(0x4000), 0x05, "bank $105, low byte fill");
    cart.write(0x3000, 0x00);
    assert_eq!(cart.mbc().rom_bank(), 0x005);
}

#[test]
fn mbc5_ram_banks_and_strict_enable() {
    let mut cart = Cartridge::from_rom(&rom_image(0x1B, 1, 4)).unwrap();
    cart.write(0x0000, 0x1A);
    cart.write(0xA000, 0x77);
    assert_eq!(cart.read(0xA000), 0xFF, "$1A does not enable MBC5 RAM");
    cart.write(0x0000, 0x0A);
    cart.write(0x4000, 0x0F);
    cart.write(0xA000, 0x77);
    assert_eq!(cart.ram()[15 * 0x2000], 0x77);
    assert!(!cart.rumble());
}

#[test]
fn mbc5_rumble_bit_is_not_a_ram_bank_bit() {
    let mut cart = Cartridge::from_rom(&rom_image(0x1E, 1, 3)).unwrap();
    cart.write(0x0000, 0x0A);
    cart.write(0x4000, 0x09);
    assert!(cart.rumble());
    cart.write(0xA000, 0x44);
    assert_eq!(cart.ram()[0x2000], 0x44, "bank 1, rumble bit ignored");
    cart.write(0x4000, 0x01);
    assert!(!cart.rumble());
}

// ---- Battery RAM ----

#[test]
fn battery_ram_round_trip_and_size_check() {
    let mut cart = Cartridge::from_rom(&rom_image(0x03, 0, 2)).unwrap();
    let mut save = vec![0u8; 8 * 1024];
    save[7] = 0x99;
    assert_eq!(
        cart.load_battery_ram(&save[..10]).unwrap_err(),
        Error::SaveSize {
            expected: 8 * 1024,
            actual: 10
        }
    );
    cart.load_battery_ram(&save).unwrap();
    cart.write(0x0000, 0x0A);
    assert_eq!(cart.read(0xA007), 0x99);

    let mut no_battery = Cartridge::from_rom(&rom_image(0x02, 0, 2)).unwrap();
    assert!(no_battery.battery_ram().is_none());
    assert_eq!(
        no_battery.load_battery_ram(&save).unwrap_err(),
        Error::NoBatteryRam
    );
}

fn rtc_state(gb: &GameBoy) -> (Rtc, u32) {
    let mbc = gb.bus.cartridge.mbc();
    (mbc.rtc().unwrap(), mbc.rtc_phase())
}

#[test]
fn advance_rtc_carries_half_seconds() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    gb.bus.cartridge.tick(CLOCK_HZ / 8);
    gb.advance_rtc(1_500_000);
    let (rtc, phase) = rtc_state(&gb);
    assert_eq!((rtc.seconds, phase), (1, CLOCK_HZ / 8 + CLOCK_HZ / 2));
    gb.advance_rtc(1_500_000);
    let (rtc, phase) = rtc_state(&gb);
    assert_eq!((rtc.seconds, phase), (3, CLOCK_HZ / 8));
}

#[test]
fn advance_rtc_phase_carries_into_seconds() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    gb.bus.cartridge.tick(CLOCK_HZ - 1);
    // 1 us = 4.19 cycles -> 4 cycles: one cycle wraps the second.
    gb.advance_rtc(1);
    let (rtc, phase) = rtc_state(&gb);
    assert_eq!((rtc.seconds, phase), (1, 3));
}

#[test]
fn advance_rtc_accumulates_999_999_us_steps() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    // 999_999 us = 4_194_299.8 cycles -> 4_194_299 per call.
    let per_call = CLOCK_HZ - 5;
    let mut total = 0u64;
    for _ in 0..1000 {
        gb.advance_rtc(999_999);
        total += u64::from(per_call);
    }
    let (rtc, phase) = rtc_state(&gb);
    let secs = total / u64::from(CLOCK_HZ);
    assert_eq!((secs, phase), (999, CLOCK_HZ - 5000));
    assert_eq!(u64::from(rtc.minutes) * 60 + u64::from(rtc.seconds), secs);
    assert_eq!(u64::from(phase), total % u64::from(CLOCK_HZ));
}

#[test]
fn advance_rtc_halted_clock_does_not_move() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    let cart = &mut gb.bus.cartridge;
    cart.tick(CLOCK_HZ / 4);
    cart.write(0x0000, 0x0A);
    cart.write(0x4000, 0x0C);
    cart.write(0xA000, 0x40);
    let before = rtc_state(&gb);
    gb.advance_rtc(10_000_000);
    gb.advance_rtc(u64::MAX);
    assert_eq!(rtc_state(&gb), before);
}

#[test]
fn advance_rtc_without_a_clock_is_a_no_op() {
    // MBC3 board with RAM and battery but no timer (`$13`).
    let mut gb = GameBoy::new(&rom_image(0x13, 1, 3)).unwrap();
    let before = gb.bus.cartridge.mbc().rtc();
    gb.advance_rtc(5_000_000);
    assert_eq!(gb.bus.cartridge.mbc().rtc(), before);
    assert_eq!(gb.bus.cartridge.mbc().rtc_phase(), 0);
    let mut gb = GameBoy::new(&rom_image(0x03, 1, 3)).unwrap();
    gb.advance_rtc(u64::MAX);
    assert!(gb.bus.cartridge.mbc().rtc().is_none());
}

#[test]
fn advance_rtc_ten_year_gap_matches_advance_seconds() {
    let mut gb = GameBoy::new(&rom_image(0x10, 1, 3)).unwrap();
    gb.bus.cartridge.tick(CLOCK_HZ / 2);
    let secs = 10 * 365 * 86_400 + 12_345;
    let mut expected = rtc_state(&gb).0;
    expected.advance_seconds(secs);
    gb.advance_rtc(secs * 1_000_000);
    assert_eq!(rtc_state(&gb), (expected, CLOCK_HZ / 2));
    assert!(expected.carry);
    // The largest input stays in range and does not panic.
    gb.advance_rtc(u64::MAX);
    let mut expected2 = expected;
    expected2.advance_seconds(u64::MAX / 1_000_000);
    let ticks = (u64::MAX % 1_000_000) * u64::from(CLOCK_HZ) / 1_000_000;
    let phase = CLOCK_HZ / 2 + ticks as u32;
    if phase >= CLOCK_HZ {
        expected2.advance_seconds(1);
    }
    assert_eq!(rtc_state(&gb), (expected2, phase % CLOCK_HZ));
}
