//! Windowed CHIP-8 frontend: `chip8 <rom> [--superchip] [--ips N]`.
//!
//! Emulation speed is driven by wall-clock time: instructions run at
//! `--ips` per second (default 700) and timers tick at 60 Hz, independent
//! of the window refresh rate. There is no audio output; while the sound
//! timer is active the window title shows "BEEP".

use std::process::ExitCode;
use std::time::{Duration, Instant};

use chip8_core::{Chip8, DISPLAY_HEIGHT, DISPLAY_WIDTH, Quirks};
use minifb::{Key, Scale, Window, WindowOptions};

const DEFAULT_IPS: u32 = 700;
const TIMER_HZ: f64 = 60.0;
const TIMER_PERIOD: f64 = 1.0 / TIMER_HZ;
/// Upper bound on emulated time per frame, so a stalled window (dragging,
/// suspend) does not cause a burst of catch-up work.
const MAX_FRAME_TIME: Duration = Duration::from_millis(100);
const TITLE: &str = "chip8";
const COLOR_ON: u32 = 0x00E0_E0E0;
const COLOR_OFF: u32 = 0x0010_1010;

/// Host keys for CHIP-8 keys 0x0-0xF, using the usual layout:
///
/// ```text
/// 1 2 3 C      1 2 3 4
/// 4 5 6 D  <=  Q W E R
/// 7 8 9 E      A S D F
/// A 0 B F      Z X C V
/// ```
const KEYMAP: [Key; 16] = [
    Key::X,    // 0
    Key::Key1, // 1
    Key::Key2, // 2
    Key::Key3, // 3
    Key::Q,    // 4
    Key::W,    // 5
    Key::E,    // 6
    Key::A,    // 7
    Key::S,    // 8
    Key::D,    // 9
    Key::Z,    // A
    Key::C,    // B
    Key::Key4, // C
    Key::R,    // D
    Key::F,    // E
    Key::V,    // F
];

struct Args {
    rom: String,
    quirks: Quirks,
    ips: u32,
}

fn usage() -> String {
    "usage: chip8 <rom> [--superchip] [--ips N]".to_string()
}

fn parse_args() -> Result<Args, String> {
    let mut rom = None;
    let mut quirks = Quirks::default();
    let mut ips = DEFAULT_IPS;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--superchip" => quirks = Quirks::superchip(),
            "--ips" => {
                let value = args.next().ok_or_else(usage)?;
                ips = value
                    .parse()
                    .ok()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| format!("invalid --ips value: {value}"))?;
            }
            "-h" | "--help" => return Err(usage()),
            _ if rom.is_none() && !arg.starts_with("--") => rom = Some(arg),
            _ => return Err(format!("unexpected argument: {arg}\n{}", usage())),
        }
    }
    Ok(Args {
        rom: rom.ok_or_else(usage)?,
        quirks,
        ips,
    })
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let rom = std::fs::read(&args.rom).map_err(|e| format!("cannot read {}: {e}", args.rom))?;

    let mut chip8 = Chip8::with_quirks(args.quirks);
    chip8.load_rom(&rom).map_err(|e| e.to_string())?;
    // Seed CXNN from the clock so games differ between runs.
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() ^ d.as_secs() as u32)
        .unwrap_or(0);
    chip8.seed_rng(seed);

    let mut window = Window::new(
        TITLE,
        DISPLAY_WIDTH,
        DISPLAY_HEIGHT,
        WindowOptions {
            scale: Scale::X16,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| format!("cannot open window: {e}"))?;
    window.set_target_fps(60);

    let mut buffer = vec![COLOR_OFF; DISPLAY_WIDTH * DISPLAY_HEIGHT];
    let steps_per_tick = f64::from(args.ips) / TIMER_HZ;
    let mut steps_budget = 0.0;
    let mut time_budget = 0.0;
    let mut beeping = false;
    let mut last = Instant::now();

    while window.is_open() && !window.is_key_down(Key::Escape) {
        for (key, host) in KEYMAP.iter().enumerate() {
            chip8.set_key(key as u8, window.is_key_down(*host));
        }

        let now = Instant::now();
        let elapsed = (now - last).min(MAX_FRAME_TIME).as_secs_f64();
        last = now;
        time_budget += elapsed;

        // Emulate in 60 Hz slices: run one slice worth of instructions,
        // then tick the timers (which also ends the display-wait vblank).
        while time_budget >= TIMER_PERIOD {
            time_budget -= TIMER_PERIOD;
            steps_budget += steps_per_tick;
            while steps_budget >= 1.0 {
                steps_budget -= 1.0;
                chip8
                    .step()
                    .map_err(|e| format!("emulation stopped: {e}"))?;
            }
            chip8.tick_timers();
        }

        if chip8.sound_active() != beeping {
            beeping = chip8.sound_active();
            window.set_title(if beeping { "chip8 - BEEP" } else { TITLE });
        }

        for (dst, &lit) in buffer.iter_mut().zip(chip8.display().iter()) {
            *dst = if lit { COLOR_ON } else { COLOR_OFF };
        }
        window
            .update_with_buffer(&buffer, DISPLAY_WIDTH, DISPLAY_HEIGHT)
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
