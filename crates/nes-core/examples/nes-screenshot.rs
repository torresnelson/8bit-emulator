//! Renders a ROM headlessly and saves the last frame as a PPM image.
//!
//! ```sh
//! cargo run --release -p nes-core --example nes-screenshot -- <rom.nes> <frames> <out.ppm> [hold]
//! ```
//!
//! Runs `<frames>` frames from power-on and writes the final frame. The
//! optional `hold` argument is `<button>@<first>-<last>` (for example
//! `start@60-65`) and holds a controller 1 button (`a`, `b`, `select`,
//! `start`, `up`, `down`, `left`, `right`) during that frame range. It
//! also prints a hash of the frame buffer, handy for recording golden
//! values in tests.

use std::process::ExitCode;
use std::{env, fs};

use nes_core::{NES_PALETTE, Nes, SCREEN_HEIGHT, SCREEN_WIDTH, buttons};

fn parse_hold(spec: &str) -> Result<(u8, u64, u64), String> {
    let bad = || format!("bad hold spec {spec:?}, expected <button>@<first>-<last>");
    let (name, range) = spec.split_once('@').ok_or_else(bad)?;
    let (first, last) = range.split_once('-').ok_or_else(bad)?;
    let button = match name {
        "a" => buttons::A,
        "b" => buttons::B,
        "select" => buttons::SELECT,
        "start" => buttons::START,
        "up" => buttons::UP,
        "down" => buttons::DOWN,
        "left" => buttons::LEFT,
        "right" => buttons::RIGHT,
        _ => return Err(bad()),
    };
    Ok((
        button,
        first.parse().map_err(|_| bad())?,
        last.parse().map_err(|_| bad())?,
    ))
}

/// FNV-1a over the frame buffer.
fn fnv1a(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
    })
}

fn run(args: &[String]) -> Result<(), String> {
    let [rom, frames, out, rest @ ..] = args else {
        return Err("usage: screenshot <rom.nes> <frames> <out.ppm> [hold]".into());
    };
    let frames: u64 = frames
        .parse()
        .map_err(|_| format!("bad frame count {frames}"))?;
    let hold = rest.first().map(|s| parse_hold(s)).transpose()?;
    let data = fs::read(rom).map_err(|e| format!("cannot read {rom}: {e}"))?;
    let mut nes = Nes::from_ines(&data).map_err(|e| format!("cannot load {rom}: {e}"))?;

    for frame in 0..frames {
        let pressed = match hold {
            Some((button, first, last)) if (first..=last).contains(&frame) => button,
            _ => 0,
        };
        nes.set_buttons(0, pressed);
        nes.run_frame()
            .map_err(|e| format!("emulation stopped in frame {frame}: {e}"))?;
    }

    let mut ppm = format!("P6\n{SCREEN_WIDTH} {SCREEN_HEIGHT}\n255\n").into_bytes();
    for &index in nes.frame_buffer() {
        let rgb = NES_PALETTE[usize::from(index & 0x3F)];
        ppm.extend_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]);
    }
    fs::write(out, ppm).map_err(|e| format!("cannot write {out}: {e}"))?;
    println!(
        "{frames} frames, frame buffer hash {:016x}, wrote {out}",
        fnv1a(nes.frame_buffer())
    );
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}
