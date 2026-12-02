//! Standard NES controller (4021 shift register).
//!
//! Reference: NESdev wiki "Standard controller" and "Controller reading".
//! Writing 1 to bit 0 of `$4016` holds the shift registers of both pads in
//! "load" mode; writing 0 latches the buttons. Each read of `$4016`
//! (port 1) or `$4017` (port 2) returns the next button in bit 0, in the
//! order A, B, Select, Start, Up, Down, Left, Right; after 8 reads an
//! official pad returns 1.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

/// Button bit masks for [`Controller::set_buttons`], in report order.
pub mod buttons {
    pub const A: u8 = 0x01;
    pub const B: u8 = 0x02;
    pub const SELECT: u8 = 0x04;
    pub const START: u8 = 0x08;
    pub const UP: u8 = 0x10;
    pub const DOWN: u8 = 0x20;
    pub const LEFT: u8 = 0x40;
    pub const RIGHT: u8 = 0x80;
}

/// One standard controller.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Controller {
    buttons: u8,
    shift: u8,
    strobe: bool,
}

impl Controller {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the pressed buttons (a mask of [`buttons`] constants).
    pub fn set_buttons(&mut self, pressed: u8) {
        self.buttons = pressed;
        if self.strobe {
            self.shift = pressed;
        }
    }

    /// Currently pressed buttons.
    pub fn buttons(&self) -> u8 {
        self.buttons
    }

    /// Strobe input level (OUT0): high holds the shift register loaded.
    pub fn strobe(&self) -> bool {
        self.strobe
    }

    /// Strobe write (bit 0 of the value written to `$4016`).
    pub fn write_strobe(&mut self, value: u8) {
        self.strobe = value & 1 != 0;
        if self.strobe {
            self.shift = self.buttons;
        }
    }

    /// Serial read: returns the next button state in bit 0 (bits 1-7 are
    /// 0; the bus adds open-bus bits).
    pub fn read(&mut self) -> u8 {
        if self.strobe {
            return self.buttons & 1;
        }
        let bit = self.shift & 1;
        self.shift = (self.shift >> 1) | 0x80;
        bit
    }
}

impl Snapshot for Controller {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.buttons);
        w.write_u8(self.shift);
        w.write_bool(self.strobe);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.buttons = r.read_u8()?;
        self.shift = r.read_u8()?;
        self.strobe = r.read_bool()?;
        Ok(())
    }
}
