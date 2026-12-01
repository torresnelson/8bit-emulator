//! The S-DSP: eight BRR sample voices with Gaussian interpolation, ADSR
//! and GAIN envelopes, a noise generator, pitch modulation and an echo
//! unit with an 8-tap FIR filter, mixed to 16-bit stereo at 32 kHz.
//!
//! References: Anomie's S-DSP notes, nocash fullsnes ("SNES APU DSP")
//! and the behavior documented by blargg's `snes_spc` 0.9.0 (rate
//! counter, envelope, BRR and echo arithmetic, KON/KOFF timing). The
//! arithmetic (16-bit clamps, the `& !1` truncations and the 16-bit
//! wraps) follows those notes bit for bit.
//!
//! Timing: [`Dsp::run_sample`] produces one stereo sample (32 SPC700
//! clocks). It runs every voice and the echo unit once, in voice order,
//! so register writes take effect at sample granularity instead of at the
//! exact clock of the hardware's 32-step pipeline. KON and KOFF are
//! latched every other sample as on hardware; a keyed-on voice spends 5
//! samples starting up (3 of them decoding BRR blocks) before its
//! envelope runs.
//!
//! The DSP owns no memory: the caller passes the 64K ARAM to every
//! [`Dsp::run_sample`] call (BRR samples, the sample directory and the
//! echo ring buffer all live there).

mod gauss;
mod state;
#[cfg(test)]
mod tests;

pub use gauss::GAUSS_TABLE;

/// Number of DSP registers (`$00-$7F`; `$80-$FF` read as a mirror).
pub const REGISTER_COUNT: usize = 0x80;
/// Number of voices.
pub const VOICE_COUNT: usize = 8;
/// Bytes per BRR block: one header and eight data bytes (16 samples).
pub const BRR_BLOCK_SIZE: u16 = 9;
/// Period of the global rate counter in samples.
pub const COUNTER_RANGE: u16 = 2048 * 5 * 3;
/// Echo buffer bytes per EDL step (16 ms of stereo 16-bit samples).
pub const ECHO_BYTES_PER_EDL: u32 = 0x800;

/// Global register addresses.
pub mod reg {
    /// Main volume, left (signed).
    pub const MVOLL: u8 = 0x0C;
    /// Main volume, right (signed).
    pub const MVOLR: u8 = 0x1C;
    /// Echo volume, left (signed).
    pub const EVOLL: u8 = 0x2C;
    /// Echo volume, right (signed).
    pub const EVOLR: u8 = 0x3C;
    /// Key on, one bit per voice.
    pub const KON: u8 = 0x4C;
    /// Key off, one bit per voice.
    pub const KOFF: u8 = 0x5C;
    /// Flags: bit 7 soft reset, 6 mute, 5 echo write disable, 0-4 noise
    /// rate.
    pub const FLG: u8 = 0x6C;
    /// Voice end flags (set when a block with the end bit is decoded);
    /// any write clears all bits.
    pub const ENDX: u8 = 0x7C;
    /// Echo feedback (signed).
    pub const EFB: u8 = 0x0D;
    /// Pitch modulation enable (voices 1-7).
    pub const PMON: u8 = 0x2D;
    /// Noise enable.
    pub const NON: u8 = 0x3D;
    /// Echo enable.
    pub const EON: u8 = 0x4D;
    /// Sample directory page.
    pub const DIR: u8 = 0x5D;
    /// Echo buffer start page.
    pub const ESA: u8 = 0x6D;
    /// Echo delay, 4 bits (`EDL * 16` ms).
    pub const EDL: u8 = 0x7D;
    /// FIR coefficient 0 (applied to the oldest sample); coefficient `i`
    /// is at `FIR0 + 0x10 * i`.
    pub const FIR0: u8 = 0x0F;

    /// Per-voice register offsets; voice `v` uses `v * 0x10 + offset`.
    pub mod voice {
        /// Left volume (signed).
        pub const VOLL: u8 = 0x0;
        /// Right volume (signed).
        pub const VOLR: u8 = 0x1;
        /// Pitch, low byte.
        pub const PITCHL: u8 = 0x2;
        /// Pitch, high 6 bits.
        pub const PITCHH: u8 = 0x3;
        /// Source number (index into the sample directory).
        pub const SRCN: u8 = 0x4;
        /// Bit 7 ADSR enable, bits 4-6 decay rate, bits 0-3 attack rate.
        pub const ADSR1: u8 = 0x5;
        /// Bits 5-7 sustain level, bits 0-4 sustain rate.
        pub const ADSR2: u8 = 0x6;
        /// GAIN mode and value, used when ADSR is disabled.
        pub const GAIN: u8 = 0x7;
        /// Current envelope, upper 7 bits (written by the DSP).
        pub const ENVX: u8 = 0x8;
        /// Current output, upper 8 bits (written by the DSP).
        pub const OUTX: u8 = 0x9;
    }
}

/// Period in samples of each of the 32 envelope and noise rates; rate 0
/// never fires.
pub const COUNTER_RATES: [u16; 32] = [
    COUNTER_RANGE + 1,
    2048,
    1536,
    1280,
    1024,
    768,
    640,
    512,
    384,
    320,
    256,
    192,
    160,
    128,
    96,
    80,
    64,
    48,
    40,
    32,
    24,
    20,
    16,
    12,
    10,
    8,
    6,
    5,
    4,
    3,
    2,
    1,
];

/// Phase offset of each rate within the global counter.
const COUNTER_OFFSETS: [u16; 32] = [
    1, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040,
    536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 0, 0,
];

/// Envelope phase of a voice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum EnvMode {
    /// Key off or end of sample: the envelope drops by 8 every sample.
    #[default]
    Release,
    /// ADSR attack (also the mode used while GAIN is active).
    Attack,
    /// ADSR decay, until the sustain level is reached.
    Decay,
    /// ADSR sustain (exponential decrease at the sustain rate).
    Sustain,
}

/// Clamps to the signed 16-bit range.
#[inline]
pub fn clamp16(x: i32) -> i32 {
    x.clamp(-0x8000, 0x7FFF)
}

/// Decodes one BRR nibble (`-8..=7`) with the block header's range and
/// filter, given the two previous decoded samples `p1` (newest) and `p2`,
/// as stored in the voice's sample buffer. Returns the stored value: the
/// sample clamped to 16 bits, then doubled with a 16-bit wrap (so it is
/// a 15-bit sample scaled by two, as on hardware).
pub fn decode_brr_sample(nibble: i32, header: u8, p1: i32, p2: i32) -> i32 {
    let shift = u32::from(header >> 4);
    let mut s = if shift <= 12 {
        (nibble << shift) >> 1
    } else {
        // Invalid ranges 13-15: -2048 for negative nibbles, 0 otherwise.
        if nibble < 0 { -0x800 } else { 0 }
    };
    let p2 = p2 >> 1;
    match header & 0x0C {
        0x00 => {}
        // s += p1 * 15/32 (p1 is doubled, so 15/16 of the sample)
        0x04 => {
            s += p1 >> 1;
            s += (-p1) >> 5;
        }
        // s += p1 * 61/64 - p2 * 15/16 (in doubled units)
        0x08 => {
            s += p1;
            s -= p2;
            s += p2 >> 4;
            s += (p1 * -3) >> 6;
        }
        // s += p1 * 115/128 - p2 * 13/16 (in doubled units)
        _ => {
            s += p1;
            s -= p2;
            s += (p1 * -13) >> 7;
            s += (p2 * 3) >> 4;
        }
    }
    i32::from((clamp16(s) * 2) as i16)
}

/// Decodes a whole 9-byte BRR block into 16 stored samples (see
/// [`decode_brr_sample`]); `prev` holds the last two samples of the
/// previous block (`[older, newer]`) and is updated.
pub fn decode_brr_block(block: &[u8; 9], prev: &mut [i32; 2]) -> [i16; 16] {
    let header = block[0];
    let mut out = [0i16; 16];
    for (i, sample) in out.iter_mut().enumerate() {
        let byte = block[1 + i / 2];
        let nibble = if i % 2 == 0 { byte >> 4 } else { byte & 0x0F };
        let nibble = i32::from(((nibble << 4) as i8) >> 4);
        let s = decode_brr_sample(nibble, header, prev[1], prev[0]);
        *prev = [prev[1], s];
        *sample = s as i16;
    }
    out
}

/// Gaussian interpolation of four consecutive samples (oldest first) at
/// the 8-bit fractional position `offset`, with the hardware's partial
/// 16-bit wrap, clamp and low-bit truncation.
pub fn gaussian_interpolate(input: [i32; 4], offset: u8) -> i32 {
    let fwd = 255 - usize::from(offset);
    let rev = usize::from(offset);
    let g = |i: usize| i32::from(GAUSS_TABLE[i]);
    let mut out = (g(fwd) * input[0]) >> 11;
    out += (g(fwd + 256) * input[1]) >> 11;
    out += (g(rev + 256) * input[2]) >> 11;
    out = i32::from(out as i16);
    out += (g(rev) * input[3]) >> 11;
    clamp16(out) & !1
}

/// Pitch after modulation by the previous voice's output (PMON).
pub fn modulated_pitch(pitch: i32, prev_output: i32) -> i32 {
    pitch + (((prev_output >> 5) * pitch) >> 10)
}

/// Internal state of one voice.
#[derive(Debug, Clone, Copy, Default)]
struct Voice {
    /// Ring buffer of the last 12 decoded samples (stored values).
    buf: [i32; 12],
    /// Where the next 4 decoded samples go (0, 4 or 8); also the oldest.
    buf_pos: usize,
    /// 4.12 fixed-point position within the buffer (relative to
    /// `buf_pos`).
    interp_pos: i32,
    /// Address of the current BRR block.
    brr_addr: u16,
    /// Offset of the next data byte pair within the block (1, 3, 5, 7).
    brr_offset: u16,
    /// Samples left in the key-on startup (5 down to 0).
    kon_delay: u8,
    env_mode: EnvMode,
    /// Envelope level, 11 bits.
    env: i32,
    /// Envelope before clamping (the bent-line GAIN mode reads it).
    hidden_env: i32,
}

/// The S-DSP. See the module documentation.
#[derive(Debug, Clone)]
pub struct Dsp {
    regs: [u8; REGISTER_COUNT],
    voices: [Voice; VOICE_COUNT],
    /// Global rate counter, counts down from `COUNTER_RANGE - 1` to 0.
    counter: u16,
    /// 15-bit noise LFSR.
    noise: i32,
    every_other_sample: bool,
    /// KON value latched from `new_kon` every other sample.
    kon: u8,
    /// Last value written to KON (cleared as voices get keyed on).
    new_kon: u8,
    /// KOFF latched every other sample.
    koff: u8,
    /// Echo history (8 stereo samples, halved), and the newest slot.
    echo_hist: [[i32; 2]; 8],
    echo_hist_pos: usize,
    /// Byte offset of the current echo frame within the echo buffer.
    echo_offset: u32,
    /// Echo buffer length in bytes, reloaded when the offset wraps.
    echo_length: u32,
    /// ESA latched one sample late.
    esa: u8,
}

impl Default for Dsp {
    fn default() -> Self {
        Self::new()
    }
}

impl Dsp {
    /// Power-on state: registers zero except FLG = `$E0` (soft reset,
    /// mute, echo writes disabled), noise LFSR `$4000`.
    pub fn new() -> Self {
        let mut dsp = Dsp {
            regs: [0; REGISTER_COUNT],
            voices: [Voice {
                brr_offset: 1,
                ..Voice::default()
            }; VOICE_COUNT],
            counter: 0,
            noise: 0x4000,
            every_other_sample: true,
            kon: 0,
            new_kon: 0,
            koff: 0,
            echo_hist: [[0; 2]; 8],
            echo_hist_pos: 0,
            echo_offset: 0,
            echo_length: 0,
            esa: 0,
        };
        dsp.regs[usize::from(reg::FLG)] = 0xE0;
        dsp
    }

    /// Soft reset (S-SMP reset line): FLG = `$E0` and the internal
    /// counters restart; other registers keep their values.
    pub fn reset(&mut self) {
        self.regs[usize::from(reg::FLG)] = 0xE0;
        self.noise = 0x4000;
        self.every_other_sample = true;
        self.echo_hist_pos = 0;
        self.echo_offset = 0;
        self.counter = 0;
    }

    /// Reads a register; `$80-$FF` mirror `$00-$7F`.
    pub fn read(&self, addr: u8) -> u8 {
        self.regs[usize::from(addr & 0x7F)]
    }

    /// Writes a register. Writes to `$80-$FF` are ignored; a write to
    /// ENDX clears it; a write to KON is latched for the next KON poll.
    pub fn write(&mut self, addr: u8, value: u8) {
        if addr >= 0x80 {
            return;
        }
        self.regs[usize::from(addr)] = value;
        match addr {
            reg::KON => self.new_kon = value,
            reg::ENDX => self.regs[usize::from(reg::ENDX)] = 0,
            _ => {}
        }
    }

    /// Restores all 128 registers from a snapshot (SPC files) without the
    /// side effects of [`Dsp::write`]: ENDX keeps its value, a set KON
    /// is latched for the next KON poll, voices restart idle and the
    /// internal counters restart as after a soft reset (as blargg's
    /// `snes_spc` does when loading an SPC).
    pub fn load_registers(&mut self, regs: &[u8; REGISTER_COUNT]) {
        let fresh = Dsp::new();
        self.voices = fresh.voices;
        self.kon = 0;
        self.koff = 0;
        self.echo_hist = fresh.echo_hist;
        self.echo_length = 0;
        self.regs = *regs;
        self.new_kon = self.r(reg::KON);
        self.esa = self.r(reg::ESA);
        self.noise = 0x4000;
        self.every_other_sample = true;
        self.echo_hist_pos = 0;
        self.echo_offset = 0;
        self.counter = 0;
    }

    /// All 128 registers.
    pub fn registers(&self) -> &[u8; REGISTER_COUNT] {
        &self.regs
    }

    /// Envelope level (11 bits) of voice `v & 7`.
    pub fn envelope(&self, v: usize) -> u16 {
        self.voices[v & 7].env as u16
    }

    /// Envelope phase of voice `v & 7`.
    pub fn env_mode(&self, v: usize) -> EnvMode {
        self.voices[v & 7].env_mode
    }

    /// Current noise LFSR value (15 bits).
    pub fn noise(&self) -> u16 {
        self.noise as u16
    }

    /// Byte offset of the next echo frame within the echo buffer.
    pub fn echo_offset(&self) -> u32 {
        self.echo_offset
    }

    #[inline]
    fn r(&self, addr: u8) -> u8 {
        self.regs[usize::from(addr)]
    }

    #[inline]
    fn rs(&self, addr: u8) -> i32 {
        i32::from(self.regs[usize::from(addr)] as i8)
    }

    /// `true` when the given rate fires on this sample.
    fn rate_fires(&self, rate: u8) -> bool {
        rate_fires_at(self.counter, rate)
    }

    /// Steps the global rate counter, the KON/KOFF latches and the noise
    /// generator (the "misc" clocks at the end of each hardware sample).
    fn run_misc(&mut self) {
        self.every_other_sample = !self.every_other_sample;
        if self.every_other_sample {
            // KON bits acted on two samples ago are cleared from the
            // latch, so one write keys a voice on once.
            self.new_kon &= !self.kon;
            self.kon = self.new_kon;
            self.koff = self.r(reg::KOFF);
        }

        self.counter = match self.counter {
            0 => COUNTER_RANGE - 1,
            n => n - 1,
        };

        if self.rate_fires(self.r(reg::FLG) & 0x1F) {
            self.noise = noise_step(self.noise);
        }
    }

    /// Runs one output sample (32 SPC700 clocks) and returns the stereo
    /// output `(left, right)`.
    pub fn run_sample(&mut self, ram: &mut [u8; 0x10000]) -> (i16, i16) {
        self.run_misc();

        let mut main = [0i32; 2];
        let mut echo = [0i32; 2];
        let mut prev_output = 0;
        for v in 0..VOICE_COUNT {
            prev_output = self.run_voice(v, ram, prev_output, &mut main, &mut echo);
        }
        self.run_echo(ram, main, echo)
    }

    /// Runs voice `v` for one sample, adds its output to the main and
    /// echo mixes and returns its post-envelope output (for PMON of the
    /// next voice).
    fn run_voice(
        &mut self,
        v: usize,
        ram: &[u8; 0x10000],
        prev_output: i32,
        main: &mut [i32; 2],
        echo: &mut [i32; 2],
    ) -> i32 {
        use reg::voice::*;
        let vbit = 1u8 << v;
        let base = (v as u8) << 4;
        let flg = self.r(reg::FLG);
        let every_other = self.every_other_sample;
        let (kon, koff) = (self.kon, self.koff);
        let noise = self.noise;

        // Directory entry: start address while keying on, loop address
        // otherwise.
        let dir_addr =
            (u16::from(self.r(reg::DIR)) << 8).wrapping_add(u16::from(self.r(base | SRCN)) * 4);
        let entry = if self.voices[v].kon_delay == 0 {
            dir_addr.wrapping_add(2)
        } else {
            dir_addr
        };
        let brr_next_addr = u16::from_le_bytes([
            ram[usize::from(entry)],
            ram[usize::from(entry.wrapping_add(1))],
        ]);
        let adsr1 = self.r(base | ADSR1);
        let mut pitch =
            i32::from(self.r(base | PITCHL)) | (i32::from(self.r(base | PITCHH) & 0x3F) << 8);

        let voice = &self.voices[v];
        let brr_byte = ram[usize::from(voice.brr_addr.wrapping_add(voice.brr_offset))];
        let mut brr_header = ram[usize::from(voice.brr_addr)];

        if self.r(reg::PMON) & 0xFE & vbit != 0 {
            pitch = modulated_pitch(pitch, prev_output);
        }

        let voice = &mut self.voices[v];
        if voice.kon_delay > 0 {
            if voice.kon_delay == 5 {
                voice.brr_addr = brr_next_addr;
                voice.brr_offset = 1;
                voice.buf_pos = 0;
                // The header is ignored on this sample.
                brr_header = 0;
            }
            // The envelope is never run during the startup.
            voice.env = 0;
            voice.hidden_env = 0;
            // BRR decoding only runs on the middle three samples.
            voice.kon_delay -= 1;
            voice.interp_pos = if voice.kon_delay & 3 != 0 { 0x4000 } else { 0 };
            // The pitch is never added during the startup.
            pitch = 0;
        }

        // Interpolation (or noise) and envelope.
        let sample = if self.regs[usize::from(reg::NON)] & vbit != 0 {
            i32::from((noise * 2) as i16)
        } else {
            let start = (voice.interp_pos >> 12) as usize + voice.buf_pos;
            let input = [0, 1, 2, 3].map(|i| voice.buf[(start + i) % 12]);
            gaussian_interpolate(input, ((voice.interp_pos >> 4) & 0xFF) as u8)
        };
        let output = ((sample * voice.env) >> 11) & !1;
        let envx = (voice.env >> 4) as u8;

        // Immediate silence on soft reset or at the end of a non-looping
        // sample.
        if flg & 0x80 != 0 || brr_header & 3 == 1 {
            voice.env_mode = EnvMode::Release;
            voice.env = 0;
        }

        if every_other {
            if koff & vbit != 0 {
                voice.env_mode = EnvMode::Release;
            }
            if kon & vbit != 0 {
                voice.kon_delay = 5;
                voice.env_mode = EnvMode::Attack;
            }
        }

        // Envelope for the next sample.
        if voice.kon_delay == 0 {
            let adsr2 = self.regs[usize::from(base | ADSR2)];
            let gain = self.regs[usize::from(base | GAIN)];
            let counter = self.counter;
            run_envelope(&mut self.voices[v], adsr1, adsr2, gain, |rate| {
                rate_fires_at(counter, rate)
            });
        }

        // BRR decoding.
        let voice = &mut self.voices[v];
        let mut looped = 0u8;
        if voice.interp_pos >= 0x4000 {
            let second = ram[usize::from(
                voice
                    .brr_addr
                    .wrapping_add(voice.brr_offset)
                    .wrapping_add(1),
            )];
            decode_brr_quad(voice, brr_header, [brr_byte, second]);
            voice.brr_offset += 2;
            if voice.brr_offset >= BRR_BLOCK_SIZE {
                voice.brr_addr = voice.brr_addr.wrapping_add(BRR_BLOCK_SIZE);
                if brr_header & 1 != 0 {
                    voice.brr_addr = brr_next_addr;
                    looped = vbit;
                }
                voice.brr_offset = 1;
            }
        }

        // Pitch, kept from running too far ahead with PMON.
        voice.interp_pos = ((voice.interp_pos & 0x3FFF) + pitch).min(0x7FFF);

        // Volumes and mixing.
        let eon = self.regs[usize::from(reg::EON)] & vbit != 0;
        for (ch, vol) in [VOLL, VOLR].into_iter().enumerate() {
            let amp = (output * self.rs(base | vol)) >> 7;
            main[ch] = clamp16(main[ch] + amp);
            if eon {
                echo[ch] = clamp16(echo[ch] + amp);
            }
        }

        // Status registers.
        let mut endx = self.r(reg::ENDX) | looped;
        if self.voices[v].kon_delay == 5 {
            endx &= !vbit;
        }
        self.regs[usize::from(reg::ENDX)] = endx;
        self.regs[usize::from(base | OUTX)] = (output >> 8) as u8;
        self.regs[usize::from(base | ENVX)] = envx;

        output
    }

    /// Runs the echo unit and the final mix for one sample: reads the
    /// echo frame, filters it, mixes main and echo outputs, then writes
    /// the voices' echo input plus feedback back to the ring buffer.
    fn run_echo(&mut self, ram: &mut [u8; 0x10000], main: [i32; 2], echo: [i32; 2]) -> (i16, i16) {
        self.echo_hist_pos = (self.echo_hist_pos + 1) % 8;
        let ptr = (u32::from(self.esa) * 0x100 + self.echo_offset) as u16;
        for (ch, slot) in self.echo_hist[self.echo_hist_pos].iter_mut().enumerate() {
            let addr = ptr.wrapping_add(ch as u16 * 2);
            let s = i16::from_le_bytes([
                ram[usize::from(addr)],
                ram[usize::from(addr.wrapping_add(1))],
            ]);
            *slot = i32::from(s) >> 1;
        }

        // FIR: tap 0 is the oldest sample, tap 7 the newest. The sum of
        // the first seven taps wraps to 16 bits, the last one is added
        // and the result clamped.
        let mut echo_in = [0i32; 2];
        for (ch, out) in echo_in.iter_mut().enumerate() {
            let tap = |i: usize| {
                let s = self.echo_hist[(self.echo_hist_pos + 1 + i) % 8][ch];
                (s * self.rs(reg::FIR0 + 0x10 * i as u8)) >> 6
            };
            let mut sum: i32 = (0..7).map(tap).sum();
            sum = i32::from(sum as i16);
            sum += i32::from(tap(7) as i16);
            *out = clamp16(sum) & !1;
        }

        let mut out = [0i32; 2];
        let mut echo_out = [0i32; 2];
        for ch in 0..2 {
            let mvol = self.rs(reg::MVOLL + 0x10 * ch as u8);
            let evol = self.rs(reg::EVOLL + 0x10 * ch as u8);
            out[ch] = clamp16(
                i32::from(((main[ch] * mvol) >> 7) as i16)
                    + i32::from(((echo_in[ch] * evol) >> 7) as i16),
            );
            let feedback = i32::from(((echo_in[ch] * self.rs(reg::EFB)) >> 7) as i16);
            echo_out[ch] = clamp16(echo[ch] + feedback) & !1;
        }

        let flg = self.r(reg::FLG);
        if flg & 0x40 != 0 {
            out = [0, 0];
        }

        // Advance the ring buffer; EDL is only reloaded at its start.
        self.esa = self.r(reg::ESA);
        if self.echo_offset == 0 {
            self.echo_length = u32::from(self.r(reg::EDL) & 0x0F) * ECHO_BYTES_PER_EDL;
        }
        self.echo_offset += 4;
        if self.echo_offset >= self.echo_length {
            self.echo_offset = 0;
        }

        if flg & 0x20 == 0 {
            for (ch, value) in echo_out.iter().enumerate() {
                let addr = ptr.wrapping_add(ch as u16 * 2);
                let [lo, hi] = (*value as i16).to_le_bytes();
                ram[usize::from(addr)] = lo;
                ram[usize::from(addr.wrapping_add(1))] = hi;
            }
        }

        (out[0] as i16, out[1] as i16)
    }
}

/// One step of the 15-bit noise LFSR (feedback from bits 0 and 1 into
/// bit 14).
fn noise_step(noise: i32) -> i32 {
    let feedback = (noise << 13) ^ (noise << 14);
    (feedback & 0x4000) ^ (noise >> 1)
}

/// `true` when `rate` fires at global counter value `counter`.
fn rate_fires_at(counter: u16, rate: u8) -> bool {
    let rate = usize::from(rate & 0x1F);
    (u32::from(counter) + u32::from(COUNTER_OFFSETS[rate])) % u32::from(COUNTER_RATES[rate]) == 0
}

/// Decodes the four nibbles of two BRR data bytes into the voice's ring
/// buffer at `buf_pos`, then advances `buf_pos`.
fn decode_brr_quad(voice: &mut Voice, header: u8, bytes: [u8; 2]) {
    let pos = voice.buf_pos;
    let nibbles = [
        bytes[0] >> 4,
        bytes[0] & 0x0F,
        bytes[1] >> 4,
        bytes[1] & 0x0F,
    ];
    for (i, nibble) in nibbles.into_iter().enumerate() {
        let at = pos + i;
        let p1 = voice.buf[(at + 11) % 12];
        let p2 = voice.buf[(at + 10) % 12];
        let nibble = i32::from(((nibble << 4) as i8) >> 4);
        voice.buf[at % 12] = decode_brr_sample(nibble, header, p1, p2);
    }
    voice.buf_pos = (pos + 4) % 12;
}

/// Runs the ADSR/GAIN envelope of one voice for one sample. `fires`
/// tells whether a rate's period elapsed on this sample; the new level
/// is computed every sample but only stored when the rate fires.
fn run_envelope(voice: &mut Voice, adsr1: u8, adsr2: u8, gain: u8, fires: impl Fn(u8) -> bool) {
    let mut env = voice.env;
    if voice.env_mode == EnvMode::Release {
        voice.env = (env - 8).max(0);
        return;
    }

    let rate;
    let mut env_data = adsr2;
    if adsr1 & 0x80 != 0 {
        if voice.env_mode >= EnvMode::Decay {
            env -= 1;
            env -= env >> 8;
            rate = if voice.env_mode == EnvMode::Decay {
                ((adsr1 >> 3) & 0x0E) + 0x10
            } else {
                adsr2 & 0x1F
            };
        } else {
            rate = (adsr1 & 0x0F) * 2 + 1;
            env += if rate < 31 { 0x20 } else { 0x400 };
        }
    } else {
        env_data = gain;
        let mode = gain >> 5;
        if mode < 4 {
            // Direct: the level is set at once.
            env = i32::from(gain) * 0x10;
            rate = 31;
        } else {
            rate = gain & 0x1F;
            match mode {
                4 => env -= 0x20,
                5 => {
                    env -= 1;
                    env -= env >> 8;
                }
                _ => {
                    env += 0x20;
                    // Bent line: slower once above 3/4.
                    if mode == 7 && voice.hidden_env as u32 >= 0x600 {
                        env += 0x8 - 0x20;
                    }
                }
            }
        }
    }

    // Sustain level (in GAIN mode the GAIN register is compared, as on
    // hardware).
    if (env >> 8) == i32::from(env_data >> 5) && voice.env_mode == EnvMode::Decay {
        voice.env_mode = EnvMode::Sustain;
    }
    voice.hidden_env = env;

    // A linear decrease below zero also lands here.
    if !(0..=0x7FF).contains(&env) {
        env = if env < 0 { 0 } else { 0x7FF };
        if voice.env_mode == EnvMode::Attack {
            voice.env_mode = EnvMode::Decay;
        }
    }

    if fires(rate) {
        voice.env = env;
    }
}
