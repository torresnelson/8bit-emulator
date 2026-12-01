//! Standard SNES controller (two 4021-style shift registers, 16 bits).
//!
//! Reference: fullsnes "SNES Controllers I/O Ports" and SNESdev wiki
//! "Standard controller". Writing 1 then 0 to bit 0 of `$4016` latches
//! the buttons; each read of `$4016`/`$4017` returns the next bit in
//! bit 0, in the order B, Y, Select, Start, Up, Down, Left, Right, A, X,
//! L, R, then four ID bits (0) and 1s after 16 reads. Auto-read stores
//! the same 16 bits, first bit in bit 15, in `$4218-$421F`.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

/// Button masks for [`Joypad::set_buttons`]; the same layout as the
/// auto-read registers (`JOY1H:JOY1L`).
pub mod buttons {
    pub const B: u16 = 0x8000;
    pub const Y: u16 = 0x4000;
    pub const SELECT: u16 = 0x2000;
    pub const START: u16 = 0x1000;
    pub const UP: u16 = 0x0800;
    pub const DOWN: u16 = 0x0400;
    pub const LEFT: u16 = 0x0200;
    pub const RIGHT: u16 = 0x0100;
    pub const A: u16 = 0x0080;
    pub const X: u16 = 0x0040;
    pub const L: u16 = 0x0020;
    pub const R: u16 = 0x0010;
    /// The 12 real buttons; the low 4 bits are the controller ID (0).
    pub const ALL: u16 = 0xFFF0;
}

/// One standard controller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Joypad {
    buttons: u16,
    shift: u16,
    latch: bool,
}

impl Joypad {
    pub const fn new() -> Self {
        Joypad {
            buttons: 0,
            shift: 0,
            latch: false,
        }
    }

    /// Sets the pressed buttons ([`buttons`] masks; the ID bits are
    /// ignored).
    pub fn set_buttons(&mut self, mask: u16) {
        self.buttons = mask & buttons::ALL;
        if self.latch {
            self.shift = self.buttons;
        }
    }

    pub fn buttons(&self) -> u16 {
        self.buttons
    }

    /// Latch line (`$4016` bit 0). While high the shift register keeps
    /// reloading the buttons.
    pub fn set_latch(&mut self, high: bool) {
        self.latch = high;
        if high {
            self.shift = self.buttons;
        }
    }

    /// Clocks one bit out; 1s once all 16 have been read.
    pub fn read_bit(&mut self) -> u8 {
        if self.latch {
            return u8::from(self.buttons & 0x8000 != 0);
        }
        let bit = u8::from(self.shift & 0x8000 != 0);
        self.shift = (self.shift << 1) | 1;
        bit
    }

    /// Bit the next [`Joypad::read_bit`] returns, without clocking.
    pub fn peek_bit(&self) -> u8 {
        u8::from(self.shift & 0x8000 != 0)
    }
}

impl Snapshot for Joypad {
    fn save(&self, w: &mut StateWriter) {
        w.write_u16(self.buttons);
        w.write_u16(self.shift);
        w.write_bool(self.latch);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.buttons = r.read_u16()? & buttons::ALL;
        self.shift = r.read_u16()?;
        self.latch = r.read_bool()?;
        Ok(())
    }
}
