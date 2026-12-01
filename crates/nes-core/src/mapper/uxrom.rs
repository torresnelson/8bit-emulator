//! Mapper 2: UxROM (UNROM, UOROM; NESdev wiki, "UxROM").
//!
//! A write to `$8000-$FFFF` selects the 16K PRG bank at `$8000-$BFFF`;
//! `$C000-$FFFF` is fixed to the last bank. CHR is 8K, normally RAM.
//! Mirroring is hardwired. No PRG RAM. The register sees the AND of the
//! written value and the ROM byte unless the NES 2.0 submapper says the
//! board has no bus conflicts.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CartMemory, Mapper, PRG_BANK_16K, bus_conflict, has_bus_conflicts};
use crate::Error;
use crate::cartridge::Header;

#[derive(Debug, Clone)]
pub struct Uxrom {
    /// Bank at `$8000`; wraps at the ROM size.
    bank: u8,
    bus_conflicts: bool,
}

impl Uxrom {
    pub fn new(header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        if mem.prg_rom.is_empty() {
            return Err(Error::UnsupportedPrgSize { size: 0 });
        }
        Ok(Uxrom {
            bank: 0,
            bus_conflicts: has_bus_conflicts(header),
        })
    }
}

impl Mapper for Uxrom {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x8000..=0xBFFF => mem.prg_read(PRG_BANK_16K, usize::from(self.bank), addr),
            0xC000..=0xFFFF => mem.prg_read(PRG_BANK_16K, mem.prg_banks(PRG_BANK_16K) - 1, addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if addr >= 0x8000 {
            self.bank = if self.bus_conflicts {
                bus_conflict(self.cpu_read(mem, addr), value)
            } else {
                value
            };
        }
    }
}

impl Snapshot for Uxrom {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.bank);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.bank = r.read_u8()?;
        Ok(())
    }
}
