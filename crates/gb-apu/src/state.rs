//! [`Snapshot`] for the [`Apu`]: every register, channel and sequencer
//! field, plus the resampler's running sums and high-pass filter so audio
//! continues seamlessly. The sample rate (a host setting) is kept and
//! buffered samples are dropped on load.
//!
//! Values that would later index a table or overflow (duty, wave
//! position, sweep shift, frame sequencer step) are range checked.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::{Apu, Envelope, HighPass, Length, Model, Noise, Square, Sweep, Wave};

impl Length {
    fn save(&self, w: &mut StateWriter) {
        w.write_u16(self.counter);
        w.write_bool(self.enabled);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.counter = r.read_u16()?;
        self.enabled = r.read_bool()?;
        Ok(())
    }
}

impl Envelope {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.initial);
        w.write_bool(self.increase);
        w.write_u8(self.period);
        w.write_u8(self.volume);
        w.write_u8(self.timer);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.initial = r.read_u8()?;
        self.increase = r.read_bool()?;
        self.period = r.read_u8()?;
        self.volume = r.read_u8()?;
        self.timer = r.read_u8()?;
        ensure(
            self.initial <= 15 && self.volume <= 15 && self.period <= 7,
            "APU envelope out of range",
        )
    }
}

impl Square {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.enabled);
        w.write_bool(self.dac);
        w.write_u8(self.duty);
        w.write_u8(self.duty_pos);
        w.write_u16(self.freq);
        w.write_u32(self.timer);
        self.length.save(w);
        self.env.save(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.enabled = r.read_bool()?;
        self.dac = r.read_bool()?;
        self.duty = r.read_u8()?;
        self.duty_pos = r.read_u8()?;
        self.freq = r.read_u16()?;
        self.timer = r.read_u32()?;
        self.length.load(r)?;
        self.env.load(r)?;
        ensure(
            self.duty < 4 && self.duty_pos < 8 && self.freq <= 0x7FF,
            "APU square channel out of range",
        )
    }
}

impl Sweep {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.period);
        w.write_bool(self.negate);
        w.write_u8(self.shift);
        w.write_u8(self.timer);
        w.write_bool(self.enabled);
        w.write_u16(self.shadow);
        w.write_bool(self.negate_used);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.period = r.read_u8()?;
        self.negate = r.read_bool()?;
        self.shift = r.read_u8()?;
        self.timer = r.read_u8()?;
        self.enabled = r.read_bool()?;
        self.shadow = r.read_u16()?;
        self.negate_used = r.read_bool()?;
        ensure(
            self.period <= 7 && self.shift <= 7 && self.shadow <= 0x7FF,
            "APU sweep out of range",
        )
    }
}

impl Wave {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.enabled);
        w.write_bool(self.dac);
        w.write_u8(self.volume_code);
        w.write_u16(self.freq);
        w.write_u32(self.timer);
        w.write_u8(self.position);
        w.write_u8(self.sample_buffer);
        w.write_bool(self.just_read);
        self.length.save(w);
        w.write_array(&self.ram);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.enabled = r.read_bool()?;
        self.dac = r.read_bool()?;
        self.volume_code = r.read_u8()?;
        self.freq = r.read_u16()?;
        self.timer = r.read_u32()?;
        self.position = r.read_u8()?;
        self.sample_buffer = r.read_u8()?;
        self.just_read = r.read_bool()?;
        self.length.load(r)?;
        r.read_array_into(&mut self.ram)?;
        ensure(
            self.volume_code <= 3
                && self.freq <= 0x7FF
                && self.position < 32
                && self.sample_buffer <= 15,
            "APU wave channel out of range",
        )
    }
}

impl Noise {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.enabled);
        w.write_bool(self.dac);
        w.write_u8(self.shift);
        w.write_bool(self.width7);
        w.write_u8(self.divisor);
        w.write_u32(self.timer);
        w.write_u16(self.lfsr);
        self.length.save(w);
        self.env.save(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.enabled = r.read_bool()?;
        self.dac = r.read_bool()?;
        self.shift = r.read_u8()?;
        self.width7 = r.read_bool()?;
        self.divisor = r.read_u8()?;
        self.timer = r.read_u32()?;
        self.lfsr = r.read_u16()?;
        self.length.load(r)?;
        self.env.load(r)?;
        ensure(
            self.shift <= 15 && self.divisor <= 7,
            "APU noise channel out of range",
        )
    }
}

impl HighPass {
    fn save(&self, w: &mut StateWriter) {
        w.write_f32(self.prev_in);
        w.write_f32(self.prev_out);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.prev_in = r.read_f32()?;
        self.prev_out = r.read_f32()?;
        Ok(())
    }
}

impl Snapshot for Apu {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(match self.model {
            Model::Dmg => 0,
            Model::Cgb => 1,
            Model::Gba => 2,
        });
        w.write_bool(self.powered);
        w.write_array(&self.regs);
        self.ch1.save(w);
        self.sweep.save(w);
        self.ch2.save(w);
        self.ch3.save(w);
        self.ch4.save(w);
        w.write_u8(self.fs_step);
        w.write_u32(self.fs_counter);
        w.write_bool(self.internal_sequencer);
        w.write_u64(self.cycles);
        let rs = &self.resampler;
        w.write_f64(rs.phase);
        w.write_f32(rs.sum[0]);
        w.write_f32(rs.sum[1]);
        w.write_u32(rs.count);
        for hp in &rs.high_pass {
            hp.save(w);
        }
        // GBA wave banking, appended so DMG/CGB states are unchanged.
        if self.model == Model::Gba {
            w.write_array(&self.ch3.bank2);
            w.write_u8(self.ch3.bank);
            w.write_bool(self.ch3.dimension);
            w.write_bool(self.ch3.force75);
        }
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.model = match r.read_u8()? {
            0 => Model::Dmg,
            1 => Model::Cgb,
            2 => Model::Gba,
            _ => return Err(StateError::Invalid("APU model")),
        };
        self.powered = r.read_bool()?;
        r.read_array_into(&mut self.regs)?;
        self.ch1.load(r)?;
        self.sweep.load(r)?;
        self.ch2.load(r)?;
        self.ch3.load(r)?;
        self.ch4.load(r)?;
        self.fs_step = r.read_u8()?;
        ensure(self.fs_step < 8, "APU frame sequencer step out of range")?;
        self.fs_counter = r.read_u32()?;
        self.internal_sequencer = r.read_bool()?;
        self.cycles = r.read_u64()?;
        let rs = &mut self.resampler;
        rs.phase = r.read_f64()?;
        rs.sum = [r.read_f32()?, r.read_f32()?];
        rs.count = r.read_u32()?;
        for hp in &mut rs.high_pass {
            hp.load(r)?;
        }
        ensure(
            rs.phase.is_finite() && (0.0..crate::CLOCK_HZ).contains(&rs.phase),
            "APU resampler phase out of range",
        )?;
        rs.samples.clear();
        let ch3 = &mut self.ch3;
        if self.model == Model::Gba {
            r.read_array_into(&mut ch3.bank2)?;
            ch3.bank = r.read_u8()?;
            ch3.dimension = r.read_bool()?;
            ch3.force75 = r.read_bool()?;
            ensure(ch3.bank <= 1, "APU wave bank out of range")?;
        } else {
            ch3.bank2 = [0; 16];
            ch3.bank = 0;
            ch3.dimension = false;
            ch3.force75 = false;
        }
        Ok(())
    }
}
