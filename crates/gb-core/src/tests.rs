//! Unit tests, one file per component under `src/tests/`.

use alloc::vec;
use alloc::vec::Vec;

use crate::mbc::NINTENDO_LOGO;

mod bus;
mod cartridge;
mod compat;
mod devices;
mod ppu;

/// Builds a ROM image of `rom_code` size (32 KiB << code) with cartridge
/// type `cart_type` and RAM size code `ram_code`. Every byte of 16 KiB
/// bank `n` is `n` (low 8 bits) except the header in bank 0, so a read
/// tells which bank is mapped. The header checksum is valid.
pub(crate) fn rom_image(cart_type: u8, rom_code: u8, ram_code: u8) -> Vec<u8> {
    let size = (32 * 1024) << rom_code;
    let mut rom = vec![0u8; size];
    for (bank, chunk) in rom.chunks_mut(0x4000).enumerate() {
        chunk.fill(bank as u8);
    }
    rom[0x0100..0x0150].fill(0);
    rom[0x0104..0x0134].copy_from_slice(&NINTENDO_LOGO);
    rom[0x0134..0x0138].copy_from_slice(b"TEST");
    rom[0x0147] = cart_type;
    rom[0x0148] = rom_code;
    rom[0x0149] = ram_code;
    fix_checksum(&mut rom);
    rom
}

/// [`rom_image`] with the licensee of Mooneye's test ROMs (old `$33`,
/// new `"ZZ"`), which the CGB compatibility-mode DIV is fitted to.
pub(crate) fn mooneye_rom() -> Vec<u8> {
    let mut rom = rom_image(0, 0, 0);
    rom[0x0144..0x0146].copy_from_slice(b"ZZ");
    rom[0x014B] = 0x33;
    fix_checksum(&mut rom);
    rom
}

/// Recomputes the header checksum at `$014D`.
pub(crate) fn fix_checksum(rom: &mut [u8]) {
    rom[0x014D] = rom[0x0134..=0x014C]
        .iter()
        .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
}
