//! SNES audio unit, everything except the SPC700 CPU: 64K ARAM, the
//! S-SMP I/O registers at `$00F0-$00FF` (control, DSP access, the four
//! CPU ports, the three timers), the 64-byte IPL boot ROM and the S-DSP
//! ([`Dsp`]).
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ARAM and the sample buffer). The SPC700 core lives in the `spc700`
//! crate; [`SnesApu`] wires it in through a thin adapter that implements
//! its bus trait on top of [`Apu::read`], [`Apu::write`] and
//! [`Apu::tick`]. `SnesApu` is the type an SNES system (or an SPC
//! player) drives; [`spc`] parses `.spc` snapshot files. [`SnesApu`],
//! [`Apu`] and [`Dsp`] implement `retro_state::Snapshot` for save
//! states (the whole sound module state, without buffered output).
//!
//! S-SMP memory map (fullsnes "SNES APU Memory and I/O Map", Anomie's
//! SPC700 notes):
//!
//! | Address       | Register | Access | Meaning                                  |
//! |---------------|----------|--------|------------------------------------------|
//! | `$0000-$00EF` |          | r/w    | ARAM                                     |
//! | `$00F0`       | TEST     | w      | test bits (stored, not emulated)         |
//! | `$00F1`       | CONTROL  | w      | timer enables, port clears, IPL enable   |
//! | `$00F2`       | DSPADDR  | r/w    | DSP register address                     |
//! | `$00F3`       | DSPDATA  | r/w    | DSP register at DSPADDR                  |
//! | `$00F4-$00F7` | CPUIO0-3 | r/w    | read: from the S-CPU; write: to the S-CPU|
//! | `$00F8-$00F9` | AUXIO4-5 | r/w    | plain latches                            |
//! | `$00FA-$00FC` | T0-T2TARGET | w   | timer dividers (0 means 256)             |
//! | `$00FD-$00FF` | T0-T2OUT | r      | 4-bit timer counters, cleared on read    |
//! | `$0100-$FFBF` |          | r/w    | ARAM                                     |
//! | `$FFC0-$FFFF` |          | r/w    | IPL ROM when CONTROL bit 7 is set (reads); ARAM otherwise and for writes |
//!
//! Writes to `$00F0-$00FF` also land in the ARAM underneath, as on
//! hardware; reads return the registers. Write-only registers read as 0.
//!
//! Timing: [`Apu::tick`] advances SPC700 clocks (1.024 MHz). Timers 0 and
//! 1 count at 8 kHz (every 128 clocks), timer 2 at 64 kHz (every 16) and
//! the DSP produces one stereo sample every 32 clocks (32 kHz), which
//! goes to a resampler. The frontend drains `f32` samples at its own
//! rate with [`Apu::take_samples`] (interleaved stereo) or
//! [`Apu::take_samples_mono`], like `nes-core`'s `Apu::take_samples`.

#![no_std]

extern crate alloc;

pub mod dsp;
mod resample;
pub mod spc;
mod state;
mod system;

#[cfg(test)]
mod tests;

use alloc::boxed::Box;
use alloc::vec::Vec;

pub use dsp::Dsp;
pub use resample::MAX_BUFFERED_FRAMES;
use resample::Resampler;
pub use spc::{SpcError, SpcFile};
pub use spc700;
pub use system::{MASTER_CLOCK_NTSC, SnesApu};

/// SPC700 clock in Hz (24.576 MHz / 24).
pub const SPC_CLOCK: u32 = 1_024_000;
/// SPC700 clocks per DSP output sample.
pub const CYCLES_PER_SAMPLE: u32 = 32;
/// DSP output rate in Hz.
pub const DSP_SAMPLE_RATE: f64 = 32_000.0;
/// Output sample rate used until [`Apu::set_sample_rate`] is called.
pub const DEFAULT_SAMPLE_RATE: f64 = 44_100.0;
/// SPC700 clocks per tick of timers 0 and 1 (8 kHz).
pub const TIMER01_DIVIDER: u32 = 128;
/// SPC700 clocks per tick of timer 2 (64 kHz).
pub const TIMER2_DIVIDER: u32 = 16;
/// Size of the audio RAM.
pub const ARAM_SIZE: usize = 0x10000;
/// Address of the IPL ROM when mapped.
pub const IPL_ROM_ADDR: u16 = 0xFFC0;

/// The 64-byte IPL boot ROM of the S-SMP, mapped at `$FFC0-$FFFF`.
///
/// Provenance: this is the program the S-SMP runs from reset (reset
/// vector `$FFC0` in its last two bytes). It clears the zero page, posts
/// `$AA $BB` on ports 0 and 1, then runs the transfer protocol the S-CPU
/// uses to upload sound drivers. The bytes are reproduced in nocash
/// fullsnes ("SNES APU SPC700 I/O Ports", boot ROM disassembly), Anomie's
/// SPC700 documentation and SNES emulators; they were checked against a
/// published disassembly listing when this file was written.
pub const IPL_ROM: [u8; 64] = [
    0xCD, 0xEF, 0xBD, 0xE8, 0x00, 0xC6, 0x1D, 0xD0, 0xFC, 0x8F, 0xAA, 0xF4, 0x8F, 0xBB, 0xF5, 0x78,
    0xCC, 0xF4, 0xD0, 0xFB, 0x2F, 0x19, 0xEB, 0xF4, 0xD0, 0xFC, 0x7E, 0xF4, 0xD0, 0x0B, 0xE4, 0xF5,
    0xCB, 0xF4, 0xD7, 0x00, 0xFC, 0xD0, 0xF3, 0xAB, 0x01, 0x10, 0xEF, 0x7E, 0xF4, 0x10, 0xEB, 0xBA,
    0xF6, 0xDA, 0x00, 0xBA, 0xF4, 0xC4, 0xF4, 0xDD, 0x5D, 0xD0, 0xDB, 0x1F, 0x00, 0x00, 0xC0, 0xFF,
];

/// S-SMP register addresses.
pub mod regs {
    /// Test register (write only).
    pub const TEST: u16 = 0x00F0;
    /// Control: bits 0-2 enable timers 0-2, bit 4 clears CPUIO0-1 input,
    /// bit 5 clears CPUIO2-3 input, bit 7 maps the IPL ROM.
    pub const CONTROL: u16 = 0x00F1;
    /// DSP register address.
    pub const DSPADDR: u16 = 0x00F2;
    /// DSP register data.
    pub const DSPDATA: u16 = 0x00F3;
    /// First CPU port; CPUIO`n` is at `CPUIO0 + n`.
    pub const CPUIO0: u16 = 0x00F4;
    /// Auxiliary latch 4.
    pub const AUXIO4: u16 = 0x00F8;
    /// Auxiliary latch 5.
    pub const AUXIO5: u16 = 0x00F9;
    /// First timer target; timer `n` is at `T0TARGET + n`.
    pub const T0TARGET: u16 = 0x00FA;
    /// First timer counter; timer `n` is at `T0OUT + n`.
    pub const T0OUT: u16 = 0x00FD;
}

/// One S-SMP timer: a stage-2 divider compared with the target and a
/// 4-bit output counter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Timer {
    /// Enabled by CONTROL.
    pub enabled: bool,
    /// Target (`0` means 256).
    pub target: u8,
    /// Ticks since the counter last advanced.
    pub divider: u8,
    /// 4-bit output, read (and cleared) at `$FD-$FF`.
    pub counter: u8,
}

impl Timer {
    /// One tick of the timer's input clock.
    fn clock(&mut self) {
        if !self.enabled {
            return;
        }
        self.divider = self.divider.wrapping_add(1);
        if self.divider == self.target {
            self.divider = 0;
            self.counter = (self.counter + 1) & 0x0F;
        }
    }
}

/// The SNES audio unit without its CPU. See the crate documentation.
#[derive(Debug, Clone)]
pub struct Apu {
    ram: Box<[u8; ARAM_SIZE]>,
    dsp: Dsp,
    test: u8,
    control: u8,
    dsp_addr: u8,
    /// Values written by the S-CPU, read by the SPC700 at `$F4-$F7`.
    cpu_to_apu: [u8; 4],
    /// Values written by the SPC700, read by the S-CPU at `$2140-$2143`.
    apu_to_cpu: [u8; 4],
    aux: [u8; 2],
    timers: [Timer; 3],
    /// SPC700 clocks within the 128-clock timer 0/1 period.
    phase: u32,
    cycles: u64,
    resampler: Resampler,
    raw: Option<Vec<[i16; 2]>>,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    /// Power-on state: ARAM zeroed, IPL ROM mapped, ports and timers
    /// cleared, DSP in soft reset (FLG = `$E0`).
    pub fn new() -> Self {
        let mut apu = Apu {
            ram: Box::new([0; ARAM_SIZE]),
            dsp: Dsp::new(),
            test: 0,
            control: 0,
            dsp_addr: 0,
            cpu_to_apu: [0; 4],
            apu_to_cpu: [0; 4],
            aux: [0; 2],
            timers: [Timer::default(); 3],
            phase: 0,
            cycles: 0,
            resampler: Resampler::new(DEFAULT_SAMPLE_RATE),
            raw: None,
        };
        apu.reset();
        apu
    }

    /// Reset line: CONTROL = `$B0` (IPL ROM mapped, ports cleared, timers
    /// off), TEST = `$0A`, all ports zero and the DSP soft reset. ARAM is
    /// kept.
    pub fn reset(&mut self) {
        self.test = 0x0A;
        self.control = 0xB0;
        self.dsp_addr = 0;
        self.cpu_to_apu = [0; 4];
        self.apu_to_cpu = [0; 4];
        self.aux = [0; 2];
        self.timers = [Timer::default(); 3];
        self.dsp.reset();
    }

    /// Reads a byte as the SPC700 sees it. Has side effects: timer
    /// counters clear on read.
    pub fn read(&mut self, addr: u16) -> u8 {
        if let 0x00FD..=0x00FF = addr {
            let timer = &mut self.timers[usize::from(addr - regs::T0OUT)];
            let value = timer.counter;
            timer.counter = 0;
            return value;
        }
        self.peek(addr)
    }

    /// Reads a byte without side effects (for debuggers and tests).
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            regs::TEST | regs::CONTROL | 0x00FA..=0x00FC => 0,
            regs::DSPADDR => self.dsp_addr,
            regs::DSPDATA => self.dsp.read(self.dsp_addr),
            0x00F4..=0x00F7 => self.cpu_to_apu[usize::from(addr - regs::CPUIO0)],
            regs::AUXIO4 | regs::AUXIO5 => self.aux[usize::from(addr - regs::AUXIO4)],
            0x00FD..=0x00FF => self.timers[usize::from(addr - regs::T0OUT)].counter,
            IPL_ROM_ADDR..=0xFFFF if self.ipl_enabled() => {
                IPL_ROM[usize::from(addr - IPL_ROM_ADDR)]
            }
            _ => self.ram[usize::from(addr)],
        }
    }

    /// Writes a byte as the SPC700 does. The ARAM underneath is always
    /// written, also for I/O registers and while the IPL ROM is mapped.
    pub fn write(&mut self, addr: u16, value: u8) {
        self.ram[usize::from(addr)] = value;
        match addr {
            regs::TEST => self.test = value,
            regs::CONTROL => self.write_control(value),
            regs::DSPADDR => self.dsp_addr = value,
            regs::DSPDATA => self.dsp.write(self.dsp_addr, value),
            0x00F4..=0x00F7 => self.apu_to_cpu[usize::from(addr - regs::CPUIO0)] = value,
            regs::AUXIO4 | regs::AUXIO5 => self.aux[usize::from(addr - regs::AUXIO4)] = value,
            0x00FA..=0x00FC => self.timers[usize::from(addr - regs::T0TARGET)].target = value,
            _ => {}
        }
    }

    fn write_control(&mut self, value: u8) {
        for (i, timer) in self.timers.iter_mut().enumerate() {
            let enable = value & (1 << i) != 0;
            // A 0 -> 1 transition restarts the timer.
            if enable && !timer.enabled {
                timer.divider = 0;
                timer.counter = 0;
            }
            timer.enabled = enable;
        }
        if value & 0x10 != 0 {
            self.cpu_to_apu[0] = 0;
            self.cpu_to_apu[1] = 0;
        }
        if value & 0x20 != 0 {
            self.cpu_to_apu[2] = 0;
            self.cpu_to_apu[3] = 0;
        }
        self.control = value;
    }

    /// Advances `cycles` SPC700 clocks: timers and DSP samples.
    pub fn tick(&mut self, cycles: u32) {
        self.cycles += u64::from(cycles);
        let mut left = cycles;
        while left > 0 {
            let to_next = TIMER2_DIVIDER - self.phase % TIMER2_DIVIDER;
            if left < to_next {
                self.phase += left;
                break;
            }
            left -= to_next;
            self.phase = (self.phase + to_next) % TIMER01_DIVIDER;
            self.timers[2].clock();
            if self.phase.is_multiple_of(CYCLES_PER_SAMPLE) {
                self.run_dsp_sample();
            }
            if self.phase == 0 {
                self.timers[0].clock();
                self.timers[1].clock();
            }
        }
    }

    fn run_dsp_sample(&mut self) {
        let (l, r) = self.dsp.run_sample(&mut self.ram);
        self.resampler.push(l, r);
        if let Some(raw) = &mut self.raw
            && raw.len() < MAX_BUFFERED_FRAMES
        {
            raw.push([l, r]);
        }
    }

    // ---- S-CPU side ----

    /// S-CPU read of port `port & 3` (`$2140-$2143`, mirrored up to
    /// `$217F`): the last value the SPC700 wrote to `$F4 + port`.
    pub fn cpu_read_port(&self, port: u8) -> u8 {
        self.apu_to_cpu[usize::from(port & 3)]
    }

    /// S-CPU write of port `port & 3`: the SPC700 reads it at
    /// `$F4 + port` until it is overwritten or cleared through CONTROL.
    pub fn cpu_write_port(&mut self, port: u8, value: u8) {
        self.cpu_to_apu[usize::from(port & 3)] = value;
    }

    // ---- State access ----

    /// `true` while the IPL ROM is mapped at `$FFC0` (CONTROL bit 7).
    pub fn ipl_enabled(&self) -> bool {
        self.control & 0x80 != 0
    }

    /// The 64K ARAM (without the IPL ROM overlay).
    pub fn ram(&self) -> &[u8; ARAM_SIZE] {
        &self.ram
    }

    /// Mutable ARAM, for loading SPC snapshots or test programs.
    pub fn ram_mut(&mut self) -> &mut [u8; ARAM_SIZE] {
        &mut self.ram
    }

    /// The S-DSP.
    pub fn dsp(&self) -> &Dsp {
        &self.dsp
    }

    /// Mutable S-DSP (for SPC snapshot loading).
    pub fn dsp_mut(&mut self) -> &mut Dsp {
        &mut self.dsp
    }

    /// Timer `n` (0-2) state.
    pub fn timer(&self, n: usize) -> Timer {
        self.timers[n % 3]
    }

    /// Last value written to TEST.
    pub fn test_register(&self) -> u8 {
        self.test
    }

    /// Last value written to CONTROL.
    pub fn control_register(&self) -> u8 {
        self.control
    }

    /// SPC700 clocks ticked since power-on.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    // ---- Audio output ----

    /// Output sample rate in Hz (`0.0` when off).
    pub fn sample_rate(&self) -> f64 {
        self.resampler.rate
    }

    /// Sets the output sample rate; `0` or a non-finite value stops
    /// sample generation. The frontend may nudge it slightly to keep its
    /// buffer level steady.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.resampler.set_rate(hz);
    }

    /// Number of stereo frames waiting in the buffer.
    pub fn buffered_frames(&self) -> usize {
        self.resampler.frames.len()
    }

    /// Moves the generated frames to the end of `out` as interleaved
    /// stereo `f32` (left, right, ...; about `-1.0..1.0`).
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        out.reserve(self.resampler.frames.len() * 2);
        for [l, r] in self.resampler.frames.drain(..) {
            out.push(l);
            out.push(r);
        }
    }

    /// Moves the generated frames to the end of `out` as mono `f32`
    /// (average of left and right).
    pub fn take_samples_mono(&mut self, out: &mut Vec<f32>) {
        out.extend(self.resampler.frames.drain(..).map(|[l, r]| (l + r) * 0.5));
    }

    /// Turns capture of the raw 32 kHz `i16` DSP output on or off (off by
    /// default; useful to compare with reference recordings).
    pub fn set_raw_capture(&mut self, on: bool) {
        self.raw = if on { Some(Vec::new()) } else { None };
    }

    /// Moves the captured raw DSP frames to the end of `out`.
    pub fn take_raw_samples(&mut self, out: &mut Vec<[i16; 2]>) {
        if let Some(raw) = &mut self.raw {
            out.append(raw);
        }
    }
}
