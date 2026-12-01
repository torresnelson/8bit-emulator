//! Game Boy (DMG) and Game Boy Color (CGB) hardware except the CPU.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM and RAM buffers). It never panics on bad ROM data: loading reports
//! an [`Error`].
//!
//! [`GbBus`] is the CPU's view of the machine: the memory map, I/O
//! registers, IF / IE, timer, joypad, serial port, PPU, OAM DMA and CGB
//! HDMA. A CPU core drives it with [`GbBus::read`], [`GbBus::write`] and
//! [`GbBus::tick`] (one call per M-cycle), dispatches
//! [`GbBus::pending_interrupts`] and calls [`GbBus::speed_switch`] from
//! `STOP`. Sound comes from the [`gb_apu`] crate ([`GbBus::apu`]).
//!
//! [`GameBoy`] wires the [`sm83`] CPU to the bus: load a ROM, run frames,
//! read the frame buffer, press buttons. [`GameBoy::save_state`] and
//! [`GameBoy::load_state`] snapshot the whole machine (without the ROM)
//! in the shared [`retro_state`] format; every device implements
//! [`retro_state::Snapshot`].
//!
//! Model: [`Model::for_cartridge`] picks CGB for CGB-aware cartridges.
//! DMG-only cartridges on a CGB run in plain DMG mode (the CGB boot ROM's
//! compatibility palettes are not emulated).

#![no_std]

extern crate alloc;

mod apu;
mod bus;
mod cartridge;
mod joypad;
pub mod mbc;
mod ppu;
mod serial;
mod system;
mod timer;

#[cfg(test)]
mod tests;

use core::fmt;

pub use bus::{
    GbBus, HDMA_BLOCK_MCYCLES, HRAM_SIZE, OAM_DMA_MCYCLES, POST_BOOT_DMG_COUNTER,
    SPEED_SWITCH_MCYCLES, WRAM_SIZE,
};
pub use cartridge::{
    CartType, Cartridge, CgbSupport, HEADER_END, HEADER_START, Header, MBC2_RAM_SIZE, MbcKind,
    RAM_BANK_SIZE, ROM_BANK_SIZE,
};
/// The APU crate, re-exported for frontends.
pub use gb_apu;
pub use joypad::{Joypad, buttons};
pub use mbc::{Mbc, Rtc};
pub use ppu::{
    DMG_GREEN, DMG_GREY, DOTS_PER_FRAME, DOTS_PER_LINE, LCD_ON_LINE_DOTS, LINES_PER_FRAME, LY_DOT,
    MODE2_DOT, MODE3_DOT, MODE3_MIN_DOTS, Mode, OAM_SCAN_DOTS, OAM_SIZE, Ppu, RENDER_DOT,
    SCREEN_HEIGHT, SCREEN_WIDTH, VRAM_SIZE, lcdc, rgb555_to_rgb888, stat,
};
/// Save-state errors ([`GameBoy::load_state`]).
pub use retro_state::StateError;
pub use serial::Serial;
/// The CPU crate, re-exported for frontends and debuggers.
pub use sm83;
pub use system::{FRAME_RATE, GameBoy, STATE_VERSION};
pub use timer::Timer;

/// CPU clock in Hz at normal speed (dots per second).
pub const CLOCK_HZ: u32 = mbc::CLOCK_HZ;

/// Interrupt bits in IF (`$FF0F`) and IE (`$FFFF`), in priority order
/// (bit 0 first). Vector = `$40 + 8 * bit`.
pub mod interrupt {
    pub const VBLANK: u8 = 0x01;
    pub const STAT: u8 = 0x02;
    pub const TIMER: u8 = 0x04;
    pub const SERIAL: u8 = 0x08;
    pub const JOYPAD: u8 = 0x10;
    /// All five sources.
    pub const ALL: u8 = 0x1F;

    /// Handler address for the single interrupt bit `bit`
    /// (`$40/$48/$50/$58/$60`), or `None` if `bit` is not one source.
    pub fn vector(bit: u8) -> Option<u16> {
        if bit.count_ones() != 1 || bit & ALL == 0 {
            return None;
        }
        Some(0x40 + 8 * bit.trailing_zeros() as u16)
    }
}

/// Hardware model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Model {
    /// Original Game Boy.
    Dmg,
    /// Game Boy Color.
    Cgb,
}

impl Model {
    /// CGB for cartridges whose header flags CGB support, else DMG.
    pub fn for_cartridge(cartridge: &Cartridge) -> Model {
        match cartridge.header().cgb {
            CgbSupport::DmgOnly => Model::Dmg,
            _ => Model::Cgb,
        }
    }
}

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
    /// The CPU hit an unused opcode (real hardware locks up).
    Cpu(sm83::Error),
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
            Error::Cpu(e) => write!(f, "CPU stopped: {e}"),
        }
    }
}

impl core::error::Error for Error {}
