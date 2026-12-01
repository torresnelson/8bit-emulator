//! Smoke runs of real games from the gitignored `roms/gba/` folder
//! (this checkout, then the main checkout). Never commit the ROMs, their
//! frames or hashes of their output.
//!
//! Each game boots without a BIOS (HLE) and runs `GBA_GAME_FRAMES`
//! frames (default 1200), pressing Start and A now and then to get past
//! the title screens. The run fails on a CPU exception (undefined
//! instruction or abort), when VBlank interrupts stop, or when the last
//! frame is blank. Frames are written to `target/gba-shots/` (gitignored)
//! for a human to look at. Missing ROMs are skipped.
//!
//! `cargo test -p gba-core --release --test games -- --nocapture`

mod common;

use std::fs;

use gba_core::{Gba, SaveType, keypad};

fn frames() -> u64 {
    std::env::var("GBA_GAME_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1200)
}

/// Buttons held during frame `f`: Start for 5 frames every 2 seconds,
/// A for 5 frames in between, after a 6 second intro.
fn input(f: u64) -> u16 {
    if f < 360 {
        return 0;
    }
    match f % 120 {
        0..5 => keypad::START,
        60..65 => keypad::A,
        _ => 0,
    }
}

struct Report {
    irqs: u64,
    exceptions: u64,
    colors: usize,
    /// Largest audio sample magnitude over the run.
    audio_peak: f32,
}

fn run_game(file: &str, shots: &[u64]) -> Option<(Gba, Report)> {
    let Some(path) = common::find_rom(file) else {
        eprintln!("skipping {file}: not found under roms/gba");
        return None;
    };
    let data = fs::read(&path).expect("read ROM");
    let mut gba = Gba::new(&data).expect("load ROM");
    let total = frames();
    let (mut irqs, mut exceptions) = (0u64, 0u64);
    let mut audio = Vec::new();
    let mut audio_peak = 0f32;
    let start = std::time::Instant::now();
    let stem = file.trim_end_matches(".gba");
    for f in 0..total {
        gba.set_buttons(input(f));
        let target = gba.frame_count() + 1;
        let mut guard = 0u32;
        while gba.frame_count() < target && guard < 2_000_000 {
            gba.step();
            guard += 1;
            match gba.cpu().next_pc() {
                0x18 => irqs += 1,
                0x04 | 0x0C | 0x10 => exceptions += 1,
                _ => {}
            }
        }
        gba.take_audio(&mut audio);
        audio_peak = audio.iter().fold(audio_peak, |m, s| m.max(s.abs()));
        audio.clear();
        if shots.contains(&f) || f % 150 == 149 || f + 1 == total {
            let shot = common::target_file(&format!("{stem}-{f:05}.png"));
            let _ = fs::write(
                &shot,
                common::encode_png(Gba::WIDTH, Gba::HEIGHT, gba.framebuffer()),
            );
        }
    }
    let secs = start.elapsed().as_secs_f64();
    let colors = common::distinct_colors(gba.framebuffer());
    eprintln!(
        "{file}: {total} frames in {secs:.2} s ({:.0} fps), {irqs} IRQ entries, \
         {exceptions} exceptions, {colors} colors in the last frame, audio peak \
         {audio_peak:.3}, save {:?} (dirty {})",
        total as f64 / secs,
        gba.save_type(),
        gba.save_dirty()
    );
    Some((
        gba,
        Report {
            irqs,
            exceptions,
            colors,
            audio_peak,
        },
    ))
}

fn check(report: &Report, file: &str) {
    assert_eq!(report.exceptions, 0, "{file}: CPU exceptions taken");
    assert!(
        report.irqs >= frames() / 2,
        "{file}: only {} IRQs in {} frames",
        report.irqs,
        frames()
    );
    assert!(report.colors > 8, "{file}: blank or uniform last frame");
    assert!(report.audio_peak > 0.01, "{file}: silent");
}

#[test]
fn minish_cap() {
    let file = "minish-cap.gba";
    let Some((gba, report)) = run_game(file, &[60, 180, 300, 420, 600, 900]) else {
        return;
    };
    check(&report, file);
    // The game probes its EEPROM at boot with 14-bit addresses (17-bit
    // DMA requests): 8 KiB.
    assert_eq!(gba.save_type(), SaveType::Eeprom8K, "{file}");
}

#[test]
fn dragon_ball_advanced_adventure() {
    let file = "dragon-ball-aa.gba";
    let Some((gba, report)) = run_game(file, &[60, 180, 300, 420, 600, 900]) else {
        return;
    };
    check(&report, file);
    // 6-bit EEPROM addresses (9-bit DMA requests): 512 bytes.
    assert_eq!(gba.save_type(), SaveType::Eeprom512B, "{file}");
}
