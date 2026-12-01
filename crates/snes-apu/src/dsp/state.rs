//! Save-state support: [`Snapshot`] for [`Dsp`].
//!
//! Layout: the 128 registers, then per voice the 12-sample BRR ring
//! buffer (stored values fit in 16 bits), its position, the
//! interpolation position, the BRR block address and offset, the
//! key-on delay, the envelope mode, level and hidden level, then the
//! global counter, noise LFSR, KON/KOFF latches and the echo state.
//! Loading checks every value that indexes a buffer or could overflow
//! later.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use super::{COUNTER_RANGE, Dsp, ECHO_BYTES_PER_EDL, EnvMode, REGISTER_COUNT, Voice};

impl Snapshot for Voice {
    fn save(&self, w: &mut StateWriter) {
        for &s in &self.buf {
            w.write_i16(s as i16);
        }
        // Always 0, 4 or 8.
        w.write_u8(self.buf_pos as u8);
        w.write_i32(self.interp_pos);
        w.write_u16(self.brr_addr);
        w.write_u16(self.brr_offset);
        w.write_u8(self.kon_delay);
        w.write_u8(match self.env_mode {
            EnvMode::Release => 0,
            EnvMode::Attack => 1,
            EnvMode::Decay => 2,
            EnvMode::Sustain => 3,
        });
        w.write_i32(self.env);
        w.write_i32(self.hidden_env);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        for s in &mut self.buf {
            *s = i32::from(r.read_i16()?);
        }
        self.buf_pos = usize::from(r.read_u8()?);
        ensure(self.buf_pos < 12, "DSP voice buffer position")?;
        self.interp_pos = r.read_i32()?;
        ensure(
            (0..=0x7FFF).contains(&self.interp_pos),
            "DSP voice interpolation position",
        )?;
        self.brr_addr = r.read_u16()?;
        self.brr_offset = r.read_u16()?;
        ensure(self.brr_offset < 16, "DSP voice BRR offset")?;
        self.kon_delay = r.read_u8()?;
        ensure(self.kon_delay <= 5, "DSP voice key-on delay")?;
        self.env_mode = match r.read_u8()? {
            0 => EnvMode::Release,
            1 => EnvMode::Attack,
            2 => EnvMode::Decay,
            3 => EnvMode::Sustain,
            _ => return Err(StateError::Invalid("DSP envelope mode")),
        };
        self.env = r.read_i32()?;
        ensure((0..=0x7FF).contains(&self.env), "DSP envelope level")?;
        self.hidden_env = r.read_i32()?;
        ensure(
            (-0x1_0000..=0x1_0000).contains(&self.hidden_env),
            "DSP hidden envelope level",
        )?;
        Ok(())
    }
}

impl Snapshot for Dsp {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.regs);
        for voice in &self.voices {
            voice.save(w);
        }
        w.write_u16(self.counter);
        w.write_u16(self.noise as u16);
        w.write_bool(self.every_other_sample);
        w.write_u8(self.kon);
        w.write_u8(self.new_kon);
        w.write_u8(self.koff);
        for &[l, r] in &self.echo_hist {
            w.write_i16(l as i16);
            w.write_i16(r as i16);
        }
        w.write_u8(self.echo_hist_pos as u8);
        w.write_u32(self.echo_offset);
        w.write_u32(self.echo_length);
        w.write_u8(self.esa);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.regs = r.read_array::<REGISTER_COUNT>()?;
        for voice in &mut self.voices {
            voice.load(r)?;
        }
        self.counter = r.read_u16()?;
        ensure(self.counter < COUNTER_RANGE, "DSP rate counter")?;
        let noise = r.read_u16()?;
        ensure(noise <= 0x7FFF, "DSP noise LFSR")?;
        self.noise = i32::from(noise);
        self.every_other_sample = r.read_bool()?;
        self.kon = r.read_u8()?;
        self.new_kon = r.read_u8()?;
        self.koff = r.read_u8()?;
        for pair in &mut self.echo_hist {
            *pair = [i32::from(r.read_i16()?), i32::from(r.read_i16()?)];
        }
        self.echo_hist_pos = usize::from(r.read_u8()?);
        ensure(self.echo_hist_pos < 8, "DSP echo history position")?;
        self.echo_offset = r.read_u32()?;
        self.echo_length = r.read_u32()?;
        ensure(
            self.echo_length <= 15 * ECHO_BYTES_PER_EDL && self.echo_offset < 0x1_0000,
            "DSP echo buffer position",
        )?;
        self.esa = r.read_u8()?;
        Ok(())
    }
}
