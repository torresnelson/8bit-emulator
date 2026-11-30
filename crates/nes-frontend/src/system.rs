//! The emulated machine behind the window.
//!
//! The window loop only talks to [`System`]: load ROM bytes, run one
//! frame, read the picture and the sound, set buttons, reset. The machine
//! is picked from the ROM file extension ([`Kind::from_path`]) and built by
//! [`load`]. NES is the only implementation so far; Game Boy, Game Boy
//! Color and SNES plug in here once their cores exist (see the `todo`
//! arms in [`load`]).

use nes_core::{NES_PALETTE, Nes, SCREEN_HEIGHT, SCREEN_WIDTH};

/// Generic controller buttons, the superset of the NES, Game Boy and SNES
/// pads. The low byte has the NES report order (`nes_core::buttons`), so
/// an NES mask is the low byte of a pad mask.
pub mod pad {
    pub const A: u16 = 1 << 0;
    pub const B: u16 = 1 << 1;
    pub const SELECT: u16 = 1 << 2;
    pub const START: u16 = 1 << 3;
    pub const UP: u16 = 1 << 4;
    pub const DOWN: u16 = 1 << 5;
    pub const LEFT: u16 = 1 << 6;
    pub const RIGHT: u16 = 1 << 7;
    pub const X: u16 = 1 << 8;
    pub const Y: u16 = 1 << 9;
    pub const L: u16 = 1 << 10;
    pub const R: u16 = 1 << 11;
    /// The eight buttons of the NES and Game Boy pads.
    pub const BASIC: u16 = 0x00FF;
}

/// A machine the frontend can run.
pub trait System {
    /// Short name for the window title, e.g. `nes`.
    fn name(&self) -> &'static str;
    /// Picture size in pixels: NES 256x240, Game Boy 160x144, SNES
    /// 256x224.
    fn screen_size(&self) -> (usize, usize);
    /// Frames per second the machine runs at.
    fn frame_rate(&self) -> f64;
    /// The [`pad`] buttons the machine reads; the others are ignored.
    fn buttons(&self) -> u16;
    /// Emulates one frame.
    fn run_frame(&mut self) -> Result<(), String>;
    /// Writes the last frame as `0x00RRGGBB` pixels, row major, into
    /// `out` (`width * height` long).
    fn frame_rgb(&self, out: &mut [u32]);
    /// Pressed [`pad`] buttons of controller `port` (0 or 1).
    fn set_buttons(&mut self, port: usize, mask: u16);
    /// Output sample rate in Hz; `0` turns sound generation off.
    fn set_audio_sample_rate(&mut self, hz: f64);
    /// Appends the mono samples generated since the last call to `out`.
    fn take_audio(&mut self, out: &mut Vec<f32>);
    /// Presses the reset button.
    fn reset(&mut self);
}

/// Which machine a ROM is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nes,
    GameBoy,
    GameBoyColor,
    Snes,
}

impl Kind {
    /// Picks the machine from the file extension (case-insensitive):
    /// `.gb`, `.gbc`, `.sfc` or `.smc`; anything else (`.nes`, no or an
    /// unknown extension) is tried as an NES image, as the web page does.
    pub fn from_path(path: &str) -> Self {
        let ext = std::path::Path::new(path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        match ext.as_deref() {
            Some("gb") => Self::GameBoy,
            Some("gbc") => Self::GameBoyColor,
            Some("sfc" | "smc") => Self::Snes,
            _ => Self::Nes,
        }
    }

    /// Human readable name for messages.
    pub fn label(self) -> &'static str {
        match self {
            Self::Nes => "NES",
            Self::GameBoy => "Game Boy",
            Self::GameBoyColor => "Game Boy Color",
            Self::Snes => "SNES",
        }
    }
}

/// Builds the machine for `kind` from ROM bytes.
pub fn load(kind: Kind, rom: &[u8]) -> Result<Box<dyn System>, String> {
    match kind {
        Kind::Nes => Ok(Box::new(NesSystem::load(rom)?)),
        // todo: `gb-core` (one model switch covers both) and `snes-core`.
        Kind::GameBoy | Kind::GameBoyColor | Kind::Snes => {
            Err(format!("{} games are not supported yet", kind.label()))
        }
    }
}

/// NTSC NES: 39375000 / 655171 Hz, from the 21.477 MHz master clock.
const NES_FRAME_RATE: f64 = 39_375_000.0 / 655_171.0;

/// [`System`] over `nes_core::Nes`.
pub struct NesSystem {
    nes: Nes,
}

impl NesSystem {
    pub fn load(rom: &[u8]) -> Result<Self, String> {
        Nes::from_ines(rom)
            .map(|nes| Self { nes })
            .map_err(|e| e.to_string())
    }
}

impl System for NesSystem {
    fn name(&self) -> &'static str {
        "nes"
    }

    fn screen_size(&self) -> (usize, usize) {
        (SCREEN_WIDTH, SCREEN_HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        NES_FRAME_RATE
    }

    fn buttons(&self) -> u16 {
        pad::BASIC
    }

    fn run_frame(&mut self) -> Result<(), String> {
        self.nes.run_frame().map_err(|e| e.to_string())
    }

    fn frame_rgb(&self, out: &mut [u32]) {
        for (out, &index) in out.iter_mut().zip(self.nes.frame_buffer()) {
            *out = NES_PALETTE[usize::from(index & 0x3F)];
        }
    }

    fn set_buttons(&mut self, port: usize, mask: u16) {
        // The low byte is in `nes_core::buttons` order; X, Y, L and R
        // do not exist on the NES pad.
        self.nes.set_buttons(port, (mask & pad::BASIC) as u8);
    }

    fn set_audio_sample_rate(&mut self, hz: f64) {
        self.nes.set_audio_sample_rate(hz);
    }

    fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.nes.take_audio(out);
    }

    fn reset(&mut self) {
        self.nes.reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nes_core::buttons;

    #[test]
    fn pad_low_byte_is_nes_order() {
        let pairs = [
            (pad::A, buttons::A),
            (pad::B, buttons::B),
            (pad::SELECT, buttons::SELECT),
            (pad::START, buttons::START),
            (pad::UP, buttons::UP),
            (pad::DOWN, buttons::DOWN),
            (pad::LEFT, buttons::LEFT),
            (pad::RIGHT, buttons::RIGHT),
        ];
        for (generic, nes) in pairs {
            assert_eq!(generic, u16::from(nes));
        }
        assert_eq!(pad::X | pad::Y | pad::L | pad::R, 0x0F00);
    }

    #[test]
    fn kind_from_extension() {
        assert_eq!(Kind::from_path("roms/smb3.nes"), Kind::Nes);
        assert_eq!(Kind::from_path("Tetris.GB"), Kind::GameBoy);
        assert_eq!(Kind::from_path("a.gb/zelda.gbc"), Kind::GameBoyColor);
        assert_eq!(Kind::from_path("mario.sfc"), Kind::Snes);
        assert_eq!(Kind::from_path("mario.SMC"), Kind::Snes);
        assert_eq!(Kind::from_path("dump.bin"), Kind::Nes);
        assert_eq!(Kind::from_path("gb"), Kind::Nes);
    }

    #[test]
    fn unsupported_systems_say_so() {
        for kind in [Kind::GameBoy, Kind::GameBoyColor, Kind::Snes] {
            let err = load(kind, &[]).err().unwrap();
            assert!(err.contains("not supported yet"), "{err}");
            assert!(err.contains(kind.label()), "{err}");
        }
        assert!(load(Kind::Nes, b"junk").is_err());
    }

    /// NROM image whose reset handler loops forever (black screen).
    fn idle_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 16 + 0x4000 + 0x2000];
        rom[..6].copy_from_slice(b"NES\x1A\x01\x01");
        rom[16..19].copy_from_slice(&[0x4C, 0x00, 0x80]); // JMP $8000
        rom[16 + 0x3FFD] = 0x80; // reset vector -> $8000
        rom
    }

    #[test]
    fn nes_system_runs_frames() {
        let mut sys = load(Kind::Nes, &idle_rom()).unwrap();
        assert_eq!(sys.name(), "nes");
        assert_eq!(sys.screen_size(), (256, 240));
        assert!((sys.frame_rate() - 60.0988).abs() < 1e-3);
        assert_eq!(sys.buttons(), pad::BASIC);
        sys.set_audio_sample_rate(48_000.0);
        sys.set_buttons(0, pad::A | pad::X | pad::R);
        let mut samples = Vec::new();
        for _ in 0..3 {
            samples.clear();
            sys.run_frame().unwrap();
            sys.take_audio(&mut samples);
        }
        // About 48000 / 60.1 samples per frame once running (the first
        // frame after power-on is shorter).
        assert!((790..=810).contains(&samples.len()), "{}", samples.len());
        let mut rgb = vec![0xDEAD; 256 * 240];
        sys.frame_rgb(&mut rgb);
        assert!(rgb.iter().all(|&p| NES_PALETTE.contains(&p)));
        sys.reset();
        sys.run_frame().unwrap();
    }
}
