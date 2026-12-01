//! The four CPU <-> APU communication ports at `$2140-$2143` (mirrored
//! up to `$217F`).
//!
//! Each port is two independent latches: what the main CPU writes is
//! read by the SPC700 at `$F4-$F7`, and what the SPC700 writes there is
//! read by the main CPU. The bus talks to the sound side through the
//! [`ApuPort`] trait so the wave-2 SPC700/DSP can plug in and catch up to
//! the master clock before each access. [`ApuLatches`] is the default:
//! plain latches with an APU-side API, preloaded with the `$AA $BB`
//! signature the IPL boot ROM writes so games waiting for it proceed.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

/// Sound side of `$2140-$2143`, as seen by the main CPU.
pub trait ApuPort {
    /// Main CPU read of port `port` (0-3) at master clock `clock`.
    fn cpu_read(&mut self, port: u8, clock: u64) -> u8;
    /// Main CPU write of port `port` (0-3) at master clock `clock`.
    fn cpu_write(&mut self, port: u8, value: u8, clock: u64);
}

/// Plain bidirectional latches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApuLatches {
    /// Written by the main CPU, read by the APU.
    pub to_apu: [u8; 4],
    /// Written by the APU, read by the main CPU.
    pub to_cpu: [u8; 4],
}

impl Default for ApuLatches {
    fn default() -> Self {
        Self::new()
    }
}

impl ApuLatches {
    /// Latches as the IPL ROM leaves them: `$2140 = $AA`, `$2141 = $BB`.
    pub const fn new() -> Self {
        ApuLatches {
            to_apu: [0; 4],
            to_cpu: [0xAA, 0xBB, 0, 0],
        }
    }

    /// APU-side read (`$F4-$F7`).
    pub fn apu_read(&self, port: u8) -> u8 {
        self.to_apu[usize::from(port & 3)]
    }

    /// APU-side write (`$F4-$F7`).
    pub fn apu_write(&mut self, port: u8, value: u8) {
        self.to_cpu[usize::from(port & 3)] = value;
    }
}

impl ApuPort for ApuLatches {
    fn cpu_read(&mut self, port: u8, _clock: u64) -> u8 {
        self.to_cpu[usize::from(port & 3)]
    }

    fn cpu_write(&mut self, port: u8, value: u8, _clock: u64) {
        self.to_apu[usize::from(port & 3)] = value;
    }
}

impl Snapshot for ApuLatches {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.to_apu);
        w.write_array(&self.to_cpu);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.to_apu = r.read_array()?;
        self.to_cpu = r.read_array()?;
        Ok(())
    }
}
