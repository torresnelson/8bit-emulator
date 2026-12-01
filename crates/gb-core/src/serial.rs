//! Serial port SB (`$FF01`) / SC (`$FF02`) without a link partner.
//!
//! An internal-clock transfer (SC = `$81`) records the byte in SB to an
//! output buffer (blargg's test ROMs print through it), shifts in `$FF`
//! (nothing connected) after 8 bit times and requests the serial
//! interrupt. External-clock transfers never finish, as with no cable.
//!
//! The internal shift clock is not a divider started by the SC write:
//! it is taken from the system counter that also drives DIV, so one bit
//! shifts on each falling edge of counter bit 8 (8192 Hz, every 512
//! T-cycles) or bit 3 on the CGB fast clock. A transfer therefore ends
//! on a counter edge aligned to reset, not 8 bit times after SC was
//! written (Mooneye `boot_sclk_align-dmgABCmgb`).
//!
//! References: Pan Docs, "Serial Data Transfer (Link Cable)"; Mooneye
//! `acceptance/serial/boot_sclk_align-dmgABCmgb.s`.

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

/// System counter bit whose falling edge shifts one bit at 8192 Hz.
/// The counter counts CPU T-cycles, so double speed doubles the clock.
pub const CLOCK_BIT: u32 = 8;
/// The same for the CGB fast clock (262144 Hz, 32 times faster).
pub const FAST_CLOCK_BIT: u32 = 3;
/// Output bytes kept before the oldest half is dropped.
pub const OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Serial {
    sb: u8,
    sc: u8,
    /// Bits left to shift in the running internal-clock transfer.
    remaining: u32,
    cgb: bool,
    output: Vec<u8>,
}

impl Serial {
    pub fn new(cgb: bool) -> Self {
        Serial {
            sb: 0,
            sc: 0,
            remaining: 0,
            cgb,
            output: Vec::new(),
        }
    }

    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0xFF01 => self.sb,
            _ if self.cgb => 0x7C | self.sc,
            _ => 0x7E | self.sc,
        }
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        if addr == 0xFF01 {
            self.sb = value;
            return;
        }
        let mask = if self.cgb { 0x83 } else { 0x81 };
        self.sc = value & mask;
        if self.sc & 0x81 == 0x81 {
            if self.output.len() >= OUTPUT_LIMIT {
                self.output.drain(..OUTPUT_LIMIT / 2);
            }
            self.output.push(self.sb);
            self.remaining = 8;
        } else {
            self.remaining = 0;
        }
    }

    /// Follows the system counter from `before` to `after` (one M-cycle
    /// of counting, or a DIV reset) and shifts a bit if the clock bit
    /// fell. Returns `true` when a transfer finishes (interrupt).
    pub fn clock(&mut self, before: u16, after: u16) -> bool {
        if self.remaining == 0 {
            return false;
        }
        let bit = if self.cgb && self.sc & 0x02 != 0 {
            FAST_CLOCK_BIT
        } else {
            CLOCK_BIT
        };
        if before & (1 << bit) == 0 || after & (1 << bit) != 0 {
            return false;
        }
        self.remaining -= 1;
        if self.remaining == 0 {
            self.sb = 0xFF;
            self.sc &= 0x7F;
            return true;
        }
        false
    }

    /// Bytes sent so far.
    pub fn output(&self) -> &[u8] {
        &self.output
    }

    /// Moves the bytes sent so far to the end of `out`.
    pub fn take_output(&mut self, out: &mut Vec<u8>) {
        out.append(&mut self.output);
    }
}

/// The port registers and transfer progress; the output log is the
/// host's and is not saved.
impl Snapshot for Serial {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.sb);
        w.write_u8(self.sc);
        w.write_u32(self.remaining);
        w.write_bool(self.cgb);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.sb = r.read_u8()?;
        self.sc = r.read_u8()?;
        // States from before the counter-driven clock stored T-cycles
        // here; a bit count never exceeds 8.
        self.remaining = r.read_u32()?.min(8);
        self.cgb = r.read_bool()?;
        Ok(())
    }
}
