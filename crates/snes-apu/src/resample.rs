//! Linear-interpolation resampler from the DSP's 32 kHz stereo output to
//! the host audio rate, with an `f32` output buffer.
//!
//! The DSP's Gaussian interpolation already band-limits the voices, so a
//! linear interpolator is enough for a frontend; it introduces one input
//! sample (about 31 us) of latency.

use alloc::vec::Vec;

use crate::DSP_SAMPLE_RATE;

/// Stereo frames kept when nobody drains the buffer (about 0.7 s at
/// 48 kHz); newer frames are dropped beyond it.
pub const MAX_BUFFERED_FRAMES: usize = 1 << 15;

#[derive(Debug, Clone)]
pub(crate) struct Resampler {
    /// Output rate in Hz, `0.0` when off.
    pub(crate) rate: f64,
    /// Input samples advanced per output frame.
    step: f64,
    /// Position of the next output frame between `prev` (0.0) and the
    /// next input sample (1.0).
    pos: f64,
    prev: [f32; 2],
    pub(crate) frames: Vec<[f32; 2]>,
}

impl Resampler {
    pub(crate) fn new(rate: f64) -> Self {
        let mut r = Resampler {
            rate: 0.0,
            step: 0.0,
            pos: 0.0,
            prev: [0.0; 2],
            frames: Vec::new(),
        };
        r.set_rate(rate);
        r
    }

    /// Sets the output rate; non-finite or non-positive values turn the
    /// output off. Rates above the DSP rate are allowed (upsampling).
    pub(crate) fn set_rate(&mut self, rate: f64) {
        if rate.is_finite() && rate > 0.0 {
            self.rate = rate;
            self.step = DSP_SAMPLE_RATE / rate;
        } else {
            self.rate = 0.0;
            self.step = 0.0;
        }
    }

    /// Feeds one 32 kHz stereo sample.
    pub(crate) fn push(&mut self, left: i16, right: i16) {
        let cur = [f32::from(left) / 32768.0, f32::from(right) / 32768.0];
        if self.step > 0.0 {
            while self.pos < 1.0 {
                let t = self.pos as f32;
                if self.frames.len() < MAX_BUFFERED_FRAMES {
                    self.frames.push([
                        self.prev[0] + (cur[0] - self.prev[0]) * t,
                        self.prev[1] + (cur[1] - self.prev[1]) * t,
                    ]);
                }
                self.pos += self.step;
            }
            self.pos -= 1.0;
        }
        self.prev = cur;
    }
}
