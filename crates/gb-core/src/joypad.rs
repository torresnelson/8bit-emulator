//! Joypad register P1 (`$FF00`).
//!
//! Bits 5 and 4 select the button and d-pad lines (0 = selected); bits
//! 3-0 read the selected lines, 0 = pressed. A line going from 1 to 0
//! requests the joypad interrupt.
//!
//! Reference: Pan Docs, "Joypad Input".

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

/// Button bits for [`Joypad::set_buttons`] (1 = pressed).
pub mod buttons {
    pub const RIGHT: u8 = 0x01;
    pub const LEFT: u8 = 0x02;
    pub const UP: u8 = 0x04;
    pub const DOWN: u8 = 0x08;
    pub const A: u8 = 0x10;
    pub const B: u8 = 0x20;
    pub const SELECT: u8 = 0x40;
    pub const START: u8 = 0x80;
}

/// P1 select bits and the host's button state.
#[derive(Debug, Clone)]
pub struct Joypad {
    /// Bits 4-5 as written.
    select: u8,
    /// [`buttons`] mask, 1 = pressed.
    pressed: u8,
}

impl Default for Joypad {
    fn default() -> Self {
        Self::new()
    }
}

impl Joypad {
    pub fn new() -> Self {
        Joypad {
            select: 0x30,
            pressed: 0,
        }
    }

    /// Low nibble as the CPU sees it (active low).
    fn lines(&self) -> u8 {
        let mut lines = 0x0F;
        if self.select & 0x10 == 0 {
            lines &= !(self.pressed & 0x0F);
        }
        if self.select & 0x20 == 0 {
            lines &= !(self.pressed >> 4);
        }
        lines
    }

    pub fn read(&self) -> u8 {
        0xC0 | self.select | self.lines()
    }

    /// Writes the select bits. Returns `true` when a line falls
    /// (interrupt).
    pub fn write(&mut self, value: u8) -> bool {
        let before = self.lines();
        self.select = value & 0x30;
        before & !self.lines() != 0
    }

    /// Sets the pressed buttons ([`buttons`] mask). Returns `true` when a
    /// selected line falls (interrupt).
    pub fn set_buttons(&mut self, pressed: u8) -> bool {
        let before = self.lines();
        self.pressed = pressed;
        before & !self.lines() != 0
    }

    pub fn buttons(&self) -> u8 {
        self.pressed
    }
}

impl Snapshot for Joypad {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.select);
        w.write_u8(self.pressed);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.select = r.read_u8()? & 0x30;
        self.pressed = r.read_u8()?;
        Ok(())
    }
}
