use alloc::vec;
use alloc::vec::Vec;

use retro_state::StateError;

use super::*;

const SAVE_BASE: u32 = 0x0E00_0000;

// ---- EEPROM helpers ---------------------------------------------------

/// Sends `bits` low bits of `value`, MSB first, one per halfword.
fn send_bits(save: &mut Save, value: u64, bits: u32) {
    for i in (0..bits).rev() {
        save.eeprom_write16(((value >> i) & 1) as u16);
    }
}

/// Full write request: `1 0`, address, 64 data bits, stop bit.
fn eeprom_write(save: &mut Save, addr_bits: u32, addr: u16, data: u64) {
    send_bits(save, 0b10, 2);
    send_bits(save, u64::from(addr), addr_bits);
    send_bits(save, data, 64);
    send_bits(save, 0, 1);
}

/// Read request then the 68-bit read-out; checks the 4 junk bits.
fn eeprom_read(save: &mut Save, addr_bits: u32, addr: u16) -> u64 {
    send_bits(save, 0b11, 2);
    send_bits(save, u64::from(addr), addr_bits);
    send_bits(save, 0, 1);
    for _ in 0..4 {
        assert_eq!(save.eeprom_read16(), 0, "junk bits read as 0");
    }
    let mut v = 0u64;
    for _ in 0..64 {
        v = (v << 1) | u64::from(save.eeprom_read16() & 1);
    }
    v
}

#[test]
fn eeprom_512_write_then_read() {
    let mut s = Save::new(SaveType::Eeprom512B);
    assert_eq!(eeprom_read(&mut s, 6, 5), u64::MAX, "fresh EEPROM is 0xFF");
    eeprom_write(&mut s, 6, 5, 0x0123_4567_89AB_CDEF);
    assert!(s.dirty());
    assert_eq!(s.eeprom_read16(), 1, "ready after write");
    assert_eq!(eeprom_read(&mut s, 6, 5), 0x0123_4567_89AB_CDEF);
    assert_eq!(eeprom_read(&mut s, 6, 4), u64::MAX);
    assert_eq!(
        &s.data()[40..48],
        &[0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF]
    );
    assert_eq!(s.eeprom_read16(), 1, "ready after read-out");
}

#[test]
fn eeprom_8k_uses_14_bit_addresses_low_10_bits() {
    let mut s = Save::new(SaveType::Eeprom8K);
    eeprom_write(&mut s, 14, 0x3FF, 0xDEAD_BEEF_0000_0001);
    assert_eq!(eeprom_read(&mut s, 14, 0x3FF), 0xDEAD_BEEF_0000_0001);
    assert_eq!(
        &s.data()[0x1FF8..0x2000],
        &0xDEAD_BEEF_0000_0001u64.to_be_bytes()
    );
    // The top 4 address bits are ignored.
    assert_eq!(
        eeprom_read(&mut s, 14, 0x3C00 | 0x3FF),
        0xDEAD_BEEF_0000_0001
    );
    eeprom_write(&mut s, 14, 0x0002, 42);
    assert_eq!(eeprom_read(&mut s, 14, 2), 42);
}

#[test]
fn eeprom_leading_zero_bits_are_ignored() {
    let mut s = Save::new(SaveType::Eeprom512B);
    send_bits(&mut s, 0, 3);
    eeprom_write(&mut s, 6, 1, 7);
    assert_eq!(eeprom_read(&mut s, 6, 1), 7);
}

#[test]
fn eeprom_new_request_aborts_read_out() {
    let mut s = Save::new(SaveType::Eeprom512B);
    eeprom_write(&mut s, 6, 0, 0x8000_0000_0000_0000);
    send_bits(&mut s, 0b11, 2);
    send_bits(&mut s, 0, 6);
    send_bits(&mut s, 0, 1);
    s.eeprom_read16();
    eeprom_write(&mut s, 6, 1, 1);
    assert_eq!(s.eeprom_read16(), 1);
}

#[test]
fn eeprom_size_hint_512() {
    for len in [9, 73] {
        let mut s = Save::new(SaveType::EepromUnknownSize);
        s.eeprom_dma_hint(len);
        assert_eq!(s.save_type(), SaveType::Eeprom512B);
        assert_eq!(s.data().len(), 512);
        eeprom_write(&mut s, 6, 63, 9);
        assert_eq!(eeprom_read(&mut s, 6, 63), 9);
    }
}

#[test]
fn eeprom_size_hint_8k_and_default() {
    for len in [17, 81] {
        let mut s = Save::new(SaveType::EepromUnknownSize);
        s.eeprom_dma_hint(len);
        assert_eq!(s.save_type(), SaveType::Eeprom8K);
    }
    // Unrelated lengths are ignored; without a hint 8 KiB is assumed.
    let mut s = Save::new(SaveType::EepromUnknownSize);
    s.eeprom_dma_hint(68);
    s.eeprom_dma_hint(0);
    assert_eq!(s.save_type(), SaveType::EepromUnknownSize);
    eeprom_write(&mut s, 14, 100, 5);
    assert_eq!(s.save_type(), SaveType::Eeprom8K);
    assert_eq!(eeprom_read(&mut s, 14, 100), 5);
    // Known sizes ignore hints.
    s.eeprom_dma_hint(9);
    assert_eq!(s.save_type(), SaveType::Eeprom8K);
}

#[test]
fn eeprom_address_rule() {
    let small = 8 * 1024 * 1024;
    let big = 32 * 1024 * 1024;
    assert!(is_eeprom_addr(0x0D00_0000, small));
    assert!(is_eeprom_addr(0x0DFF_FFFE, small));
    assert!(!is_eeprom_addr(0x0CFF_FFFF, small));
    assert!(!is_eeprom_addr(0x0D00_0000, big));
    assert!(!is_eeprom_addr(0x0DFF_FEFF, big));
    assert!(is_eeprom_addr(0x0DFF_FF00, big));
    assert!(is_eeprom_addr(0x0DFF_FFFF, big));
    assert!(!is_eeprom_addr(0x0E00_0000, big));
}

#[test]
fn eeprom_ignored_by_other_chips() {
    for kind in [SaveType::None, SaveType::Sram32K, SaveType::Flash64K] {
        let mut s = Save::new(kind);
        s.eeprom_write16(1);
        assert_eq!(s.eeprom_read16(), 0);
        assert!(!s.dirty());
    }
}

// ---- Flash ------------------------------------------------------------

fn flash_cmd(s: &mut Save, cmd: u8) {
    s.write8(SAVE_BASE + 0x5555, 0xAA);
    s.write8(SAVE_BASE + 0x2AAA, 0x55);
    s.write8(SAVE_BASE + 0x5555, cmd);
}

fn flash_program(s: &mut Save, off: u32, v: u8) {
    flash_cmd(s, 0xA0);
    s.write8(SAVE_BASE + off, v);
}

#[test]
fn flash_id_mode_per_chip() {
    let cases = [
        (SaveType::Flash64K, None, 0x32, 0x1B),
        (SaveType::Flash128K, None, 0x62, 0x13),
        (
            SaveType::Flash128K,
            Some(FlashId::MACRONIX_128K),
            0xC2,
            0x09,
        ),
        (SaveType::Flash64K, Some(FlashId::SST_64K), 0xBF, 0xD4),
    ];
    for (kind, id, mfr, dev) in cases {
        let mut s = Save::new(kind);
        if let Some(id) = id {
            s.set_flash_id(id);
        }
        flash_program(&mut s, 0, 0x11);
        flash_cmd(&mut s, 0x90);
        assert_eq!(s.read8(SAVE_BASE), mfr);
        assert_eq!(s.read8(SAVE_BASE + 1), dev);
        flash_cmd(&mut s, 0xF0);
        assert_eq!(s.read8(SAVE_BASE), 0x11, "data again after exit");
        // Plain 0xF0 also exits ID mode.
        flash_cmd(&mut s, 0x90);
        s.write8(SAVE_BASE + 0x5555, 0xF0);
        assert_eq!(s.read8(SAVE_BASE), 0x11);
    }
}

#[test]
fn flash_program_needs_unlock() {
    let mut s = Save::new(SaveType::Flash64K);
    s.write8(SAVE_BASE + 0x1234, 0x42);
    assert_eq!(s.read8(SAVE_BASE + 0x1234), 0xFF, "plain writes ignored");
    assert!(!s.dirty());
    flash_program(&mut s, 0x1234, 0x42);
    assert_eq!(s.read8(SAVE_BASE + 0x1234), 0x42);
    assert!(s.dirty());
    // A wrong unlock sequence does nothing.
    s.write8(SAVE_BASE + 0x5555, 0xAA);
    s.write8(SAVE_BASE + 0x2AAB, 0x55);
    s.write8(SAVE_BASE + 0x5555, 0xA0);
    s.write8(SAVE_BASE + 0x10, 0x99);
    assert_eq!(s.read8(SAVE_BASE + 0x10), 0xFF);
    // Mirrored over the region (low 16 bits decoded).
    assert_eq!(s.read8(0x0F00_1234), 0x42);
}

#[test]
fn flash_sector_and_chip_erase() {
    let mut s = Save::new(SaveType::Flash64K);
    flash_program(&mut s, 0x1000, 1);
    flash_program(&mut s, 0x1FFF, 2);
    flash_program(&mut s, 0x2000, 3);
    flash_cmd(&mut s, 0x80);
    s.write8(SAVE_BASE + 0x5555, 0xAA);
    s.write8(SAVE_BASE + 0x2AAA, 0x55);
    s.write8(SAVE_BASE + 0x1000, 0x30);
    assert_eq!(s.read8(SAVE_BASE + 0x1000), 0xFF);
    assert_eq!(s.read8(SAVE_BASE + 0x1FFF), 0xFF);
    assert_eq!(s.read8(SAVE_BASE + 0x2000), 3, "next sector untouched");

    // 0x30 without the 0x80 arm does not erase.
    s.write8(SAVE_BASE + 0x5555, 0xAA);
    s.write8(SAVE_BASE + 0x2AAA, 0x55);
    s.write8(SAVE_BASE + 0x2000, 0x30);
    assert_eq!(s.read8(SAVE_BASE + 0x2000), 3);

    flash_cmd(&mut s, 0x80);
    flash_cmd(&mut s, 0x10);
    assert!(s.data().iter().all(|&b| b == 0xFF));
}

#[test]
fn flash_128k_bank_switch() {
    let mut s = Save::new(SaveType::Flash128K);
    flash_program(&mut s, 0x10, 0xA1);
    flash_cmd(&mut s, 0xB0);
    s.write8(SAVE_BASE, 1);
    assert_eq!(s.read8(SAVE_BASE + 0x10), 0xFF);
    flash_program(&mut s, 0x10, 0xB2);
    assert_eq!(s.data()[0x1_0010], 0xB2);
    // Sector erase stays inside the selected bank.
    flash_cmd(&mut s, 0x80);
    s.write8(SAVE_BASE + 0x5555, 0xAA);
    s.write8(SAVE_BASE + 0x2AAA, 0x55);
    s.write8(SAVE_BASE, 0x30);
    assert_eq!(s.data()[0x1_0010], 0xFF);
    assert_eq!(s.data()[0x10], 0xA1);
    flash_cmd(&mut s, 0xB0);
    s.write8(SAVE_BASE, 0);
    assert_eq!(s.read8(SAVE_BASE + 0x10), 0xA1);
}

#[test]
fn flash_64k_ignores_bank_switch() {
    let mut s = Save::new(SaveType::Flash64K);
    flash_cmd(&mut s, 0xB0);
    s.write8(SAVE_BASE, 1);
    flash_program(&mut s, 0x10, 7);
    assert_eq!(s.data()[0x10], 7);
}

// ---- SRAM and none ----------------------------------------------------

#[test]
fn sram_read_write_and_mirroring() {
    let mut s = Save::new(SaveType::Sram32K);
    s.write8(SAVE_BASE + 0x7FFF, 0x5A);
    assert!(s.dirty());
    assert_eq!(s.read8(SAVE_BASE + 0x7FFF), 0x5A);
    assert_eq!(s.read8(SAVE_BASE + 0xFFFF), 0x5A, "32 KiB mirror");
    assert_eq!(s.read8(0x0FFF_7FFF), 0x5A, "region mirror");
    s.write8(SAVE_BASE + 0x8000, 0x11);
    assert_eq!(s.data()[0], 0x11);
    assert_eq!(s.data().len(), 0x8000);
}

#[test]
fn none_reads_ff_and_ignores_writes() {
    let mut s = Save::new(SaveType::None);
    s.write8(SAVE_BASE, 0);
    assert_eq!(s.read8(SAVE_BASE), 0xFF);
    assert!(s.data().is_empty());
    assert!(!s.dirty());
    assert_eq!(s.load(&[]), Err(Error::NoSaveMemory));
}

// ---- Persistence ------------------------------------------------------

#[test]
fn persistence_round_trip_and_dirty() {
    let mut s = Save::new(SaveType::Flash128K);
    flash_program(&mut s, 0x42, 0x24);
    assert!(s.dirty());
    let file: Vec<u8> = s.data().to_vec();
    s.clear_dirty();
    assert!(!s.dirty());

    let mut t = Save::new(SaveType::Flash128K);
    t.load(&file).unwrap();
    assert!(!t.dirty());
    assert_eq!(t.read8(SAVE_BASE + 0x42), 0x24);
    // Rewriting the same byte does not dirty SRAM.
    let mut r = Save::new(SaveType::Sram32K);
    r.write8(SAVE_BASE, 0xFF);
    assert!(!r.dirty());
}

#[test]
fn load_checks_size() {
    let mut s = Save::new(SaveType::Sram32K);
    assert_eq!(
        s.load(&[0; 100]),
        Err(Error::SizeMismatch {
            expected: 0x8000,
            found: 100
        })
    );
    let mut e = Save::new(SaveType::Eeprom512B);
    assert!(e.load(&[0; 0x2000]).is_err());
    assert!(e.load(&[0; 0x200]).is_ok());
}

#[test]
fn load_resolves_unknown_eeprom_size() {
    let mut s = Save::new(SaveType::EepromUnknownSize);
    let mut file = vec![0xFF; 512];
    file[8..16].copy_from_slice(&77u64.to_be_bytes());
    s.load(&file).unwrap();
    assert_eq!(s.save_type(), SaveType::Eeprom512B);
    assert_eq!(eeprom_read(&mut s, 6, 1), 77);

    let mut s = Save::new(SaveType::EepromUnknownSize);
    s.load(&[0; 0x2000]).unwrap();
    assert_eq!(s.save_type(), SaveType::Eeprom8K);

    let mut s = Save::new(SaveType::EepromUnknownSize);
    assert!(s.load(&[0; 100]).is_err());
    assert_eq!(s.save_type(), SaveType::EepromUnknownSize);
}

// ---- Save states ------------------------------------------------------

#[test]
fn state_round_trip_mid_protocol() {
    let mut s = Save::new(SaveType::Eeprom8K);
    eeprom_write(&mut s, 14, 3, 0x1122_3344_5566_7788);
    send_bits(&mut s, 0b11, 2);
    send_bits(&mut s, 3, 14);
    send_bits(&mut s, 0, 1);
    for _ in 0..10 {
        s.eeprom_read16();
    }
    let mut state = Vec::new();
    s.save_state(&mut state);
    let mut t = Save::new(SaveType::EepromUnknownSize);
    t.load_state(&state).unwrap();
    assert_eq!(t.save_type(), SaveType::Eeprom8K);
    for _ in 0..58 {
        assert_eq!(s.eeprom_read16(), t.eeprom_read16());
    }
    assert!(t.dirty(), "contents changed by the load");

    let mut f = Save::new(SaveType::Flash128K);
    flash_cmd(&mut f, 0xB0);
    f.write8(SAVE_BASE, 1);
    flash_cmd(&mut f, 0x90);
    let mut state = Vec::new();
    f.save_state(&mut state);
    let mut g = Save::new(SaveType::Flash128K);
    g.load_state(&state).unwrap();
    assert_eq!(f, g);
}

#[test]
fn state_rejects_bad_data_without_changes() {
    let mut s = Save::new(SaveType::Sram32K);
    s.write8(SAVE_BASE, 1);
    let mut state = Vec::new();
    s.save_state(&mut state);
    let before = s.clone();

    assert_eq!(s.load_state(&state[..10]), Err(StateError::Truncated));
    let mut bad = state.clone();
    bad[0] = 99;
    assert!(s.load_state(&bad).is_err());
    let mut extra = state.clone();
    extra.push(0);
    assert!(s.load_state(&extra).is_err());
    assert_eq!(s, before);
}

// ---- Garbage never panics ---------------------------------------------

/// Small xorshift so the fuzz tests are deterministic.
fn rng(seed: &mut u32) -> u32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    *seed
}

const ALL: [SaveType; 7] = [
    SaveType::None,
    SaveType::Sram32K,
    SaveType::Flash64K,
    SaveType::Flash128K,
    SaveType::Eeprom512B,
    SaveType::Eeprom8K,
    SaveType::EepromUnknownSize,
];

#[test]
fn garbage_bus_traffic_never_panics() {
    let mut seed = 0x1234_5678;
    for kind in ALL {
        let mut s = Save::new(kind);
        for _ in 0..20_000 {
            let r = rng(&mut seed);
            match r % 6 {
                0 => s.write8(rng(&mut seed), r as u8),
                // Biased towards the command addresses.
                1 => s.write8(
                    [0x5555, 0x2AAA, 0, 0x1000][(r >> 8) as usize % 4],
                    [0xAA, 0x55, 0x80, 0x10, 0x30, 0x90, 0xA0, 0xB0, 0xF0][(r >> 12) as usize % 9],
                ),
                2 => {
                    s.read8(rng(&mut seed));
                }
                3 => s.eeprom_write16(r as u16),
                4 => {
                    s.eeprom_read16();
                }
                _ => s.eeprom_dma_hint(r % 100),
            }
        }
        let mut st = Vec::new();
        s.save_state(&mut st);
        let mut t = Save::new(kind);
        t.load_state(&st).unwrap();
        assert_eq!(s, t);
    }
}

#[test]
fn garbage_states_never_panic() {
    let mut seed = 0xCAFE_F00D;
    for kind in ALL {
        let mut st = Vec::new();
        Save::new(kind).save_state(&mut st);
        for _ in 0..2_000 {
            let mut bad = st.clone();
            for _ in 0..4 {
                let i = rng(&mut seed) as usize % bad.len();
                bad[i] = rng(&mut seed) as u8;
            }
            let cut = rng(&mut seed) as usize % (bad.len() + 1);
            let mut s = Save::new(kind);
            let _ = s.load_state(&bad);
            let _ = s.load_state(&bad[..cut]);
            // Whatever loaded must still run.
            for _ in 0..100 {
                let r = rng(&mut seed);
                s.eeprom_write16(r as u16);
                s.eeprom_read16();
                s.write8(r, (r >> 8) as u8);
                s.read8(r);
            }
        }
        let mut s = Save::new(kind);
        let _ = s.load(&[0xAB; 0x2_0001]);
        let _ = s.load(&[]);
    }
}
