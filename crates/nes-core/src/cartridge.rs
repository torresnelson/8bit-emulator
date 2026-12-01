//! iNES / NES 2.0 parsing and the cartridge (memory plus mapper).
//!
//! Reference: NESdev wiki, "INES" and "NES 2.0".

use alloc::boxed::Box;
use alloc::vec;
use retro_state::{Crc32, Snapshot, StateError, StateReader, StateWriter};

use crate::Error;
use crate::mapper::{self, CartMemory, Mapper};

/// Size of the iNES header.
pub const HEADER_SIZE: usize = 16;
/// Size of the optional trainer that sits between header and PRG ROM.
pub const TRAINER_SIZE: usize = 512;
/// PRG ROM size unit (byte 4).
pub const PRG_UNIT: usize = 16 * 1024;
/// CHR ROM size unit (byte 5).
pub const CHR_UNIT: usize = 8 * 1024;
/// CHR RAM provided when the header declares no CHR ROM.
pub const CHR_RAM_SIZE: usize = 8 * 1024;
/// PRG RAM mapped at `$6000-$7FFF`.
pub const PRG_RAM_SIZE: usize = 8 * 1024;

const MAGIC: &[u8; 4] = b"NES\x1A";

/// Header format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    INes,
    Nes2,
}

/// Nametable mirroring, wired by the cartridge or set by its mapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    /// Four nametables (the cartridge adds 2K of VRAM).
    FourScreen,
    /// All four nametables show the first 1K of CIRAM (MMC1, AxROM).
    SingleScreenLower,
    /// All four nametables show the second 1K of CIRAM.
    SingleScreenUpper,
}

impl Mirroring {
    /// Save-state code.
    pub(crate) fn to_u8(self) -> u8 {
        match self {
            Mirroring::Horizontal => 0,
            Mirroring::Vertical => 1,
            Mirroring::FourScreen => 2,
            Mirroring::SingleScreenLower => 3,
            Mirroring::SingleScreenUpper => 4,
        }
    }

    /// Inverse of [`Mirroring::to_u8`].
    pub(crate) fn from_u8(code: u8) -> Result<Mirroring, StateError> {
        Ok(match code {
            0 => Mirroring::Horizontal,
            1 => Mirroring::Vertical,
            2 => Mirroring::FourScreen,
            3 => Mirroring::SingleScreenLower,
            4 => Mirroring::SingleScreenUpper,
            _ => return Err(StateError::Invalid("mirroring")),
        })
    }
}

/// Parsed iNES / NES 2.0 header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub format: Format,
    /// Mapper number (12 bits for NES 2.0, 8 bits for iNES).
    pub mapper: u16,
    /// NES 2.0 submapper, 0 for iNES.
    pub submapper: u8,
    /// PRG ROM size in bytes.
    pub prg_rom_size: usize,
    /// CHR ROM size in bytes; 0 means the board uses CHR RAM.
    pub chr_rom_size: usize,
    pub mirroring: Mirroring,
    /// Battery-backed PRG RAM present.
    pub battery: bool,
    /// 512-byte trainer present before PRG ROM.
    pub trainer: bool,
}

impl Header {
    /// Parses the 16-byte header at the start of `data`. Does not check
    /// that the mapper is supported or that the file holds all the ROM
    /// data; [`Cartridge::from_ines`] does.
    pub fn parse(data: &[u8]) -> Result<Header, Error> {
        if data.len() < HEADER_SIZE {
            return Err(Error::Truncated {
                expected: HEADER_SIZE,
                actual: data.len(),
            });
        }
        if &data[0..4] != MAGIC {
            return Err(Error::BadMagic);
        }
        let flags6 = data[6];
        let flags7 = data[7];
        let nes2 = flags7 & 0x0C == 0x08;

        let mut mapper = u16::from(flags6 >> 4);
        let mut submapper = 0;
        let mut prg_units = usize::from(data[4]);
        let mut chr_units = usize::from(data[5]);
        if nes2 {
            mapper |= u16::from(flags7 & 0xF0);
            mapper |= u16::from(data[8] & 0x0F) << 8;
            submapper = data[8] >> 4;
            let prg_msb = usize::from(data[9] & 0x0F);
            let chr_msb = usize::from(data[9] >> 4);
            if prg_msb == 0x0F || chr_msb == 0x0F {
                return Err(Error::UnsupportedSizeEncoding);
            }
            prg_units |= prg_msb << 8;
            chr_units |= chr_msb << 8;
        } else if data[12..16].iter().all(|&b| b == 0) {
            mapper |= u16::from(flags7 & 0xF0);
        }
        // Otherwise: archaic iNES with garbage ("DiskDude!") in bytes 7-15;
        // only the low mapper nibble is trustworthy.

        let mirroring = if flags6 & 0x08 != 0 {
            Mirroring::FourScreen
        } else if flags6 & 0x01 != 0 {
            Mirroring::Vertical
        } else {
            Mirroring::Horizontal
        };

        Ok(Header {
            format: if nes2 { Format::Nes2 } else { Format::INes },
            mapper,
            submapper,
            prg_rom_size: prg_units * PRG_UNIT,
            chr_rom_size: chr_units * CHR_UNIT,
            mirroring,
            battery: flags6 & 0x02 != 0,
            trainer: flags6 & 0x04 != 0,
        })
    }

    /// Total file size implied by the header.
    pub fn file_size(&self) -> usize {
        let trainer = if self.trainer { TRAINER_SIZE } else { 0 };
        HEADER_SIZE + trainer + self.prg_rom_size + self.chr_rom_size
    }
}

/// A cartridge: parsed header, ROM/RAM contents and the board's mapper.
///
/// Supported boards are listed in [`mapper::SUPPORTED_MAPPERS`]. Every
/// cartridge gets 8K of PRG RAM in [`CartMemory::prg_ram`] and 8K of CHR
/// RAM when the header declares no CHR ROM; the mapper decides what is
/// visible where.
#[derive(Debug, Clone)]
pub struct Cartridge {
    pub header: Header,
    pub mem: CartMemory,
    mapper: Box<dyn Mapper>,
}

impl Cartridge {
    /// Parses an iNES / NES 2.0 image and checks that this core can run it.
    pub fn from_ines(data: &[u8]) -> Result<Cartridge, Error> {
        let header = Header::parse(data)?;
        let expected = header.file_size();
        if data.len() < expected {
            return Err(Error::Truncated {
                expected,
                actual: data.len(),
            });
        }
        let prg_start = HEADER_SIZE + if header.trainer { TRAINER_SIZE } else { 0 };
        let chr_start = prg_start + header.prg_rom_size;
        let chr_is_ram = header.chr_rom_size == 0;
        let mem = CartMemory {
            prg_rom: data[prg_start..chr_start].to_vec(),
            chr: if chr_is_ram {
                vec![0; CHR_RAM_SIZE]
            } else {
                data[chr_start..chr_start + header.chr_rom_size].to_vec()
            },
            chr_is_ram,
            prg_ram: vec![0; PRG_RAM_SIZE],
            mirroring: header.mirroring,
        };
        let mapper = mapper::create(&header, &mem)?;
        Ok(Cartridge {
            header,
            mem,
            mapper,
        })
    }

    /// Assembles a cartridge from parts, bypassing [`mapper::create`]
    /// (custom boards, tests).
    pub fn with_mapper(header: Header, mem: CartMemory, mapper: Box<dyn Mapper>) -> Cartridge {
        Cartridge {
            header,
            mem,
            mapper,
        }
    }

    /// Current nametable mirroring (the mapper may change it).
    pub fn mirroring(&self) -> Mirroring {
        self.mapper.mirroring(&self.mem)
    }

    /// CPU read in `$4020-$FFFF` without side effects. `None` means open
    /// bus.
    pub fn cpu_read(&self, addr: u16) -> Option<u8> {
        self.mapper.cpu_read(&self.mem, addr)
    }

    /// CPU write in `$4020-$FFFF` (PRG RAM, mapper registers).
    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        self.mapper.cpu_write(&mut self.mem, addr, value);
    }

    /// Tells the mapper an instruction starts at `cpu_cycle` (see
    /// [`Mapper::begin_instruction`]).
    pub fn begin_instruction(&mut self, cpu_cycle: u64) {
        self.mapper.begin_instruction(cpu_cycle);
    }

    /// PPU read in the pattern tables, `$0000-$1FFF`.
    pub fn chr_read(&self, addr: u16) -> u8 {
        self.mapper.chr_read(&self.mem, addr & 0x1FFF)
    }

    /// PPU write in the pattern tables. Only CHR RAM is writable.
    pub fn chr_write(&mut self, addr: u16, value: u8) {
        self.mapper.chr_write(&mut self.mem, addr & 0x1FFF, value);
    }

    /// Level of the mapper's IRQ output.
    pub fn irq_pending(&self) -> bool {
        self.mapper.irq_pending()
    }

    /// Tells the mapper about a PPU bus address (see
    /// [`Mapper::notify_ppu_a12`]).
    pub fn notify_ppu_a12(&mut self, addr: u16, ppu_cycle: u64) {
        self.mapper.notify_ppu_a12(addr, ppu_cycle);
    }

    /// Tells the mapper the console's reset button was pressed (see
    /// [`Mapper::reset`]).
    pub fn reset(&mut self) {
        self.mapper.reset();
    }

    /// CRC-32 of the PRG ROM followed by the CHR ROM (the headerless
    /// checksum ROM databases list). Save states carry it so they only
    /// load into the game they came from.
    pub fn rom_fingerprint(&self) -> u32 {
        let mut crc = Crc32::new();
        crc.update(&self.mem.prg_rom);
        if !self.mem.chr_is_ram {
            crc.update(&self.mem.chr);
        }
        crc.finish()
    }
}

/// Saves the writable memories (PRG RAM, CHR RAM) and the mapper's
/// registers; ROM contents are not saved.
impl Snapshot for Cartridge {
    fn save(&self, w: &mut StateWriter) {
        w.write_bytes(&self.mem.prg_ram);
        if self.mem.chr_is_ram {
            w.write_bytes(&self.mem.chr);
        }
        self.mapper.save(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_bytes_into(&mut self.mem.prg_ram)?;
        if self.mem.chr_is_ram {
            r.read_bytes_into(&mut self.mem.chr)?;
        }
        self.mapper.load(r)
    }
}
