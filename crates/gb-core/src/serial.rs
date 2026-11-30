//! Serial port SB (`$FF01`) / SC (`$FF02`) without a link partner.
//!
//! An internal-clock transfer (SC = `$81`) records the byte in SB to an
//! output buffer (blargg's test ROMs print through it), shifts in `$FF`
//! (nothing connected) after 8 bit times and requests the serial
//! interrupt. External-clock transfers never finish, as with no cable.
//!
//! Reference: Pan Docs, "Serial Data Transfer (Link Cable)".

use alloc::vec::Vec;

/// CPU T-cycles per bit at 8192 Hz (the CGB fast clock is 32 times
/// faster). Doubled CPU speed doubles the serial clock too, so this is
/// in CPU cycles.
pub const CYCLES_PER_BIT: u32 = 512;
/// Output bytes kept before the oldest half is dropped.
pub const OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct Serial {
    sb: u8,
    sc: u8,
    /// CPU T-cycles left in the running internal-clock transfer.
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
            let per_bit = if self.sc & 0x02 != 0 {
                CYCLES_PER_BIT / 32
            } else {
                CYCLES_PER_BIT
            };
            self.remaining = 8 * per_bit;
        } else {
            self.remaining = 0;
        }
    }

    /// Advances one M-cycle (4 CPU T-cycles). Returns `true` when a
    /// transfer finishes (interrupt).
    pub fn tick_mcycle(&mut self) -> bool {
        if self.remaining == 0 {
            return false;
        }
        self.remaining = self.remaining.saturating_sub(4);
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
