//! Windowed NES frontend:
//! `nes [--mute] [--input-config <path>] [--print-controls] <rom.nes>`.
//!
//! Shows the 256x240 picture scaled 3x and runs the console at the NTSC
//! frame rate (about 60.1 Hz), paced by wall-clock time independently of
//! the window refresh rate. Both controllers can be driven by the keyboard
//! (remappable) and by gamepads, see [`input`]. Sound
//! goes to the default output device through `cpal` (see [`audio`] for how
//! it stays in sync); without a device it prints one warning and runs
//! silently. Only the mappers listed by `nes_core::SUPPORTED_MAPPERS` are
//! supported; other cartridges are rejected with an error message.

mod audio;
mod input;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use minifb::{Key, Window, WindowOptions};
use nes_core::{NES_PALETTE, Nes, SCREEN_HEIGHT, SCREEN_WIDTH};

/// Integer scale factor (minifb has no 3x scale mode, so the frontend
/// scales the buffer itself).
const SCALE: usize = 3;
const WINDOW_WIDTH: usize = SCREEN_WIDTH * SCALE;
const WINDOW_HEIGHT: usize = SCREEN_HEIGHT * SCALE;
/// NTSC: 39375000 / 655171 Hz, from the 21.477 MHz master clock.
const FRAME_RATE: f64 = 39_375_000.0 / 655_171.0;
/// Upper bound on emulated time per window update, so a stalled window
/// (dragging, suspend) does not cause a burst of catch-up frames.
const MAX_FRAME_TIME: Duration = Duration::from_millis(100);

fn usage() -> String {
    "usage: nes [--mute] [--input-config <path>] [--print-controls] <rom.nes>\n\
     --mute: no sound (does not open an audio device)\n\
     --input-config <path>: keyboard mapping file (default:\n  \
     $XDG_CONFIG_HOME/8bit-emulator/nes-input.conf if it exists)\n\
     --print-controls: print the effective controls and exit\n\
     Esc = quit; see --print-controls for the keys and gamepad mapping"
        .to_string()
}

/// Command line options.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    rom: Option<String>,
    mute: bool,
    input_config: Option<String>,
    print_controls: bool,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Options, String> {
    let mut opts = Options::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Err(usage()),
            "--mute" => opts.mute = true,
            "--print-controls" => opts.print_controls = true,
            "--input-config" => {
                opts.input_config = Some(
                    args.next()
                        .ok_or_else(|| format!("--input-config needs a path\n{}", usage()))?,
                );
            }
            _ if opts.rom.is_none() && !arg.starts_with('-') => opts.rom = Some(arg),
            _ => return Err(format!("unexpected argument: {arg}\n{}", usage())),
        }
    }
    if opts.rom.is_none() && !opts.print_controls {
        return Err(usage());
    }
    Ok(opts)
}

/// Converts palette indices to `0x00RRGGBB` and scales by [`SCALE`] with
/// nearest-neighbor sampling into `out` (`WINDOW_WIDTH` x `WINDOW_HEIGHT`).
fn scale_frame(frame: &[u8], out: &mut [u32]) {
    for y in 0..SCREEN_HEIGHT {
        let row = &frame[y * SCREEN_WIDTH..(y + 1) * SCREEN_WIDTH];
        let start = y * SCALE * WINDOW_WIDTH;
        let line = &mut out[start..start + WINDOW_WIDTH];
        for (x, &index) in row.iter().enumerate() {
            let rgb = NES_PALETTE[usize::from(index & 0x3F)];
            line[x * SCALE..(x + 1) * SCALE].fill(rgb);
        }
        for copy in 1..SCALE {
            out.copy_within(start..start + WINDOW_WIDTH, start + copy * WINDOW_WIDTH);
        }
    }
}

fn run() -> Result<(), String> {
    let opts = parse_args(std::env::args().skip(1))?;
    let controls = input::load_controls(opts.input_config.as_deref())?;
    if opts.print_controls {
        println!("{}", controls.describe());
        return Ok(());
    }
    let Some(path) = opts.rom else {
        return Err(usage());
    };
    let mute = opts.mute;
    let rom = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut nes = Nes::from_ines(&rom).map_err(|e| format!("cannot load {path}: {e}"))?;

    let name = std::path::Path::new(&path)
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let mut window = Window::new(
        &format!("nes - {name}"),
        WINDOW_WIDTH,
        WINDOW_HEIGHT,
        WindowOptions::default(),
    )
    .map_err(|e| format!("cannot open window: {e}"))?;
    println!("{}", controls.describe());
    let mut pads = input::Gamepads::new();
    // Caps the update loop; emulation speed comes from the time budget.
    window.set_target_fps(60);

    let audio = if mute {
        None
    } else {
        match audio::Audio::open() {
            Ok(audio) => Some(audio),
            Err(e) => {
                eprintln!("warning: no audio output ({e}); running silently");
                None
            }
        }
    };
    // Without an audio device, skip mixing and resampling altogether.
    nes.set_audio_sample_rate(audio.as_ref().map_or(0.0, audio::Audio::sample_rate));
    let mut samples = Vec::new();

    let mut buffer = vec![0u32; WINDOW_WIDTH * WINDOW_HEIGHT];
    let frame_period = 1.0 / FRAME_RATE;
    let mut time_budget = 0.0;
    let mut last = Instant::now();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        pads.poll();
        for port in 0..2 {
            let keys = controls.keyboard_mask(port, |key| window.is_key_down(key));
            nes.set_buttons(port, keys | pads.mask(port));
        }

        let now = Instant::now();
        time_budget += (now - last).min(MAX_FRAME_TIME).as_secs_f64();
        last = now;
        while time_budget >= frame_period {
            time_budget -= frame_period;
            nes.run_frame()
                .map_err(|e| format!("emulation stopped: {e}"))?;
        }
        if let Some(audio) = &audio {
            nes.take_audio(&mut samples);
            nes.set_audio_sample_rate(audio.push(&samples));
            samples.clear();
        }

        scale_frame(nes.frame_buffer(), &mut buffer);
        window
            .update_with_buffer(&buffer, WINDOW_WIDTH, WINDOW_HEIGHT)
            .map_err(|e| format!("cannot update window: {e}"))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flags_and_rom() {
        let args = |a: &[&str]| parse_args(a.iter().map(|s| s.to_string()));
        let rom = |mute| Options {
            rom: Some("game.nes".into()),
            mute,
            ..Options::default()
        };
        assert_eq!(args(&["game.nes"]), Ok(rom(false)));
        assert_eq!(args(&["--mute", "game.nes"]), Ok(rom(true)));
        assert_eq!(args(&["game.nes", "--mute"]), Ok(rom(true)));
        assert!(args(&[]).is_err());
        assert!(args(&["--loud", "game.nes"]).is_err());
        assert!(args(&["a.nes", "b.nes"]).is_err());
        let o = args(&["--input-config", "k.conf", "game.nes"]).unwrap();
        assert_eq!(o.input_config.as_deref(), Some("k.conf"));
        assert!(args(&["game.nes", "--input-config"]).is_err());
        let o = args(&["--print-controls"]).unwrap();
        assert!(o.print_controls && o.rom.is_none());
    }

    #[test]
    fn scale_frame_replicates_pixels() {
        let mut frame = vec![0x0Fu8; SCREEN_WIDTH * SCREEN_HEIGHT];
        frame[0] = 0x30;
        frame[SCREEN_WIDTH * SCREEN_HEIGHT - 1] = 0x16;
        let mut out = vec![0u32; WINDOW_WIDTH * WINDOW_HEIGHT];
        scale_frame(&frame, &mut out);
        for y in 0..SCALE {
            for x in 0..SCALE {
                assert_eq!(out[y * WINDOW_WIDTH + x], NES_PALETTE[0x30]);
                let (bx, by) = (WINDOW_WIDTH - 1 - x, WINDOW_HEIGHT - 1 - y);
                assert_eq!(out[by * WINDOW_WIDTH + bx], NES_PALETTE[0x16]);
            }
        }
        assert_eq!(out[SCALE], NES_PALETTE[0x0F]);
        assert_eq!(out[SCALE * WINDOW_WIDTH], NES_PALETTE[0x0F]);
    }
}
