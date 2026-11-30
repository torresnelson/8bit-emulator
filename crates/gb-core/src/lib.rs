//! Game Boy (DMG) and Game Boy Color (CGB) hardware except the CPU.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM and RAM buffers). It never panics on bad ROM data: loading reports
//! an [`Error`].

#![no_std]

extern crate alloc;

mod cartridge;
pub mod mbc;

#[cfg(test)]
mod tests;

use core::fmt;

pub use cartridge::{
    CartType, Cartridge, CgbSupport, HEADER_END, HEADER_START, Header, MBC2_RAM_SIZE, MbcKind,
    RAM_BANK_SIZE, ROM_BANK_SIZE,
};
pub use mbc::{Mbc, Rtc};

/// Errors from loading a ROM or a save file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The image is shorter than the header (or its declared ROM size).
    Truncated { expected: usize, actual: usize },
    /// Cartridge type byte `$0147` names a board this core lacks.
    UnsupportedCartType { code: u8 },
    /// ROM size byte `$0148` is not `$00-$08`.
    UnsupportedRomSize { code: u8 },
    /// RAM size byte `$0149` is not `$00-$05`.
    UnsupportedRamSize { code: u8 },
    /// The cartridge has no battery-backed RAM to load a save into.
    NoBatteryRam,
    /// A save file does not match the cartridge RAM size.
    SaveSize { expected: usize, actual: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::Truncated { expected, actual } => {
                write!(f, "ROM is {actual} bytes, header needs {expected}")
            }
            Error::UnsupportedCartType { code } => {
                write!(f, "cartridge type ${code:02X} is not supported")
            }
            Error::UnsupportedRomSize { code } => write!(f, "ROM size code ${code:02X} is invalid"),
            Error::UnsupportedRamSize { code } => write!(f, "RAM size code ${code:02X} is invalid"),
            Error::NoBatteryRam => write!(f, "cartridge has no battery-backed RAM"),
            Error::SaveSize { expected, actual } => {
                write!(f, "save is {actual} bytes, cartridge RAM is {expected}")
            }
        }
    }
}

impl core::error::Error for Error {}
