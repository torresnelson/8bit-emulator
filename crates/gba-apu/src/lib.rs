//! Game Boy Advance sound unit: the four legacy PSG channels (reused
//! from [`gb_apu`] with [`gb_apu::Model::Gba`]), the two Direct Sound
//! FIFOs, the mixer with `SOUNDBIAS`, and a resampler to the host rate.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! sample buffer; its dependencies are `gb-apu` and `retro-state`). It
//! never panics on register writes or bad input.
//!
//! References: GBATEK "GBA Sound Controller" (register layout, FIFO and
//! DMA behaviour, `SOUNDBIAS`), Pan Docs for the legacy channels.
//!
//! # API for the system core
//!
//! - Registers: [`Apu::write_io`] / [`Apu::read_io`] (16-bit) and
//!   [`Apu::write_io8`] / [`Apu::read_io8`] take the I/O offset
//!   relative to `0x0400_0000`, `0x60..0xA8` (see [`reg`]). Only the
//!   low 10 bits are used, so absolute addresses work too. 16-bit
//!   accesses use the even offset (bit 0 is ignored); 32-bit accesses
//!   are two 16-bit ones, low half first. Write-only bits and unused
//!   registers inside the range read 0; the FIFOs and `0x8C-0x8F` read
//!   0 as well (a core that models open bus should handle those).
//! - FIFOs: [`Apu::fifo_write`] pushes a 32-bit word (the sound DMA's
//!   unit); 8/16-bit writes to `FIFO_A`/`FIFO_B` through `write_io8`
//!   or `write_io` fill a latch and push the word when its byte 3 is
//!   written.
//! - Timers: call [`Apu::timer_overflow`] with the timer index (0 to 3)
//!   whenever timer 0 or 1 overflows. Each FIFO driven by that timer
//!   (`SOUNDCNT_H` bits 10/14) plays its next sample; the returned
//!   [`FifoRequest`] says which FIFOs now hold 4 words or fewer, so the
//!   core must start DMA1/DMA2 in sound FIFO mode for them (4 words
//!   each).
//! - Time: [`Apu::tick`] takes CPU cycles at 16.777216 MHz
//!   ([`CLOCK_HZ`]). The legacy channels run on a quarter of that
//!   (4.194304 MHz, as on the Game Boy).
//! - Audio: [`Apu::take_samples_i16`] drains interleaved stereo `i16`
//!   frames; [`Apu::take_stereo_samples`] and [`Apu::take_samples`]
//!   give interleaved and mono `f32` like `gb-apu` and the NES APU.
//! - Save states: [`Apu`] implements [`retro_state::Snapshot`].
//!
//! # Mixing
//!
//! The mixer runs at the `SOUNDBIAS` sampling rate (32768 Hz at 9-bit
//! resolution up to 262144 Hz at 6-bit) and holds its output between
//! sampling points, like the hardware's PWM output. Per side:
//!
//! - PSG: the sum of the panned channels' digital outputs (0 to 15
//!   each), times the `SOUNDCNT_L` master volume (1 to 8), times 25%,
//!   50% or 100% (`SOUNDCNT_H` bits 0-1; the prohibited value 3 mutes
//!   the PSG), so at most 480.
//! - Direct Sound: each enabled FIFO's current signed 8-bit sample
//!   times 2 (50%) or 4 (100%).
//! - The sum plus the bias level (`SOUNDBIAS` bits 1-9, `0x200` after
//!   the BIOS) is clipped to `0..=0x3FF`, the low bits below the
//!   selected resolution are dropped, and the result minus `0x200`
//!   is scaled by 64 to an `i16`.
//!
//! The host samples are box-filtered averages of that output over each
//! host sample period.
//!
//! # Master enable
//!
//! While `SOUNDCNT_X` bit 7 is clear the PSG registers (`0x60-0x81`)
//! are reset and ignore writes, timer overflows do not consume FIFO
//! samples (and request no DMA), and the output is the bias level
//! alone (silence). `SOUNDCNT_H`, `SOUNDBIAS`, wave RAM and FIFO writes
//! keep working.

#![no_std]

extern crate alloc;

use alloc::vec::Vec;

use gb_apu::{Apu as Psg, Model};

mod state;
#[cfg(test)]
mod tests;

/// CPU clock: 16.777216 MHz.
pub const CLOCK_HZ: u32 = 16_777_216;
/// Output sample rate used until [`Apu::set_sample_rate`] is called.
pub const DEFAULT_SAMPLE_RATE: u32 = 44_100;
/// Most output frames (stereo pairs) kept before newer ones are dropped.
pub const MAX_BUFFERED_FRAMES: usize = 1 << 15;
/// Capacity of each Direct Sound FIFO in bytes (8 words).
pub const FIFO_BYTES: usize = 32;
/// A FIFO holding this many bytes (4 words) or fewer requests DMA.
pub const FIFO_DMA_THRESHOLD: usize = 16;

/// I/O offsets (relative to `0x0400_0000`) of the sound registers.
pub mod reg {
    pub const SOUND1CNT_L: u32 = 0x60;
    pub const SOUND1CNT_H: u32 = 0x62;
    pub const SOUND1CNT_X: u32 = 0x64;
    pub const SOUND2CNT_L: u32 = 0x68;
    pub const SOUND2CNT_H: u32 = 0x6C;
    pub const SOUND3CNT_L: u32 = 0x70;
    pub const SOUND3CNT_H: u32 = 0x72;
    pub const SOUND3CNT_X: u32 = 0x74;
    pub const SOUND4CNT_L: u32 = 0x78;
    pub const SOUND4CNT_H: u32 = 0x7C;
    pub const SOUNDCNT_L: u32 = 0x80;
    pub const SOUNDCNT_H: u32 = 0x82;
    pub const SOUNDCNT_X: u32 = 0x84;
    pub const SOUNDBIAS: u32 = 0x88;
    /// Wave RAM, `0x90-0x9F` (the bank not selected for playback).
    pub const WAVE_RAM: u32 = 0x90;
    pub const FIFO_A: u32 = 0xA0;
    pub const FIFO_B: u32 = 0xA4;
    /// First offset past the sound registers.
    pub const END: u32 = 0xA8;
}

/// SOUNDCNT_H bits that hold state (the FIFO reset bits 11 and 15 are
/// write-only).
const SOUNDCNT_H_MASK: u16 = 0x770F;
/// SOUNDBIAS bits that hold state.
const SOUNDBIAS_MASK: u16 = 0xC3FE;

/// One of the two Direct Sound channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FifoChannel {
    A,
    B,
}

impl FifoChannel {
    fn index(self) -> usize {
        match self {
            FifoChannel::A => 0,
            FifoChannel::B => 1,
        }
    }
}

/// Which FIFOs need a sound DMA transfer after a timer overflow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FifoRequest {
    /// FIFO A holds 4 words or fewer: trigger DMA1 (or whichever DMA
    /// targets `FIFO_A`).
    pub a: bool,
    /// FIFO B holds 4 words or fewer: trigger DMA2 (or whichever DMA
    /// targets `FIFO_B`).
    pub b: bool,
}

impl FifoRequest {
    /// Whether any FIFO requests DMA.
    pub fn any(self) -> bool {
        self.a || self.b
    }
}

/// A Direct Sound FIFO: a 32-byte ring buffer of signed 8-bit samples
/// and the sample currently played.
#[derive(Debug, Clone, Copy, Default)]
struct Fifo {
    data: [u8; FIFO_BYTES],
    read: usize,
    len: usize,
    /// Bytes of a word being written 8 or 16 bits at a time.
    pending: [u8; 4],
    /// The sample played since the last timer overflow.
    sample: i8,
}

impl Fifo {
    /// Pushes a word, low byte first. A word that does not fit is
    /// dropped.
    fn push_word(&mut self, word: u32) {
        if self.len + 4 > FIFO_BYTES {
            return;
        }
        for byte in word.to_le_bytes() {
            self.data[(self.read + self.len) % FIFO_BYTES] = byte;
            self.len += 1;
        }
    }

    fn write_byte(&mut self, index: usize, value: u8) {
        self.pending[index & 3] = value;
        if index & 3 == 3 {
            self.push_word(u32::from_le_bytes(self.pending));
        }
    }

    /// Plays the next sample; an empty FIFO keeps the last one.
    fn pop(&mut self) {
        if self.len > 0 {
            self.sample = self.data[self.read] as i8;
            self.read = (self.read + 1) % FIFO_BYTES;
            self.len -= 1;
        }
    }

    /// FIFO reset: empties the buffer and the write latch. The current
    /// sample keeps playing.
    fn reset(&mut self) {
        self.read = 0;
        self.len = 0;
        self.pending = [0; 4];
    }
}

/// Box-filter resampler from CPU cycles to the host rate.
#[derive(Debug, Clone)]
struct Resampler {
    rate: u32,
    /// Accumulated `cycles * rate`; a sample is due at [`CLOCK_HZ`].
    phase: u64,
    sum: [i64; 2],
    count: u64,
    /// Interleaved left/right frames.
    samples: Vec<i16>,
}

impl Resampler {
    /// Adds `cycles` CPU cycles at the constant `level`.
    fn push(&mut self, level: [i16; 2], cycles: u32) {
        if self.rate == 0 {
            return;
        }
        let clock = u64::from(CLOCK_HZ);
        let rate = u64::from(self.rate);
        let mut left = u64::from(cycles);
        while left > 0 {
            let take = left.min((clock - self.phase).div_ceil(rate));
            self.sum[0] += i64::from(level[0]) * take as i64;
            self.sum[1] += i64::from(level[1]) * take as i64;
            self.count += take;
            self.phase += take * rate;
            left -= take;
            if self.phase >= clock {
                self.phase -= clock;
                let n = self.count.max(1) as i64;
                let frame = [(self.sum[0] / n) as i16, (self.sum[1] / n) as i16];
                self.sum = [0; 2];
                self.count = 0;
                if self.samples.len() < MAX_BUFFERED_FRAMES * 2 {
                    self.samples.extend_from_slice(&frame);
                }
            }
        }
    }
}

/// The GBA sound unit. See the crate documentation for the API
/// contract with the system core.
#[derive(Debug, Clone)]
pub struct Apu {
    psg: Psg,
    /// CPU cycles not yet given to the PSG (it runs at a quarter).
    psg_remainder: u32,
    soundcnt_h: u16,
    soundbias: u16,
    fifos: [Fifo; 2],
    /// CPU cycles until the mixer's next sampling point.
    sample_countdown: u32,
    /// Mixer output held since the last sampling point (left, right).
    level: [i16; 2],
    cycles: u64,
    resampler: Resampler,
}

impl Default for Apu {
    fn default() -> Self {
        Self::new()
    }
}

impl Apu {
    /// The sound unit after the BIOS: master enable off, `SOUNDBIAS`
    /// `0x0200`, empty FIFOs, output at [`DEFAULT_SAMPLE_RATE`].
    pub fn new() -> Self {
        let mut psg = Psg::new(Model::Gba);
        psg.set_sample_rate(0.0);
        let mut apu = Apu {
            psg,
            psg_remainder: 0,
            soundcnt_h: 0,
            soundbias: 0x0200,
            fifos: [Fifo::default(); 2],
            sample_countdown: 0,
            level: [0; 2],
            cycles: 0,
            resampler: Resampler {
                rate: DEFAULT_SAMPLE_RATE,
                phase: 0,
                sum: [0; 2],
                count: 0,
                samples: Vec::new(),
            },
        };
        apu.sample_countdown = apu.sample_period();
        apu.level = apu.mix();
        apu
    }

    // ---- Registers ----

    /// Writes a 16-bit sound register at I/O offset `offset` (see the
    /// crate documentation); bit 0 of the offset is ignored. The low
    /// byte is written first, so a trigger in the high byte sees the
    /// new frequency.
    pub fn write_io(&mut self, offset: u32, value: u16) {
        let offset = offset & 0x3FE;
        let [lo, hi] = value.to_le_bytes();
        self.write_io8(offset, lo);
        self.write_io8(offset | 1, hi);
    }

    /// Writes one byte of a sound register. Offsets outside
    /// `0x60..0xA8` and read-only bytes are ignored.
    pub fn write_io8(&mut self, offset: u32, value: u8) {
        let offset = offset & 0x3FF;
        match offset {
            0x82 => self.soundcnt_h = (self.soundcnt_h & 0xFF00) | u16::from(value),
            0x83 => {
                let h = (self.soundcnt_h & 0x00FF) | (u16::from(value) << 8);
                self.soundcnt_h = h & SOUNDCNT_H_MASK;
                if h & 0x0800 != 0 {
                    self.fifos[0].reset();
                }
                if h & 0x8000 != 0 {
                    self.fifos[1].reset();
                }
            }
            0x88 => {
                self.soundbias = ((self.soundbias & 0xFF00) | u16::from(value)) & SOUNDBIAS_MASK
            }
            0x89 => {
                self.soundbias =
                    ((self.soundbias & 0x00FF) | (u16::from(value) << 8)) & SOUNDBIAS_MASK;
                self.sample_countdown = self.sample_countdown.min(self.sample_period());
            }
            0x90..=0x9F => self.psg.write(0xFF30 + (offset - 0x90) as u16, value),
            0xA0..=0xA3 => self.fifos[0].write_byte(offset as usize, value),
            0xA4..=0xA7 => self.fifos[1].write_byte(offset as usize, value),
            _ => {
                if let Some(addr) = psg_addr(offset) {
                    self.psg.write(addr, value);
                }
            }
        }
    }

    /// Reads a 16-bit sound register (see the crate documentation for
    /// the read masks); bit 0 of the offset is ignored.
    pub fn read_io(&self, offset: u32) -> u16 {
        let offset = offset & 0x3FE;
        match offset {
            0x82 => self.soundcnt_h,
            0x88 => self.soundbias,
            0x90..=0x9F => {
                let addr = 0xFF30 + (offset - 0x90) as u16;
                u16::from_le_bytes([self.psg.read(addr), self.psg.read(addr + 1)])
            }
            0x60..=0x84 => {
                let byte = |o| psg_addr(o).map_or(0, |a| self.psg.read(a));
                u16::from_le_bytes([byte(offset), byte(offset + 1)]) & psg_read_mask(offset)
            }
            _ => 0,
        }
    }

    /// Reads one byte of a sound register.
    pub fn read_io8(&self, offset: u32) -> u8 {
        let [lo, hi] = self.read_io(offset).to_le_bytes();
        if offset & 1 == 0 { lo } else { hi }
    }

    // ---- Direct Sound ----

    /// Pushes a 32-bit word (four samples, low byte first) into a FIFO,
    /// as the sound DMA does. A word that does not fit is dropped.
    pub fn fifo_write(&mut self, channel: FifoChannel, word: u32) {
        self.fifos[channel.index()].push_word(word);
    }

    /// Timer `timer` (0 to 3) overflowed: each FIFO driven by it plays
    /// its next sample. Returns the FIFOs that now need a DMA refill
    /// (also when the FIFO is not enabled on either side). Does nothing
    /// while the master enable is off.
    pub fn timer_overflow(&mut self, timer: u8) -> FifoRequest {
        let mut request = FifoRequest::default();
        if !self.psg.powered() {
            return request;
        }
        for (i, fifo) in self.fifos.iter_mut().enumerate() {
            let select = (self.soundcnt_h >> (10 + 4 * i)) & 1;
            if u16::from(timer) == select {
                fifo.pop();
                if fifo.len <= FIFO_DMA_THRESHOLD {
                    if i == 0 {
                        request.a = true;
                    } else {
                        request.b = true;
                    }
                }
            }
        }
        request
    }

    /// Bytes waiting in a FIFO (0 to [`FIFO_BYTES`]).
    pub fn fifo_len(&self, channel: FifoChannel) -> usize {
        self.fifos[channel.index()].len
    }

    /// The sample a FIFO currently plays.
    pub fn fifo_sample(&self, channel: FifoChannel) -> i8 {
        self.fifos[channel.index()].sample
    }

    // ---- Time and output ----

    /// Advances `cycles` CPU cycles (16.777216 MHz).
    pub fn tick(&mut self, cycles: u32) {
        self.cycles = self.cycles.wrapping_add(u64::from(cycles));
        let mut left = cycles;
        while left > 0 {
            let step = left.min(self.sample_countdown.max(1));
            let psg_cycles = self.psg_remainder + step;
            self.psg.tick(psg_cycles / 4);
            self.psg_remainder = psg_cycles % 4;
            self.resampler.push(self.level, step);
            self.sample_countdown = self.sample_countdown.saturating_sub(step);
            left -= step;
            if self.sample_countdown == 0 {
                self.sample_countdown = self.sample_period();
                self.level = self.mix();
            }
        }
    }

    /// CPU cycles ticked since creation.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// `SOUNDCNT_X` bit 7.
    pub fn master_enabled(&self) -> bool {
        self.psg.powered()
    }

    /// The legacy PSG (read-only access, for debuggers and tests).
    pub fn psg(&self) -> &gb_apu::Apu {
        &self.psg
    }

    /// Digital outputs (0 to 15) of PSG channels 1 to 4.
    pub fn psg_outputs(&self) -> [u8; 4] {
        let (p12, p34) = (self.psg.pcm12(), self.psg.pcm34());
        [p12 & 0x0F, p12 >> 4, p34 & 0x0F, p34 >> 4]
    }

    /// Mixer output (left, right) held since the last sampling point.
    pub fn output_level(&self) -> (i16, i16) {
        (self.level[0], self.level[1])
    }

    /// CPU cycles between mixer sampling points (`SOUNDBIAS` bits
    /// 14-15: 512, 256, 128 or 64).
    pub fn sample_period(&self) -> u32 {
        512 >> (self.soundbias >> 14)
    }

    /// Output sample rate in Hz. `0` means sample generation is off.
    pub fn sample_rate(&self) -> u32 {
        self.resampler.rate
    }

    /// Sets the output sample rate (clamped to [`CLOCK_HZ`]); `0` stops
    /// sample generation.
    pub fn set_sample_rate(&mut self, hz: u32) {
        self.resampler.rate = hz.min(CLOCK_HZ);
        self.resampler.phase = 0;
        self.resampler.sum = [0; 2];
        self.resampler.count = 0;
    }

    /// Number of output frames (stereo pairs) waiting in the buffer.
    pub fn buffered_frames(&self) -> usize {
        self.resampler.samples.len() / 2
    }

    /// Moves up to `out.len() / 2` frames into `out` as interleaved
    /// left/right `i16` and returns the number of values written (always
    /// even).
    pub fn take_samples_i16(&mut self, out: &mut [i16]) -> usize {
        let n = (out.len() & !1).min(self.resampler.samples.len());
        for (dst, src) in out.iter_mut().zip(self.resampler.samples.drain(..n)) {
            *dst = src;
        }
        n
    }

    /// Moves the generated samples as interleaved left/right `f32` pairs
    /// (`-1.0..1.0`) to the end of `out`, like `gb-apu`.
    pub fn take_stereo_samples(&mut self, out: &mut Vec<f32>) {
        out.extend(
            self.resampler
                .samples
                .iter()
                .map(|&s| f32::from(s) / 32768.0),
        );
        self.resampler.samples.clear();
    }

    /// Moves the generated samples, mixed down to mono `f32`, to the
    /// end of `out`, like `gb-apu` and the NES APU.
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        let (frames, _) = self.resampler.samples.as_chunks::<2>();
        out.extend(
            frames
                .iter()
                .map(|f| (f32::from(f[0]) + f32::from(f[1])) / 65536.0),
        );
        self.resampler.samples.clear();
    }

    // ---- Internals ----

    /// The mixer output for the current register and channel state.
    fn mix(&self) -> [i16; 2] {
        let bias = i32::from(self.soundbias & 0x03FE);
        let drop_mask = !((1i32 << ((self.soundbias >> 14) + 1)) - 1);
        let mut sums = [0i32; 2];
        if self.psg.powered() {
            let h = self.soundcnt_h;
            let nr50 = self.psg.read(0xFF24);
            let nr51 = self.psg.read(0xFF25);
            let outputs = self.psg_outputs();
            let psg_scale = match h & 3 {
                0 => 1,
                1 => 2,
                2 => 4,
                _ => 0,
            };
            // Side 0 is left (NR50 bits 4-6, NR51 bits 4-7, SOUNDCNT_H
            // bits 9/13), side 1 is right.
            for (side, sum) in sums.iter_mut().enumerate() {
                let (vol_shift, pan_shift) = if side == 0 { (4, 4) } else { (0, 0) };
                let volume = i32::from((nr50 >> vol_shift) & 7) + 1;
                let mut psg = 0;
                for (ch, &out) in outputs.iter().enumerate() {
                    if nr51 & (1 << (pan_shift + ch)) != 0 {
                        psg += i32::from(out);
                    }
                }
                *sum += psg * volume * psg_scale / 4;
                for (i, fifo) in self.fifos.iter().enumerate() {
                    let enable = 8 + 4 * i + if side == 0 { 1 } else { 0 };
                    if h & (1 << enable) != 0 {
                        let scale = if h & (4 << i) != 0 { 4 } else { 2 };
                        *sum += i32::from(fifo.sample) * scale;
                    }
                }
            }
        }
        sums.map(|s| ((((s + bias).clamp(0, 0x3FF) & drop_mask) - 0x200) * 64) as i16)
    }
}

/// The `gb-apu` address for a PSG register byte (`0x60-0x84`).
fn psg_addr(offset: u32) -> Option<u16> {
    Some(match offset {
        0x60 => 0xFF10,
        0x62 => 0xFF11,
        0x63 => 0xFF12,
        0x64 => 0xFF13,
        0x65 => 0xFF14,
        0x68 => 0xFF16,
        0x69 => 0xFF17,
        0x6C => 0xFF18,
        0x6D => 0xFF19,
        0x70 => 0xFF1A,
        0x72 => 0xFF1B,
        0x73 => 0xFF1C,
        0x74 => 0xFF1D,
        0x75 => 0xFF1E,
        0x78 => 0xFF20,
        0x79 => 0xFF21,
        0x7C => 0xFF22,
        0x7D => 0xFF23,
        0x80 => 0xFF24,
        0x81 => 0xFF25,
        0x84 => 0xFF26,
        _ => return None,
    })
}

/// Readable bits of the PSG registers (GBATEK; lengths and frequencies
/// are write-only).
fn psg_read_mask(offset: u32) -> u16 {
    match offset {
        0x60 => 0x007F,
        0x62 | 0x68 => 0xFFC0,
        0x64 | 0x6C | 0x74 => 0x4000,
        0x70 => 0x00E0,
        0x72 => 0xE000,
        0x78 => 0xFF00,
        0x7C => 0x40FF,
        0x80 => 0xFF77,
        0x84 => 0x008F,
        _ => 0,
    }
}
