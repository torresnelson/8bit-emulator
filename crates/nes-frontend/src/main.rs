//! Windowed emulator frontend:
//! `nes [--mute] [--input-config <path>] [--bios <path>] [--gb-palette <name>]
//! [--nes-cpu early|late] [--print-controls] <rom>`.
//!
//! The ROM file extension picks the machine (see [`system`]): `.gb` and
//! `.gbc` run the Game Boy (DMG or CGB from the cartridge header; a
//! DMG-only cartridge runs on a Game Boy Color with `--gb-palette`, see
//! [`system::GbPalette`]; `--nes-cpu` picks the NES CPU revision, see
//! [`nes_cpu_for`]), `.sfc`
//! and `.smc` the SNES, `.gba` the Game Boy Advance (with an optional
//! BIOS image, `--bios`), anything else the NES. The window follows the
//! machine's picture size (NES 256x240, Game Boy 160x144, SNES 256x224,
//! Game Boy Advance 240x160),
//! scaled by an integer factor to about [`TARGET_HEIGHT`] pixels; SNES
//! hi-res and interlaced frames (512 wide, 448 lines) are squeezed into
//! that window at the base aspect (see [`system::display_size`]), and the
//! machine runs at its own frame rate (NTSC NES about 60.1 Hz), paced by
//! wall-clock time independently of the window refresh rate. Both
//! controllers can be driven by the keyboard (remappable) and by
//! gamepads, see [`input`]. `F2` saves the machine state to the
//! selected slot next to the ROM, `F4` loads it back and `F3` opens the
//! slot selector over the paused game (see [`state`] and
//! [`slot_menu`]). A cartridge's battery save (GBA, Game Boy) is read from
//! `<rom>.sav` at start and written back when the game changes it, with
//! the Game Boy MBC3 clock appended (see [`battery`]). Sound goes to the default output device
//! through `cpal` (see [`audio`] for how it stays in sync); without a
//! device it prints one warning and runs silently. Only the mappers listed
//! by `nes_core::SUPPORTED_MAPPERS` are supported; other cartridges are
//! rejected with an error message.

mod audio;
mod battery;
mod input;
mod slot_menu;
mod state;
mod system;

use std::process::ExitCode;
use std::time::{Duration, Instant};

use minifb::{Key, KeyRepeat, Window, WindowOptions};
use nes_core::CpuRevision;

/// Window height the integer scale aims for: 3x for the NES and SNES,
/// 4x for the Game Boy Advance, 5x for the Game Boy (minifb has no free scale mode, so the frontend
/// scales the buffer itself).
const TARGET_HEIGHT: usize = 720;
/// Upper bound on emulated time per window update, so a stalled window
/// (dragging, suspend) does not cause a burst of catch-up frames.
const MAX_FRAME_TIME: Duration = Duration::from_millis(100);
/// How long a status line (state saved, load failed) stays in the window
/// title; it is also printed to the terminal.
const STATUS_TIME: Duration = Duration::from_secs(3);

fn usage() -> String {
    "usage: nes [--mute] [--input-config <path>] [--bios <path>] [--gb-palette <name>]\n  \
     [--nes-cpu early|late] [--print-controls] <rom>\n\
     <rom>: a .nes, .gb, .gbc, .sfc, .smc or .gba file\n\
     --mute: no sound (does not open an audio device)\n\
     --bios <path>: 16 KiB Game Boy Advance BIOS image to boot through\n  \
     (default: none, BIOS calls are emulated)\n\
     --gb-palette <name>: how original (DMG-only) Game Boy games run:\n  \
     dmg (default, green), cgb (Game Boy Color with the boot ROM's palette\n  \
     for the title), or cgb-<dir>[-a|-b] for the palette of a button combo\n  \
     held at power-on (dir: up, down, left, right); Color games ignore it;\n  \
     also `gb.palette = <name>` in the input config; takes effect at start\n\
     --nes-cpu early|late: NES CPU revision (NES games only): early (default;\n  \
     letterless, RP2A03E, RP2A03G before 1990) or late (RP2A03G 1990 or later,\n  \
     RP2A03H: a 1-byte DMC sample can play twice); also `nes.cpu = late`\n  \
     in the input config; kept across reset and state loads\n\
     --input-config <path>: keyboard mapping file (default:\n  \
     $XDG_CONFIG_HOME/retrobox/nes-input.conf if it exists,\n  \
     else the same file in the old 8bit-emulator directory)\n\
     --print-controls: print the effective controls and exit\n\
     F2 = save state to the selected slot (slot 1: <rom>.state next to\n  \
     the ROM, slot N: <rom>.N.state), F3 = save slot menu, F4 = load state,\n\
     F5 = reset, Esc = quit; see --print-controls for the keys and gamepad mapping\n\
     battery saves (GB, GBC, GBA) are kept in <rom>.sav next to the ROM,\n  \
     with the MBC3 clock as an RTC footer"
        .to_string()
}

/// Command line options.
#[derive(Debug, Default, PartialEq, Eq)]
struct Options {
    rom: Option<String>,
    mute: bool,
    input_config: Option<String>,
    bios: Option<String>,
    gb_palette: Option<system::GbPalette>,
    nes_cpu: Option<CpuRevision>,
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
            "--bios" => {
                opts.bios = Some(
                    args.next()
                        .ok_or_else(|| format!("--bios needs a path\n{}", usage()))?,
                );
            }
            "--gb-palette" => {
                let name = args
                    .next()
                    .ok_or_else(|| format!("--gb-palette needs a name\n{}", usage()))?;
                opts.gb_palette = Some(system::GbPalette::parse(&name)?);
            }
            "--nes-cpu" => {
                let name = args
                    .next()
                    .ok_or_else(|| format!("--nes-cpu needs early or late\n{}", usage()))?;
                opts.nes_cpu = Some(system::parse_nes_cpu(&name)?);
            }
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

/// The NES CPU revision to run a `kind` game with: the command line's
/// (`cli`) wins over the config file's (`config`), else the core's
/// default. `--nes-cpu` with a game of another machine is an error, like
/// `--bios` outside the GBA; the config file serves every machine, so
/// its `nes.cpu` is ignored there.
fn nes_cpu_for(
    kind: system::Kind,
    cli: Option<CpuRevision>,
    config: Option<CpuRevision>,
) -> Result<CpuRevision, String> {
    match (kind, cli) {
        (system::Kind::Nes, _) => Ok(cli.or(config).unwrap_or_default()),
        (_, Some(_)) => Err("--nes-cpu is only used by NES (.nes) games".to_string()),
        (_, None) => Ok(CpuRevision::default()),
    }
}

/// Integer scale that brings a picture `height` pixels tall close to
/// [`TARGET_HEIGHT`] without exceeding it (at least 1).
fn window_scale(height: usize) -> usize {
    (TARGET_HEIGHT / height.max(1)).max(1)
}

/// Scales a `width`-pixel-wide frame with nearest-neighbor sampling into
/// `out`, `out_width` x `out_height` pixels. Integer ratios replicate
/// pixels evenly (3x for 256 -> 768); a SNES hi-res or interlaced frame
/// (512 wide or 448 lines) is squeezed into the same window, keeping the
/// base aspect.
fn scale_frame(frame: &[u32], width: usize, out: &mut [u32], out_width: usize) {
    let height = frame.len() / width;
    let out_height = out.len() / out_width;
    let columns: Vec<usize> = (0..out_width).map(|x| x * width / out_width).collect();
    let mut prev_row = usize::MAX;
    for y in 0..out_height {
        let src_row = y * height / out_height;
        let start = y * out_width;
        if src_row == prev_row {
            out.copy_within(start - out_width..start, start);
            continue;
        }
        prev_row = src_row;
        let row = &frame[src_row * width..(src_row + 1) * width];
        for (pixel, &x) in out[start..start + out_width].iter_mut().zip(&columns) {
            *pixel = row[x];
        }
    }
}

/// Title line of a save or load on `slot` (`slot 3 saved`, or the error
/// as is), printing the slot's path or the error to the terminal.
fn report(result: Result<&str, String>, slot: u8, path: &std::path::Path) -> String {
    match result {
        Ok(done) => {
            let line = state::done_status(slot, done);
            println!("{line}: {}", path.display());
            line
        }
        Err(e) => {
            eprintln!("{e}");
            e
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
    let bios = match &opts.bios {
        Some(bios) => Some(std::fs::read(bios).map_err(|e| format!("cannot read {bios}: {e}"))?),
        None => None,
    };
    // The command line wins over the config file.
    let gb_palette = opts.gb_palette.or(controls.gb_palette).unwrap_or_default();
    let nes_cpu = nes_cpu_for(kind, opts.nes_cpu, controls.nes_cpu)?;
    let mut machine = system::load_with_bios(kind, &rom, bios.as_deref(), gb_palette)
        .map_err(|e| format!("cannot load {path}: {e}"))?;
    if matches!(kind, system::Kind::GameBoy | system::Kind::GameBoyColor) {
        // A Color game shows as gbc whatever the setting says.
        println!(
            "game boy palette: {} ({})",
            gb_palette.label,
            machine.name()
        );
    }
    if kind == system::Kind::Nes {
        // Before the first frame; resets and state loads keep it.
        machine.set_nes_cpu(nes_cpu);
        let (name, chips) = system::nes_cpu_label(nes_cpu);
        println!("nes cpu: {name} ({chips})");
    }
    let rom_path = std::path::Path::new(&path);
    // The game reads its battery save when it boots: load it first.
    let mut saver = battery::Saver::new(battery::sav_path(rom_path));
    if battery::load(machine.as_mut(), saver.path(), battery::unix_now())? {
        println!("battery save loaded: {}", saver.path().display());
    } else if battery::has_save(machine.as_ref()) {
        println!("battery save: {} (new)", saver.path().display());
    }

    // The window follows the logical size, so it keeps its size when a
    // SNES game switches to hi-res or interlace mid-play.
    let (width, height) = machine.display_size();
    let scale = window_scale(height);
    let (window_width, window_height) = (width * scale, height * scale);
    let name = std::path::Path::new(&path)
        .file_name()
        .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
    let title = format!("{} - {name}", machine.name());
    let mut slot = state::FIRST_SLOT;
    let mut status_until: Option<Instant> = None;
    let mut window = Window::new(
        &title,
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

    // The open save slot menu; the game is paused while it is shown.
    let mut menu: Option<slot_menu::SlotMenu> = None;
    // Keys held when the menu closed (Enter is also Start): kept from the
    // game until released, so closing the menu does not press them.
    let mut held_from_menu: Vec<Key> = Vec::new();

    let outcome = loop {
        if !window.is_open() {
            break Ok(());
        }
        pads.poll();
        let mut status = None;
        if let Some(open) = &mut menu {
            for port in 0..2 {
                machine.set_buttons(port, 0);
            }
            let key = input::menu_key(|key| {
                let repeat = if matches!(key, Key::Up | Key::Down) {
                    KeyRepeat::Yes
                } else {
                    KeyRepeat::No
                };
                window.is_key_pressed(key, repeat)
            });
            let action = key.map_or(slot_menu::MenuAction::Stay, |key| open.key(key));
            let mut close = true;
            match action {
                slot_menu::MenuAction::Stay => close = false,
                slot_menu::MenuAction::Cancel => {}
                slot_menu::MenuAction::Select(chosen) => {
                    slot = chosen;
                    let exists = open.times[usize::from(slot) - 1].is_some();
                    let line = state::selected_status(slot, exists);
                    println!("{line}: {}", state::state_path(rom_path, slot).display());
                    status = Some(line);
                }
                slot_menu::MenuAction::Save(chosen) => {
                    slot = chosen;
                    let slot_path = state::state_path(rom_path, slot);
                    let saved = state::save(machine.as_ref(), &slot_path);
                    status = Some(report(saved.map(|()| "saved"), slot, &slot_path));
                    open.times = state::slot_times(rom_path);
                    close = false;
                }
                slot_menu::MenuAction::Load(chosen) => {
                    slot = chosen;
                    let slot_path = state::state_path(rom_path, slot);
                    let loaded = state::load(machine.as_mut(), &slot_path);
                    // A failed load keeps the menu open on the message.
                    close = loaded.is_ok();
                    status = Some(report(loaded.map(|()| "loaded"), slot, &slot_path));
                }
            }
            if close {
                menu = None;
                held_from_menu = window.get_keys();
            }
        } else {
            if window.is_key_pressed(Key::Escape, KeyRepeat::No) {
                break Ok(());
            }
            held_from_menu.retain(|&key| window.is_key_down(key));
            for port in 0..2 {
                let keys = controls.keyboard_mask(port, |key| {
                    window.is_key_down(key) && !held_from_menu.contains(&key)
                });
                machine.set_buttons(port, keys | pads.mask(port, face));
            }
            if window.is_key_pressed(input::RESET_KEY, KeyRepeat::No) {
                machine.reset();
            }
            // Each hotkey yields the title line; the terminal also gets
            // the slot's path (or the error).
            if window.is_key_pressed(input::SLOT_MENU_KEY, KeyRepeat::No) {
                menu = Some(slot_menu::SlotMenu::new(slot, state::slot_times(rom_path)));
                // Drop queued sound so the pause is silent at once.
                if let Some(audio) = &audio {
                    audio.clear();
                }
            } else if window.is_key_pressed(input::SAVE_STATE_KEY, KeyRepeat::No) {
                let slot_path = state::state_path(rom_path, slot);
                let saved = state::save(machine.as_ref(), &slot_path);
                status = Some(report(saved.map(|()| "saved"), slot, &slot_path));
            } else if window.is_key_pressed(input::LOAD_STATE_KEY, KeyRepeat::No) {
                let slot_path = state::state_path(rom_path, slot);
                let loaded = state::load(machine.as_mut(), &slot_path);
                if let (Ok(()), Some(audio)) = (&loaded, &audio) {
                    audio.clear();
                }
                status = Some(report(loaded.map(|()| "loaded"), slot, &slot_path));
            }
        }
        if let Err(e) = saver.flush(machine.as_mut(), false) {
            eprintln!("{e}");
            status = Some(format!("battery save failed: {e}"));
        }
        if let Some(line) = status {
            window.set_title(&format!("{title} - {line}"));
            status_until = Some(Instant::now() + STATUS_TIME);
        } else if status_until.is_some_and(|t| Instant::now() >= t) {
            window.set_title(&title);
            status_until = None;
        }

        let now = Instant::now();
        time_budget += (now - last).min(MAX_FRAME_TIME).as_secs_f64();
        last = now;
        if menu.is_some() {
            // Paused: no emulated time builds up behind the menu.
            time_budget = 0.0;
        }
        let mut stopped = None;
        while time_budget >= frame_period {
            time_budget -= frame_period;
            if let Err(e) = machine.run_frame() {
                stopped = Some(format!("emulation stopped: {e}"));
                break;
            }
        }
        if let Some(e) = stopped {
            break Err(e);
        }
        if let Some(audio) = &audio {
            machine.take_audio(&mut samples);
            machine.set_audio_sample_rate(audio.push(&samples));
            samples.clear();
        }

        // The picture size can change between frames (SNES overscan,
        // hi-res, interlace); it is scaled to the fixed window size.
        let (width, height) = machine.screen_size();
        frame.resize(width * height, 0);
        buffer.resize(window_width * window_height, 0);
        machine.frame_rgb(&mut frame);
        scale_frame(&frame, width, &mut buffer, window_width);
        if let Some(open) = &menu {
            // The paused picture stays underneath, dimmed.
            slot_menu::draw(&mut buffer, window_width, scale, open);
        }
        if let Err(e) = window.update_with_buffer(&buffer, window_width, window_height) {
            break Err(format!("cannot update window: {e}"));
        }
    };
    // Whatever ended the loop, keep what the game saved.
    match saver.flush(machine.as_mut(), true) {
        Ok(true) => println!("battery save written: {}", saver.path().display()),
        Ok(false) => {}
        Err(e) => eprintln!("{e}"),
    }
    outcome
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
        let o = args(&["--bios", "gba_bios.bin", "game.gba"]).unwrap();
        assert_eq!(o.bios.as_deref(), Some("gba_bios.bin"));
        assert_eq!(o.rom.as_deref(), Some("game.gba"));
        assert!(args(&["game.gba", "--bios"]).is_err());
        let o = args(&["--gb-palette", "cgb-up-a", "tetris.gb"]).unwrap();
        assert_eq!(o.gb_palette, system::GbPalette::parse("cgb-up-a").ok());
        assert_eq!(o.rom.as_deref(), Some("tetris.gb"));
        assert_eq!(args(&["tetris.gb"]).unwrap().gb_palette, None);
        assert!(args(&["tetris.gb", "--gb-palette"]).is_err());
        let err = args(&["--gb-palette", "sepia", "tetris.gb"]).unwrap_err();
        assert!(
            err.contains("sepia") && err.contains("cgb-right-b"),
            "{err}"
        );
        let o = args(&["--nes-cpu", "late", "game.nes"]).unwrap();
        assert_eq!(o.nes_cpu, Some(CpuRevision::LateGOrH));
        assert_eq!(o.rom.as_deref(), Some("game.nes"));
        let o = args(&["game.nes", "--nes-cpu", "Early"]).unwrap();
        assert_eq!(o.nes_cpu, Some(CpuRevision::EarlyG));
        assert_eq!(args(&["game.nes"]).unwrap().nes_cpu, None);
        assert!(args(&["game.nes", "--nes-cpu"]).is_err());
        let err = args(&["--nes-cpu", "h", "game.nes"]).unwrap_err();
        assert!(err.contains("`h`") && err.contains("early, late"), "{err}");
        let o = args(&["--print-controls"]).unwrap();
        assert!(o.print_controls && o.rom.is_none());
    }

    #[test]
    fn nes_cpu_flag_wins_and_is_nes_only() {
        use system::Kind;
        let (early, late) = (CpuRevision::EarlyG, CpuRevision::LateGOrH);
        assert_eq!(nes_cpu_for(Kind::Nes, None, None), Ok(early));
        assert_eq!(nes_cpu_for(Kind::Nes, None, Some(late)), Ok(late));
        assert_eq!(nes_cpu_for(Kind::Nes, Some(late), None), Ok(late));
        assert_eq!(nes_cpu_for(Kind::Nes, Some(early), Some(late)), Ok(early));
        // The shared config file's setting does not bother other games.
        assert_eq!(nes_cpu_for(Kind::Snes, None, Some(late)), Ok(early));
        for kind in [
            Kind::GameBoy,
            Kind::GameBoyColor,
            Kind::Snes,
            Kind::GameBoyAdvance,
        ] {
            let err = nes_cpu_for(kind, Some(late), None).unwrap_err();
            assert!(err.contains("--nes-cpu") && err.contains(".nes"), "{err}");
        }
    }

    #[test]
    fn window_follows_picture_size() {
        // NES 256x240 and SNES 256x224 at 3x, Game Boy Advance 240x160
        // at 4x, Game Boy 160x144 at 5x.
        assert_eq!(window_scale(240), 3);
        assert_eq!(window_scale(224), 3);
        assert_eq!(window_scale(160), 4);
        assert_eq!(window_scale(144), 5);
        assert_eq!(window_scale(1000), 1);
        assert_eq!(window_scale(0), TARGET_HEIGHT);
    }

    #[test]
    fn scale_frame_replicates_pixels() {
        for (width, height) in [(256, 240), (160, 144), (256, 224), (240, 160)] {
            let scale = window_scale(height);
            let (out_w, out_h) = (width * scale, height * scale);
            let mut frame = vec![0x0F0F0F; width * height];
            frame[0] = 0xFFFFFF;
            frame[width * height - 1] = 0xB53120;
            let mut out = vec![0u32; out_w * out_h];
            scale_frame(&frame, width, &mut out, out_w);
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

    #[test]
    fn hires_frames_fill_the_base_window() {
        // A 512x448 SNES frame in the 768x672 window of a 256x224 game:
        // every source column and line lands in the window, none is
        // dropped, and the corners stay in the corners.
        let (width, height) = (512, 448);
        let (out_w, out_h) = (768, 672);
        let frame: Vec<u32> = (0..width * height).map(|i| i as u32).collect();
        let mut out = vec![u32::MAX; out_w * out_h];
        scale_frame(&frame, width, &mut out, out_w);
        assert_eq!(out[0], 0);
        assert_eq!(out[out_w * out_h - 1], (width * height - 1) as u32);
        let mut seen = vec![false; width * height];
        for &p in &out {
            seen[p as usize] = true;
        }
        assert!(seen.iter().all(|&s| s), "every source pixel is shown");
    }
}
