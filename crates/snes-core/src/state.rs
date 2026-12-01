//! Save states for [`Snes`] (format: the `retro-state` crate).
//!
//! A state is the `retro-state` header (system tag `SNES`, version
//! [`STATE_VERSION`], CRC-32 of the ROM without a copier header)
//! followed by the 65816 registers and latches and then the whole bus:
//! WRAM, SRAM (the Game Pak RAM on Super FX boards), the DSP-1, the
//! Super FX GSU (registers, caches, buffers, catch-up clock), the PPU with its frame buffer, the pads, the
//! sound module (SPC700, ARAM, S-SMP registers and timers, S-DSP voices
//! and echo, catch-up counters), the DMA channels, the CPU I/O
//! registers and the master clock position. The ROM itself is not
//! stored.
//!
//! The output sample rate is a frontend setting and is kept on load;
//! audio buffered before the load is dropped.

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, crc32, ensure, system};
use wdc65816::{Latches, RunState};

use crate::bus::{LINES_PAL, MASTER_CYCLES_PER_LINE};
use crate::system::Snes;

/// Layout version written by [`Snes::save_state`]; bumped whenever the
/// layout changes.
pub const STATE_VERSION: u16 = 1;

impl Snes {
    /// CRC-32 of the cartridge ROM, stored in save states.
    pub fn rom_fingerprint(&self) -> u32 {
        crc32(self.bus.cart.rom())
    }

    /// Captures the whole machine. Restore it with [`Snes::load_state`]
    /// on a `Snes` built from the same ROM.
    pub fn save_state(&self) -> Vec<u8> {
        let mut w = StateWriter::with_header(system::SNES, STATE_VERSION, self.rom_fingerprint());
        self.save_cpu(&mut w);
        self.bus.save(&mut w);
        w.finish()
    }

    /// Restores a state written by [`Snes::save_state`]. Fails without
    /// changing anything if the data is not an SNES state of this
    /// version, was saved with another ROM, is truncated or holds
    /// impossible values.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let (mut r, _) =
            StateReader::open(data, system::SNES, STATE_VERSION, self.rom_fingerprint())?;
        let mut next = self.clone();
        next.load_cpu(&mut r)?;
        next.bus.load(&mut r)?;
        r.finish()?;
        // The sound module catches up from `last_clock` to the bus
        // clock; it is at most about two frames behind.
        let master = next.bus.master_clock();
        let last = next.bus.apu.last_clock;
        ensure(
            last <= master
                && master - last <= 4 * u64::from(MASTER_CYCLES_PER_LINE * u32::from(LINES_PAL)),
            "APU clock position",
        )?;
        // Same for the GSU (a long DMA can leave it behind).
        if let Some(fx) = &next.bus.superfx {
            ensure(
                fx.last_clock <= master
                    && master - fx.last_clock
                        <= 4 * u64::from(MASTER_CYCLES_PER_LINE * u32::from(LINES_PAL)),
                "GSU clock position",
            )?;
        }
        *self = next;
        Ok(())
    }

    fn save_cpu(&self, w: &mut StateWriter) {
        let cpu = &self.cpu;
        for v in [cpu.a, cpu.x, cpu.y, cpu.s, cpu.d, cpu.pc] {
            w.write_u16(v);
        }
        w.write_u8(cpu.dbr);
        w.write_u8(cpu.pbr);
        w.write_u8(cpu.p);
        w.write_bool(cpu.e);
        w.write_u64(cpu.cycles);
        let latches = cpu.latches();
        w.write_u8(match latches.run_state {
            RunState::Running => 0,
            RunState::Waiting => 1,
            RunState::Stopped => 2,
        });
        w.write_bool(latches.nmi_pending);
        w.write_bool(latches.irq_line);
    }

    fn load_cpu(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let cpu = &mut self.cpu;
        for v in [
            &mut cpu.a,
            &mut cpu.x,
            &mut cpu.y,
            &mut cpu.s,
            &mut cpu.d,
            &mut cpu.pc,
        ] {
            *v = r.read_u16()?;
        }
        cpu.dbr = r.read_u8()?;
        cpu.pbr = r.read_u8()?;
        cpu.p = r.read_u8()?;
        cpu.e = r.read_bool()?;
        cpu.cycles = r.read_u64()?;
        let run_state = match r.read_u8()? {
            0 => RunState::Running,
            1 => RunState::Waiting,
            2 => RunState::Stopped,
            _ => return Err(StateError::Invalid("65816 run state")),
        };
        cpu.set_latches(Latches {
            run_state,
            nmi_pending: r.read_bool()?,
            irq_line: r.read_bool()?,
        });
        // A consistent state is unchanged by this; a corrupt one gets
        // the mode invariants back.
        cpu.normalize();
        Ok(())
    }
}
