//! The complete SNES sound module: the SPC700 CPU (`spc700` crate) wired
//! to the [`Apu`] (ARAM, I/O registers, timers, IPL ROM, S-DSP).
//!
//! Every SPC700 bus cycle (read, write or idle) performs its access and
//! then advances the APU by one SPC700 clock, so timers and DSP samples
//! line up with the instruction stream cycle by cycle.
//!
//! Scheduling from the S-CPU side is catch-up style: the S-CPU runs
//! ahead and, before every access to `$2140-$2143` (and once per frame
//! or so to keep audio flowing), calls [`SnesApu::catch_up`] with the
//! master clocks elapsed since the previous call. The SPC700 then runs
//! whole instructions until it reaches the matching SPC700 cycle; it may
//! end a few cycles past it, and that overshoot is carried over.

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};
use spc700::{Bus, Cpu, RunState};

use crate::spc::{SpcError, SpcFile};
use crate::{Apu, IPL_ROM_ADDR, SPC_CLOCK, regs};

/// NTSC SNES master clock in Hz, rounded down (exactly
/// 236.25 MHz / 11 = 21.477272... MHz).
pub const MASTER_CLOCK_NTSC: u64 = 21_477_272;

/// SPC700 cycles per master cycle as an exact fraction:
/// `1_024_000 / (236_250_000 / 11) = 5632 / 118125`.
const SPC_PER_MASTER_NUM: u128 = 5_632;
const SPC_PER_MASTER_DEN: u128 = 118_125;

const _: () = assert!(SPC_CLOCK == 1_024_000);

/// Adapter that implements the SPC700 bus on top of the [`Apu`]: one
/// access, then one clock.
struct ApuBus<'a>(&'a mut Apu);

impl Bus for ApuBus<'_> {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.0.read(addr);
        self.0.tick(1);
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.0.write(addr, value);
        self.0.tick(1);
    }

    fn idle(&mut self) {
        self.0.tick(1);
    }
}

/// SPC700 plus APU: the whole SNES sound module.
#[derive(Debug, Clone)]
pub struct SnesApu {
    cpu: Cpu,
    apu: Apu,
    /// SPC700 cycle (in [`Apu::cycles`] units) the S-CPU has asked us to
    /// reach.
    target: u64,
    /// Remainder of the master -> SPC700 clock conversion, in units of
    /// `1 / 118125` SPC700 cycles.
    frac: u128,
}

impl Default for SnesApu {
    fn default() -> Self {
        Self::new()
    }
}

impl SnesApu {
    /// Power-on: ARAM zeroed, IPL ROM mapped and the SPC700 at the reset
    /// vector (`$FFC0`). Run it (for example with [`SnesApu::run`]) and
    /// the IPL posts `$AA $BB` on ports 0 and 1.
    pub fn new() -> Self {
        let mut sys = SnesApu {
            cpu: Cpu::new(),
            apu: Apu::new(),
            target: 0,
            frac: 0,
        };
        sys.reset();
        sys
    }

    /// Reset line: resets the APU (ARAM kept) and the SPC700, which
    /// restarts in the IPL ROM. The scheduling target restarts at the
    /// current cycle.
    pub fn reset(&mut self) {
        self.apu.reset();
        self.cpu.reset(&mut ApuBus(&mut self.apu));
        self.target = self.apu.cycles();
        self.frac = 0;
    }

    /// Runs one SPC700 instruction (or one halted iteration) and
    /// returns the cycles it took. The scheduling target moves along, so
    /// later [`SnesApu::run`] or [`SnesApu::catch_up`] calls count from
    /// here.
    pub fn step(&mut self) -> u32 {
        let cycles = self.cpu.step(&mut ApuBus(&mut self.apu));
        self.target = self.target.max(self.apu.cycles());
        cycles
    }

    /// Runs `spc_cycles` more SPC700 cycles (relative to the scheduling
    /// target, so overshoot from earlier calls is absorbed).
    pub fn run(&mut self, spc_cycles: u64) {
        self.target = self.target.wrapping_add(spc_cycles);
        self.run_to_target();
    }

    /// Runs until [`SnesApu::cycles`] reaches `spc_cycle` (does nothing
    /// if it already has).
    pub fn run_until(&mut self, spc_cycle: u64) {
        self.target = self.target.max(spc_cycle);
        self.run_to_target();
    }

    /// Catch-up entry point for the S-CPU side: advances by
    /// `master_cycles` SNES master clocks (21.477 MHz NTSC) elapsed since
    /// the previous call, converted exactly to SPC700 cycles (1.024 MHz)
    /// with a fractional accumulator, and runs the SPC700 to that point.
    pub fn catch_up(&mut self, master_cycles: u64) {
        let acc = self.frac + u128::from(master_cycles) * SPC_PER_MASTER_NUM;
        self.frac = acc % SPC_PER_MASTER_DEN;
        self.run((acc / SPC_PER_MASTER_DEN) as u64);
    }

    fn run_to_target(&mut self) {
        let mut bus = ApuBus(&mut self.apu);
        while bus.0.cycles() < self.target {
            self.cpu.step(&mut bus);
        }
    }

    /// SPC700 cycles run since power-on (the APU clock).
    pub fn cycles(&self) -> u64 {
        self.apu.cycles()
    }

    // ---- S-CPU side ----

    /// S-CPU read of `$2140 + (port & 3)`: the last value the SPC700
    /// wrote to `$F4 + port`. Call [`SnesApu::catch_up`] first so the
    /// SPC700 has run up to the S-CPU's current time.
    pub fn cpu_read_port(&self, port: u8) -> u8 {
        self.apu.cpu_read_port(port)
    }

    /// S-CPU write of `$2140 + (port & 3)`. Call [`SnesApu::catch_up`]
    /// first so the SPC700 sees the value at the right time.
    pub fn cpu_write_port(&mut self, port: u8, value: u8) {
        self.apu.cpu_write_port(port, value);
    }

    // ---- State access ----

    /// The SPC700 registers.
    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }

    /// Mutable SPC700 registers.
    pub fn cpu_mut(&mut self) -> &mut Cpu {
        &mut self.cpu
    }

    /// The APU (ARAM, registers, DSP).
    pub fn apu(&self) -> &Apu {
        &self.apu
    }

    /// Mutable APU.
    pub fn apu_mut(&mut self) -> &mut Apu {
        &mut self.apu
    }

    // ---- Audio output (see the `Apu` methods of the same names) ----

    /// Sets the output sample rate in Hz; `0` stops sample generation.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.apu.set_sample_rate(hz);
    }

    /// Output sample rate in Hz.
    pub fn sample_rate(&self) -> f64 {
        self.apu.sample_rate()
    }

    /// Number of stereo frames waiting in the buffer.
    pub fn buffered_frames(&self) -> usize {
        self.apu.buffered_frames()
    }

    /// Moves the generated audio to `out` as interleaved stereo `f32`.
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        self.apu.take_samples(out);
    }

    /// Moves the generated audio to `out` as mono `f32`, like
    /// `nes_core`'s `take_samples`.
    pub fn take_samples_mono(&mut self, out: &mut Vec<f32>) {
        self.apu.take_samples_mono(out);
    }

    // ---- SPC snapshots ----

    /// Loads an `.spc` file (see [`crate::spc`]): SPC700 registers, ARAM,
    /// DSP registers and the I/O state stored in ARAM `$F0-$FF`. Output
    /// settings (sample rate, raw capture) and the cycle counter are
    /// kept. On error nothing changes.
    pub fn load_spc(&mut self, data: &[u8]) -> Result<(), SpcError> {
        let spc = SpcFile::parse(data)?;
        self.load_spc_file(&spc);
        Ok(())
    }

    /// Loads a parsed SPC snapshot, see [`SnesApu::load_spc`].
    pub fn load_spc_file(&mut self, spc: &SpcFile) {
        self.apu.reset();
        *self.apu.ram_mut() = *spc.ram;
        self.apu.dsp_mut().load_registers(&spc.dsp);
        self.apu.restore_io_from_ram();
        if self.apu.ipl_enabled() {
            self.apu.ram_mut()[usize::from(IPL_ROM_ADDR)..].copy_from_slice(&spc.extra_ram);
        }
        self.cpu = Cpu {
            a: spc.a,
            x: spc.x,
            y: spc.y,
            sp: spc.sp,
            pc: spc.pc,
            psw: spc.psw,
            cycles: self.cpu.cycles,
            ..Cpu::new()
        };
        self.target = self.apu.cycles();
        self.frac = 0;
    }

    /// Captures the current state as an SPC snapshot (no ID666 tag).
    /// The pending S-CPU -> SPC700 port values are stored at `$F4-$F7`
    /// and the timer counters at `$FD-$FF`, so loading it back resumes
    /// the same program.
    pub fn save_spc(&self) -> SpcFile {
        let mut ram = alloc::boxed::Box::new(*self.apu.ram());
        let mut extra_ram = [0u8; 64];
        extra_ram.copy_from_slice(&ram[usize::from(IPL_ROM_ADDR)..]);
        ram[usize::from(regs::CONTROL)] = self.apu.control_register();
        ram[usize::from(regs::DSPADDR)] = self.apu.peek(regs::DSPADDR);
        for p in 0..4u16 {
            ram[usize::from(regs::CPUIO0 + p)] = self.apu.peek(regs::CPUIO0 + p);
        }
        for t in 0..3u16 {
            ram[usize::from(regs::T0OUT + t)] = self.apu.timer(usize::from(t)).counter;
        }
        let mut dsp = [0u8; crate::dsp::REGISTER_COUNT];
        dsp.copy_from_slice(self.apu.dsp().registers());
        SpcFile {
            pc: self.cpu.pc,
            a: self.cpu.a,
            x: self.cpu.x,
            y: self.cpu.y,
            psw: self.cpu.psw,
            sp: self.cpu.sp,
            ram,
            dsp,
            extra_ram,
        }
    }
}

impl Apu {
    /// Rebuilds the I/O register state from the values an SPC snapshot
    /// stores in ARAM `$F0-$FF` (after a reset). CONTROL's port-clear
    /// bits are ignored; `$F4-$F7` become the values the SPC700 reads
    /// and also what the S-CPU reads back; timer counters keep their low
    /// 4 bits.
    fn restore_io_from_ram(&mut self) {
        let io: [u8; 16] = core::array::from_fn(|i| self.ram[0xF0 + i]);
        self.test = io[0];
        for (t, timer) in self.timers.iter_mut().enumerate() {
            timer.target = io[0xA + t];
        }
        self.write_control(io[1] & 0x87);
        for (t, timer) in self.timers.iter_mut().enumerate() {
            timer.counter = io[0xD + t] & 0x0F;
        }
        self.dsp_addr = io[2];
        self.cpu_to_apu.copy_from_slice(&io[4..8]);
        self.apu_to_cpu.copy_from_slice(&io[4..8]);
        self.aux.copy_from_slice(&io[8..10]);
    }
}

/// Save states: the SPC700 registers and run state, the [`Apu`] (see
/// `state.rs`) and the catch-up scheduling target and remainder.
impl Snapshot for SnesApu {
    fn save(&self, w: &mut StateWriter) {
        let cpu = &self.cpu;
        for v in [cpu.a, cpu.x, cpu.y, cpu.sp, cpu.psw] {
            w.write_u8(v);
        }
        w.write_u16(cpu.pc);
        w.write_u8(match cpu.state {
            RunState::Running => 0,
            RunState::Sleeping => 1,
            RunState::Stopped => 2,
        });
        w.write_u64(cpu.cycles);
        self.apu.save(w);
        w.write_u64(self.target);
        // Always below `SPC_PER_MASTER_DEN`.
        w.write_u32(self.frac as u32);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let cpu = &mut self.cpu;
        for v in [
            &mut cpu.a,
            &mut cpu.x,
            &mut cpu.y,
            &mut cpu.sp,
            &mut cpu.psw,
        ] {
            *v = r.read_u8()?;
        }
        cpu.pc = r.read_u16()?;
        cpu.state = match r.read_u8()? {
            0 => RunState::Running,
            1 => RunState::Sleeping,
            2 => RunState::Stopped,
            _ => return Err(StateError::Invalid("SPC700 run state")),
        };
        cpu.cycles = r.read_u64()?;
        self.apu.load(r)?;
        self.target = r.read_u64()?;
        // Between calls the SPC700 has always reached its target; a
        // later target would make the next catch-up run unbounded.
        ensure(self.target <= self.apu.cycles(), "APU scheduling target")?;
        self.frac = u128::from(r.read_u32()?);
        ensure(self.frac < SPC_PER_MASTER_DEN, "APU clock remainder")
    }
}
