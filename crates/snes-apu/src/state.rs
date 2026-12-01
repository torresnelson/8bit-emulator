//! Save-state support: [`Snapshot`] for [`Apu`] (the SPC700 side is in
//! `system.rs`, the S-DSP in `dsp/state.rs`).
//!
//! Layout: the 64K ARAM, the S-DSP, the S-SMP registers (TEST,
//! CONTROL, DSPADDR, both port directions, the aux latches), the three
//! timers, the timer phase and cycle counter, then the resampler phase.
//! The output sample rate and raw capture setting are frontend choices
//! and are kept; buffered output is dropped on load.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::{ARAM_SIZE, Apu, TIMER01_DIVIDER, Timer};

impl Snapshot for Timer {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.enabled);
        w.write_u8(self.target);
        w.write_u8(self.divider);
        w.write_u8(self.counter);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.enabled = r.read_bool()?;
        self.target = r.read_u8()?;
        self.divider = r.read_u8()?;
        self.counter = r.read_u8()?;
        ensure(self.counter <= 0x0F, "S-SMP timer counter")
    }
}

impl Snapshot for Apu {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.ram[..]);
        self.dsp.save(w);
        w.write_u8(self.test);
        w.write_u8(self.control);
        w.write_u8(self.dsp_addr);
        w.write_array(&self.cpu_to_apu);
        w.write_array(&self.apu_to_cpu);
        w.write_array(&self.aux);
        for timer in &self.timers {
            timer.save(w);
        }
        w.write_u32(self.phase);
        w.write_u64(self.cycles);
        self.resampler.save_phase(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_array_into(&mut self.ram[..ARAM_SIZE])?;
        self.dsp.load(r)?;
        self.test = r.read_u8()?;
        self.control = r.read_u8()?;
        self.dsp_addr = r.read_u8()?;
        self.cpu_to_apu = r.read_array()?;
        self.apu_to_cpu = r.read_array()?;
        self.aux = r.read_array()?;
        for timer in &mut self.timers {
            timer.load(r)?;
        }
        self.phase = r.read_u32()?;
        ensure(self.phase < TIMER01_DIVIDER, "S-SMP timer phase")?;
        self.cycles = r.read_u64()?;
        self.resampler.load_phase(r)?;
        if let Some(raw) = &mut self.raw {
            raw.clear();
        }
        Ok(())
    }
}
