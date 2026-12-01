//! Mapper 0: NROM (NESdev wiki, "NROM").
//!
//! No registers. PRG ROM is 16K (NROM-128, mirrored at `$C000`) or 32K
//! (NROM-256) at `$8000`; CHR is 8K of ROM or RAM. Besides the ROMs this
//! maps 8K of PRG RAM at `$6000-$7FFF` (only Family Basic has it on real
//! NROM boards, but emulators commonly provide it).

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CartMemory, Mapper};
use crate::Error;
use crate::cartridge::{Header, PRG_UNIT};

#[derive(Debug, Clone, Default)]
pub struct Nrom;

impl Nrom {
    pub fn new(header: &Header, _mem: &CartMemory) -> Result<Self, Error> {
        if header.prg_rom_size != PRG_UNIT && header.prg_rom_size != 2 * PRG_UNIT {
            return Err(Error::UnsupportedPrgSize {
                size: header.prg_rom_size,
            });
        }
        Ok(Nrom)
    }
}

impl Mapper for Nrom {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x6000..=0x7FFF => mem.prg_ram_read(addr),
            0x8000..=0xFFFF => mem.prg_read(2 * PRG_UNIT, 0, addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if let 0x6000..=0x7FFF = addr {
            mem.prg_ram_write(addr, value);
        }
    }
}

/// No registers: nothing to save.
impl Snapshot for Nrom {
    fn save(&self, _w: &mut StateWriter) {}

    fn load(&mut self, _r: &mut StateReader<'_>) -> Result<(), StateError> {
        Ok(())
    }
}
