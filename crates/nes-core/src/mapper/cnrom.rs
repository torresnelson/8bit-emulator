//! Mapper 3: CNROM (NESdev wiki, "CNROM").
//!
//! PRG ROM is fixed like NROM (16K mirrored or 32K at `$8000`). A write to
//! `$8000-$FFFF` selects the 8K CHR ROM bank. Mirroring is hardwired. No
//! PRG RAM. The register sees the AND of the written value and the ROM
//! byte unless the NES 2.0 submapper says the board has no bus conflicts.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CHR_BANK_8K, CartMemory, Mapper, bus_conflict, has_bus_conflicts};
use crate::Error;
use crate::cartridge::{Header, PRG_UNIT};

#[derive(Debug, Clone)]
pub struct Cnrom {
    /// CHR bank; wraps at the CHR size.
    chr_bank: u8,
    bus_conflicts: bool,
}

impl Cnrom {
    pub fn new(header: &Header, _mem: &CartMemory) -> Result<Self, Error> {
        if header.prg_rom_size != PRG_UNIT && header.prg_rom_size != 2 * PRG_UNIT {
            return Err(Error::UnsupportedPrgSize {
                size: header.prg_rom_size,
            });
        }
        Ok(Cnrom {
            chr_bank: 0,
            bus_conflicts: has_bus_conflicts(header),
        })
    }
}

impl Mapper for Cnrom {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x8000..=0xFFFF => mem.prg_read(2 * PRG_UNIT, 0, addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if addr >= 0x8000 {
            self.chr_bank = if self.bus_conflicts {
                bus_conflict(self.cpu_read(mem, addr), value)
            } else {
                value
            };
        }
    }

    fn chr_read(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.chr_read(CHR_BANK_8K, usize::from(self.chr_bank), addr)
    }

    fn chr_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        mem.chr_write(CHR_BANK_8K, usize::from(self.chr_bank), addr, value);
    }
}

impl Snapshot for Cnrom {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.chr_bank);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.chr_bank = r.read_u8()?;
        Ok(())
    }
}
