//! Windowed emulator frontend:
//! `nes [--mute] [--input-config <path>] [--print-controls] <rom>`.
//!
//! The ROM file extension picks the machine (see [`system`]): `.gb` and
//! `.gbc` run the Game Boy (DMG or CGB from the cartridge header), `.sfc`
//! and `.smc` the SNES, anything else the NES. The window follows the
//! machine's picture size (NES 256x240, Game Boy 160x144, SNES 256x224),
//! scaled by an integer factor to about [`TARGET_HEIGHT`] pixels, and the
//! machine runs at its own frame rate (NTSC NES about 60.1 Hz), paced by
//! wall-clock time independently of the window refresh rate. Both
//! controllers can be driven by the keyboard (remappable) and by
//! gamepads, see [`input`]. Sound goes to the default output device
//! through `cpal` (see [`audio`] for how it stays in sync); without a
//! device it prints one warning and runs silently. Only the mappers listed
//! by `nes_core::SUPPORTED_MAPPERS` are supported; other cartridges are
//! rejected with an error message.

mod audio;
mod input;
mod system;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use minifb::{Key, KeyRepeat, Window, WindowOptions};

/// Window height the integer scale aims for: 3x for the NES and SNES,
/// 5x for the Game Boy (minifb has no free scale mode, so the frontend
/// scales the buffer itself).
const TARGET_HEIGHT: usize = 720;
/// Upper bound on emulated time per window update, so a stalled window
/// (dragging, suspend) does not cause a burst of catch-up frames.
const MAX_FRAME_TIME: Duration = Duration::from_millis(100);

fn usage() -> String {
    "usage: nes [--mute] [--input-config <path>] [--print-controls] <rom>\n\
     <rom>: a .nes, .gb, .gbc, .sfc or .smc file\n\
     --mute: no sound (does not open an audio device)\n\
     --input-config <path>: keyboard mapping file (default:\n  \
     $XDG_CONFIG_HOME/8bit-emulator/nes-input.conf if it exists)\n\
     --print-controls: print the effective controls and exit\n\
     F5 = reset, Esc = quit; see --print-controls for the keys and gamepad mapping"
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

/// Integer scale that brings a picture `height` pixels tall close to
/// [`TARGET_HEIGHT`] without exceeding it (at least 1).
fn window_scale(height: usize) -> usize {
    (TARGET_HEIGHT / height.max(1)).max(1)
}

/// Scales a `width`-pixel-wide frame by `scale` with nearest-neighbor
/// sampling into `out` (`width * scale` by `frame.len() / width * scale`).
fn scale_frame(frame: &[u32], width: usize, scale: usize, out: &mut [u32]) {
    let out_width = width * scale;
    for (y, row) in frame.chunks_exact(width).enumerate() {
        let start = y * scale * out_width;
        let line = &mut out[start..start + out_width];
        for (x, &rgb) in row.iter().enumerate() {
            line[x * scale..(x + 1) * scale].fill(rgb);
        }
        for copy in 1..scale {
            out.copy_within(start..start + out_width, start + copy * out_width);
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
    let kind = system::Kind::from_path(&path);
    let rom = std::fs::read(&path).map_err(|e| format!("cannot read {path}: {e}"))?;
    let mut machine = system::load(kind, &rom).map_err(|e| format!("cannot load {path}: {e}"))?;

    let (width, height) = machine.screen_size();
    let scale = window_scale(height);
    let (window_width, window_height) = (width * scale, height * scale);
    let name = std::path::Path::new(&path)
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let mut window = Window::new(
        &format!("{} - {name}", machine.name()),
        window_width,
        window_height,
        WindowOptions::default(),
    )
    .map_err(|e| format!("cannot open window: {e}"))?;
    println!("{}", controls.describe());
    let mut pads = input::Gamepads::new();
    let face = input::FaceLayout::for_buttons(machine.buttons());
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
    machine.set_audio_sample_rate(audio.as_ref().map_or(0.0, audio::Audio::sample_rate));
    let mut samples = Vec::new();

    let mut frame = Vec::new();
    let mut buffer = Vec::new();
    let frame_period = 1.0 / machine.frame_rate();
    let mut time_budget = 0.0;
    let mut last = Instant::now();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        pads.poll();
        for port in 0..2 {
            let keys = controls.keyboard_mask(port, |key| window.is_key_down(key));
            machine.set_buttons(port, keys | pads.mask(port, face));
        }
        if window.is_key_pressed(input::RESET_KEY, KeyRepeat::No) {
            machine.reset();
        }

        let now = Instant::now();
        time_budget += (now - last).min(MAX_FRAME_TIME).as_secs_f64();
        last = now;
        while time_budget >= frame_period {
            time_budget -= frame_period;
            machine
                .run_frame()
                .map_err(|e| format!("emulation stopped: {e}"))?;
        }
        if let Some(audio) = &audio {
            machine.take_audio(&mut samples);
            machine.set_audio_sample_rate(audio.push(&samples));
            samples.clear();
        }

        // The picture size can change between frames (SNES overscan);
        // minifb stretches a differently sized buffer to the window.
        let (width, height) = machine.screen_size();
        frame.resize(width * height, 0);
        buffer.resize(width * height * scale * scale, 0);
        machine.frame_rgb(&mut frame);
        scale_frame(&frame, width, scale, &mut buffer);
        window
            .update_with_buffer(&buffer, width * scale, height * scale)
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
    fn window_follows_picture_size() {
        // NES 256x240 and SNES 256x224 at 3x, Game Boy 160x144 at 5x.
        assert_eq!(window_scale(240), 3);
        assert_eq!(window_scale(224), 3);
        assert_eq!(window_scale(144), 5);
        assert_eq!(window_scale(1000), 1);
        assert_eq!(window_scale(0), TARGET_HEIGHT);
    }

    #[test]
    fn scale_frame_replicates_pixels() {
        for (width, height) in [(256, 240), (160, 144), (256, 224)] {
            let scale = window_scale(height);
            let (out_w, out_h) = (width * scale, height * scale);
            let mut frame = vec![0x0F0F0F; width * height];
            frame[0] = 0xFFFFFF;
            frame[width * height - 1] = 0xB53120;
            let mut out = vec![0u32; out_w * out_h];
            scale_frame(&frame, width, scale, &mut out);
            for y in 0..scale {
                for x in 0..scale {
                    assert_eq!(out[y * out_w + x], 0xFFFFFF);
                    let (bx, by) = (out_w - 1 - x, out_h - 1 - y);
                    assert_eq!(out[by * out_w + bx], 0xB53120);
                }
            }
            assert_eq!(out[scale], 0x0F0F0F);
            assert_eq!(out[scale * out_w], 0x0F0F0F);
        }
    }
}
