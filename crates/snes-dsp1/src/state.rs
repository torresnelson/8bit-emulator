//! Save-state support: [`Snapshot`] for [`Dsp1`].
//!
//! Layout: SR, DR, phase, the latched command as a command byte, the
//! word counter, the parameter and result buffers, the freeze flag,
//! then the persistent [`State`] (three attitude matrices and the
//! projection parameters, in declaration order).

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::ops::State;
use crate::{DATA_ROM, Dsp1, MAX_READS, MAX_WRITES, Op, Phase};

impl Op {
    /// A command byte that [`Op::decode`]s back to `self`.
    fn code(self) -> u8 {
        match self {
            Op::Multiply => 0x00,
            Op::Multiply2 => 0x20,
            Op::Inverse => 0x10,
            Op::Triangle => 0x04,
            Op::Radius => 0x08,
            Op::Range => 0x18,
            Op::Range2 => 0x38,
            Op::Distance => 0x28,
            Op::Rotate => 0x0C,
            Op::Polar => 0x1C,
            Op::Parameter => 0x02,
            Op::Raster => 0x0A,
            Op::Project => 0x06,
            Op::Target => 0x0E,
            Op::Attitude(n) => [0x01, 0x11, 0x21][n % 3],
            Op::Objective(n) => [0x0D, 0x1D, 0x2D][n % 3],
            Op::Subjective(n) => [0x03, 0x13, 0x23][n % 3],
            Op::Scalar(n) => [0x0B, 0x1B, 0x2B][n % 3],
            Op::Gyrate => 0x14,
            Op::MemoryTest => 0x0F,
            Op::MemoryDump => 0x1F,
            Op::MemorySize => 0x2F,
            Op::Freeze => 0x1A,
        }
    }
}

impl State {
    /// Every persistent word: the 27 matrix entries, then the
    /// projection words in declaration order.
    fn words_mut(&mut self) -> impl Iterator<Item = &mut i16> {
        let State {
            matrix,
            centre_x,
            centre_y,
            v_offset,
            vplane_c,
            vplane_e,
            sin_aas,
            cos_aas,
            sin_azs,
            cos_azs,
            sin_azs_clip,
            cos_azs_clip,
            sec_azs_c1,
            sec_azs_e1,
            sec_azs_c2,
            sec_azs_e2,
            nx,
            ny,
            nz,
            gx,
            gy,
            gz,
            c_les,
            e_les,
            g_les,
        } = self;
        let scalars = [
            centre_x,
            centre_y,
            v_offset,
            vplane_c,
            vplane_e,
            sin_aas,
            cos_aas,
            sin_azs,
            cos_azs,
            sin_azs_clip,
            cos_azs_clip,
            sec_azs_c1,
            sec_azs_e1,
            sec_azs_c2,
            sec_azs_e2,
            nx,
            ny,
            nz,
            gx,
            gy,
            gz,
            c_les,
            e_les,
            g_les,
        ];
        matrix
            .as_flattened_mut()
            .as_flattened_mut()
            .iter_mut()
            .chain(scalars)
    }
}

impl Snapshot for Dsp1 {
    fn save(&self, w: &mut StateWriter) {
        w.write_u16(self.sr);
        w.write_u16(self.dr);
        w.write_u8(match self.phase {
            Phase::WaitCommand => 0,
            Phase::ReadData => 1,
            Phase::WriteData => 2,
        });
        w.write_u8(self.op.code());
        // At most `DATA_ROM.len()` (the ROM dump), checked on load.
        w.write_u16(self.counter as u16);
        for &v in self.input.iter().chain(&self.output) {
            w.write_i16(v);
        }
        w.write_bool(self.frozen);
        for v in self.state.clone().words_mut() {
            w.write_i16(*v);
        }
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.sr = r.read_u16()?;
        self.dr = r.read_u16()?;
        self.phase = match r.read_u8()? {
            0 => Phase::WaitCommand,
            1 => Phase::ReadData,
            2 => Phase::WriteData,
            _ => return Err(StateError::Invalid("DSP-1 phase")),
        };
        let code = r.read_u8()?;
        self.op = Op::decode(code)
            .filter(|_| code & 0xC0 == 0)
            .ok_or(StateError::Invalid("DSP-1 command"))?;
        self.counter = usize::from(r.read_u16()?);
        ensure(
            self.counter <= DATA_ROM.len().max(MAX_READS).max(MAX_WRITES),
            "DSP-1 word counter",
        )?;
        for v in self.input.iter_mut().chain(&mut self.output) {
            *v = r.read_i16()?;
        }
        self.frozen = r.read_bool()?;
        for v in self.state.words_mut() {
            *v = r.read_i16()?;
        }
        Ok(())
    }
}
