//! Save states for [`Gba`], in the `retro-state` format shared by the
//! other cores: header (system tag [`STATE_TAG`], [`STATE_VERSION`],
//! CRC-32 of the ROM), then the CPU, the system's scheduler state, the
//! frame, and the bus (memories, I/O, timers, DMA, PPU, APU and the
//! save chip). The ROM and BIOS image are not stored.

use alloc::vec::Vec;

use arm7tdmi::{Cpu, Mode};
use retro_state::{StateError, StateReader, StateWriter, ensure};

use crate::Gba;

/// System tag in the save-state header.
pub const STATE_TAG: [u8; 4] = *b"GBA\0";
/// Save-state layout version; bump it when the layout changes.
pub const STATE_VERSION: u16 = 1;

/// Modes whose `R13`/`R14` are banked (System shares User's).
const BANKED: [Mode; 6] = [
    Mode::User,
    Mode::Fiq,
    Mode::Irq,
    Mode::Supervisor,
    Mode::Abort,
    Mode::Undefined,
];

fn save_cpu(cpu: &Cpu, flush_pending: bool, w: &mut StateWriter) {
    w.write_u32(cpu.cpsr());
    for n in 0..8 {
        w.write_u32(cpu.reg(n));
    }
    for mode in [Mode::User, Mode::Fiq] {
        for n in 8..13 {
            w.write_u32(cpu.reg_in_mode(mode, n));
        }
    }
    for mode in BANKED {
        w.write_u32(cpu.reg_in_mode(mode, 13));
        w.write_u32(cpu.reg_in_mode(mode, 14));
    }
    for &mode in &BANKED[1..] {
        w.write_u32(cpu.spsr(mode).unwrap_or(0));
    }
    w.write_u32(cpu.reg(15));
    for op in cpu.pipeline() {
        w.write_u32(op);
    }
    w.write_bool(flush_pending);
    w.write_bool(cpu.is_halted());
}

fn load_cpu(r: &mut StateReader<'_>) -> Result<(Cpu, bool), StateError> {
    let mut cpu = Cpu::new();
    cpu.set_cpsr(r.read_u32()?);
    for n in 0..8 {
        cpu.set_reg(n, r.read_u32()?);
    }
    for mode in [Mode::User, Mode::Fiq] {
        for n in 8..13 {
            cpu.set_reg_in_mode(mode, n, r.read_u32()?);
        }
    }
    for mode in BANKED {
        cpu.set_reg_in_mode(mode, 13, r.read_u32()?);
        cpu.set_reg_in_mode(mode, 14, r.read_u32()?);
    }
    for &mode in &BANKED[1..] {
        cpu.set_spsr(mode, r.read_u32()?);
    }
    let pc = r.read_u32()?;
    let pipeline = [r.read_u32()?, r.read_u32()?];
    let flush_pending = r.read_bool()?;
    // Restore the words even when the pipeline is empty: the next step
    // refills it, but a state saved again before that must match.
    cpu.set_reg_in_mode(Mode::System, 15, pc);
    cpu.set_pipeline(pipeline);
    if flush_pending {
        cpu.set_pc(pc);
    }
    if r.read_bool()? {
        cpu.halt();
    }
    Ok((cpu, flush_pending))
}

impl Gba {
    /// Encodes the whole machine (CPU, memories, I/O, timers, DMA, PPU,
    /// APU, save chip, the current frame) as a save state. The ROM is
    /// not included; the header holds its CRC-32 instead.
    pub fn save_state(&self) -> Vec<u8> {
        let mut w = StateWriter::with_header(STATE_TAG, STATE_VERSION, self.rom_fingerprint());
        save_cpu(&self.cpu, self.cpu_flush_pending, &mut w);
        w.write_bool(self.hle);
        match self.intr_wait {
            Some((pc, mask)) => {
                w.write_bool(true);
                w.write_u32(pc);
                w.write_u16(mask);
            }
            None => {
                w.write_bool(false);
                w.write_u32(0);
                w.write_u16(0);
            }
        }
        w.write_u64(self.cycles);
        w.write_u64(self.frames);
        w.write_u16(self.keys);
        for &p in &self.frame {
            w.write_u32(p);
        }
        self.bus.save_state(&mut w);
        w.finish()
    }

    /// Restores a state from [`Gba::save_state`]. Fails, leaving the
    /// machine untouched, when the data is not a GBA state of this
    /// layout version, was saved with another ROM (or with a BIOS image
    /// when this machine runs without one, or the other way round), or
    /// is truncated or corrupt. The audio sample rate is kept and
    /// buffered audio is dropped.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let (mut r, _) = StateReader::open(data, STATE_TAG, STATE_VERSION, self.rom_fingerprint())?;
        // Decode into a copy without the ROM (up to 32 MiB) and swap it
        // in only when everything parsed.
        let rom = self.bus.take_rom();
        let mut next = self.clone();
        let result = next.load_body(&mut r).and_then(|()| r.finish());
        if result.is_ok() {
            next.bus.put_rom(rom);
            *self = next;
        } else {
            self.bus.put_rom(rom);
        }
        result
    }

    fn load_body(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let (cpu, flush_pending) = load_cpu(r)?;
        self.cpu = cpu;
        self.cpu_flush_pending = flush_pending;
        ensure(r.read_bool()? == self.hle, "BIOS image use differs")?;
        let waiting = r.read_bool()?;
        let (pc, mask) = (r.read_u32()?, r.read_u16()?);
        self.intr_wait = waiting.then_some((pc, mask));
        self.cycles = r.read_u64()?;
        self.frames = r.read_u64()?;
        self.keys = r.read_u16()? & crate::keypad::ALL;
        for p in &mut self.frame {
            *p = r.read_u32()? & 0x00FF_FFFF;
        }
        self.bus.load_state(r)
    }
}
