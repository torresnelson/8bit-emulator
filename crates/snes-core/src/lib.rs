//! SNES core: cartridge loading, the 24-bit memory map, the CPU I/O
//! registers, master clock timing, DMA/HDMA, the PPU and the joypads,
//! plus [`Snes`], the whole machine with the `wdc65816` CPU and the
//! `snes-apu` sound module wired in.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM, RAM and frame buffers). The 65816 main CPU and the SPC700/S-DSP
//! sound side live in their own crates and are wired in by [`Snes`]:
//! the CPU drives [`SnesBus`] through [`SnesBus::read`], [`SnesBus::write`],
//! [`SnesBus::memory_speed`] and [`SnesBus::step`], polls
//! [`SnesBus::take_nmi`] / [`SnesBus::irq_line`] and runs
//! [`SnesBus::run_pending_dma`] after writes that arm DMA. The sound side
//! plugs in through [`ApuPort`].
//!
//! Memory map (banks `$00-$3F` and `$80-$BF`, fullsnes "SNES Memory
//! Map"):
//!
//! | Range         | Device                                          |
//! |---------------|-------------------------------------------------|
//! | `$0000-$1FFF` | first 8K of WRAM                                |
//! | `$2100-$213F` | PPU (B-bus)                                     |
//! | `$2140-$217F` | APU ports, 4 mirrored                           |
//! | `$2180-$2183` | WRAM data port and address                      |
//! | `$4016-$4017` | serial joypad ports                             |
//! | `$4200-$421F` | CPU I/O: NMI/IRQ, multiply/divide, DMA enables  |
//! | `$4300-$437F` | DMA channel registers                           |
//! | `$6000-$7FFF` | HiROM SRAM (banks `$20-$3F`)                    |
//! | `$8000-$FFFF` | cartridge ROM                                   |
//!
//! Banks `$7E-$7F` are the full 128K WRAM; the rest is cartridge space
//! decoded by [`Cartridge::decode`] per [`MapMode`]. Anything unmapped
//! reads the last data bus value (open bus).
//!
//! Super FX boards ([`SuperFxBoard`], the `snes-superfx` GSU) add the
//! GSU registers and cache RAM at `$3000-$34FF`, put the first 8K of
//! the Game Pak RAM at `$6000-$7FFF` and all of it at banks `$70-$71`,
//! and map the ROM both LoROM style and linearly at `$40-$5F`.

#![no_std]

extern crate alloc;

mod apu_port;
mod bus;
mod cartridge;
mod dma;
mod joypad;
mod ppu;
mod state;
mod system;

#[cfg(test)]
mod tests;

use core::fmt;

pub use apu_port::{ApuLatches, ApuPort};
pub use bus::{
    AUTO_JOYPAD_CYCLES, DOTS_PER_LINE, Dsp1Board, LINES_NTSC, LINES_PAL, MASTER_CLOCK_NTSC,
    MASTER_CLOCK_PAL, MASTER_CYCLES_PER_LINE, SnesBus, SuperFxBoard, WRAM_SIZE, dot_at, nmitimen,
};
pub use cartridge::{
    COPIER_HEADER_SIZE, CartAddr, Cartridge, Coprocessor, DEFAULT_SUPERFX_RAM_SIZE, EXHIROM_HEADER,
    HIROM_HEADER, Header, LOROM_HEADER, MAX_SRAM_SIZE, MAX_SUPERFX_RAM_SIZE, MapMode, Region,
    detect_header, mirror, score_header, strip_copier_header, superfx_ram_size,
};
pub use dma::{DmaChannel, TRANSFER_PATTERNS, dmap};
pub use joypad::{Joypad, buttons};
pub use ppu::{
    MAX_HEIGHT, MAX_WIDTH, OAM_SIZE, Ppu, SCREEN_HEIGHT, SCREEN_HEIGHT_OVERSCAN, SCREEN_WIDTH,
    VRAM_WORDS, bgr555_to_rgb, inidisp,
};
pub use retro_state::StateError;
pub use snes_apu::SnesApu;
pub use snes_dsp1::{Dsp1, Dsp1Map, Dsp1Port};
pub use snes_superfx::Gsu;
pub use state::STATE_VERSION;
pub use system::{FRAME_RATE_NTSC, FRAME_RATE_PAL, IDLE_CYCLE, Snes, SnesApuPort};
pub use wdc65816::{Cpu, RunState};

/// Errors from loading a cartridge. The core never panics on bad ROM
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The image is too small to hold a header (after removing a copier
    /// header).
    RomTooSmall { size: usize },
    /// The board needs a coprocessor that is not emulated.
    UnsupportedCoprocessor(Coprocessor),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::RomTooSmall { size } => {
                write!(
                    f,
                    "ROM image of {size} bytes is too small for a SNES header"
                )
            }
            Error::UnsupportedCoprocessor(c) => {
                write!(f, "cartridge coprocessor {c:?} is not supported")
            }
        }
    }
}

impl core::error::Error for Error {}
