//! Audio output through `cpal`.
//!
//! The emulator runs on the video loop's wall-clock pacing and appends
//! its samples to a queue; the `cpal` callback pops them on the audio
//! thread. Both sides follow nominally the same clock (emulated time is
//! paced by wall-clock time), but the sound card's crystal drifts against
//! the system clock and video pacing is bursty, so the frontend nudges the
//! APU's output rate by up to [`MAX_RATE_ADJUST`] to keep the queue near
//! [`TARGET_LATENCY`] (dynamic rate control). A pitch change of 0.5% is
//! inaudible. Hard limits back this up: on underrun the callback fades the
//! last sample to silence, and the queue drops its oldest samples beyond
//! [`MAX_LATENCY`]. Samples are discarded until the device first asks for
//! data, so a slow stream start does not leave a backlog of latency.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};

/// Queue level the rate control aims for.
pub const TARGET_LATENCY: Duration = Duration::from_millis(60);
/// Queue level beyond which the oldest samples are dropped.
pub const MAX_LATENCY: Duration = Duration::from_millis(250);
/// Largest relative change of the APU output rate.
pub const MAX_RATE_ADJUST: f64 = 0.005;
/// Callback size requested from the device when it allows it (frames).
const PREFERRED_BUFFER_FRAMES: u32 = 512;
/// Per-frame decay of the held sample during an underrun.
const UNDERRUN_DECAY: f32 = 0.995;

type Queue = Arc<Mutex<VecDeque<f32>>>;

/// An open output stream and the sample queue that feeds it.
pub struct Audio {
    _stream: Stream,
    queue: Queue,
    /// Set by the callback on its first call.
    started: Arc<AtomicBool>,
    sample_rate: f64,
    target: usize,
    max: usize,
}

impl Audio {
    /// Opens the default output device at its default rate. Fails when no
    /// device or backend is available (for example on a headless CI
    /// machine).
    pub fn open() -> Result<Audio, String> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or("no default output device")?;
        let supported = device
            .default_output_config()
            .map_err(|e| format!("no output configuration: {e}"))?;
        let mut config = supported.config();
        if let cpal::SupportedBufferSize::Range { min, max } = supported.buffer_size()
            && (*min..=*max).contains(&PREFERRED_BUFFER_FRAMES)
        {
            config.buffer_size = cpal::BufferSize::Fixed(PREFERRED_BUFFER_FRAMES);
        }
        let queue = Queue::default();
        let started = Arc::new(AtomicBool::new(false));
        let shared = (&queue, &started);
        let stream = match supported.sample_format() {
            SampleFormat::F32 => build::<f32>(&device, &config, shared),
            SampleFormat::I16 => build::<i16>(&device, &config, shared),
            SampleFormat::U16 => build::<u16>(&device, &config, shared),
            SampleFormat::I32 => build::<i32>(&device, &config, shared),
            other => return Err(format!("unsupported sample format {other}")),
        }
        .map_err(|e| format!("cannot open output stream: {e}"))?;
        stream
            .play()
            .map_err(|e| format!("cannot start output stream: {e}"))?;
        let sample_rate = f64::from(config.sample_rate);
        Ok(Audio {
            _stream: stream,
            queue,
            started,
            sample_rate,
            target: latency_samples(TARGET_LATENCY, sample_rate),
            max: latency_samples(MAX_LATENCY, sample_rate),
        })
    }

    /// Device sample rate in Hz.
    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Queues `samples`, dropping the oldest beyond [`MAX_LATENCY`], and
    /// returns the APU output rate to use next (dynamic rate control).
    pub fn push(&self, samples: &[f32]) -> f64 {
        if !self.started.load(Ordering::Relaxed) {
            return self.sample_rate;
        }
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.extend(samples);
        if queue.len() > self.max {
            let excess = queue.len() - self.max;
            queue.drain(..excess);
        }
        self.sample_rate * rate_adjustment(queue.len(), self.target)
    }
}

impl Audio {
    /// Drops the queued samples (after loading a save state, so the old
    /// moment does not play on); the underrun fade covers the gap.
    pub fn clear(&self) {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}

fn latency_samples(latency: Duration, rate: f64) -> usize {
    (latency.as_secs_f64() * rate) as usize
}

/// Factor for the APU output rate: above 1 (more samples per emulated
/// second) when the queue is below `target`, below 1 when above it,
/// proportional to the relative error and clamped to
/// [`MAX_RATE_ADJUST`].
pub fn rate_adjustment(queued: usize, target: usize) -> f64 {
    if target == 0 {
        return 1.0;
    }
    let error = (target as f64 - queued as f64) / target as f64;
    1.0 + MAX_RATE_ADJUST * error.clamp(-1.0, 1.0)
}

/// Pops up to `out.len()` samples from `queue`; on underrun holds the
/// last sample and lets it decay toward 0 (no click).
fn fill_mono(queue: &mut VecDeque<f32>, out: &mut [f32], last: &mut f32) {
    for sample in out {
        *last = match queue.pop_front() {
            Some(s) => s.clamp(-1.0, 1.0),
            None => *last * UNDERRUN_DECAY,
        };
        *sample = *last;
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    (queue, started): (&Queue, &Arc<AtomicBool>),
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels.max(1));
    let queue = Arc::clone(queue);
    let started = Arc::clone(started);
    let mut last = 0.0;
    let mut mono = Vec::new();
    let reported = AtomicBool::new(false);
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            started.store(true, Ordering::Relaxed);
            mono.resize(data.len() / channels, 0.0);
            {
                let mut queue = queue.lock().unwrap_or_else(PoisonError::into_inner);
                fill_mono(&mut queue, &mut mono, &mut last);
            }
            for (frame, &sample) in data.chunks_mut(channels).zip(&mono) {
                frame.fill(T::from_sample(sample));
            }
        },
        move |e| {
            if !reported.swap(true, Ordering::Relaxed) {
                eprintln!("warning: audio stream error: {e}");
            }
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_adjustment_steers_toward_target() {
        assert_eq!(rate_adjustment(1000, 1000), 1.0);
        assert!(rate_adjustment(500, 1000) > 1.0);
        assert!(rate_adjustment(1500, 1000) < 1.0);
        assert_eq!(rate_adjustment(0, 1000), 1.0 + MAX_RATE_ADJUST);
        assert_eq!(rate_adjustment(100_000, 1000), 1.0 - MAX_RATE_ADJUST);
        assert_eq!(rate_adjustment(5, 0), 1.0);
    }

    #[test]
    fn underrun_holds_and_decays_last_sample() {
        let mut queue = VecDeque::from([0.5, 2.0]);
        let mut out = [0.0; 4];
        let mut last = 0.0;
        fill_mono(&mut queue, &mut out, &mut last);
        assert_eq!(out[..2], [0.5, 1.0]);
        assert!(out[2] < 1.0 && out[2] > 0.9);
        assert!(out[3] < out[2]);
        assert!(queue.is_empty());
    }

    #[test]
    fn latency_in_samples() {
        assert_eq!(latency_samples(Duration::from_millis(60), 48_000.0), 2880);
    }
}
