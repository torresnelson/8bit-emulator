//! Game Boy / Game Boy Color APU: two square channels (channel 1 with
//! frequency sweep), the wave channel, the noise channel, the frame
//! sequencer, the stereo mixer and a resampler to the host audio rate.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! sample buffer). It never panics on register writes.
//!
//! References: Pan Docs "Audio" and "Audio Registers", and the gbdev wiki
//! "Gameboy sound hardware" page (length, sweep and trigger quirks).
//!
//! # Timing
//!
//! [`Apu::tick`] takes T-cycles at the normal-speed clock of 4.194304 MHz
//! ([`CLOCK_HZ`]). In CGB double-speed mode the APU still runs at normal
//! speed, so the system must pass normal-speed cycles (half the
//! double-speed CPU cycles).
//!
//! The frame sequencer (512 Hz: length at 256 Hz, sweep at 128 Hz,
//! envelope at 64 Hz) is driven by the timer's DIV register: the system
//! calls [`Apu::div_event`] on the falling edge of DIV bit 4 (bit 5 in
//! double speed). Until the first call, an internal counter clocks it
//! every 8192 T-cycles, so the crate also works stand-alone; the first
//! `div_event` (or [`Apu::set_internal_sequencer`]) switches that off.
//!
//! # Wave RAM
//!
//! While channel 3 plays, CPU accesses to `$FF30-$FF3F` hit the byte the
//! channel is reading. A CGB allows that at any time; a DMG only on the
//! T-cycle right after the channel read wave RAM (other reads give `$FF`,
//! other writes are lost), and retriggering a DMG's channel 3 just
//! before a read corrupts the first bytes of wave RAM. A trigger
//! delays the first read by 6 T-cycles. (gbdev wiki "Gameboy sound
//! hardware", SameBoy `Core/apu.c`, Blargg's `09`, `10` and `12`
//! sound tests.)
//!
//! # Audio
//!
//! Each channel's digital output (0 to 15) goes through its DAC
//! (`-1.0..=1.0` when the DAC is on, `0.0` when off), is panned with
//! NR51 and scaled with the NR50 master volume. The stereo levels are
//! averaged over each output sample period (a box filter that also
//! band-limits), go through a one-pole high-pass filter like the
//! console's output capacitor and are stored as `f32` samples. Frontends
//! drain them like the NES APU: [`Apu::take_samples`] gives mono samples,
//! [`Apu::take_stereo_samples`] interleaved left/right pairs.
//!
//! # Game Boy Advance
//!
//! [`Model::Gba`] turns the APU into the GBA's legacy PSG: the `gba-apu`
//! crate maps the GBA's `SOUND1CNT_L..SOUNDCNT_X` registers onto the
//! `$FF10-$FF26` addresses and mixes [`Apu::pcm12`]/[`Apu::pcm34`]
//! itself. Differences from the CGB: wave RAM has two 16-byte banks
//! (NR30 bit 6 selects the bank that plays, CPU accesses to
//! `$FF30-$FF3F` reach the other one), NR30 bit 5 plays both banks as
//! one 64-sample wave (the playing bank, and NR30 bit 6, toggle after
//! each 32 samples), NR32 bit 7 forces 75% wave volume, and NR30/NR32
//! read those bits back (GBATEK "GBA Sound Channel 3").
//!
//! # Save states
//!
//! [`Apu`] implements [`retro_state::Snapshot`]: registers, channels,
//! the frame sequencer and the output filter state are saved; the
//! sample rate stays the host's and buffered samples are dropped on
//! load.

#![no_std]

extern crate alloc;

use alloc::vec::Vec;

mod state;
#[cfg(test)]
mod tests;

/// Normal-speed T-cycle clock: 4.194304 MHz.
pub const CLOCK_HZ: f64 = 4_194_304.0;
/// Output sample rate used until [`Apu::set_sample_rate`] is called.
pub const DEFAULT_SAMPLE_RATE: f64 = 44_100.0;
/// Most output frames (stereo pairs) kept before newer ones are dropped.
pub const MAX_BUFFERED_FRAMES: usize = 1 << 15;
/// T-cycles per frame sequencer step for the internal counter (512 Hz).
pub const FRAME_SEQUENCER_PERIOD: u32 = 8192;
/// High-pass cutoff of the output capacitor. Derived from the DMG charge
/// factor of 0.999958 per T-cycle (gbdev wiki); also used for CGB.
pub const HIGH_PASS_HZ: f64 = 28.0;

/// Which console the APU behaves like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Model {
    /// Original Game Boy: length counters survive power-off and their
    /// NRx1 bits stay writable while powered off; no PCM registers;
    /// narrow wave RAM access window and retrigger corruption.
    #[default]
    Dmg,
    /// Game Boy Color: power-off clears the length counters; PCM12 and
    /// PCM34 ($FF76/$FF77) are readable.
    Cgb,
    /// Game Boy Advance PSG: CGB behaviour plus two wave RAM banks,
    /// 64-sample wave mode and the 75% wave volume (see the crate
    /// documentation).
    Gba,
}

/// Bits that read back as 1 for $FF10-$FF26 (write-only and unused bits).
const READ_MASKS: [u8; 0x17] = [
    0x80, 0x3F, 0x00, 0xFF, 0xBF, // NR10-NR14
    0xFF, 0x3F, 0x00, 0xFF, 0xBF, // $FF15, NR21-NR24
    0x7F, 0xFF, 0x9F, 0xFF, 0xBF, // NR30-NR34
    0xFF, 0xFF, 0x00, 0x00, 0xBF, // $FF1F, NR41-NR44
    0x00, 0x00, 0x70, // NR50-NR52
];

/// Duty waveforms, step 0 in bit 7 (12.5%, 25%, 50%, 75%).
const DUTY_TABLE: [u8; 4] = [0b0000_0001, 0b1000_0001, 0b1000_0111, 0b0111_1110];

/// Noise divisors for NR43 bits 0-2 (in T-cycles, before the shift).
const NOISE_DIVISORS: [u32; 8] = [8, 16, 32, 48, 64, 80, 96, 112];

// ---- Building blocks ----

#[derive(Debug, Clone, Copy, Default)]
struct Length {
    counter: u16,
    enabled: bool,
}

impl Length {
    /// Clocks the counter; returns `true` when it just reached zero.
    fn clock(&mut self) -> bool {
        if self.enabled && self.counter > 0 {
            self.counter -= 1;
            return self.counter == 0;
        }
        false
    }

    /// NRx4 length-enable write. Enabling it while the next frame
    /// sequencer step does not clock length gives an extra clock; returns
    /// `true` when that extra clock reached zero.
    fn write_enable(&mut self, enable: bool, next_step_skips_length: bool) -> bool {
        let was = self.enabled;
        self.enabled = enable;
        if !was && enable && next_step_skips_length && self.counter != 0 {
            self.counter -= 1;
            return self.counter == 0;
        }
        false
    }

    /// Trigger: a zero counter is reloaded with the maximum (minus the
    /// extra clock when applicable).
    fn trigger(&mut self, max: u16, next_step_skips_length: bool) {
        if self.counter == 0 {
            self.counter = max;
            if self.enabled && next_step_skips_length {
                self.counter -= 1;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Envelope {
    initial: u8,
    increase: bool,
    period: u8,
    volume: u8,
    timer: u8,
}

impl Envelope {
    fn write(&mut self, value: u8) {
        self.initial = value >> 4;
        self.increase = value & 0x08 != 0;
        self.period = value & 0x07;
    }

    fn trigger(&mut self) {
        self.volume = self.initial;
        self.timer = if self.period == 0 { 8 } else { self.period };
    }

    fn clock(&mut self) {
        if self.period == 0 {
            return;
        }
        self.timer = self.timer.saturating_sub(1);
        if self.timer == 0 {
            self.timer = self.period;
            if self.increase && self.volume < 15 {
                self.volume += 1;
            } else if !self.increase && self.volume > 0 {
                self.volume -= 1;
            }
        }
    }
}

// ---- Channels ----

#[derive(Debug, Clone, Copy, Default)]
struct Square {
    enabled: bool,
    dac: bool,
    duty: u8,
    duty_pos: u8,
    freq: u16,
    timer: u32,
    length: Length,
    env: Envelope,
}

impl Square {
    fn period(&self) -> u32 {
        (2048 - u32::from(self.freq & 0x7FF)) * 4
    }

    fn tick(&mut self) {
        if self.timer > 1 {
            self.timer -= 1;
        } else {
            self.timer = self.period();
            self.duty_pos = (self.duty_pos + 1) & 7;
        }
    }

    fn trigger(&mut self, skip: bool) {
        self.enabled = self.dac;
        self.timer = self.period();
        self.env.trigger();
        self.length.trigger(64, skip);
    }

    fn output(&self) -> u8 {
        if !self.enabled {
            return 0;
        }
        let bit = (DUTY_TABLE[usize::from(self.duty)] >> (7 - self.duty_pos)) & 1;
        bit * self.env.volume
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Sweep {
    period: u8,
    negate: bool,
    shift: u8,
    timer: u8,
    enabled: bool,
    shadow: u16,
    /// A calculation in negate mode happened since the last trigger.
    negate_used: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct Wave {
    enabled: bool,
    dac: bool,
    volume_code: u8,
    freq: u16,
    timer: u32,
    /// Sample index 0..32 into wave RAM (high nibble first).
    position: u8,
    sample_buffer: u8,
    /// Wave RAM was read on the last T-cycle ticked (the DMG's CPU
    /// access window while the channel plays).
    just_read: bool,
    length: Length,
    /// The wave RAM bank being played.
    ram: [u8; 16],
    /// GBA only: the other wave RAM bank (the one the CPU accesses).
    bank2: [u8; 16],
    /// GBA only: the bank number (0 or 1) held in `ram` (NR30 bit 6).
    bank: u8,
    /// GBA only: play both banks as one 64-sample wave (NR30 bit 5).
    dimension: bool,
    /// GBA only: force 75% volume (NR32 bit 7).
    force75: bool,
}

impl Wave {
    fn period(&self) -> u32 {
        (2048 - u32::from(self.freq & 0x7FF)) * 2
    }

    fn tick(&mut self) {
        self.just_read = false;
        if self.timer > 1 {
            self.timer -= 1;
        } else {
            self.timer = self.period();
            self.just_read = true;
            self.position = (self.position + 1) & 31;
            if self.position == 0 && self.dimension {
                self.swap_banks();
            }
            let byte = self.ram[usize::from(self.position / 2)];
            self.sample_buffer = if self.position & 1 == 0 {
                byte >> 4
            } else {
                byte & 0x0F
            };
        }
    }

    /// GBA: the other bank becomes the playing one.
    fn swap_banks(&mut self) {
        core::mem::swap(&mut self.ram, &mut self.bank2);
        self.bank ^= 1;
    }

    /// Restarts the channel. The first sample is read 6 T-cycles later
    /// than a full period, and the sample buffer keeps its old value
    /// until then. On DMG, retriggering just before a read (`timer` 2:
    /// the read lands on the next 2 MHz tick) corrupts the first bytes
    /// of wave RAM with the byte being read: byte 0 alone when it is in
    /// bytes 0-3, else bytes 0-3 get the aligned block it is in.
    fn trigger(&mut self, skip: bool, dmg: bool) {
        if dmg && self.enabled && self.timer == 2 {
            let next = usize::from((self.position + 1) & 31) / 2;
            if next < 4 {
                self.ram[0] = self.ram[next];
            } else {
                let block = next & !3;
                self.ram.copy_within(block..block + 4, 0);
            }
        }
        self.enabled = self.dac;
        self.timer = self.period() + 6;
        self.position = 0;
        self.length.trigger(256, skip);
    }

    fn output(&self) -> u8 {
        if !self.enabled {
            return 0;
        }
        if self.force75 {
            return self.sample_buffer * 3 / 4;
        }
        match self.volume_code {
            0 => 0,
            1 => self.sample_buffer,
            2 => self.sample_buffer >> 1,
            _ => self.sample_buffer >> 2,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Noise {
    enabled: bool,
    dac: bool,
    shift: u8,
    width7: bool,
    divisor: u8,
    timer: u32,
    lfsr: u16,
    length: Length,
    env: Envelope,
}

impl Default for Noise {
    fn default() -> Self {
        Noise {
            enabled: false,
            dac: false,
            shift: 0,
            width7: false,
            divisor: 0,
            timer: 0,
            lfsr: 0x7FFF,
            length: Length::default(),
            env: Envelope::default(),
        }
    }
}

impl Noise {
    fn period(&self) -> u32 {
        NOISE_DIVISORS[usize::from(self.divisor & 7)] << (self.shift & 0x0F)
    }

    /// One LFSR shift: XOR of bits 0 and 1 goes into bit 14 (and bit 6 in
    /// 7-bit mode).
    fn step_lfsr(&mut self) {
        let x = (self.lfsr ^ (self.lfsr >> 1)) & 1;
        self.lfsr = (self.lfsr >> 1) | (x << 14);
        if self.width7 {
            self.lfsr = (self.lfsr & !(1 << 6)) | (x << 6);
        }
    }

    fn tick(&mut self) {
        if self.timer > 1 {
            self.timer -= 1;
        } else {
            self.timer = self.period();
            // Shift 14 and 15 give the LFSR no clocks.
            if self.shift < 14 {
                self.step_lfsr();
            }
        }
    }

    fn trigger(&mut self, skip: bool) {
        self.enabled = self.dac;
        self.timer = self.period();
        self.lfsr = 0x7FFF;
        self.env.trigger();
        self.length.trigger(64, skip);
    }

    fn output(&self) -> u8 {
        if !self.enabled {
            return 0;
        }
        (!self.lfsr & 1) as u8 * self.env.volume
    }
}

// ---- Output ----

/// One-pole high-pass filter.
#[derive(Debug, Clone, Copy, Default)]
struct HighPass {
    alpha: f32,
    prev_in: f32,
    prev_out: f32,
}

impl HighPass {
    fn set_rate(&mut self, cutoff: f64, rate: f64) {
        let rc = 1.0 / (2.0 * core::f64::consts::PI * cutoff);
        let dt = 1.0 / rate;
        self.alpha = (rc / (rc + dt)) as f32;
    }

    fn filter(&mut self, x: f32) -> f32 {
        let y = self.alpha * (self.prev_out + x - self.prev_in);
        self.prev_in = x;
        self.prev_out = y;
        y
    }
}

#[derive(Debug, Clone)]
struct Resampler {
    rate: f64,
    phase: f64,
    sum: [f32; 2],
    count: u32,
    high_pass: [HighPass; 2],
    /// Interleaved left/right frames.
    samples: Vec<f32>,
}

impl Resampler {
    fn new(rate: f64) -> Self {
        let mut r = Resampler {
            rate: 0.0,
            phase: 0.0,
            sum: [0.0; 2],
            count: 0,
            high_pass: [HighPass::default(); 2],
            samples: Vec::new(),
        };
        r.set_rate(rate);
        r
    }

    fn set_rate(&mut self, rate: f64) {
        let rate = if rate.is_finite() && rate > 0.0 {
            rate.min(CLOCK_HZ)
        } else {
            0.0
        };
        self.rate = rate;
        if rate > 0.0 {
            for hp in &mut self.high_pass {
                hp.set_rate(HIGH_PASS_HZ, rate);
            }
        }
    }

    fn push(&mut self, left: f32, right: f32) {
        self.sum[0] += left;
        self.sum[1] += right;
        self.count += 1;
        self.phase += self.rate;
        if self.phase >= CLOCK_HZ {
            self.phase -= CLOCK_HZ;
            let n = self.count as f32;
            let l = self.high_pass[0].filter(self.sum[0] / n);
            let r = self.high_pass[1].filter(self.sum[1] / n);
            self.sum = [0.0; 2];
            self.count = 0;
            if self.samples.len() < MAX_BUFFERED_FRAMES * 2 {
                self.samples.push(l);
                self.samples.push(r);
            }
        }
    }
}

// ---- APU ----

/// The Game Boy APU. See the crate documentation for timing and audio
/// output.
#[derive(Debug, Clone)]
pub struct Apu {
    model: Model,
    powered: bool,
    /// Last values written to $FF10-$FF26 (NR52 is computed on read).
    regs: [u8; 0x17],
    ch1: Square,
    sweep: Sweep,
    ch2: Square,
    ch3: Wave,
    ch4: Noise,
    /// Next frame sequencer step (0..8).
    fs_step: u8,
    /// T-cycles towards the next internal frame sequencer step.
    fs_counter: u32,
    internal_sequencer: bool,
    cycles: u64,
    resampler: Resampler,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new(Model::Dmg)
    }
}

impl Apu {
    /// A powered-off APU (NR52 = $00 as at reset before the boot ROM),
    /// with the internal frame sequencer counter enabled and output at
    /// [`DEFAULT_SAMPLE_RATE`].
    pub fn new(model: Model) -> Self {
        Apu {
            model,
            powered: false,
            regs: [0; 0x17],
            ch1: Square::default(),
            sweep: Sweep::default(),
            ch2: Square::default(),
            ch3: Wave::default(),
            ch4: Noise::default(),
            fs_step: 0,
            fs_counter: 0,
            internal_sequencer: true,
            cycles: 0,
            resampler: Resampler::new(DEFAULT_SAMPLE_RATE),
        }
    }

    /// The emulated console model.
    pub fn model(&self) -> Model {
        self.model
    }

    /// NR52 bit 7.
    pub fn powered(&self) -> bool {
        self.powered
    }

    /// T-cycles ticked since creation.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Whether channel `n` (1 to 4) is active (the NR52 status bit).
    pub fn channel_active(&self, n: u8) -> bool {
        match n {
            1 => self.ch1.enabled,
            2 => self.ch2.enabled,
            3 => self.ch3.enabled,
            4 => self.ch4.enabled,
            _ => false,
        }
    }

    /// Enables or disables the internal 512 Hz frame sequencer counter.
    pub fn set_internal_sequencer(&mut self, enabled: bool) {
        self.internal_sequencer = enabled;
        self.fs_counter = 0;
    }

    /// Output sample rate in Hz. `0` means sample generation is off.
    pub fn sample_rate(&self) -> f64 {
        self.resampler.rate
    }

    /// Sets the output sample rate (clamped to [`CLOCK_HZ`]); `0` or a
    /// non-finite value stops sample generation.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.resampler.set_rate(hz);
    }

    /// Moves the generated samples, mixed down to mono (about
    /// `-1.0..=1.0`), to the end of `out`. Same shape as the NES APU.
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        let (frames, _) = self.resampler.samples.as_chunks::<2>();
        out.extend(frames.iter().map(|f| (f[0] + f[1]) * 0.5));
        self.resampler.samples.clear();
    }

    /// Moves the generated samples as interleaved left/right pairs to the
    /// end of `out`.
    pub fn take_stereo_samples(&mut self, out: &mut Vec<f32>) {
        out.append(&mut self.resampler.samples);
    }

    /// Number of output frames (stereo pairs) waiting in the buffer.
    pub fn buffered_samples(&self) -> usize {
        self.resampler.samples.len() / 2
    }

    /// PCM12 ($FF76): channel 1 digital output in bits 0-3, channel 2 in
    /// bits 4-7.
    pub fn pcm12(&self) -> u8 {
        self.ch1.output() | (self.ch2.output() << 4)
    }

    /// PCM34 ($FF77): channel 3 digital output in bits 0-3, channel 4 in
    /// bits 4-7.
    pub fn pcm34(&self) -> u8 {
        self.ch3.output() | (self.ch4.output() << 4)
    }

    /// Reads an APU register: $FF10-$FF3F, and $FF76/$FF77 on CGB. Other
    /// addresses (and the PCM registers on DMG) read $FF.
    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0xFF26 => {
                let mut v = 0x70;
                if self.powered {
                    v |= 0x80;
                }
                for n in 1..=4 {
                    if self.channel_active(n) {
                        v |= 1 << (n - 1);
                    }
                }
                v
            }
            // GBA: bank select and dimension (NR30), force 75% (NR32).
            0xFF1A if self.model == Model::Gba => {
                (self.regs[0x0A] & 0xA0) | (self.ch3.bank << 6) | 0x1F
            }
            0xFF1C if self.model == Model::Gba => self.regs[0x0C] | 0x1F,
            0xFF10..=0xFF25 => {
                let i = usize::from(addr - 0xFF10);
                self.regs[i] | READ_MASKS[i]
            }
            0xFF30..=0xFF3F if self.model == Model::Gba => self.ch3.bank2[usize::from(addr & 0x0F)],
            0xFF30..=0xFF3F => match self.wave_index(addr) {
                Some(i) => self.ch3.ram[i],
                None => 0xFF,
            },
            0xFF76 if self.model == Model::Cgb => self.pcm12(),
            0xFF77 if self.model == Model::Cgb => self.pcm34(),
            _ => 0xFF,
        }
    }

    /// Writes an APU register. Writes to $FF10-$FF25 are ignored while
    /// powered off, except the length bits of NR11/NR21/NR31/NR41 on DMG.
    /// Other addresses are ignored.
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF26 => self.write_nr52(value),
            0xFF30..=0xFF3F if self.model == Model::Gba => {
                self.ch3.bank2[usize::from(addr & 0x0F)] = value;
            }
            0xFF30..=0xFF3F => {
                if let Some(i) = self.wave_index(addr) {
                    self.ch3.ram[i] = value;
                }
            }
            0xFF10..=0xFF25 if !self.powered => {
                if self.model == Model::Dmg {
                    match addr {
                        0xFF11 => self.ch1.length.counter = 64 - u16::from(value & 0x3F),
                        0xFF16 => self.ch2.length.counter = 64 - u16::from(value & 0x3F),
                        0xFF1B => self.ch3.length.counter = 256 - u16::from(value),
                        0xFF20 => self.ch4.length.counter = 64 - u16::from(value & 0x3F),
                        _ => {}
                    }
                }
            }
            0xFF10..=0xFF25 => {
                self.regs[usize::from(addr - 0xFF10)] = value;
                self.write_powered(addr, value);
            }
            _ => {}
        }
    }

    /// Advances `t_cycles` normal-speed T-cycles (4.194304 MHz).
    pub fn tick(&mut self, t_cycles: u32) {
        for _ in 0..t_cycles {
            self.cycles = self.cycles.wrapping_add(1);
            if self.powered {
                self.ch1.tick();
                self.ch2.tick();
                self.ch3.tick();
                self.ch4.tick();
                if self.internal_sequencer {
                    self.fs_counter += 1;
                    if self.fs_counter >= FRAME_SEQUENCER_PERIOD {
                        self.fs_counter = 0;
                        self.step_frame_sequencer();
                    }
                }
            }
            if self.resampler.rate > 0.0 {
                let (l, r) = self.mix();
                self.resampler.push(l, r);
            }
        }
    }

    /// DIV-APU event: the system calls this on the falling edge of DIV
    /// bit 4 (bit 5 in CGB double speed), 512 times a second. The first
    /// call switches off the internal counter.
    pub fn div_event(&mut self) {
        self.internal_sequencer = false;
        if self.powered {
            self.step_frame_sequencer();
        }
    }

    // ---- Internals ----

    /// Wave RAM index for a CPU access. While channel 3 plays, accesses
    /// hit the byte it is currently reading; on DMG only right after the
    /// channel read it (the same 2 MHz tick), otherwise reads give `$FF`
    /// and writes are lost (`None`).
    fn wave_index(&self, addr: u16) -> Option<usize> {
        if !self.ch3.enabled {
            Some(usize::from(addr & 0x0F))
        } else if self.model == Model::Cgb || self.ch3.just_read {
            Some(usize::from(self.ch3.position / 2))
        } else {
            None
        }
    }

    /// `true` when the next frame sequencer step does not clock length.
    fn next_step_skips_length(&self) -> bool {
        self.fs_step & 1 == 1
    }

    fn step_frame_sequencer(&mut self) {
        match self.fs_step {
            0 | 4 => self.clock_length(),
            2 | 6 => {
                self.clock_length();
                self.clock_sweep();
            }
            7 => {
                self.ch1.env.clock();
                self.ch2.env.clock();
                self.ch4.env.clock();
            }
            _ => {}
        }
        self.fs_step = (self.fs_step + 1) & 7;
    }

    fn clock_length(&mut self) {
        if self.ch1.length.clock() {
            self.ch1.enabled = false;
        }
        if self.ch2.length.clock() {
            self.ch2.enabled = false;
        }
        if self.ch3.length.clock() {
            self.ch3.enabled = false;
        }
        if self.ch4.length.clock() {
            self.ch4.enabled = false;
        }
    }

    /// New sweep frequency from the shadow register; disables channel 1
    /// on overflow past 2047.
    fn sweep_calc(&mut self) -> u16 {
        let delta = self.sweep.shadow >> self.sweep.shift;
        let new = if self.sweep.negate {
            self.sweep.negate_used = true;
            self.sweep.shadow.wrapping_sub(delta)
        } else {
            self.sweep.shadow + delta
        };
        if new > 2047 {
            self.ch1.enabled = false;
        }
        new
    }

    fn clock_sweep(&mut self) {
        self.sweep.timer = self.sweep.timer.saturating_sub(1);
        if self.sweep.timer == 0 {
            self.sweep.timer = if self.sweep.period == 0 {
                8
            } else {
                self.sweep.period
            };
            if self.sweep.enabled && self.sweep.period != 0 {
                let new = self.sweep_calc();
                if new <= 2047 && self.sweep.shift != 0 {
                    self.sweep.shadow = new;
                    self.ch1.freq = new;
                    self.sweep_calc();
                }
            }
        }
    }

    fn trigger_sweep(&mut self) {
        self.sweep.shadow = self.ch1.freq;
        self.sweep.timer = if self.sweep.period == 0 {
            8
        } else {
            self.sweep.period
        };
        self.sweep.enabled = self.sweep.period != 0 || self.sweep.shift != 0;
        self.sweep.negate_used = false;
        if self.sweep.shift != 0 {
            self.sweep_calc();
        }
    }

    fn write_powered(&mut self, addr: u16, value: u8) {
        let skip = self.next_step_skips_length();
        let trigger = value & 0x80 != 0;
        let length_enable = value & 0x40 != 0;
        match addr {
            0xFF10 => {
                let was_negate = self.sweep.negate;
                self.sweep.period = (value >> 4) & 7;
                self.sweep.negate = value & 0x08 != 0;
                self.sweep.shift = value & 7;
                // Leaving negate mode after a negate calculation kills
                // the channel.
                if was_negate && !self.sweep.negate && self.sweep.negate_used {
                    self.ch1.enabled = false;
                }
            }
            0xFF11 | 0xFF16 => {
                let ch = if addr == 0xFF11 {
                    &mut self.ch1
                } else {
                    &mut self.ch2
                };
                ch.duty = value >> 6;
                ch.length.counter = 64 - u16::from(value & 0x3F);
            }
            0xFF12 | 0xFF17 => {
                let ch = if addr == 0xFF12 {
                    &mut self.ch1
                } else {
                    &mut self.ch2
                };
                ch.env.write(value);
                ch.dac = value & 0xF8 != 0;
                if !ch.dac {
                    ch.enabled = false;
                }
            }
            0xFF13 => self.ch1.freq = (self.ch1.freq & 0x700) | u16::from(value),
            0xFF18 => self.ch2.freq = (self.ch2.freq & 0x700) | u16::from(value),
            0xFF14 | 0xFF19 => {
                let ch = if addr == 0xFF14 {
                    &mut self.ch1
                } else {
                    &mut self.ch2
                };
                ch.freq = (ch.freq & 0xFF) | (u16::from(value & 7) << 8);
                let expired = ch.length.write_enable(length_enable, skip);
                if trigger {
                    ch.trigger(skip);
                } else if expired {
                    ch.enabled = false;
                }
                if trigger && addr == 0xFF14 {
                    self.trigger_sweep();
                }
            }
            0xFF1A => {
                self.ch3.dac = value & 0x80 != 0;
                if !self.ch3.dac {
                    self.ch3.enabled = false;
                }
                if self.model == Model::Gba {
                    self.ch3.dimension = value & 0x20 != 0;
                    if (value >> 6) & 1 != self.ch3.bank {
                        self.ch3.swap_banks();
                    }
                }
            }
            0xFF1B => self.ch3.length.counter = 256 - u16::from(value),
            0xFF1C => {
                self.ch3.volume_code = (value >> 5) & 3;
                self.ch3.force75 = self.model == Model::Gba && value & 0x80 != 0;
            }
            0xFF1D => self.ch3.freq = (self.ch3.freq & 0x700) | u16::from(value),
            0xFF1E => {
                self.ch3.freq = (self.ch3.freq & 0xFF) | (u16::from(value & 7) << 8);
                let expired = self.ch3.length.write_enable(length_enable, skip);
                if trigger {
                    self.ch3.trigger(skip, self.model == Model::Dmg);
                } else if expired {
                    self.ch3.enabled = false;
                }
            }
            0xFF20 => self.ch4.length.counter = 64 - u16::from(value & 0x3F),
            0xFF21 => {
                self.ch4.env.write(value);
                self.ch4.dac = value & 0xF8 != 0;
                if !self.ch4.dac {
                    self.ch4.enabled = false;
                }
            }
            0xFF22 => {
                self.ch4.shift = value >> 4;
                self.ch4.width7 = value & 0x08 != 0;
                self.ch4.divisor = value & 7;
            }
            0xFF23 => {
                let expired = self.ch4.length.write_enable(length_enable, skip);
                if trigger {
                    self.ch4.trigger(skip);
                } else if expired {
                    self.ch4.enabled = false;
                }
            }
            // NR50, NR51 and the unused $FF15/$FF1F only latch.
            _ => {}
        }
    }

    fn write_nr52(&mut self, value: u8) {
        let on = value & 0x80 != 0;
        if on == self.powered {
            return;
        }
        if on {
            // The next frame sequencer step is 0; duty steps and the wave
            // sample buffer start from zero.
            self.powered = true;
            self.fs_step = 0;
            self.fs_counter = 0;
            self.ch1.duty_pos = 0;
            self.ch2.duty_pos = 0;
            self.ch3.sample_buffer = 0;
        } else {
            // Power-off clears every register; wave RAM survives, and on
            // DMG so do the length counters.
            let lengths = [
                self.ch1.length.counter,
                self.ch2.length.counter,
                self.ch3.length.counter,
                self.ch4.length.counter,
            ];
            // GBA: NR30 resets to bank 0, so bank 0 becomes `ram`.
            if self.ch3.bank != 0 {
                self.ch3.swap_banks();
            }
            let ram = self.ch3.ram;
            let bank2 = self.ch3.bank2;
            self.powered = false;
            self.regs = [0; 0x17];
            self.ch1 = Square::default();
            self.sweep = Sweep::default();
            self.ch2 = Square::default();
            self.ch3 = Wave {
                ram,
                bank2,
                ..Wave::default()
            };
            self.ch4 = Noise::default();
            if self.model == Model::Dmg {
                self.ch1.length.counter = lengths[0];
                self.ch2.length.counter = lengths[1];
                self.ch3.length.counter = lengths[2];
                self.ch4.length.counter = lengths[3];
            }
        }
    }

    /// Stereo output level for the current T-cycle.
    fn mix(&self) -> (f32, f32) {
        if !self.powered {
            return (0.0, 0.0);
        }
        let outputs = [
            (self.ch1.dac, self.ch1.output()),
            (self.ch2.dac, self.ch2.output()),
            (self.ch3.dac, self.ch3.output()),
            (self.ch4.dac, self.ch4.output()),
        ];
        let nr50 = self.regs[0x14];
        let nr51 = self.regs[0x15];
        let mut left = 0.0;
        let mut right = 0.0;
        for (i, &(dac, digital)) in outputs.iter().enumerate() {
            if !dac {
                continue;
            }
            let analog = f32::from(digital) / 7.5 - 1.0;
            if nr51 & (0x10 << i) != 0 {
                left += analog;
            }
            if nr51 & (1 << i) != 0 {
                right += analog;
            }
        }
        let left_vol = f32::from((nr50 >> 4) & 7) + 1.0;
        let right_vol = f32::from(nr50 & 7) + 1.0;
        (left * left_vol / 32.0, right * right_vol / 32.0)
    }
}
