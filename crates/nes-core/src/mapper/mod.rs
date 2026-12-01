//! Cartridge boards (mappers).
//!
//! A [`Mapper`] holds only a board's registers; the ROM and RAM it banks
//! live in [`CartMemory`], which the [`Cartridge`](crate::Cartridge)
//! passes in on every access. To add a board, put it in its own file
//! (with its [`Snapshot`] impl for save states) and add one arm to
//! [`create`] plus one entry to [`SUPPORTED_MAPPERS`].
//!
//! Reference: NESdev wiki, "Mapper" and the per-board pages.

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use retro_state::Snapshot;

use crate::Error;
use crate::cartridge::{Header, Mirroring};

mod axrom;
mod cnrom;
mod m227;
mod mmc1;
mod mmc2;
mod mmc3;
mod nrom;
mod uxrom;

pub use axrom::Axrom;
pub use cnrom::Cnrom;
pub use m227::M227;
pub use mmc1::Mmc1;
pub use mmc2::Mmc2;
pub use mmc3::{A12_LOW_FILTER_DOTS, IrqBehavior, Mmc3};
pub use nrom::Nrom;
pub use uxrom::Uxrom;

/// Mapper numbers this core implements, with board names, for error
/// messages and frontends.
pub const SUPPORTED_MAPPERS: &[(u16, &str)] = &[
    (0, "NROM"),
    (1, "MMC1"),
    (2, "UxROM"),
    (3, "CNROM"),
    (4, "MMC3"),
    (7, "AxROM"),
    (9, "MMC2"),
    (227, "multicart 227"),
];

/// Builds the board for `header.mapper` after checking that the ROM sizes
/// in `mem` suit it. This is the single registration point for mappers.
pub fn create(header: &Header, mem: &CartMemory) -> Result<Box<dyn Mapper>, Error> {
    Ok(match header.mapper {
        0 => Box::new(Nrom::new(header, mem)?),
        1 => Box::new(Mmc1::new(header, mem)?),
        2 => Box::new(Uxrom::new(header, mem)?),
        3 => Box::new(Cnrom::new(header, mem)?),
        4 => Box::new(Mmc3::new(header, mem)?),
        7 => Box::new(Axrom::new(header, mem)?),
        9 => Box::new(Mmc2::new(header, mem)?),
        227 => Box::new(M227::new(header, mem)?),
        mapper => return Err(Error::UnsupportedMapper { mapper }),
    })
}

/// A cartridge board: bank registers, mirroring control and IRQ logic.
///
/// The CPU side sees `$4020-$FFFF`, the PPU side `$0000-$1FFF` (pattern
/// tables); nametables stay in the PPU's internal VRAM, arranged by
/// [`Mapper::mirroring`].
///
/// Every board also implements [`Snapshot`] for save states: it saves
/// the registers that change at run time (bank registers, latches, IRQ
/// counters), not the ones fixed by the header (bus conflicts, IRQ
/// revision), and checks loaded values that index anything. Boards
/// without registers write nothing.
pub trait Mapper: fmt::Debug + MapperClone + Snapshot {
    /// CPU read in `$4020-$FFFF`. `None` means the board does not drive
    /// the bus (open bus). Must not have side effects: it also serves
    /// debugger peeks and bus-conflict lookups.
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8>;

    /// CPU write in `$4020-$FFFF`: PRG RAM and bank registers.
    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8);

    /// PPU read in `$0000-$1FFF`. Default: the first 8K of CHR, unbanked.
    fn chr_read(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.chr_read(CHR_BANK_8K, 0, addr)
    }

    /// PPU write in `$0000-$1FFF`; only CHR RAM is writable. Default: the
    /// first 8K of CHR, unbanked.
    fn chr_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        mem.chr_write(CHR_BANK_8K, 0, addr, value);
    }

    /// Current nametable mirroring. Default: as wired in the header.
    fn mirroring(&self, mem: &CartMemory) -> Mirroring {
        mem.mirroring
    }

    /// Called by [`Nes::step`] before each CPU instruction with the CPU
    /// cycle count at its start, so a board can tell the writes of one
    /// instruction from another (MMC1 drops the second write of a
    /// read-modify-write).
    ///
    /// [`Nes::step`]: crate::Nes::step
    fn begin_instruction(&mut self, cpu_cycle: u64) {
        let _ = cpu_cycle;
    }

    /// Level of the board's IRQ output (`true` = asserted). [`Nes::step`]
    /// forwards it to the CPU after every instruction.
    ///
    /// [`Nes::step`]: crate::Nes::step
    fn irq_pending(&self) -> bool {
        false
    }

    /// Called with every address the PPU puts on its bus while rendering
    /// (nametable, attribute and pattern fetches, including the sprite
    /// fetches for empty slots) and on `PPUDATA` accesses. `ppu_cycle` is
    /// a dot counter that never wraps, so a board can filter A12 (bit 12)
    /// rising edges by how long A12 stayed low (MMC3 scanline counter).
    fn notify_ppu_a12(&mut self, addr: u16, ppu_cycle: u64) {
        let _ = (addr, ppu_cycle);
    }

    /// Called by [`Nes::reset`] (the console's reset button). Boards whose
    /// registers are cleared by the reset line (many multicarts return to
    /// their menu) override this; the default keeps every register, as on
    /// boards that only reset at power-on.
    ///
    /// [`Nes::reset`]: crate::Nes::reset
    fn reset(&mut self) {}
}

/// Lets `Box<dyn Mapper>` be cloned; implemented for every `Clone`
/// mapper, so boards only need `#[derive(Clone)]`.
pub trait MapperClone {
    fn clone_box(&self) -> Box<dyn Mapper>;
}

impl<T: Mapper + Clone + 'static> MapperClone for T {
    fn clone_box(&self) -> Box<dyn Mapper> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn Mapper> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// 1K CHR bank.
pub const CHR_BANK_1K: usize = 1024;
/// 8K CHR bank.
pub const CHR_BANK_8K: usize = 8 * 1024;
/// 8K PRG bank.
pub const PRG_BANK_8K: usize = 8 * 1024;
/// 16K PRG bank.
pub const PRG_BANK_16K: usize = 16 * 1024;

/// ROM and RAM on the cartridge, shared by all boards.
#[derive(Debug, Clone)]
pub struct CartMemory {
    pub prg_rom: Vec<u8>,
    /// CHR ROM, or CHR RAM when `chr_is_ram` is set.
    pub chr: Vec<u8>,
    pub chr_is_ram: bool,
    /// PRG RAM (8K); each board decides whether and where to map it.
    pub prg_ram: Vec<u8>,
    /// Mirroring from the header (solder pads or hardwired).
    pub mirroring: Mirroring,
}

impl CartMemory {
    /// Number of `bank_size` PRG ROM banks (at least 1).
    pub fn prg_banks(&self, bank_size: usize) -> usize {
        (self.prg_rom.len() / bank_size).max(1)
    }

    /// Number of `bank_size` CHR banks (at least 1).
    pub fn chr_banks(&self, bank_size: usize) -> usize {
        (self.chr.len() / bank_size).max(1)
    }

    /// Byte `addr % bank_size` of PRG ROM bank `bank`, which wraps at the
    /// ROM size (boards leave the extra bank bits unconnected). `None`
    /// without PRG ROM.
    pub fn prg_read(&self, bank_size: usize, bank: usize, addr: u16) -> Option<u8> {
        banked(self.prg_rom.len(), bank_size, bank, addr).map(|i| self.prg_rom[i])
    }

    /// Byte `addr % bank_size` of CHR bank `bank` (wrapping); 0 without
    /// CHR.
    pub fn chr_read(&self, bank_size: usize, bank: usize, addr: u16) -> u8 {
        banked(self.chr.len(), bank_size, bank, addr).map_or(0, |i| self.chr[i])
    }

    /// Writes CHR bank `bank` when it is RAM; CHR ROM ignores writes.
    pub fn chr_write(&mut self, bank_size: usize, bank: usize, addr: u16, value: u8) {
        if !self.chr_is_ram {
            return;
        }
        if let Some(i) = banked(self.chr.len(), bank_size, bank, addr) {
            self.chr[i] = value;
        }
    }

    /// PRG RAM for `addr` in `$6000-$7FFF`, mirrored if smaller than 8K.
    /// `None` without PRG RAM.
    pub fn prg_ram_read(&self, addr: u16) -> Option<u8> {
        let len = self.prg_ram.len();
        (len != 0).then(|| self.prg_ram[usize::from(addr & 0x1FFF) % len])
    }

    /// Writes PRG RAM for `addr` in `$6000-$7FFF`.
    pub fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let len = self.prg_ram.len();
        if len != 0 {
            self.prg_ram[usize::from(addr & 0x1FFF) % len] = value;
        }
    }
}

/// Index of `addr` within bank `bank` of a `len`-byte memory split into
/// `bank_size` banks, or `None` when the memory is empty.
fn banked(len: usize, bank_size: usize, bank: usize, addr: u16) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let banks = (len / bank_size).max(1);
    let index = (bank % banks) * bank_size + usize::from(addr) % bank_size;
    Some(index % len)
}

/// AND bus conflict: on boards whose ROM is enabled during register
/// writes, the CPU's value and the ROM byte at `addr` fight, and the
/// register latches their AND (NESdev wiki, "Bus conflict"). `rom` is the
/// byte the board drives at the written address.
pub fn bus_conflict(rom: Option<u8>, value: u8) -> u8 {
    value & rom.unwrap_or(0xFF)
}

/// Whether a discrete-logic board (UxROM, CNROM, ...) has AND bus
/// conflicts: NES 2.0 submapper 1 means none, 2 means AND conflicts and 0
/// (also every iNES file) is unspecified, which we treat as conflicts like
/// the original boards.
pub fn has_bus_conflicts(header: &Header) -> bool {
    header.submapper != 1
}
