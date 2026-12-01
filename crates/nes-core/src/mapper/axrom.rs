//! Mapper 7: AxROM (ANROM, AMROM, AOROM; NESdev wiki, "AxROM").
//!
//! A write to `$8000-$FFFF` selects the 32K PRG bank (bits 0-2, wrapping
//! at the ROM size) and the single-screen nametable (bit 4: 0 = lower,
//! 1 = upper). CHR is 8K RAM, no PRG RAM.
//!
//! Bus conflicts: AOROM has them, ANROM and AMROM do not. NES 2.0
//! submapper 2 (AOROM) gets AND conflicts and submapper 1 (ANROM/AMROM)
//! none. Unlike UxROM/CNROM, an unspecified submapper (0, every iNES
//! file) defaults to NO conflicts: most AxROM games are ANROM, and
//! ignoring a conflict never breaks a game that avoids them.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CartMemory, Mapper, bus_conflict};
use crate::Error;
use crate::cartridge::{Header, Mirroring};

/// 32K PRG bank.
const PRG_BANK_32K: usize = 32 * 1024;

#[derive(Debug, Clone)]
pub struct Axrom {
    /// Bank at `$8000`; wraps at the ROM size.
    bank: u8,
    upper_screen: bool,
    bus_conflicts: bool,
}

impl Axrom {
    pub fn new(header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        let size = mem.prg_rom.len();
        if size == 0 || !size.is_multiple_of(PRG_BANK_32K) {
            return Err(Error::UnsupportedPrgSize { size });
        }
        Ok(Axrom {
            bank: 0,
            upper_screen: false,
            bus_conflicts: header.submapper == 2,
        })
    }
}

impl Mapper for Axrom {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x8000..=0xFFFF => mem.prg_read(PRG_BANK_32K, usize::from(self.bank), addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if addr >= 0x8000 {
            let value = if self.bus_conflicts {
                bus_conflict(self.cpu_read(mem, addr), value)
            } else {
                value
            };
            self.bank = value & 0x07;
            self.upper_screen = value & 0x10 != 0;
        }
    }

    fn mirroring(&self, _mem: &CartMemory) -> Mirroring {
        if self.upper_screen {
            Mirroring::SingleScreenUpper
        } else {
            Mirroring::SingleScreenLower
        }
    }
}

impl Snapshot for Axrom {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.bank);
        w.write_bool(self.upper_screen);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.bank = r.read_u8()?;
        self.upper_screen = r.read_bool()?;
        Ok(())
    }
}
