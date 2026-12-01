//! SNES cartridge images: copier header removal, map mode detection,
//! internal header parsing and the ROM/SRAM address decoding.
//!
//! References: fullsnes ("SNES Cartridge ROM Header", "SNES Cartridge
//! ROM Speed and Memory Map"), SNESdev wiki ("ROM header", "Memory
//! map").
//!
//! The internal header sits at `$7FC0` (LoROM), `$FFC0` (HiROM) or
//! `$40FFC0` (ExHiROM) in the image. Since nothing in the file says which
//! one is valid, every candidate is scored ([`score_header`]) and the best
//! one wins, LoROM first on ties.

use alloc::vec;
use alloc::vec::Vec;

use snes_dsp1::Dsp1Map;

use crate::Error;

/// Size of the optional copier header in front of some dumps.
pub const COPIER_HEADER_SIZE: usize = 512;
/// Offset of the internal header in a LoROM image.
pub const LOROM_HEADER: usize = 0x7FC0;
/// Offset of the internal header in a HiROM image.
pub const HIROM_HEADER: usize = 0xFFC0;
/// Offset of the internal header in an ExHiROM image.
pub const EXHIROM_HEADER: usize = 0x40_FFC0;
/// Largest SRAM the core allocates (the header can claim up to 2^255 K).
pub const MAX_SRAM_SIZE: usize = 512 * 1024;
/// Largest Game Pak RAM a Super FX board decodes (banks `$70-$71`).
pub const MAX_SUPERFX_RAM_SIZE: usize = 128 * 1024;
/// Game Pak RAM assumed for Super FX boards whose header does not say
/// (the early Star Fox header has no RAM size byte).
pub const DEFAULT_SUPERFX_RAM_SIZE: usize = 64 * 1024;

/// How the cartridge decodes the 24-bit address bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapMode {
    /// Mode 20: 32K ROM banks at `$8000-$FFFF`, SRAM in banks `$70-$7D`.
    LoRom,
    /// Mode 21: 64K ROM banks in `$40-$7D`/`$C0-$FF`, SRAM at
    /// `$20-$3F:$6000-$7FFF`.
    HiRom,
    /// Mode 25: HiROM with up to 8M of ROM; the first 4M sit in banks
    /// `$C0-$FF`, the rest in `$40-$7D`.
    ExHiRom,
}

/// Video standard from the region byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    /// 60 Hz, 262 lines.
    Ntsc,
    /// 50 Hz, 312 lines.
    Pal,
}

/// Coprocessor declared by the chipset byte (`$FFD6`, high nibble), when
/// its low nibble says one is present. DSP-1 boards (see
/// [`Cartridge::dsp1_map`]) and Super FX boards are emulated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coprocessor {
    /// DSP-1/2/3/4 (NEC uPD77C25).
    Dsp,
    /// Super FX (GSU).
    SuperFx,
    /// OBC-1.
    Obc1,
    /// SA-1.
    Sa1,
    /// S-DD1.
    Sdd1,
    /// S-RTC.
    Srtc,
    /// Super Game Boy, Satellaview and other `$Ex` boards.
    Other,
    /// `$Fx` custom chips (SPC7110, ST010/011/018, CX4), subtype at
    /// `$FFBF`.
    Custom,
}

impl Coprocessor {
    fn from_chipset(chipset: u8) -> Option<Coprocessor> {
        if chipset & 0x0F < 3 {
            return None;
        }
        Some(match chipset >> 4 {
            0x0 => Coprocessor::Dsp,
            0x1 => Coprocessor::SuperFx,
            0x2 => Coprocessor::Obc1,
            0x3 => Coprocessor::Sa1,
            0x4 => Coprocessor::Sdd1,
            0x5 => Coprocessor::Srtc,
            0xF => Coprocessor::Custom,
            _ => Coprocessor::Other,
        })
    }
}

/// Parsed internal cartridge header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub map_mode: MapMode,
    /// Image offset the header was found at.
    pub offset: usize,
    /// Title, 21 bytes, trailing spaces kept (non-ASCII bytes as `?`).
    pub title: [u8; 21],
    /// Raw map mode byte (`$FFD5`); bit 4 marks FastROM.
    pub map_byte: u8,
    /// Raw chipset byte (`$FFD6`).
    pub chipset: u8,
    pub coprocessor: Option<Coprocessor>,
    /// Battery-backed SRAM (chipset low nibble 2, 5 or 6).
    pub battery: bool,
    /// ROM size claimed by the header, in bytes.
    pub rom_size: usize,
    /// SRAM size claimed by the header, in bytes (0 = none).
    pub sram_size: usize,
    /// Expansion RAM size (`$FFBD`) in bytes, from the extended header
    /// that is present when the developer ID (`$FFDA`) is `$33`; 0
    /// otherwise. Super FX boards give their Game Pak RAM size here.
    pub expansion_ram_size: usize,
    /// Raw region byte (`$FFD9`).
    pub country: u8,
    pub region: Region,
    pub version: u8,
    pub checksum: u16,
    pub complement: u16,
    /// Reset vector (`$FFFC`, emulation mode).
    pub reset_vector: u16,
}

impl Header {
    /// Title as a string slice with trailing spaces and NULs trimmed.
    pub fn title_str(&self) -> &str {
        let end = self
            .title
            .iter()
            .rposition(|&b| b != b' ' && b != 0)
            .map_or(0, |i| i + 1);
        // Non-ASCII bytes were replaced while parsing, so this is UTF-8.
        core::str::from_utf8(&self.title[..end]).unwrap_or("")
    }

    /// FastROM flag of the map mode byte. Informational: the speed is
    /// switched by the game through `MEMSEL` (`$420D`).
    pub fn fast_rom(&self) -> bool {
        self.map_byte & 0x10 != 0
    }

    fn parse(rom: &[u8], offset: usize, map_mode: MapMode) -> Option<Header> {
        let h = rom.get(offset..offset + 0x40)?;
        let mut title = [0u8; 21];
        for (dst, &src) in title.iter_mut().zip(&h[..21]) {
            *dst = if (0x20..0x7F).contains(&src) || src == 0 {
                src
            } else {
                b'?'
            };
        }
        let chipset = h[0x16];
        let size_kb = |exp: u8| -> usize {
            if exp == 0 || exp > 13 {
                0
            } else {
                1024usize << exp
            }
        };
        let country = h[0x19];
        let expansion_ram_size = if h[0x1A] == 0x33 {
            rom.get(offset - 3).map_or(0, |&e| size_kb(e))
        } else {
            0
        };
        let region = match country {
            0x02..=0x0C | 0x11 => Region::Pal,
            _ => Region::Ntsc,
        };
        Some(Header {
            map_mode,
            offset,
            title,
            map_byte: h[0x15],
            chipset,
            coprocessor: Coprocessor::from_chipset(chipset),
            battery: matches!(chipset & 0x0F, 2 | 5 | 6),
            rom_size: size_kb(h[0x17]),
            sram_size: size_kb(h[0x18]).min(MAX_SRAM_SIZE),
            expansion_ram_size,
            country,
            region,
            version: h[0x1B],
            complement: u16::from_le_bytes([h[0x1C], h[0x1D]]),
            checksum: u16::from_le_bytes([h[0x1E], h[0x1F]]),
            reset_vector: u16::from_le_bytes([h[0x3C], h[0x3D]]),
        })
    }
}

/// Scores the header candidate at `offset` for `mode`: higher is more
/// plausible, `None` when the image is too small to hold it.
///
/// Points: checksum + complement = `$FFFF` (+4, +2 more when the checksum
/// is not trivially zero), map mode byte matching `mode` (+2), reset
/// vector in `$8000-$FFFF` (+2, else -4), a typical first opcode at the
/// reset vector (+2, `BRK`/`COP`/`STP`/`WDM`/`$FF` -4), a plausible
/// ROM size byte (+1) and a printable title (+1).
pub fn score_header(rom: &[u8], offset: usize, mode: MapMode) -> Option<i32> {
    let h = rom.get(offset..offset + 0x40)?;
    let mut score = 0;
    let checksum = u16::from_le_bytes([h[0x1E], h[0x1F]]);
    let complement = u16::from_le_bytes([h[0x1C], h[0x1D]]);
    if checksum ^ complement == 0xFFFF {
        score += 4;
        if checksum != 0 && checksum != 0xFFFF {
            score += 2;
        }
    }
    let map = h[0x15] & 0x2F;
    let map_ok = match mode {
        MapMode::LoRom => matches!(map, 0x20 | 0x22),
        MapMode::HiRom => matches!(map, 0x21 | 0x23),
        MapMode::ExHiRom => map == 0x25,
    };
    if map_ok {
        score += 2;
    }
    let reset = u16::from_le_bytes([h[0x3C], h[0x3D]]);
    if reset >= 0x8000 {
        score += 2;
        // The reset vector points into bank $00, which maps the start of
        // the image (LoROM: $8000 -> 0; HiROM: $8000 -> $8000; ExHiROM:
        // bank $00 -> 4M + offset).
        let target = match mode {
            MapMode::LoRom => usize::from(reset - 0x8000),
            MapMode::HiRom => usize::from(reset),
            MapMode::ExHiRom => 0x40_0000 + usize::from(reset),
        };
        match rom.get(target) {
            // SEI, CLC, SEC, STZ abs, JMP abs, JML long, SEP, REP, LDX#, LDA#
            Some(0x78 | 0x18 | 0x38 | 0x9C | 0x4C | 0x5C | 0xE2 | 0xC2 | 0xA2 | 0xA9) => score += 2,
            Some(0x00 | 0x02 | 0xDB | 0x42 | 0xFF) => score -= 4,
            _ => {}
        }
    } else {
        score -= 4;
    }
    if (0x07..=0x0D).contains(&h[0x17]) {
        score += 1;
    }
    if h[..21].iter().all(|&b| (0x20..0x7F).contains(&b)) {
        score += 1;
    }
    Some(score)
}

/// Strips a 512-byte copier header when the image size is 512 more than a
/// multiple of 1K.
pub fn strip_copier_header(data: &[u8]) -> &[u8] {
    if data.len() % 1024 == COPIER_HEADER_SIZE {
        &data[COPIER_HEADER_SIZE..]
    } else {
        data
    }
}

/// Detects the map mode of a headerless image. Returns the best header.
pub fn detect_header(rom: &[u8]) -> Result<Header, Error> {
    let mut best: Option<(i32, usize, MapMode)> = None;
    let mut candidates = [
        (LOROM_HEADER, MapMode::LoRom),
        (HIROM_HEADER, MapMode::HiRom),
        (EXHIROM_HEADER, MapMode::ExHiRom),
    ];
    // ExHiROM is only meaningful above 4M.
    if rom.len() <= 0x40_0000 {
        candidates[2].0 = usize::MAX;
    }
    for (offset, mode) in candidates {
        if offset == usize::MAX {
            continue;
        }
        if let Some(score) = score_header(rom, offset, mode) {
            // Strictly greater: LoROM wins ties, then HiROM.
            if best.is_none_or(|(s, _, _)| score > s) {
                best = Some((score, offset, mode));
            }
        }
    }
    let (_, offset, mode) = best.ok_or(Error::RomTooSmall { size: rom.len() })?;
    Header::parse(rom, offset, mode).ok_or(Error::RomTooSmall { size: rom.len() })
}

/// Game Pak RAM size of a Super FX board: the larger of the expansion
/// RAM and SRAM sizes in the header, [`DEFAULT_SUPERFX_RAM_SIZE`] when
/// neither is given, at most [`MAX_SUPERFX_RAM_SIZE`].
pub fn superfx_ram_size(header: &Header) -> usize {
    match header.expansion_ram_size.max(header.sram_size) {
        0 => DEFAULT_SUPERFX_RAM_SIZE,
        n => n.min(MAX_SUPERFX_RAM_SIZE),
    }
}

/// Mirrors `addr` into a ROM of `size` bytes the way the cartridge
/// address lines do: a non power of two image is a power of two part
/// followed by a smaller part that repeats (bsnes `Bus::mirror`).
pub fn mirror(addr: usize, size: usize) -> usize {
    if size == 0 {
        return 0;
    }
    let mut addr = addr;
    let mut size = size;
    let mut base = 0;
    let mut mask = 1usize << 24;
    while addr >= size {
        while addr & mask == 0 {
            mask >>= 1;
        }
        addr -= mask;
        if size > mask {
            size -= mask;
            base += mask;
        }
        mask >>= 1;
    }
    base + addr
}

/// Where a cartridge address decodes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CartAddr {
    Rom(usize),
    Sram(usize),
    /// Nothing answers (open bus).
    None,
}

/// A loaded cartridge: ROM image, SRAM and the decoded header. On Super
/// FX boards the SRAM is the Game Pak RAM shared with the GSU.
#[derive(Debug, Clone)]
pub struct Cartridge {
    pub header: Header,
    rom: Vec<u8>,
    sram: Vec<u8>,
}

impl Cartridge {
    /// Loads an image (with or without a copier header). Coprocessor
    /// boards load but are flagged in [`Header::coprocessor`]; see
    /// [`Cartridge::require_supported`].
    pub fn from_bytes(data: &[u8]) -> Result<Cartridge, Error> {
        let rom = strip_copier_header(data);
        if rom.len() < 0x8000 {
            return Err(Error::RomTooSmall { size: rom.len() });
        }
        let header = detect_header(rom)?;
        let sram_size = if header.coprocessor == Some(Coprocessor::SuperFx) {
            superfx_ram_size(&header)
        } else {
            header.sram_size
        };
        let sram = vec![0xFF; sram_size];
        Ok(Cartridge {
            header,
            rom: rom.to_vec(),
            sram,
        })
    }

    /// Errors when the board needs a coprocessor this core lacks. DSP
    /// boards are accepted unless the title is a known DSP-2/3/4 game.
    pub fn require_supported(&self) -> Result<(), Error> {
        match self.header.coprocessor {
            None => Ok(()),
            Some(Coprocessor::Dsp) if self.dsp1_map().is_some() => Ok(()),
            Some(Coprocessor::SuperFx) => Ok(()),
            Some(c) => Err(Error::UnsupportedCoprocessor(c)),
        }
    }

    /// The DSP-1 layout when the board has one: chipset says DSP and
    /// the title is not one of the single DSP-2/3/4 games (the header
    /// cannot tell the DSP-n chips apart; fullsnes lists the games).
    pub fn dsp1_map(&self) -> Option<Dsp1Map> {
        if self.header.coprocessor != Some(Coprocessor::Dsp) {
            return None;
        }
        let title = self.header.title_str();
        // DSP-2: Dungeon Master. DSP-3: SD Gundam GX (katakana title,
        // non-ASCII bytes read as `?`). DSP-4: Top Gear 3000.
        let other_dsp = title.starts_with("DUNGEON MASTER")
            || (title.starts_with("SD") && title.ends_with("GX"))
            || title.starts_with("TOP GEAR 3000")
            || title.starts_with("PLANETS CHAMP TG3000");
        if other_dsp {
            return None;
        }
        Some(match self.header.map_mode {
            MapMode::LoRom => Dsp1Map::LoRom,
            MapMode::HiRom | MapMode::ExHiRom => Dsp1Map::HiRom,
        })
    }

    /// The board has a Super FX (GSU) and uses its memory map
    /// ([`Cartridge::decode`]).
    pub fn has_superfx(&self) -> bool {
        self.header.coprocessor == Some(Coprocessor::SuperFx)
    }

    pub fn rom(&self) -> &[u8] {
        &self.rom
    }

    /// The ROM and the SRAM (Game Pak RAM) at once, for a coprocessor
    /// that reads the ROM while it writes the RAM.
    pub(crate) fn rom_and_sram_mut(&mut self) -> (&[u8], &mut [u8]) {
        (&self.rom, &mut self.sram)
    }

    /// Battery RAM contents, for saving.
    pub fn sram(&self) -> &[u8] {
        &self.sram
    }

    /// Restores battery RAM from a save; extra bytes are ignored, missing
    /// ones are left unchanged.
    pub fn load_sram(&mut self, data: &[u8]) {
        let n = data.len().min(self.sram.len());
        self.sram[..n].copy_from_slice(&data[..n]);
    }

    /// Decodes a 24-bit address that is not system area (WRAM, I/O).
    ///
    /// Super FX boards (fullsnes "SNES Cart GSU-n"): ROM LoROM style at
    /// `$00-$3F:$8000-$FFFF` and linearly at `$40-$5F`, Game Pak RAM at
    /// `$70-$71` with its first 8K mirrored at `$00-$3F:$6000-$7FFF`,
    /// all mirrored at `$80-$FF`. The GSU registers at `$3000-$34FF` are
    /// decoded by the bus.
    pub fn decode(&self, addr: u32) -> CartAddr {
        let bank = ((addr >> 16) & 0xFF) as usize;
        let off = (addr & 0xFFFF) as usize;
        let rom = |a: usize| CartAddr::Rom(mirror(a, self.rom.len()));
        let sram_len = self.sram.len();
        if self.has_superfx() {
            let b = bank & 0x7F;
            let sram = |a: usize| {
                if sram_len == 0 {
                    CartAddr::None
                } else {
                    CartAddr::Sram(a % sram_len)
                }
            };
            return match (b, off) {
                (0x00..=0x3F, 0x8000..) => rom(b * 0x8000 + (off & 0x7FFF)),
                (0x00..=0x3F, 0x6000..=0x7FFF) => sram(off - 0x6000),
                (0x40..=0x5F, _) => rom((b - 0x40) * 0x10000 + off),
                (0x70..=0x71, _) => sram((b - 0x70) * 0x10000 + off),
                _ => CartAddr::None,
            };
        }
        match self.header.map_mode {
            MapMode::LoRom => {
                let b = bank & 0x7F;
                if b >= 0x70 && off < 0x8000 && sram_len > 0 {
                    CartAddr::Sram(((b - 0x70) * 0x8000 + off) % sram_len)
                } else if off >= 0x8000 || b >= 0x40 {
                    rom(b * 0x8000 + (off & 0x7FFF))
                } else {
                    CartAddr::None
                }
            }
            MapMode::HiRom | MapMode::ExHiRom => {
                let b = bank & 0x7F;
                if b < 0x40 && (0x6000..0x8000).contains(&off) {
                    if b >= 0x20 && sram_len > 0 {
                        CartAddr::Sram(((b - 0x20) * 0x2000 + off - 0x6000) % sram_len)
                    } else {
                        CartAddr::None
                    }
                } else if off >= 0x8000 || b >= 0x40 {
                    let mut a = (bank & 0x3F) * 0x10000 + off;
                    if self.header.map_mode == MapMode::ExHiRom && bank < 0x80 {
                        a += 0x40_0000;
                    }
                    rom(a)
                } else {
                    CartAddr::None
                }
            }
        }
    }

    /// Reads a cartridge address; `None` for open bus.
    pub fn read(&self, addr: u32) -> Option<u8> {
        match self.decode(addr) {
            CartAddr::Rom(a) => self.rom.get(a).copied(),
            CartAddr::Sram(a) => self.sram.get(a).copied(),
            CartAddr::None => None,
        }
    }

    /// Writes a cartridge address (only SRAM is writable).
    pub fn write(&mut self, addr: u32, value: u8) {
        if let CartAddr::Sram(a) = self.decode(addr)
            && let Some(b) = self.sram.get_mut(a)
        {
            *b = value;
        }
    }
}
