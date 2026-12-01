//! GBA Game Pak images: header parsing, ROM reads with open bus past
//! the end of the image, and save memory type detection.
//!
//! References: GBATEK "GBA Cartridge Header", "GBA Cartridge Backup
//! IDs", "GBA Unpredictable Things" (Game Pak open bus).

use alloc::vec::Vec;

use crate::Error;

/// Largest ROM the Game Pak bus addresses (25 address lines, 16-bit).
pub const MAX_ROM_SIZE: usize = 32 * 1024 * 1024;
/// Size of the cartridge header at the start of the ROM.
pub const HEADER_SIZE: usize = 0xC0;
/// Size of the plain battery SRAM backing `0x0E000000` (mirrored).
pub const SRAM_SIZE: usize = 32 * 1024;

/// Save memory type, detected from the ID strings the Nintendo SDK
/// libraries embed in the ROM (GBATEK "GBA Cartridge Backup IDs").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveType {
    /// No ID string found.
    None,
    /// `SRAM_V` (or `SRAM_F_V`, FRAM): 32 KiB SRAM at `0x0E000000`.
    Sram,
    /// `FLASH_V` or `FLASH512_V`: 64 KiB flash.
    Flash64K,
    /// `FLASH1M_V`: 128 KiB flash (two banks).
    Flash128K,
    /// `EEPROM_V`: 512 B or 8 KiB serial EEPROM at the top of `0x0D`
    /// (the size is not in the string; it shows in the DMA length).
    Eeprom,
}

/// Parsed cartridge header (`0x00-0xBF`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// ARM branch at `0x00` to the real entry point.
    pub entry: u32,
    /// Game title, `0xA0-0xAB`, NUL padded.
    pub title: [u8; 12],
    /// Game code, `0xAC-0xAF` (for example `AXVE`).
    pub game_code: [u8; 4],
    /// Maker code, `0xB0-0xB1` (`01` is Nintendo).
    pub maker_code: [u8; 2],
    /// Fixed value at `0xB2`, `0x96` on licensed carts.
    pub fixed: u8,
    /// Main unit code at `0xB3` (0 for GBA).
    pub unit_code: u8,
    /// Device type at `0xB4`.
    pub device_type: u8,
    /// Software version at `0xBC`.
    pub version: u8,
    /// Complement check byte stored at `0xBD`.
    pub checksum: u8,
    /// Complement check computed from `0xA0-0xBC`.
    pub computed_checksum: u8,
}

impl Header {
    /// Parses the header of `rom`; `None` when it is shorter than
    /// [`HEADER_SIZE`].
    pub fn parse(rom: &[u8]) -> Option<Header> {
        let h = rom.get(..HEADER_SIZE)?;
        let mut title = [0; 12];
        title.copy_from_slice(&h[0xA0..0xAC]);
        let mut game_code = [0; 4];
        game_code.copy_from_slice(&h[0xAC..0xB0]);
        let mut maker_code = [0; 2];
        maker_code.copy_from_slice(&h[0xB0..0xB2]);
        Some(Header {
            entry: u32::from_le_bytes([h[0], h[1], h[2], h[3]]),
            title,
            game_code,
            maker_code,
            fixed: h[0xB2],
            unit_code: h[0xB3],
            device_type: h[0xB4],
            version: h[0xBC],
            checksum: h[0xBD],
            computed_checksum: header_checksum(h),
        })
    }

    /// Title without the NUL padding; empty when it is not ASCII.
    pub fn title(&self) -> &str {
        ascii_field(&self.title)
    }

    /// Game code; empty when it is not ASCII.
    pub fn game_code(&self) -> &str {
        ascii_field(&self.game_code)
    }

    /// Maker code; empty when it is not ASCII.
    pub fn maker_code(&self) -> &str {
        ascii_field(&self.maker_code)
    }

    /// Whether the stored complement check matches the header.
    pub fn checksum_ok(&self) -> bool {
        self.checksum == self.computed_checksum
    }
}

fn ascii_field(bytes: &[u8]) -> &str {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let field = &bytes[..end];
    if field.is_ascii() {
        core::str::from_utf8(field).unwrap_or("").trim_end()
    } else {
        ""
    }
}

/// Header complement check over `0xA0-0xBC`:
/// `-(sum of bytes) - 0x19`, as the BIOS computes it. `header` shorter
/// than `0xBD` bytes yields the check of the bytes present.
pub fn header_checksum(header: &[u8]) -> u8 {
    header
        .get(0xA0..0xBD)
        .unwrap_or(&[])
        .iter()
        .fold(0u8, |c, &b| c.wrapping_sub(b))
        .wrapping_sub(0x19)
}

/// Scans `rom` for the save library ID strings. The first match wins.
pub fn detect_save_type(rom: &[u8]) -> SaveType {
    // Longer names first where one is a prefix-free variant of another;
    // `FLASH_V`, `FLASH512_V` and `FLASH1M_V` do not overlap.
    const IDS: [(&[u8], SaveType); 6] = [
        (b"EEPROM_V", SaveType::Eeprom),
        (b"SRAM_V", SaveType::Sram),
        (b"SRAM_F_V", SaveType::Sram),
        (b"FLASH_V", SaveType::Flash64K),
        (b"FLASH512_V", SaveType::Flash64K),
        (b"FLASH1M_V", SaveType::Flash128K),
    ];
    for (i, &b) in rom.iter().enumerate() {
        if b != b'E' && b != b'S' && b != b'F' {
            continue;
        }
        let rest = &rom[i..];
        for (id, ty) in IDS {
            if rest.starts_with(id) {
                return ty;
            }
        }
    }
    SaveType::None
}

/// A loaded Game Pak: ROM image, header and save type.
#[derive(Debug, Clone)]
pub struct Cartridge {
    rom: Vec<u8>,
    /// Parsed header.
    pub header: Header,
    /// Save memory detected from the ROM's ID strings.
    pub save_type: SaveType,
}

impl Cartridge {
    /// Loads `rom`, refusing images that are too small, larger than
    /// 32 MiB or whose header complement check is wrong (garbage, or a
    /// cart the BIOS would refuse). The Nintendo logo is not checked, so
    /// homebrew with a bad logo loads.
    pub fn from_bytes(rom: &[u8]) -> Result<Cartridge, Error> {
        let cart = Cartridge::from_bytes_lenient(rom)?;
        if !cart.header.checksum_ok() {
            return Err(Error::BadHeaderChecksum {
                expected: cart.header.computed_checksum,
                found: cart.header.checksum,
            });
        }
        Ok(cart)
    }

    /// Like [`Cartridge::from_bytes`] but accepts a wrong header
    /// checksum (unfixed homebrew, test ROMs booted without the BIOS).
    pub fn from_bytes_lenient(rom: &[u8]) -> Result<Cartridge, Error> {
        if rom.len() > MAX_ROM_SIZE {
            return Err(Error::RomTooLarge { size: rom.len() });
        }
        let header = Header::parse(rom).ok_or(Error::RomTooSmall { size: rom.len() })?;
        Ok(Cartridge {
            rom: rom.to_vec(),
            header,
            save_type: detect_save_type(rom),
        })
    }

    /// The ROM image.
    pub fn rom(&self) -> &[u8] {
        &self.rom
    }

    /// Reads the halfword at Game Pak address `addr` (any of the three
    /// mirrors; bit 0 ignored). Past the end of the image the bus floats
    /// and returns the low 16 bits of the halfword address, `addr / 2`.
    pub fn read16(&self, addr: u32) -> u16 {
        let off = (addr & 0x01FF_FFFE) as usize;
        let open = (addr >> 1) as u16;
        match (self.rom.get(off), self.rom.get(off + 1)) {
            (Some(&lo), Some(&hi)) => u16::from_le_bytes([lo, hi]),
            (Some(&lo), None) => (open & 0xFF00) | u16::from(lo),
            _ => open,
        }
    }
}
