//! Renders a Game Boy ROM headlessly and saves the last frame as a PNG.
//!
//! ```sh
//! cargo run --release -p gb-core --example gb-screenshot -- <rom.gb> <frames> <out.png> [grey]
//! ```
//!
//! Runs `<frames>` frames from power-on and writes the final frame
//! (uncompressed RGB PNG). With `grey`, DMG games use the plain grey
//! shades `$FF/$AA/$55/$00` (the dmg-acid2 reference colors) instead of
//! the default green ones. Also prints the serial output, if any.

#[path = "../tests/common/mod.rs"]
mod common;

use std::process::ExitCode;
use std::{env, fs};

use gb_core::{DMG_GREY, GameBoy};

fn run(args: &[String]) -> Result<(), String> {
    let [rom, frames, out, rest @ ..] = args else {
        return Err("usage: screenshot <rom.gb> <frames> <out.png> [grey]".into());
    };
    let frames: u64 = frames
        .parse()
        .map_err(|_| format!("bad frame count {frames}"))?;
    let data = fs::read(rom).map_err(|e| format!("cannot read {rom}: {e}"))?;
    let mut gb = GameBoy::new(&data).map_err(|e| format!("cannot load {rom}: {e}"))?;
    if rest.first().is_some_and(|a| a == "grey") {
        gb.bus.ppu.set_dmg_shades(DMG_GREY);
    }
    for frame in 0..frames {
        gb.run_frame()
            .map_err(|e| format!("emulation stopped in frame {frame}: {e}"))?;
    }
    let png = common::encode_png(GameBoy::WIDTH, GameBoy::HEIGHT, gb.framebuffer());
    fs::write(out, png).map_err(|e| format!("cannot write {out}: {e}"))?;
    let serial = String::from_utf8_lossy(gb.serial_output());
    if !serial.is_empty() {
        println!("serial: {}", serial.trim());
    }
    println!("{:?}, {frames} frames, wrote {out}", gb.model());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
