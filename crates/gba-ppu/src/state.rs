//! [`Snapshot`] for the [`Ppu`]: the latched display registers, the
//! internal affine reference points and the line/dot counters. The OBJ
//! cycle budget switch ([`Ppu::sprite_cycle_limit`]) is a host setting
//! and is kept.
//!
//! The line and dot are range checked, so a corrupt state cannot break
//! the timing logic.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::{CYCLES_PER_LINE, LINES_PER_FRAME, Ppu};

impl Snapshot for Ppu {
    fn save(&self, w: &mut StateWriter) {
        for &r in &self.regs {
            w.write_u16(r);
        }
        for (x, y) in self.affine_ref {
            w.write_i32(x);
            w.write_i32(y);
        }
        w.write_u16(self.line);
        w.write_u32(self.dot);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        for reg in &mut self.regs {
            *reg = r.read_u16()?;
        }
        for p in &mut self.affine_ref {
            *p = (r.read_i32()?, r.read_i32()?);
        }
        self.line = r.read_u16()?;
        self.dot = r.read_u32()?;
        ensure(
            self.line < LINES_PER_FRAME && self.dot < CYCLES_PER_LINE,
            "PPU line or dot out of range",
        )
    }
}
