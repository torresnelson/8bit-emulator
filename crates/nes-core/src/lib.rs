//! NES core: cartridge loading and the CPU side of the machine.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM buffers). Current scope (milestone 2): the 2A03 CPU (a
//! [`mos6502::Cpu`] with decimal mode disabled), 2K of work RAM, iNES /
//! NES 2.0 header parsing and mapper 0 (NROM). The PPU and APU are not
//! emulated yet: their registers read as open bus and ignore writes. That
//! is enough to run `nestest.nes` in automation mode.
//!
//! CPU memory map (NESdev wiki, "CPU memory map"):
//!
//! | Range         | Device                                       |
//! |---------------|----------------------------------------------|
//! | `$0000-$07FF` | 2K work RAM, mirrored up to `$1FFF`          |
//! | `$2000-$3FFF` | PPU registers (stub)                         |
//! | `$4000-$401F` | APU and I/O registers (stub)                 |
//! | `$4020-$7FFF` | cartridge expansion / PRG RAM (open bus here) |
//! | `$8000-$FFFF` | PRG ROM                                      |

#![no_std]

extern crate alloc;

mod cartridge;

#[cfg(test)]
mod tests;

use core::fmt;

pub use cartridge::{
    CHR_UNIT, Cartridge, Format, HEADER_SIZE, Header, Mirroring, PRG_UNIT, TRAINER_SIZE,
};
pub use mos6502;
use mos6502::{Bus, Config, Cpu};

/// Size of the CPU work RAM.
pub const RAM_SIZE: usize = 2048;
/// Entry point of nestest's automation mode (no PPU needed).
pub const NESTEST_START: u16 = 0xC000;

/// Errors from loading or running a ROM. The core never panics on bad ROM
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The file does not start with `NES\x1A`.
    BadMagic,
    /// The file is shorter than its header says.
    Truncated { expected: usize, actual: usize },
    /// The mapper is not implemented.
    UnsupportedMapper { mapper: u16 },
    /// The PRG ROM size is not valid for the mapper.
    UnsupportedPrgSize { size: usize },
    /// NES 2.0 exponent-multiplier ROM size notation.
    UnsupportedSizeEncoding,
    /// The CPU hit an opcode it cannot execute.
    Cpu(mos6502::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::BadMagic => write!(f, "not an iNES file (bad magic)"),
            Error::Truncated { expected, actual } => {
                write!(f, "file is {actual} bytes, header needs {expected}")
            }
            Error::UnsupportedMapper { mapper } => {
                write!(f, "mapper {mapper} is not supported (only mapper 0, NROM)")
            }
            Error::UnsupportedPrgSize { size } => {
                write!(f, "PRG ROM size {size} is not valid for NROM (16K or 32K)")
            }
            Error::UnsupportedSizeEncoding => {
                write!(f, "NES 2.0 exponent ROM size notation is not supported")
            }
            Error::Cpu(e) => write!(f, "CPU: {e}"),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Error::Cpu(e) => Some(e),
            _ => None,
        }
    }
}

impl From<mos6502::Error> for Error {
    fn from(e: mos6502::Error) -> Self {
        Error::Cpu(e)
    }
}

/// The CPU address space: work RAM, stubbed PPU/APU registers and the
/// cartridge.
#[derive(Debug, Clone)]
pub struct NesBus {
    pub ram: [u8; RAM_SIZE],
    pub cartridge: Cartridge,
    /// Last value driven on the data bus, returned for unmapped reads.
    open_bus: u8,
}

impl NesBus {
    pub fn new(cartridge: Cartridge) -> Self {
        NesBus {
            ram: [0; RAM_SIZE],
            cartridge,
            open_bus: 0,
        }
    }

    /// Reads without side effects (for debuggers and trace formatting).
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => self.ram[usize::from(addr) & (RAM_SIZE - 1)],
            // PPU, APU and I/O registers are not emulated yet.
            0x2000..=0x401F => self.open_bus,
            _ => self.cartridge.cpu_read(addr).unwrap_or(self.open_bus),
        }
    }
}

impl Bus for NesBus {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.peek(addr);
        self.open_bus = value;
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.open_bus = value;
        if let 0x0000..=0x1FFF = addr {
            self.ram[usize::from(addr) & (RAM_SIZE - 1)] = value;
        }
        // PPU/APU writes are ignored for now; NROM has no registers.
    }
}

/// A NES: the 2A03 CPU wired to [`NesBus`].
#[derive(Debug, Clone)]
pub struct Nes {
    pub cpu: Cpu,
    pub bus: NesBus,
}

impl Nes {
    /// Powers on with `cartridge` inserted and runs the reset sequence, so
    /// `PC` holds the reset vector, `SP = $FD`, `P = $24` and the cycle
    /// counter is 7.
    pub fn new(cartridge: Cartridge) -> Self {
        let mut nes = Nes {
            cpu: Cpu::with_config(Config::RP2A03),
            bus: NesBus::new(cartridge),
        };
        nes.cpu.reset(&mut nes.bus);
        nes
    }

    /// Parses an iNES image and powers on.
    pub fn from_ines(data: &[u8]) -> Result<Self, Error> {
        Ok(Nes::new(Cartridge::from_ines(data)?))
    }

    /// Presses the reset button.
    pub fn reset(&mut self) {
        self.cpu.reset(&mut self.bus);
    }

    /// Runs one CPU instruction and returns its cycles.
    pub fn step(&mut self) -> Result<u32, Error> {
        Ok(self.cpu.step(&mut self.bus)?)
    }
}
