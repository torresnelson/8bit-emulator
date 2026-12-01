//! Runs a SNES ROM headlessly and saves the last frame as a PNG.
//!
//! ```sh
//! cargo run --release -p snes-core --example snes-screenshot -- <rom.sfc> <out.png> [frames] [hold]
//! ```
//!
//! Runs `frames` frames (default 60) from power-on and writes the final
//! frame (uncompressed PNG, no extra crates). The optional `hold`
//! argument is `<button>@<first>-<last>` (for example `start@60-65`)
//! and holds a pad 1 button (`a`, `b`, `x`, `y`, `l`, `r`, `select`,
//! `start`, `up`, `down`, `left`, `right`) during that frame range. It
//! also prints a hash of the frame, handy for golden values in tests.

use std::process::ExitCode;
use std::{env, fs};

use snes_core::{Snes, buttons};

fn parse_hold(spec: &str) -> Result<(u16, u64, u64), String> {
    let bad = || format!("bad hold spec {spec:?}, expected <button>@<first>-<last>");
    let (name, range) = spec.split_once('@').ok_or_else(bad)?;
    let (first, last) = range.split_once('-').ok_or_else(bad)?;
    let button = match name {
        "a" => buttons::A,
        "b" => buttons::B,
        "x" => buttons::X,
        "y" => buttons::Y,
        "l" => buttons::L,
        "r" => buttons::R,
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

/// FNV-1a over the frame.
fn fnv1a(pixels: &[u32]) -> u64 {
    pixels
        .iter()
        .flat_map(|p| p.to_le_bytes())
        .fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01B3)
        })
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + u32::from(x)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Encodes `0x00RRGGBB` pixels as an 8-bit RGB PNG (stored deflate).
fn encode_png(width: usize, height: usize, pixels: &[u32]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(height * (1 + 3 * width));
    for row in pixels.chunks(width).take(height) {
        raw.push(0);
        for &p in row {
            raw.extend_from_slice(&[(p >> 16) as u8, (p >> 8) as u8, p as u8]);
        }
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65535).peekable();
    while let Some(block) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none()));
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(width as u32).to_be_bytes());
    ihdr.extend_from_slice(&(height as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

fn run(args: &[String]) -> Result<(), String> {
    let [rom, out, rest @ ..] = args else {
        return Err("usage: screenshot <rom.sfc> <out.png> [frames] [hold]".into());
    };
    let frames: u64 = match rest.first() {
        Some(f) => f.parse().map_err(|_| format!("bad frame count {f}"))?,
        None => 60,
    };
    let hold = rest.get(1).map(|s| parse_hold(s)).transpose()?;
    let data = fs::read(rom).map_err(|e| format!("cannot read {rom}: {e}"))?;
    let mut snes = Snes::new(&data).map_err(|e| format!("cannot load {rom}: {e}"))?;

    for frame in 0..frames {
        let pressed = match hold {
            Some((button, first, last)) if (first..=last).contains(&frame) => button,
            _ => 0,
        };
        snes.set_buttons(0, pressed);
        snes.run_frame();
    }

    let (w, h) = (snes.width(), snes.height());
    fs::write(out, encode_png(w, h, snes.framebuffer()))
        .map_err(|e| format!("cannot write {out}: {e}"))?;
    println!(
        "{frames} frames, {w}x{h}, frame hash {:016x}, wrote {out}",
        fnv1a(snes.framebuffer())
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
