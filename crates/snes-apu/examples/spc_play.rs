//! Renders an `.spc` file to a 16-bit stereo 32 kHz WAV file (the raw
//! S-DSP output, no resampling).
//!
//! ```sh
//! cargo run --release -p snes-apu --example spc_play -- song.spc out.wav [seconds]
//! ```

use std::process::ExitCode;

use snes_apu::{CYCLES_PER_SAMPLE, SnesApu};

const RATE: u32 = 32_000;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 || args.len() > 4 {
        eprintln!("usage: spc_play <file.spc> <out.wav> [seconds (default 30)]");
        return ExitCode::FAILURE;
    }
    match run(&args[1], &args[2], args.get(3).map(String::as_str)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(spc_path: &str, wav_path: &str, seconds: Option<&str>) -> Result<(), String> {
    let seconds: f64 = match seconds {
        Some(s) => s
            .parse()
            .ok()
            .filter(|s: &f64| s.is_finite() && *s > 0.0 && *s <= 3600.0)
            .ok_or_else(|| format!("bad seconds value {s:?}"))?,
        None => 30.0,
    };
    let data = std::fs::read(spc_path).map_err(|e| format!("{spc_path}: {e}"))?;
    let mut sys = SnesApu::new();
    sys.load_spc(&data)
        .map_err(|e| format!("{spc_path}: {e}"))?;
    sys.set_sample_rate(0.0);
    sys.apu_mut().set_raw_capture(true);

    let total_frames = (seconds * f64::from(RATE)) as usize;
    let mut frames = Vec::with_capacity(total_frames);
    while frames.len() < total_frames {
        sys.run(u64::from(CYCLES_PER_SAMPLE) * 4096);
        sys.apu_mut().take_raw_samples(&mut frames);
    }
    frames.truncate(total_frames);

    let mut wav = wav_header(frames.len());
    for [l, r] in &frames {
        wav.extend_from_slice(&l.to_le_bytes());
        wav.extend_from_slice(&r.to_le_bytes());
    }
    std::fs::write(wav_path, wav).map_err(|e| format!("{wav_path}: {e}"))?;
    let peak = frames
        .iter()
        .flatten()
        .map(|s| s.unsigned_abs())
        .max()
        .unwrap_or(0);
    println!(
        "wrote {wav_path}: {} frames ({seconds} s at {RATE} Hz), peak {peak}",
        frames.len()
    );
    Ok(())
}

/// 44-byte RIFF/WAVE header for 16-bit PCM stereo at [`RATE`].
fn wav_header(frames: usize) -> Vec<u8> {
    let channels: u16 = 2;
    let bits: u16 = 16;
    let block_align = channels * bits / 8;
    let data_len = (frames * usize::from(block_align)) as u32;
    let mut h = Vec::with_capacity(44);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&(36 + data_len).to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&16u32.to_le_bytes());
    h.extend_from_slice(&1u16.to_le_bytes()); // PCM
    h.extend_from_slice(&channels.to_le_bytes());
    h.extend_from_slice(&RATE.to_le_bytes());
    h.extend_from_slice(&(RATE * u32::from(block_align)).to_le_bytes());
    h.extend_from_slice(&block_align.to_le_bytes());
    h.extend_from_slice(&bits.to_le_bytes());
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data_len.to_le_bytes());
    h
}
