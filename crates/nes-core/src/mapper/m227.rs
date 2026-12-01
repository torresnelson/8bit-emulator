//! Mapper 227: multicart address latch (810449-C-A1 and similar boards,
//! for example "1200-in-1"; NESdev wiki, "INES Mapper 227").
//!
//! Any write to `$8000-$FFFF` latches the CPU address; the data is
//! ignored:
//!
//! ```text
//! A~[1... .mLQ OQQP PpMS]
//!   S (A0)  PRG A14: 0 = p, 1 = CPU A14 (32K NROM-256 when O = 1)
//!   M (A1)  mirroring: 0 = vertical, 1 = horizontal
//!   PPp     inner 16K bank, PRG A16-A14 (A4-A2)
//!   QQQ     outer 128K block, PRG A19 (A8), A18-A17 (A6-A5)
//!   O (A7)  1 = NROM-128/256; 0 = UNROM-like, `$C000` fixed
//!   L (A9)  with O = 0, `$C000` holds inner bank 7 (L = 1) or 0
//!   m (A10) solder-pad menu select (submapper 1, not emulated)
//! ```
//!
//! CHR is 8K RAM. On multicarts (no battery, or NES 2.0 submapper 1 or
//! 2) it is write-protected in the NROM modes (O = 1). The battery
//! variant (Chinese RPG boards) has 8K PRG RAM at `$6000-$7FFF`. Power-on
//! and reset clear the latch, mapping 16K bank 0 at both `$8000` and
//! `$C000` (the menu).

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CHR_BANK_8K, CartMemory, Mapper, PRG_BANK_16K};
use crate::Error;
use crate::cartridge::{Header, Mirroring};

/// Latched address bits (A10-A0).
const LATCH_MASK: u16 = 0x07FF;

#[derive(Debug, Clone)]
pub struct M227 {
    latch: u16,
    /// Write-protect CHR RAM in the NROM modes.
    chr_protect: bool,
    /// Map PRG RAM at `$6000-$7FFF` (battery variant).
    prg_ram: bool,
}

impl M227 {
    pub fn new(header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        if mem.prg_rom.is_empty() {
            return Err(Error::UnsupportedPrgSize { size: 0 });
        }
        Ok(M227 {
            latch: 0,
            chr_protect: !header.battery || matches!(header.submapper, 1 | 2),
            prg_ram: header.battery,
        })
    }

    fn bit(&self, n: u16) -> bool {
        self.latch & (1 << n) != 0
    }

    /// 16K PRG bank (PRG A19-A14) mapped at CPU address `addr`.
    fn prg_bank(&self, addr: u16) -> usize {
        let l = self.latch;
        let outer = ((l >> 5) & 0x03) | (((l >> 8) & 0x01) << 2);
        let mut inner = (l >> 2) & 0x07;
        let cpu_a14 = addr & 0x4000 != 0;
        if self.bit(0) {
            inner = (inner & 0x06) | u16::from(cpu_a14);
        }
        if cpu_a14 && !self.bit(7) {
            inner = if self.bit(9) { 0x07 } else { 0x00 };
        }
        usize::from((outer << 3) | inner)
    }
}

impl Mapper for M227 {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x6000..=0x7FFF if self.prg_ram => mem.prg_ram_read(addr),
            0x8000..=0xFFFF => mem.prg_read(PRG_BANK_16K, self.prg_bank(addr), addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        match addr {
            0x6000..=0x7FFF if self.prg_ram => mem.prg_ram_write(addr, value),
            0x8000..=0xFFFF => self.latch = addr & LATCH_MASK,
            _ => {}
        }
    }

    fn chr_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if !(self.chr_protect && self.bit(7)) {
            mem.chr_write(CHR_BANK_8K, 0, addr, value);
        }
    }

    fn mirroring(&self, _mem: &CartMemory) -> Mirroring {
        if self.bit(1) {
            Mirroring::Horizontal
        } else {
            Mirroring::Vertical
        }
    }

    fn reset(&mut self) {
        self.latch = 0;
    }
}

/// Only the latch changes at run time; CHR protection and PRG RAM come
/// from the header.
impl Snapshot for M227 {
    fn save(&self, w: &mut StateWriter) {
        w.write_u16(self.latch);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.latch = r.read_u16()? & LATCH_MASK;
        Ok(())
    }
}
