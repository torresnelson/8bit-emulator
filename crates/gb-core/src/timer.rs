//! DIV / TIMA / TMA / TAC timer.
//!
//! DIV is the upper byte of a 16-bit counter that counts CPU T-cycles
//! (so it runs twice as fast in CGB double speed). TIMA counts falling
//! edges of one counter bit (picked by TAC) AND-ed with the TAC enable
//! bit, so writing DIV or TAC can increment TIMA. When TIMA overflows it
//! reads `$00` for one M-cycle; the next M-cycle it is reloaded from TMA
//! and the timer interrupt is requested. A TIMA write in the `$00` cycle
//! cancels the reload; in the reload cycle TIMA writes are ignored and
//! TMA writes go to TIMA too.
//!
//! The timer steps per M-cycle. The bus calls [`Timer::tick_mcycle`]
//! before the CPU's access in the same M-cycle.
//!
//! Reference: Pan Docs, "Timer and Divider Registers" and "Timer
//! obscure behaviour"; Gekkio, "Game Boy: Complete Technical Reference".

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

/// Timer state.
#[derive(Debug, Clone)]
pub struct Timer {
    counter: u16,
    tima: u8,
    tma: u8,
    tac: u8,
    /// TIMA overflowed this M-cycle; reload on the next one.
    overflow: bool,
    /// TIMA was reloaded from TMA during the current M-cycle.
    reloading: bool,
}

impl Timer {
    /// A timer whose internal counter starts at `counter` (DIV is its
    /// upper byte).
    pub fn new(counter: u16) -> Self {
        Timer {
            counter,
            tima: 0,
            tma: 0,
            tac: 0,
            overflow: false,
            reloading: false,
        }
    }

    /// The full 16-bit internal counter.
    pub fn counter(&self) -> u16 {
        self.counter
    }

    pub fn div(&self) -> u8 {
        (self.counter >> 8) as u8
    }

    pub fn tima(&self) -> u8 {
        self.tima
    }

    /// The signal whose falling edge increments TIMA.
    fn signal(&self) -> bool {
        let bit = match self.tac & 0x03 {
            0 => 9,
            1 => 3,
            2 => 5,
            _ => 7,
        };
        self.tac & 0x04 != 0 && self.counter & (1 << bit) != 0
    }

    fn increment_tima(&mut self) {
        let (value, overflow) = self.tima.overflowing_add(1);
        self.tima = value;
        if overflow {
            self.overflow = true;
        }
    }

    /// Advances one M-cycle (4 counter steps). Returns `true` when the
    /// timer interrupt is requested.
    pub fn tick_mcycle(&mut self) -> bool {
        self.reloading = false;
        let mut irq = false;
        if self.overflow {
            self.overflow = false;
            self.tima = self.tma;
            self.reloading = true;
            irq = true;
        }
        let before = self.signal();
        self.counter = self.counter.wrapping_add(4);
        if before && !self.signal() {
            self.increment_tima();
        }
        irq
    }

    /// Reads `$FF04-$FF07`.
    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0xFF04 => self.div(),
            0xFF05 => self.tima,
            0xFF06 => self.tma,
            0xFF07 => 0xF8 | self.tac,
            _ => 0xFF,
        }
    }

    /// Writes `$FF04-$FF07`.
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF04 => {
                let before = self.signal();
                self.counter = 0;
                if before {
                    self.increment_tima();
                }
            }
            0xFF05 => {
                if !self.reloading {
                    self.tima = value;
                    self.overflow = false;
                }
            }
            0xFF06 => {
                self.tma = value;
                if self.reloading {
                    self.tima = value;
                }
            }
            0xFF07 => {
                let before = self.signal();
                self.tac = value & 0x07;
                if before && !self.signal() {
                    self.increment_tima();
                }
            }
            _ => {}
        }
    }

    /// Clears the internal counter (CGB speed switch), like a DIV write
    /// but without the falling-edge increment.
    pub fn reset_counter(&mut self) {
        self.counter = 0;
    }
}

impl Snapshot for Timer {
    fn save(&self, w: &mut StateWriter) {
        w.write_u16(self.counter);
        w.write_u8(self.tima);
        w.write_u8(self.tma);
        w.write_u8(self.tac);
        w.write_bool(self.overflow);
        w.write_bool(self.reloading);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.counter = r.read_u16()?;
        self.tima = r.read_u8()?;
        self.tma = r.read_u8()?;
        self.tac = r.read_u8()?;
        self.overflow = r.read_bool()?;
        self.reloading = r.read_bool()?;
        ensure(self.tac <= 0x07, "TAC out of range")
    }
}
