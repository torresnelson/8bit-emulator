//! Game Boy Advance core: cartridge loading, the 32-bit memory map,
//! waitstates, interrupts, timers, DMA, the keypad, and the wiring of
//! the PPU (`gba-ppu`), APU (`gba-apu`) and save chip (`gba-save`).
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM and RAM buffers). [`Bus`] owns the memories and devices:
//!
//! - the CPU calls [`Bus::read8`]/[`Bus::read16`]/[`Bus::read32`] and the
//!   matching writes (addresses are force-aligned here; the CPU rotates
//!   misaligned loads itself), charges [`Bus::access_cycles`] per access,
//!   reports its PC with [`Bus::set_pc`] (BIOS read protection) and the
//!   last prefetched opcode with [`Bus::set_open_bus`];
//! - after each instruction the system calls [`Bus::step_timers`] with
//!   the elapsed cycles (timer 0/1 overflows feed the sound FIFOs and
//!   trigger their DMA), [`Bus::run_pending_dma`], and checks
//!   [`Bus::irq_pending`], [`Bus::take_halt`] and [`Bus::halt_wakeup`];
//! - display and sound registers go to [`Bus::ppu`] and [`Bus::apu`];
//!   PPU events come back through [`Bus::request_irq`] and
//!   [`Bus::dma_trigger`].
//!
//! Memory map (GBATEK "GBA Memory Map"):
//!
//! | Range                     | Device                                  |
//! |---------------------------|-----------------------------------------|
//! | `0x00000000-0x00003FFF`   | BIOS (16 KiB, read-protected)           |
//! | `0x02000000-0x02FFFFFF`   | EWRAM 256 KiB, mirrored                 |
//! | `0x03000000-0x03FFFFFF`   | IWRAM 32 KiB, mirrored                  |
//! | `0x04000000-0x040003FF`   | I/O registers                           |
//! | `0x05000000-0x05FFFFFF`   | palette RAM 1 KiB, mirrored             |
//! | `0x06000000-0x06FFFFFF`   | VRAM 96 KiB, mirrored per 128 KiB       |
//! | `0x07000000-0x07FFFFFF`   | OAM 1 KiB, mirrored                     |
//! | `0x08000000-0x0DFFFFFF`   | Game Pak ROM, waitstates 0/1/2          |
//! | `0x0E000000-0x0FFFFFFF`   | Game Pak SRAM (8-bit bus), mirrored     |
//!
//! Anything else reads the open-bus value ([`Bus::set_open_bus`]).

#![no_std]

extern crate alloc;

mod bios;
mod bus;
mod cartridge;
mod dma;
pub mod irq;
pub mod keypad;
mod state;
mod system;
mod timer;
mod waitstate;

#[cfg(test)]
mod tests;

use core::fmt;

pub use bus::{
    BIOS_SIZE, Bus, DEFAULT_BIOS_LATCH, DISPLAY_REGS_END, EWRAM_SIZE, HaltMode, IO_SIZE,
    IWRAM_SIZE, OAM_SIZE, PALETTE_SIZE, SOUND_REGS_END, SOUND_REGS_START, VRAM_SIZE, vram_offset,
};
pub use cartridge::{
    Cartridge, HEADER_SIZE, Header, MAX_ROM_SIZE, SaveType, detect_save_type, header_checksum,
};
pub use dma::{DmaChannel, DmaTrigger};
pub use state::{STATE_TAG, STATE_VERSION};
pub use system::{CLOCK_HZ, FRAME_RATE, Gba, bgr555_to_rgb};
pub use timer::{Timer, Timers};
pub use waitstate::{Width, access_cycles};

/// Errors from loading a cartridge or BIOS image. The core never panics
/// on bad input data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The image is too small to hold the 192-byte cartridge header.
    RomTooSmall { size: usize },
    /// The image is larger than the 32 MiB Game Pak address space.
    RomTooLarge { size: usize },
    /// The header complement check byte at `0xBD` does not match the
    /// header contents (the real BIOS refuses to boot such a cartridge).
    BadHeaderChecksum { expected: u8, found: u8 },
    /// A BIOS image must be exactly 16 KiB.
    BadBiosSize { size: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::RomTooSmall { size } => {
                write!(f, "ROM image of {size} bytes is too small for a GBA header")
            }
            Error::RomTooLarge { size } => {
                write!(f, "ROM image of {size} bytes is larger than 32 MiB")
            }
            Error::BadHeaderChecksum { expected, found } => write!(
                f,
                "header checksum is {found:#04x}, expected {expected:#04x}"
            ),
            Error::BadBiosSize { size } => {
                write!(f, "BIOS image is {size} bytes, expected 16384")
            }
        }
    }
}

impl core::error::Error for Error {}
