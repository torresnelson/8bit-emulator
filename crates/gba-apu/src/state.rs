//! [`Snapshot`] for the [`Apu`]: the PSG (through `gb-apu`'s own
//! snapshot), the Direct Sound FIFOs, `SOUNDCNT_H`, `SOUNDBIAS` and the
//! mixer timing, plus the resampler's phase and running sums so audio
//! continues seamlessly. The sample rate (a host setting) is kept and
//! buffered samples are dropped on load.
//!
//! FIFO positions and lengths are range checked, so a corrupt state
//! cannot index past the ring buffer.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::{Apu, CLOCK_HZ, FIFO_BYTES, Fifo};

impl Fifo {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.data);
        w.write_u8(self.read as u8);
        w.write_u8(self.len as u8);
        w.write_array(&self.pending);
        w.write_i8(self.sample);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_array_into(&mut self.data)?;
        self.read = usize::from(r.read_u8()?);
        self.len = usize::from(r.read_u8()?);
        self.pending = r.read_array()?;
        self.sample = r.read_i8()?;
        ensure(
            self.read < FIFO_BYTES && self.len <= FIFO_BYTES,
            "sound FIFO position out of range",
        )
    }
}

impl Snapshot for Apu {
    fn save(&self, w: &mut StateWriter) {
        self.psg.save(w);
        w.write_u32(self.psg_remainder);
        w.write_u16(self.soundcnt_h);
        w.write_u16(self.soundbias);
        for fifo in &self.fifos {
            fifo.save(w);
        }
        w.write_u32(self.sample_countdown);
        w.write_i16(self.level[0]);
        w.write_i16(self.level[1]);
        w.write_u64(self.cycles);
        let rs = &self.resampler;
        w.write_u64(rs.phase);
        w.write_i64(rs.sum[0]);
        w.write_i64(rs.sum[1]);
        w.write_u64(rs.count);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.psg.load(r)?;
        self.psg_remainder = r.read_u32()?;
        ensure(self.psg_remainder < 4, "PSG cycle remainder out of range")?;
        self.soundcnt_h = r.read_u16()?;
        self.soundbias = r.read_u16()?;
        for fifo in &mut self.fifos {
            fifo.load(r)?;
        }
        self.sample_countdown = r.read_u32()?;
        self.level = [r.read_i16()?, r.read_i16()?];
        self.cycles = r.read_u64()?;
        let rs = &mut self.resampler;
        rs.phase = r.read_u64()?;
        rs.sum = [r.read_i64()?, r.read_i64()?];
        rs.count = r.read_u64()?;
        ensure(
            rs.phase < u64::from(CLOCK_HZ),
            "resampler phase out of range",
        )?;
        rs.samples.clear();
        Ok(())
    }
}
