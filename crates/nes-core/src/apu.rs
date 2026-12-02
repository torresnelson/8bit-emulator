//! The 2A03 APU: two pulse channels, triangle, noise, DMC, the frame
//! counter, the mixer and a resampler to the host audio rate.
//!
//! References: NESdev wiki pages "APU", "APU Pulse", "APU Sweep", "APU
//! Envelope", "APU Length Counter", "APU Triangle", "APU Noise", "APU DMC",
//! "APU Frame Counter" and "APU Mixer" (NTSC timing throughout).
//!
//! Timing: [`Apu::clock`] advances one CPU cycle. The pulse timers tick on
//! every other CPU cycle (APU cycles); the triangle, noise and DMC timers
//! and the frame counter count CPU cycles. The DMC sample reader does not
//! access memory itself: after each clock the bus asks
//! [`Apu::dmc_fetch_address`] whether it wants a byte, runs the DMA that
//! halts the CPU (3 or 4 cycles, more around OAM DMA), reads
//! [`Apu::dmc_address`] on its last cycle and hands the byte back with
//! [`Apu::dmc_fill`].
//!
//! Audio: every CPU cycle the channel outputs go through the nonlinear
//! mixer (lookup tables), are averaged over each output sample period (a
//! box filter that also band-limits), then filtered like the console's
//! output stage (high-pass 90 Hz and 440 Hz, low-pass 14 kHz) and stored
//! as `f32` samples that the frontend drains with [`Apu::take_samples`].

use alloc::vec::Vec;
use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

#[cfg(test)]
mod tests;

/// NTSC CPU clock: 236.25 MHz / 11 / 12.
pub const CPU_CLOCK_NTSC: f64 = 236_250_000.0 / 11.0 / 12.0;
/// Output sample rate used until [`Apu::set_sample_rate`] is called.
pub const DEFAULT_SAMPLE_RATE: f64 = 44_100.0;
/// Samples kept when nobody drains the buffer (about 0.7 s at 44.1 kHz);
/// newer samples are dropped beyond it.
pub const MAX_BUFFERED_SAMPLES: usize = 1 << 15;

/// Length counter load values, indexed by bits 3-7 of `$4003` etc.
pub const LENGTH_TABLE: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14, 12, 16, 24, 18, 48, 20, 96, 22,
    192, 24, 72, 26, 16, 28, 32, 30,
];
/// Pulse waveforms for duty 12.5%, 25%, 50% and 25% negated.
const DUTY_TABLE: [[u8; 8]; 4] = [
    [0, 1, 0, 0, 0, 0, 0, 0],
    [0, 1, 1, 0, 0, 0, 0, 0],
    [0, 1, 1, 1, 1, 0, 0, 0],
    [1, 0, 0, 1, 1, 1, 1, 1],
];
/// Triangle sequence: 15 down to 0, then 0 up to 15.
const TRIANGLE_TABLE: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    13, 14, 15,
];
/// Noise timer periods in CPU cycles (NTSC).
pub const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];
/// DMC output rates in CPU cycles per bit (NTSC).
pub const DMC_RATES: [u16; 16] = [
    428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54,
];

/// Frame counter step positions in CPU cycles after the counter reset.
const FRAME_STEP_1: u32 = 7457;
const FRAME_STEP_2: u32 = 14913;
const FRAME_STEP_3: u32 = 22371;
/// 4-step mode: IRQ on these three cycles, quarter and half frame on the
/// middle one, and the sequence restarts after the last.
const FRAME_STEP_4: u32 = 29828;
const FRAME_4_STEP_END: u32 = 29830;
/// 5-step mode: last quarter and half frame, then restart.
const FRAME_STEP_5: u32 = 37281;
const FRAME_5_STEP_END: u32 = 37282;

/// `pulse_table[n] = 95.52 / (8128 / n + 100)` for `n = pulse1 + pulse2`.
const PULSE_TABLE: [f32; 31] = {
    let mut table = [0.0; 31];
    let mut n = 1;
    while n < 31 {
        table[n] = 95.52 / (8128.0 / n as f32 + 100.0);
        n += 1;
    }
    table
};
/// `tnd_table[n] = 163.67 / (24329 / n + 100)` for
/// `n = 3 * triangle + 2 * noise + dmc`.
const TND_TABLE: [f32; 203] = {
    let mut table = [0.0; 203];
    let mut n = 1;
    while n < 203 {
        table[n] = 163.67 / (24329.0 / n as f32 + 100.0);
        n += 1;
    }
    table
};

/// Nonlinear mix of the five channel outputs (pulses and noise 0-15,
/// triangle 0-15, DMC 0-127), in about `0.0..=1.0`.
pub fn mix(pulse1: u8, pulse2: u8, triangle: u8, noise: u8, dmc: u8) -> f32 {
    let pulse = usize::from(pulse1) + usize::from(pulse2);
    let tnd = 3 * usize::from(triangle) + 2 * usize::from(noise) + usize::from(dmc);
    PULSE_TABLE[pulse.min(30)] + TND_TABLE[tnd.min(202)]
}

// ---- Shared units ----

#[derive(Debug, Clone, Default)]
struct Envelope {
    start: bool,
    looping: bool,
    constant: bool,
    volume: u8,
    divider: u8,
    decay: u8,
}

impl Envelope {
    /// `--LC VVVV` of `$4000`/`$4004`/`$400C`.
    fn write(&mut self, value: u8) {
        self.looping = value & 0x20 != 0;
        self.constant = value & 0x10 != 0;
        self.volume = value & 0x0F;
    }

    /// Quarter-frame clock.
    fn clock(&mut self) {
        if self.start {
            self.start = false;
            self.decay = 15;
            self.divider = self.volume;
        } else if self.divider == 0 {
            self.divider = self.volume;
            if self.decay > 0 {
                self.decay -= 1;
            } else if self.looping {
                self.decay = 15;
            }
        } else {
            self.divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if self.constant {
            self.volume
        } else {
            self.decay
        }
    }
}

#[derive(Debug, Clone, Default)]
struct LengthCounter {
    enabled: bool,
    halt: bool,
    value: u8,
}

impl LengthCounter {
    /// Loads from [`LENGTH_TABLE`] (bits 3-7 of the written value), only
    /// while the channel is enabled in `$4015`.
    fn load(&mut self, value: u8) {
        if self.enabled {
            self.value = LENGTH_TABLE[usize::from(value >> 3)];
        }
    }

    fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.value = 0;
        }
    }

    /// Half-frame clock.
    fn clock(&mut self) {
        if !self.halt && self.value > 0 {
            self.value -= 1;
        }
    }

    fn active(&self) -> bool {
        self.value > 0
    }
}

// ---- Channels ----

#[derive(Debug, Clone, Default)]
struct Pulse {
    /// Pulse 1 negates with ones' complement (`-c - 1`), pulse 2 with
    /// two's complement (`-c`).
    ones_complement: bool,
    duty: u8,
    step: u8,
    period: u16,
    timer: u16,
    envelope: Envelope,
    length: LengthCounter,
    sweep_enabled: bool,
    sweep_period: u8,
    sweep_negate: bool,
    sweep_shift: u8,
    sweep_divider: u8,
    sweep_reload: bool,
}

impl Pulse {
    fn new(ones_complement: bool) -> Self {
        Pulse {
            ones_complement,
            ..Pulse::default()
        }
    }

    fn write(&mut self, reg: u16, value: u8) {
        match reg & 3 {
            0 => {
                self.duty = value >> 6;
                self.length.halt = value & 0x20 != 0;
                self.envelope.write(value);
            }
            1 => {
                self.sweep_enabled = value & 0x80 != 0;
                self.sweep_period = (value >> 4) & 7;
                self.sweep_negate = value & 0x08 != 0;
                self.sweep_shift = value & 7;
                self.sweep_reload = true;
            }
            2 => self.period = (self.period & 0x700) | u16::from(value),
            _ => {
                self.period = (self.period & 0xFF) | (u16::from(value & 7) << 8);
                self.length.load(value);
                self.envelope.start = true;
                self.step = 0;
            }
        }
    }

    /// Period the sweep unit would set. Computed continuously, also when
    /// the sweep is disabled, because it drives muting.
    fn target_period(&self) -> u16 {
        let change = self.period >> self.sweep_shift;
        if self.sweep_negate {
            let change = change + u16::from(self.ones_complement);
            self.period.saturating_sub(change)
        } else {
            self.period + change
        }
    }

    /// Muted when the period is below 8 or the sweep target overflows
    /// `$7FF`, regardless of the sweep enable flag.
    fn muted(&self) -> bool {
        self.period < 8 || self.target_period() > 0x7FF
    }

    /// Half-frame clock.
    fn clock_sweep(&mut self) {
        if self.sweep_divider == 0 && self.sweep_enabled && self.sweep_shift > 0 && !self.muted() {
            self.period = self.target_period();
        }
        if self.sweep_divider == 0 || self.sweep_reload {
            self.sweep_divider = self.sweep_period;
            self.sweep_reload = false;
        } else {
            self.sweep_divider -= 1;
        }
    }

    /// APU-cycle (every other CPU cycle) clock.
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            self.step = (self.step + 1) & 7;
        } else {
            self.timer -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.length.active()
            || self.muted()
            || DUTY_TABLE[usize::from(self.duty)][usize::from(self.step)] == 0
        {
            0
        } else {
            self.envelope.output()
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Triangle {
    period: u16,
    timer: u16,
    step: u8,
    length: LengthCounter,
    /// Control flag: halts the length counter and keeps reloading the
    /// linear counter.
    control: bool,
    linear_reload_value: u8,
    linear: u8,
    linear_reload: bool,
}

impl Triangle {
    fn write(&mut self, reg: u16, value: u8) {
        match reg & 3 {
            0 => {
                self.control = value & 0x80 != 0;
                self.length.halt = self.control;
                self.linear_reload_value = value & 0x7F;
            }
            1 => {}
            2 => self.period = (self.period & 0x700) | u16::from(value),
            _ => {
                self.period = (self.period & 0xFF) | (u16::from(value & 7) << 8);
                self.length.load(value);
                self.linear_reload = true;
            }
        }
    }

    /// Quarter-frame clock.
    fn clock_linear(&mut self) {
        if self.linear_reload {
            self.linear = self.linear_reload_value;
        } else if self.linear > 0 {
            self.linear -= 1;
        }
        if !self.control {
            self.linear_reload = false;
        }
    }

    /// CPU-cycle clock. Periods 0 and 1 (ultrasonic, used by games to
    /// silence the channel) freeze the sequencer instead of producing an
    /// inaudible 55 kHz tone that would only alias.
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period;
            if self.length.active() && self.linear > 0 && self.period >= 2 {
                self.step = (self.step + 1) & 31;
            }
        } else {
            self.timer -= 1;
        }
    }

    fn output(&self) -> u8 {
        TRIANGLE_TABLE[usize::from(self.step)]
    }
}

#[derive(Debug, Clone)]
struct Noise {
    envelope: Envelope,
    length: LengthCounter,
    /// Mode 1: feedback from bit 6 (93- or 31-step sequence).
    short_mode: bool,
    period: u16,
    timer: u16,
    lfsr: u16,
}

impl Noise {
    fn new() -> Self {
        Noise {
            envelope: Envelope::default(),
            length: LengthCounter::default(),
            short_mode: false,
            period: NOISE_PERIODS[0],
            timer: 0,
            lfsr: 1,
        }
    }

    fn write(&mut self, reg: u16, value: u8) {
        match reg & 3 {
            0 => {
                self.length.halt = value & 0x20 != 0;
                self.envelope.write(value);
            }
            1 => {}
            2 => {
                self.short_mode = value & 0x80 != 0;
                self.period = NOISE_PERIODS[usize::from(value & 0x0F)];
            }
            _ => {
                self.length.load(value);
                self.envelope.start = true;
            }
        }
    }

    /// CPU-cycle clock.
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.period - 1;
            let tap = if self.short_mode { 6 } else { 1 };
            let feedback = (self.lfsr ^ (self.lfsr >> tap)) & 1;
            self.lfsr = (self.lfsr >> 1) | (feedback << 14);
        } else {
            self.timer -= 1;
        }
    }

    fn output(&self) -> u8 {
        if self.lfsr & 1 != 0 || !self.length.active() {
            0
        } else {
            self.envelope.output()
        }
    }
}

/// 2A03 CPU revision, for the DMC DMA behaviour that differs between
/// them (NESdev wiki, "DMA", Bugs; Fiskbit, NESdev forum t=23543).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CpuRevision {
    /// An RP2A03G made before 1990, or an earlier revision (letterless,
    /// RP2A03E): the default.
    #[default]
    EarlyG,
    /// An RP2A03G made in 1990 or later, or an RP2A03H. When a 1-byte
    /// sample's load DMA fetches its byte on the APU cycle the output
    /// unit reloads, a full reload DMA from the same address follows
    /// (4 cycles) and the byte plays twice. AccuracyCoin's "Implicit
    /// DMA Abort" reports `$05` (alternate behaviour 1) instead of `$09`.
    LateGOrH,
}

#[derive(Debug, Clone)]
struct Dmc {
    irq_enabled: bool,
    looping: bool,
    rate: u16,
    timer: u16,
    level: u8,
    sample_addr: u16,
    sample_len: u16,
    addr: u16,
    bytes_remaining: u16,
    buffer: Option<u8>,
    shift: u8,
    bits_remaining: u8,
    silence: bool,
    irq: bool,
    /// CPU cycles until a `$4015` enable may request its first sample
    /// byte (the "load" DMA), 0 when none is waiting.
    start_delay: u8,
    /// CPU cycles until a `$4015` disable (or the implicit stop of a
    /// 1-byte sample, see [`Dmc::fill`]) clears `bytes_remaining`, 0
    /// when none is waiting.
    disable_delay: u8,
    /// Set on the cycle a delayed disable takes effect, until the bus
    /// takes it to stop a DMC DMA in flight.
    stop_dma: bool,
    /// The timer reloaded on the current CPU cycle. Only read by a
    /// `$4010` write in the same cycle, so it is not saved.
    reloaded: bool,
    /// The CPU revision: a hardware setting, not machine state.
    revision: CpuRevision,
}

impl Dmc {
    fn new() -> Self {
        Dmc {
            irq_enabled: false,
            looping: false,
            rate: DMC_RATES[0],
            // The rates are even, so this power-on phase fixes the
            // parity of every output-unit step: a reload DMA is
            // requested on an even CPU cycle and halts the CPU on the
            // odd (put) one after it, 4 cycles in all. The other parity
            // gives 3 and never lets blargg's DMC sync loops converge.
            timer: DMC_RATES[0] - 2,
            level: 0,
            sample_addr: 0xC000,
            sample_len: 1,
            addr: 0xC000,
            bytes_remaining: 0,
            buffer: None,
            shift: 0,
            bits_remaining: 8,
            silence: true,
            irq: false,
            start_delay: 0,
            disable_delay: 0,
            stop_dma: false,
            reloaded: false,
            revision: CpuRevision::EarlyG,
        }
    }

    fn write(&mut self, reg: u16, value: u8) {
        match reg & 3 {
            0 => {
                self.irq_enabled = value & 0x80 != 0;
                if !self.irq_enabled {
                    self.irq = false;
                }
                self.looping = value & 0x40 != 0;
                self.rate = DMC_RATES[usize::from(value & 0x0F)];
                // The APU clocks before the CPU's write in a cycle, but
                // a write on the cycle the timer reloads still sets
                // its period (AccuracyCoin's "DMC Reload Timing",
                // recorded on consoles); later writes wait for the
                // next reload.
                if self.reloaded {
                    self.timer = self.rate - 1;
                }
            }
            1 => self.level = value & 0x7F,
            2 => self.sample_addr = 0xC000 | (u16::from(value) << 6),
            _ => self.sample_len = (u16::from(value) << 4) | 1,
        }
    }

    fn restart(&mut self) {
        self.addr = self.sample_addr;
        self.bytes_remaining = self.sample_len;
    }

    /// `$4015` bit 4, written on the CPU cycle that made the APU's
    /// clock count `cycles`. Starting a sample waits until the second
    /// APU cycle after the write to request its first byte, 2 or 3 CPU
    /// cycles, so that DMA halts the CPU on a get cycle and takes 3
    /// cycles, where a reload (the buffer emptied by the output unit)
    /// halts on a put cycle and takes 4 (NESdev wiki, "DMA"; Mesen 2's
    /// `_transferStartDelay`).
    ///
    /// Stopping takes effect with the same delay, at the start of the
    /// second APU cycle after the write (a put cycle); a disable already
    /// waiting is not restarted, and bytes remain while it waits, so an
    /// enable then does not restart a playing sample. A DMC DMA it
    /// catches before its halt cycle is dropped, one it catches on the
    /// halt cycle stops after it, leaving 1 halted cycle (NESdev wiki,
    /// "DMA"; Fiskbit's explicit stop test; AccuracyCoin's "Explicit
    /// DMA Abort"; Mesen 2's `_disableDelay` and `StopDmcTransfer`).
    fn set_enabled(&mut self, enabled: bool, cycles: u64) {
        if !enabled {
            if self.disable_delay == 0 {
                self.disable_delay = if cycles & 1 == 0 { 2 } else { 3 };
            }
        } else if self.bytes_remaining == 0 {
            self.restart();
            self.start_delay = if cycles & 1 == 0 { 2 } else { 3 };
        }
    }

    fn fetch_address(&self) -> Option<u16> {
        (self.buffer.is_none() && self.bytes_remaining > 0 && self.start_delay == 0)
            .then_some(self.addr)
    }

    fn fill(&mut self, value: u8) {
        if self.bytes_remaining == 0 {
            return;
        }
        self.buffer = Some(value);
        self.addr = if self.addr == 0xFFFF {
            0x8000
        } else {
            self.addr + 1
        };
        self.bytes_remaining -= 1;
        if self.bytes_remaining == 0 {
            if self.looping {
                self.restart();
            } else if self.irq_enabled {
                self.irq = true;
            }
        }
        // The implicit stop: a 1-byte sample that does not loop ends
        // on the APU cycle before the output unit empties the buffer
        // (its last bit plays and the timer fires in 1 or 2 CPU
        // cycles). The reload DMA still starts and is aborted after its
        // halt cycle, or dropped when that cycle is a CPU write. Mesen 2
        // models it by restarting the sample, so the output unit
        // requests the DMA, and stopping it with the `$4015` disable
        // delay; the buffered byte is played again. The NESdev wiki
        // ("DMA") and Fiskbit's implicit stop test give the cycles.
        if self.sample_len == 1 && !self.looping && self.bits_remaining == 1 && self.timer < 2 {
            self.shift = value;
            self.restart();
            self.disable_delay = 3;
        }
        // On a late CPU (see [`CpuRevision::LateGOrH`]) a 1-byte
        // sample's byte fetched on the cycle the output unit reloads
        // its bit counter (`clock_timer` ran first: 8 bits left, the
        // timer just reloaded) goes straight to the output unit, which
        // an early CPU misses (it starts a silent cycle). The buffer
        // is empty again, so a full reload DMA follows at once and
        // fetches the same byte: a sample that does not loop restarts
        // (the wiki's "unexpected reload DMA occurs from the same
        // address"; Fiskbit's measurements; Mesen 2's
        // `EnableDmcSampleDuplicationGlitch`), a looping one already
        // did. The looping case rests only on AccuracyCoin's post-1990
        // "Implicit DMA Abort" key (4 cycles at X = 8 and 9 in its
        // looping loop); Mesen 2 leaves it out.
        if self.revision == CpuRevision::LateGOrH
            && self.sample_len == 1
            && self.bits_remaining == 8
            && self.timer == self.rate - 1
        {
            self.shift = value;
            self.silence = false;
            self.buffer = None;
            if !self.looping {
                self.restart();
            }
        }
    }

    /// CPU-cycle clock.
    fn clock_timer(&mut self) {
        if self.disable_delay > 0 {
            self.disable_delay -= 1;
            if self.disable_delay == 0 {
                self.bytes_remaining = 0;
                self.stop_dma = true;
            }
        }
        self.start_delay = self.start_delay.saturating_sub(1);
        self.reloaded = self.timer == 0;
        if self.timer > 0 {
            self.timer -= 1;
            return;
        }
        self.timer = self.rate - 1;
        if !self.silence {
            if self.shift & 1 != 0 {
                if self.level <= 125 {
                    self.level += 2;
                }
            } else if self.level >= 2 {
                self.level -= 2;
            }
        }
        self.shift >>= 1;
        self.bits_remaining -= 1;
        if self.bits_remaining == 0 {
            self.bits_remaining = 8;
            match self.buffer.take() {
                Some(byte) => {
                    self.silence = false;
                    self.shift = byte;
                }
                None => self.silence = true,
            }
        }
    }
}

// ---- Output filters ----

/// One-pole filter state; `alpha` is set from the cutoff and sample rate.
#[derive(Debug, Clone, Copy, Default)]
struct OnePole {
    alpha: f32,
    prev_in: f32,
    prev_out: f32,
}

impl OnePole {
    /// `RC / (RC + dt)` for a high-pass, `dt / (RC + dt)` for a low-pass.
    fn coefficients(cutoff: f64, rate: f64) -> (f32, f32) {
        let rc = 1.0 / (2.0 * core::f64::consts::PI * cutoff);
        let dt = 1.0 / rate;
        ((rc / (rc + dt)) as f32, (dt / (rc + dt)) as f32)
    }

    fn high_pass(&mut self, x: f32) -> f32 {
        let y = self.alpha * (self.prev_out + x - self.prev_in);
        self.prev_in = x;
        self.prev_out = y;
        y
    }

    fn low_pass(&mut self, x: f32) -> f32 {
        self.prev_out += self.alpha * (x - self.prev_out);
        self.prev_out
    }
}

#[derive(Debug, Clone)]
struct Resampler {
    rate: f64,
    phase: f64,
    sum: f32,
    count: u32,
    high_pass_90: OnePole,
    high_pass_440: OnePole,
    low_pass_14k: OnePole,
    samples: Vec<f32>,
}

impl Resampler {
    fn new(rate: f64) -> Self {
        let mut r = Resampler {
            rate: 0.0,
            phase: 0.0,
            sum: 0.0,
            count: 0,
            high_pass_90: OnePole::default(),
            high_pass_440: OnePole::default(),
            low_pass_14k: OnePole::default(),
            samples: Vec::new(),
        };
        r.set_rate(rate);
        r
    }

    fn set_rate(&mut self, rate: f64) {
        let rate = if rate.is_finite() && rate > 0.0 {
            rate.min(CPU_CLOCK_NTSC)
        } else {
            0.0
        };
        self.rate = rate;
        if rate > 0.0 {
            self.high_pass_90.alpha = OnePole::coefficients(90.0, rate).0;
            self.high_pass_440.alpha = OnePole::coefficients(440.0, rate).0;
            // Above Nyquist the low-pass would be meaningless; pass through.
            self.low_pass_14k.alpha = if rate > 28_000.0 {
                OnePole::coefficients(14_000.0, rate).1
            } else {
                1.0
            };
        }
    }

    fn push(&mut self, level: f32) {
        self.sum += level;
        self.count += 1;
        self.phase += self.rate;
        if self.phase >= CPU_CLOCK_NTSC {
            self.phase -= CPU_CLOCK_NTSC;
            let average = self.sum / self.count as f32;
            self.sum = 0.0;
            self.count = 0;
            let x = self.high_pass_90.high_pass(average);
            let x = self.high_pass_440.high_pass(x);
            let x = self.low_pass_14k.low_pass(x);
            if self.samples.len() < MAX_BUFFERED_SAMPLES {
                self.samples.push(x);
            }
        }
    }
}

// ---- APU ----

/// The 2A03 APU. See the module documentation for timing and audio
/// output.
#[derive(Debug, Clone)]
pub struct Apu {
    pulse: [Pulse; 2],
    triangle: Triangle,
    noise: Noise,
    dmc: Dmc,
    /// CPU cycles clocked since power-on.
    cycles: u64,
    /// `true` for the 5-step sequence.
    five_step: bool,
    irq_inhibit: bool,
    frame_irq: bool,
    /// A `$4015` read saw `frame_irq`: the flag clears at the start of
    /// the next get cycle, while the IRQ output drops at once.
    frame_irq_read: bool,
    /// CPU cycles since the frame counter was last reset.
    frame_cycle: u32,
    /// Value written to `$4017`, applied when `frame_delay` runs out.
    frame_pending: u8,
    frame_delay: u8,
    /// Last value written to `$4017`, rewritten on reset.
    frame_last_write: u8,
    resampler: Resampler,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    /// Power-on state: all channels silent and disabled, 4-step frame
    /// sequence with IRQs enabled (as if `$4017 = $00`), sample output at
    /// [`DEFAULT_SAMPLE_RATE`].
    pub fn new() -> Self {
        Apu {
            pulse: [Pulse::new(true), Pulse::new(false)],
            triangle: Triangle::default(),
            noise: Noise::new(),
            dmc: Dmc::new(),
            cycles: 0,
            five_step: false,
            irq_inhibit: false,
            frame_irq: false,
            frame_irq_read: false,
            frame_cycle: 0,
            frame_pending: 0,
            frame_delay: 0,
            frame_last_write: 0,
            resampler: Resampler::new(DEFAULT_SAMPLE_RATE),
        }
    }

    /// Reset button: silences every channel (`$4015 = 0`), clears the
    /// IRQ flags and restarts the frame counter with the last `$4017`
    /// value.
    pub fn reset(&mut self) {
        self.write_register(0x4015, 0);
        // The reset stops the sample at once.
        self.dmc.bytes_remaining = 0;
        self.dmc.start_delay = 0;
        self.dmc.disable_delay = 0;
        self.frame_irq = false;
        self.frame_irq_read = false;
        self.write_register(0x4017, self.frame_last_write);
        self.triangle.step = 0;
        self.dmc.level &= 1;
    }

    /// CPU cycles clocked since power-on.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Level of the APU's IRQ output (frame counter or DMC). A frame
    /// IRQ flag set while IRQs are inhibited does not drive it.
    pub fn irq(&self) -> bool {
        (self.frame_irq && !self.frame_irq_read && !self.irq_inhibit) || self.dmc.irq
    }

    /// Output sample rate in Hz. The frontend may nudge it slightly to
    /// keep its audio buffer level steady. `0` stops sample generation.
    pub fn sample_rate(&self) -> f64 {
        self.resampler.rate
    }

    /// Sets the output sample rate (clamped to the CPU clock); `0` or a
    /// non-finite value stops sample generation. Filter state is kept,
    /// so small adjustments do not click.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.resampler.set_rate(hz);
    }

    /// Moves the generated mono samples (about `-1.0..=1.0`) to the end
    /// of `out`.
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        out.append(&mut self.resampler.samples);
    }

    /// Number of samples waiting in the buffer.
    pub fn buffered_samples(&self) -> usize {
        self.resampler.samples.len()
    }

    /// `$4015` read value without side effects. Bit 5 is open bus and
    /// returned as 0.
    pub fn peek_status(&self) -> u8 {
        u8::from(self.pulse[0].length.active())
            | u8::from(self.pulse[1].length.active()) << 1
            | u8::from(self.triangle.length.active()) << 2
            | u8::from(self.noise.length.active()) << 3
            | u8::from(self.dmc.bytes_remaining > 0) << 4
            | u8::from(self.frame_irq) << 6
            | u8::from(self.dmc.irq) << 7
    }

    /// `$4015` read: length counter and DMC status, IRQ flags. Clears the
    /// frame IRQ flag (not the DMC one): the IRQ output drops at once,
    /// but the flag itself only clears when the next get cycle starts,
    /// so a read on the cycle after a get cycle still sees it set, and
    /// one after a put cycle does not (AccuracyCoin's "Frame Counter
    /// IRQ" tests 6 and 7, and its `SLO $4015,X` parity sync; Mesen 2's
    /// `_irqFlagClearClock`). The flag setting again cancels the clear.
    pub fn read_status(&mut self) -> u8 {
        let status = self.peek_status();
        self.frame_irq_read = self.frame_irq;
        status
    }

    /// Writes an APU register: `$4000-$4013`, `$4015` or `$4017`. Other
    /// addresses are ignored.
    pub fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            0x4000..=0x4003 => self.pulse[0].write(addr, value),
            0x4004..=0x4007 => self.pulse[1].write(addr, value),
            0x4008..=0x400B => self.triangle.write(addr, value),
            0x400C..=0x400F => self.noise.write(addr, value),
            0x4010..=0x4013 => self.dmc.write(addr, value),
            0x4015 => {
                self.pulse[0].length.set_enabled(value & 0x01 != 0);
                self.pulse[1].length.set_enabled(value & 0x02 != 0);
                self.triangle.length.set_enabled(value & 0x04 != 0);
                self.noise.length.set_enabled(value & 0x08 != 0);
                self.dmc.irq = false;
                self.dmc.set_enabled(value & 0x10 != 0, self.cycles);
            }
            0x4017 => {
                self.frame_last_write = value;
                self.irq_inhibit = value & 0x40 != 0;
                if self.irq_inhibit {
                    self.frame_irq = false;
                    self.frame_irq_read = false;
                }
                // The reset takes effect 3 CPU cycles after a write on an
                // APU cycle (even CPU cycle), 4 after one between them.
                self.frame_pending = value;
                self.frame_delay = if self.cycles & 1 == 0 { 3 } else { 4 };
            }
            _ => {}
        }
    }

    /// Sets the CPU revision, which only changes DMC DMA timing (see
    /// [`CpuRevision`]).
    pub fn set_cpu_revision(&mut self, revision: CpuRevision) {
        self.dmc.revision = revision;
    }

    /// The CPU revision set by [`Apu::set_cpu_revision`].
    pub fn cpu_revision(&self) -> CpuRevision {
        self.dmc.revision
    }

    /// Address the DMC wants to read next, if its sample buffer is empty
    /// and bytes remain. The bus reads it and calls [`Apu::dmc_fill`].
    pub fn dmc_fetch_address(&self) -> Option<u16> {
        self.dmc.fetch_address()
    }

    /// Cycles left before a started sample may request its first byte
    /// (saved by the bus, see [`Nes::save_state`](crate::Nes)).
    pub(crate) fn dmc_start_delay(&self) -> u8 {
        self.dmc.start_delay
    }

    pub(crate) fn set_dmc_start_delay(&mut self, delay: u8) {
        self.dmc.start_delay = delay;
    }

    /// Cycles left before a `$4015` disable stops the sample (saved by
    /// the bus like the start delay).
    pub(crate) fn dmc_disable_delay(&self) -> u8 {
        self.dmc.disable_delay
    }

    pub(crate) fn set_dmc_disable_delay(&mut self, delay: u8) {
        self.dmc.disable_delay = delay;
    }

    /// Whether a delayed `$4015` disable took effect on this cycle; the
    /// bus then stops any DMC DMA in flight. Clears the flag.
    pub(crate) fn take_dmc_dma_stop(&mut self) -> bool {
        core::mem::take(&mut self.dmc.stop_dma)
    }

    /// Address of the DMC's next sample byte, read by the DMA's fetch
    /// cycle even when the request is no longer wanted.
    pub fn dmc_address(&self) -> u16 {
        self.dmc.addr
    }

    /// Delivers the byte read for [`Apu::dmc_fetch_address`]; ignored
    /// when no bytes remain (the DMC was disabled meanwhile).
    pub fn dmc_fill(&mut self, value: u8) {
        self.dmc.fill(value);
    }

    fn quarter_frame(&mut self) {
        self.pulse[0].envelope.clock();
        self.pulse[1].envelope.clock();
        self.noise.envelope.clock();
        self.triangle.clock_linear();
    }

    fn half_frame(&mut self) {
        for pulse in &mut self.pulse {
            pulse.length.clock();
            pulse.clock_sweep();
        }
        self.triangle.length.clock();
        self.noise.length.clock();
    }

    /// Sets the frame IRQ flag on one of the last three cycles of the
    /// 4-step sequence (`last` for the final one). The flag is set on
    /// the first two even with IRQs inhibited (readable in `$4015`,
    /// while [`Apu::irq`] stays low), and the last one sets it to
    /// "not inhibited": AccuracyCoin's "Frame Counter IRQ" tests I to
    /// L, Mesen 2's `ApuFrameCounter::Run`.
    fn set_frame_irq(&mut self, last: bool) {
        self.frame_irq = !(last && self.irq_inhibit);
        self.frame_irq_read = false;
    }

    fn clock_frame_counter(&mut self) {
        if self.frame_delay > 0 {
            self.frame_delay -= 1;
            if self.frame_delay == 0 {
                self.five_step = self.frame_pending & 0x80 != 0;
                self.frame_cycle = 0;
                if self.five_step {
                    self.quarter_frame();
                    self.half_frame();
                }
                return;
            }
        }
        self.frame_cycle += 1;
        match self.frame_cycle {
            FRAME_STEP_1 | FRAME_STEP_3 => self.quarter_frame(),
            FRAME_STEP_2 => {
                self.quarter_frame();
                self.half_frame();
            }
            FRAME_STEP_4 if !self.five_step => self.set_frame_irq(false),
            c if c == FRAME_STEP_4 + 1 && !self.five_step => {
                self.quarter_frame();
                self.half_frame();
                self.set_frame_irq(false);
            }
            FRAME_4_STEP_END if !self.five_step => {
                self.set_frame_irq(true);
                self.frame_cycle = 0;
            }
            FRAME_STEP_5 => {
                self.quarter_frame();
                self.half_frame();
            }
            FRAME_5_STEP_END => self.frame_cycle = 0,
            _ => {}
        }
    }

    /// Advances one CPU cycle.
    pub fn clock(&mut self) {
        self.cycles += 1;
        // A get cycle starts (an odd count, see `Dmc::set_enabled`): a
        // frame IRQ flag read by `$4015` clears.
        if self.cycles & 1 == 1 && self.frame_irq_read {
            self.frame_irq = false;
            self.frame_irq_read = false;
        }
        self.clock_frame_counter();
        if self.cycles & 1 == 0 {
            self.pulse[0].clock_timer();
            self.pulse[1].clock_timer();
        }
        self.triangle.clock_timer();
        self.noise.clock_timer();
        self.dmc.clock_timer();
        if self.resampler.rate > 0.0 {
            let level = mix(
                self.pulse[0].output(),
                self.pulse[1].output(),
                self.triangle.output(),
                self.noise.output(),
                self.dmc.level,
            );
            self.resampler.push(level);
        }
    }
}

// ---- Save states ----

impl Envelope {
    fn save_state(&self, w: &mut StateWriter) {
        w.write_bool(self.start);
        w.write_bool(self.looping);
        w.write_bool(self.constant);
        w.write_u8(self.volume);
        w.write_u8(self.divider);
        w.write_u8(self.decay);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.start = r.read_bool()?;
        self.looping = r.read_bool()?;
        self.constant = r.read_bool()?;
        self.volume = r.read_u8()? & 0x0F;
        self.divider = r.read_u8()? & 0x0F;
        self.decay = r.read_u8()? & 0x0F;
        Ok(())
    }
}

impl LengthCounter {
    fn save_state(&self, w: &mut StateWriter) {
        w.write_bool(self.enabled);
        w.write_bool(self.halt);
        w.write_u8(self.value);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.enabled = r.read_bool()?;
        self.halt = r.read_bool()?;
        self.value = r.read_u8()?;
        Ok(())
    }
}

impl Pulse {
    /// `ones_complement` is fixed per channel and not saved.
    fn save_state(&self, w: &mut StateWriter) {
        w.write_u8(self.duty);
        w.write_u8(self.step);
        w.write_u16(self.period);
        w.write_u16(self.timer);
        self.envelope.save_state(w);
        self.length.save_state(w);
        w.write_bool(self.sweep_enabled);
        w.write_u8(self.sweep_period);
        w.write_bool(self.sweep_negate);
        w.write_u8(self.sweep_shift);
        w.write_u8(self.sweep_divider);
        w.write_bool(self.sweep_reload);
    }

    /// Fields are masked to their register widths, which also keeps the
    /// duty table index and the sweep shift in range.
    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.duty = r.read_u8()? & 3;
        self.step = r.read_u8()? & 7;
        self.period = r.read_u16()? & 0x7FF;
        self.timer = r.read_u16()? & 0x7FF;
        self.envelope.load_state(r)?;
        self.length.load_state(r)?;
        self.sweep_enabled = r.read_bool()?;
        self.sweep_period = r.read_u8()? & 7;
        self.sweep_negate = r.read_bool()?;
        self.sweep_shift = r.read_u8()? & 7;
        self.sweep_divider = r.read_u8()? & 7;
        self.sweep_reload = r.read_bool()?;
        Ok(())
    }
}

impl Triangle {
    fn save_state(&self, w: &mut StateWriter) {
        w.write_u16(self.period);
        w.write_u16(self.timer);
        w.write_u8(self.step);
        self.length.save_state(w);
        w.write_bool(self.control);
        w.write_u8(self.linear_reload_value);
        w.write_u8(self.linear);
        w.write_bool(self.linear_reload);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.period = r.read_u16()? & 0x7FF;
        self.timer = r.read_u16()? & 0x7FF;
        self.step = r.read_u8()? & 31;
        self.length.load_state(r)?;
        self.control = r.read_bool()?;
        self.linear_reload_value = r.read_u8()? & 0x7F;
        self.linear = r.read_u8()? & 0x7F;
        self.linear_reload = r.read_bool()?;
        Ok(())
    }
}

impl Noise {
    fn save_state(&self, w: &mut StateWriter) {
        self.envelope.save_state(w);
        self.length.save_state(w);
        w.write_bool(self.short_mode);
        w.write_u16(self.period);
        w.write_u16(self.timer);
        w.write_u16(self.lfsr);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.envelope.load_state(r)?;
        self.length.load_state(r)?;
        self.short_mode = r.read_bool()?;
        self.period = r.read_u16()?;
        ensure(NOISE_PERIODS.contains(&self.period), "noise period")?;
        self.timer = r.read_u16()?;
        self.lfsr = r.read_u16()? & 0x7FFF;
        Ok(())
    }
}

impl Dmc {
    fn save_state(&self, w: &mut StateWriter) {
        w.write_bool(self.irq_enabled);
        w.write_bool(self.looping);
        w.write_u16(self.rate);
        w.write_u16(self.timer);
        w.write_u8(self.level);
        w.write_u16(self.sample_addr);
        w.write_u16(self.sample_len);
        w.write_u16(self.addr);
        w.write_u16(self.bytes_remaining);
        w.write_bool(self.buffer.is_some());
        w.write_u8(self.buffer.unwrap_or(0));
        w.write_u8(self.shift);
        w.write_u8(self.bits_remaining);
        w.write_bool(self.silence);
        w.write_bool(self.irq);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.irq_enabled = r.read_bool()?;
        self.looping = r.read_bool()?;
        self.rate = r.read_u16()?;
        ensure(DMC_RATES.contains(&self.rate), "DMC rate")?;
        self.timer = r.read_u16()?;
        self.level = r.read_u8()? & 0x7F;
        self.sample_addr = r.read_u16()?;
        self.sample_len = r.read_u16()?;
        self.addr = r.read_u16()?;
        self.bytes_remaining = r.read_u16()?;
        let has_buffer = r.read_bool()?;
        let buffer = r.read_u8()?;
        self.buffer = has_buffer.then_some(buffer);
        self.shift = r.read_u8()?;
        self.bits_remaining = r.read_u8()?;
        ensure(
            self.bits_remaining >= 1 && self.bits_remaining <= 8,
            "DMC bit count",
        )?;
        self.silence = r.read_bool()?;
        self.irq = r.read_bool()?;
        self.reloaded = false;
        Ok(())
    }
}

impl OnePole {
    /// The state only; `alpha` follows the host sample rate.
    fn save_state(&self, w: &mut StateWriter) {
        w.write_f32(self.prev_in);
        w.write_f32(self.prev_out);
    }

    fn load_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.prev_in = r.read_f32()?;
        self.prev_out = r.read_f32()?;
        Ok(())
    }
}

/// Saves the channels, the frame counter and the resampler's phase and
/// filter state, so a loaded state produces the same samples as the
/// original run at the same output rate. The output rate is a host
/// setting and is kept; samples not taken yet are dropped on load.
impl Snapshot for Apu {
    fn save(&self, w: &mut StateWriter) {
        self.pulse[0].save_state(w);
        self.pulse[1].save_state(w);
        self.triangle.save_state(w);
        self.noise.save_state(w);
        self.dmc.save_state(w);
        w.write_u64(self.cycles);
        w.write_bool(self.five_step);
        w.write_bool(self.irq_inhibit);
        // A read flag waiting to clear is saved as clear: states are
        // taken between instructions, and the next one cannot read
        // `$4015` before the clear (its first cycle fetches the opcode).
        w.write_bool(self.frame_irq && !self.frame_irq_read);
        w.write_u32(self.frame_cycle);
        w.write_u8(self.frame_pending);
        w.write_u8(self.frame_delay);
        w.write_u8(self.frame_last_write);
        let rs = &self.resampler;
        w.write_f64(rs.phase);
        w.write_f32(rs.sum);
        w.write_u32(rs.count);
        rs.high_pass_90.save_state(w);
        rs.high_pass_440.save_state(w);
        rs.low_pass_14k.save_state(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        for pulse in &mut self.pulse {
            pulse.load_state(r)?;
        }
        self.triangle.load_state(r)?;
        self.noise.load_state(r)?;
        self.dmc.load_state(r)?;
        self.cycles = r.read_u64()?;
        self.five_step = r.read_bool()?;
        self.irq_inhibit = r.read_bool()?;
        self.frame_irq = r.read_bool()?;
        self.frame_irq_read = false;
        self.frame_cycle = r.read_u32()?;
        ensure(self.frame_cycle <= FRAME_5_STEP_END, "APU frame counter")?;
        self.frame_pending = r.read_u8()?;
        self.frame_delay = r.read_u8()?;
        ensure(self.frame_delay <= 4, "APU frame counter delay")?;
        self.frame_last_write = r.read_u8()?;
        let rs = &mut self.resampler;
        rs.phase = r.read_f64()?;
        // `push` keeps the phase in this range and the count below one
        // output sample's worth of CPU cycles.
        ensure(
            rs.phase >= 0.0 && rs.phase < CPU_CLOCK_NTSC,
            "resampler phase",
        )?;
        rs.sum = r.read_f32()?;
        rs.count = r.read_u32()?;
        ensure(f64::from(rs.count) <= CPU_CLOCK_NTSC, "resampler count")?;
        rs.high_pass_90.load_state(r)?;
        rs.high_pass_440.load_state(r)?;
        rs.low_pass_14k.load_state(r)?;
        rs.samples.clear();
        Ok(())
    }
}
