//! The emulated machine behind the window.
//!
//! The window loop only talks to [`System`]: load ROM bytes, run one
//! frame, read the picture and the sound, set buttons, reset. The machine
//! is picked from the ROM file extension ([`Kind::from_path`]) and built by
//! [`load`]: NES, Game Boy (DMG and CGB, model from the cartridge header),
//! SNES and Game Boy Advance. A machine's picture size may change while
//! it runs (SNES overscan: 224 or 239 lines), so callers read
//! [`System::screen_size`] every frame. Save states go through
//! [`System::save_state`] and [`System::load_state`], so the window loop
//! handles every machine the same way. Battery saves (the cartridge's
//! save memory, the `.sav` file) go through [`System::battery`] and
//! [`System::load_battery`], and a cartridge clock (the Game Boy MBC3
//! real-time clock) through [`System::rtc_footer`] and
//! [`System::load_rtc_footer`]; machines without them keep the defaults.
//! DMG-only Game Boy cartridges run as a DMG or, with a [`GbPalette`]
//! other than [`GbPalette::DMG`], as a Game Boy Color in compatibility
//! mode with the boot ROM's colors. The NES CPU revision
//! ([`parse_nes_cpu`]) is set with [`System::set_nes_cpu`] after loading
//! and kept across resets and state loads.

use gb_core::{Cartridge, CgbSupport, GameBoy, Model};
use gba_core::Gba;
use nes_core::{CpuRevision, NES_PALETTE, Nes, SCREEN_HEIGHT, SCREEN_WIDTH};
use snes_core::Snes;

/// Generic controller buttons, the superset of the NES, Game Boy, SNES
/// and Game Boy Advance pads. The low byte has the NES report order (`nes_core::buttons`), so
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

/// Logical size of a `width` x `height` picture, which sets the display
/// aspect and the window size: the SNES doubles its width in hi-res modes
/// (512 for 256) and its lines when interlaced (448 or 478 for 224 or
/// 239), so a dimension above the base 256x240 is halved. The frontend
/// still shows every pixel, squeezed into the logical size.
pub fn display_size(width: usize, height: usize) -> (usize, usize) {
    let width = if width > 256 { width / 2 } else { width };
    let height = if height > 240 { height / 2 } else { height };
    (width, height)
}

/// A machine the frontend can run.
pub trait System {
    /// Short name for the window title, e.g. `nes`.
    fn name(&self) -> &'static str;
    /// Current picture size in pixels: NES 256x240, Game Boy 160x144,
    /// Game Boy Advance 240x160, SNES 256x224 (256x239 with overscan; it can change between
    /// frames; 512 wide in hi-res modes and 448 or 478 lines when
    /// interlaced).
    fn screen_size(&self) -> (usize, usize);
    /// Size the picture is shown at, see [`display_size`].
    fn display_size(&self) -> (usize, usize) {
        let (width, height) = self.screen_size();
        display_size(width, height)
    }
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
    /// Sets the NES CPU revision (a hardware setting: resets and save
    /// state loads keep it); other machines ignore it.
    fn set_nes_cpu(&mut self, _revision: CpuRevision) {}
    /// Snapshot of the whole machine: the core's save state blob, tagged
    /// with the machine and a fingerprint of the ROM it belongs to.
    fn save_state(&self) -> Vec<u8>;
    /// Restores a [`System::save_state`] blob. A blob from another game,
    /// another machine or a damaged file is rejected with the core's
    /// reason and leaves the running game untouched. Sound the core had
    /// buffered is dropped.
    fn load_state(&mut self, data: &[u8]) -> Result<(), String>;
    /// The battery save (the cartridge's save memory, the `.sav` file);
    /// empty when the cartridge has none.
    fn battery(&self) -> &[u8] {
        &[]
    }
    /// Restores a battery save read from a `.sav` file. Call it before
    /// the first frame: games read their save when they boot.
    fn load_battery(&mut self, _data: &[u8]) -> Result<(), String> {
        Err("this cartridge has no battery save".to_string())
    }
    /// Whether the battery save changed since
    /// [`System::clear_battery_dirty`].
    fn battery_dirty(&self) -> bool {
        false
    }
    /// Marks the battery save as written to disk.
    fn clear_battery_dirty(&mut self) {}
    /// Whether the cartridge has a battery-backed real-time clock whose
    /// state follows the battery RAM in the `.sav` file.
    fn has_rtc(&self) -> bool {
        false
    }
    /// The clock as the standard 48-byte `.sav` footer (registers,
    /// latched registers, then `now_unix`, the wall-clock time in Unix
    /// seconds); `None` without a clock.
    fn rtc_footer(&self, _now_unix: u64) -> Option<[u8; 48]> {
        None
    }
    /// Restores the clock from a 48- or 44-byte footer, advanced by the
    /// wall-clock time between its timestamp and `now_unix`.
    fn load_rtc_footer(&mut self, _footer: &[u8], _now_unix: u64) -> Result<(), String> {
        Err("this cartridge has no clock".to_string())
    }
}

/// Which machine a ROM is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Nes,
    GameBoy,
    GameBoyColor,
    Snes,
    GameBoyAdvance,
}

impl Kind {
    /// Picks the machine from the file extension (case-insensitive):
    /// `.gb`, `.gbc`, `.sfc`, `.smc` or `.gba`; anything else (`.nes`, no
    /// or an unknown extension) is tried as an NES image, as the web page
    /// does.
    pub fn from_path(path: &str) -> Self {
        let ext = std::path::Path::new(path)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase());
        match ext.as_deref() {
            Some("gb") => Self::GameBoy,
            Some("gbc") => Self::GameBoyColor,
            Some("sfc" | "smc") => Self::Snes,
            Some("gba") => Self::GameBoyAdvance,
            _ => Self::Nes,
        }
    }
}

/// Builds the machine for `kind` from ROM bytes, without a BIOS image
/// (the frontend itself goes through [`load_with_bios`]).
#[cfg(test)]
pub fn load(kind: Kind, rom: &[u8]) -> Result<Box<dyn System>, String> {
    load_with_bios(kind, rom, None, GbPalette::DMG)
}

/// Like [`load`], with an optional BIOS image: only the Game Boy Advance
/// takes one (16 KiB; without it BIOS calls are emulated). A BIOS for
/// another machine is an error rather than silently ignored.
/// `gb_palette` picks how a DMG-only Game Boy cartridge runs; other
/// machines and CGB-aware cartridges ignore it.
pub fn load_with_bios(
    kind: Kind,
    rom: &[u8],
    bios: Option<&[u8]>,
    gb_palette: GbPalette,
) -> Result<Box<dyn System>, String> {
    match (kind, bios) {
        (Kind::GameBoyAdvance, bios) => Ok(Box::new(GbaSystem::load(rom, bios)?)),
        (_, Some(_)) => Err("--bios is only used by Game Boy Advance (.gba) games".to_string()),
        (Kind::Nes, None) => Ok(Box::new(NesSystem::load(rom)?)),
        // The header picks DMG or CGB, whatever the extension says.
        (Kind::GameBoy | Kind::GameBoyColor, None) => {
            Ok(Box::new(GbSystem::load(rom, gb_palette)?))
        }
        (Kind::Snes, None) => Ok(Box::new(SnesSystem::load(rom)?)),
    }
}

/// NES CPU revisions by their name on the command line (`--nes-cpu`)
/// and in the config file (`nes.cpu`), with the chips each stands for.
pub const NES_CPUS: [(&str, CpuRevision, &str); 2] = [
    (
        "early",
        CpuRevision::EarlyG,
        "letterless, RP2A03E or RP2A03G before 1990",
    ),
    (
        "late",
        CpuRevision::LateGOrH,
        "RP2A03G 1990 or later, RP2A03H",
    ),
];

/// Looks an NES CPU revision up by name in [`NES_CPUS`], ignoring case
/// and surrounding spaces.
pub fn parse_nes_cpu(name: &str) -> Result<CpuRevision, String> {
    let name = name.trim();
    NES_CPUS
        .iter()
        .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
        .map(|&(_, revision, _)| revision)
        .ok_or_else(|| format!("unknown NES CPU revision `{name}`; valid: early, late"))
}

/// Name and chips of an NES CPU revision, as listed in [`NES_CPUS`].
pub fn nes_cpu_label(revision: CpuRevision) -> (&'static str, &'static str) {
    let (name, _, chips) = match revision {
        CpuRevision::EarlyG => NES_CPUS[0],
        CpuRevision::LateGOrH => NES_CPUS[1],
    };
    (name, chips)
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

    fn set_nes_cpu(&mut self, revision: CpuRevision) {
        self.nes.set_cpu_revision(revision);
    }

    fn save_state(&self) -> Vec<u8> {
        self.nes.save_state()
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.nes.load_state(data).map_err(|e| e.to_string())
    }
}

/// Game Boy joypad bits (`gb_core::buttons`: Right, Left, Up, Down, A,
/// B, Select, Start from bit 0) for a [`pad`] mask; X, Y, L and R are
/// dropped.
pub fn gb_buttons(mask: u16) -> u8 {
    use gb_core::buttons as gb;
    [
        (pad::RIGHT, gb::RIGHT),
        (pad::LEFT, gb::LEFT),
        (pad::UP, gb::UP),
        (pad::DOWN, gb::DOWN),
        (pad::A, gb::A),
        (pad::B, gb::B),
        (pad::SELECT, gb::SELECT),
        (pad::START, gb::START),
    ]
    .iter()
    .filter(|&&(bit, _)| mask & bit != 0)
    .fold(0, |out, &(_, gb)| out | gb)
}

/// How a DMG-only Game Boy cartridge runs: as a DMG (the core's green
/// shades), or as a Game Boy Color in compatibility mode with the
/// palettes its boot ROM picks: from the title checksum
/// (`cgb`) or from one of the 12 button combinations held
/// at power-on (a d-pad direction, alone or with A or B). CGB-aware
/// cartridges always run in CGB mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GbPalette {
    /// Name on the command line and in the config file.
    pub name: &'static str,
    /// Name shown to the player.
    pub label: &'static str,
    /// Run as a Game Boy Color (else as a DMG).
    pub color: bool,
    /// `gb_core::buttons` held at power-on (0: none).
    pub boot_buttons: u8,
}

impl GbPalette {
    pub const DMG: GbPalette = GB_PALETTES[0];
    #[cfg(test)]
    pub const CGB: GbPalette = GB_PALETTES[1];

    /// Looks a palette up by [`GbPalette::name`], ignoring case.
    pub fn parse(name: &str) -> Result<Self, String> {
        let name = name.trim();
        GB_PALETTES
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .copied()
            .ok_or_else(|| {
                let names: Vec<&str> = GB_PALETTES.iter().map(|p| p.name).collect();
                format!(
                    "unknown Game Boy palette `{name}`; valid: {}",
                    names.join(", ")
                )
            })
    }

    /// The model and boot buttons for a cartridge with CGB support `cgb`.
    pub fn model_for(self, cgb: CgbSupport) -> (Model, u8) {
        match cgb {
            CgbSupport::DmgOnly if self.color => (Model::Cgb, self.boot_buttons),
            CgbSupport::DmgOnly => (Model::Dmg, 0),
            CgbSupport::CgbCompatible | CgbSupport::CgbOnly => (Model::Cgb, 0),
        }
    }
}

impl Default for GbPalette {
    fn default() -> Self {
        Self::DMG
    }
}

const fn gb_palette(name: &'static str, label: &'static str, color: bool, b: u8) -> GbPalette {
    GbPalette {
        name,
        label,
        color,
        boot_buttons: b,
    }
}

/// Every [`GbPalette`]: DMG, the checksum palette, then the 12 boot
/// combinations, in the order the web page numbers them too.
pub const GB_PALETTES: [GbPalette; 14] = {
    use gb_core::buttons::{A, B, DOWN, LEFT, RIGHT, UP};
    [
        gb_palette("dmg", "DMG", false, 0),
        gb_palette("cgb", "Color (boot ROM palette)", true, 0),
        gb_palette("cgb-up", "Color: Up", true, UP),
        gb_palette("cgb-up-a", "Color: Up+A", true, UP | A),
        gb_palette("cgb-up-b", "Color: Up+B", true, UP | B),
        gb_palette("cgb-left", "Color: Left", true, LEFT),
        gb_palette("cgb-left-a", "Color: Left+A", true, LEFT | A),
        gb_palette("cgb-left-b", "Color: Left+B", true, LEFT | B),
        gb_palette("cgb-down", "Color: Down", true, DOWN),
        gb_palette("cgb-down-a", "Color: Down+A", true, DOWN | A),
        gb_palette("cgb-down-b", "Color: Down+B", true, DOWN | B),
        gb_palette("cgb-right", "Color: Right", true, RIGHT),
        gb_palette("cgb-right-a", "Color: Right+A", true, RIGHT | A),
        gb_palette("cgb-right-b", "Color: Right+B", true, RIGHT | B),
    ]
};

/// Why a Game Boy state cannot load: it was saved on the other kind of
/// hardware (`saved_color`: a Game Boy Color run) than the one running.
pub fn gb_mode_mismatch(saved_color: bool) -> String {
    if saved_color {
        "this state was saved with a Color palette; restart with --gb-palette cgb \
         (or a cgb-* palette) to load it"
            .to_string()
    } else {
        "this state was saved in DMG mode; restart with --gb-palette dmg to load it".to_string()
    }
}

/// [`System`] over `gb_core::GameBoy` (one player; DMG shades stay the
/// core's default green, which suits the handheld look).
pub struct GbSystem {
    gb: GameBoy,
    /// The battery RAM as last loaded or written to disk. The core has
    /// no dirty flag, so [`System::battery_dirty`] compares against
    /// this copy (at most 128 KiB, cheap next to a frame).
    saved: Vec<u8>,
}

impl GbSystem {
    /// Powers on in the model the header and `palette` ask for
    /// ([`GbPalette::model_for`]).
    pub fn load(rom: &[u8], palette: GbPalette) -> Result<Self, String> {
        let cgb = Cartridge::from_rom(rom)
            .map_err(|e| e.to_string())?
            .header()
            .cgb;
        let (model, buttons) = palette.model_for(cgb);
        let gb =
            GameBoy::with_model_and_boot_buttons(rom, model, buttons).map_err(|e| e.to_string())?;
        let saved = gb.battery_ram().unwrap_or_default().to_vec();
        Ok(Self { gb, saved })
    }
}

impl System for GbSystem {
    fn name(&self) -> &'static str {
        match self.gb.model() {
            gb_core::Model::Cgb | gb_core::Model::Cgb0 | gb_core::Model::Agb => "gbc",
            gb_core::Model::Dmg
            | gb_core::Model::Dmg0
            | gb_core::Model::Mgb
            | gb_core::Model::Sgb
            | gb_core::Model::Sgb2 => "gb",
        }
    }

    fn screen_size(&self) -> (usize, usize) {
        (GameBoy::WIDTH, GameBoy::HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        self.gb.frame_rate()
    }

    fn buttons(&self) -> u16 {
        pad::BASIC
    }

    fn run_frame(&mut self) -> Result<(), String> {
        self.gb.run_frame().map_err(|e| e.to_string())
    }

    fn frame_rgb(&self, out: &mut [u32]) {
        out.copy_from_slice(self.gb.framebuffer());
    }

    fn set_buttons(&mut self, port: usize, mask: u16) {
        // A single joypad: player 2 has nothing to press.
        if port == 0 {
            self.gb.set_buttons(gb_buttons(mask));
        }
    }

    fn set_audio_sample_rate(&mut self, hz: f64) {
        self.gb.set_audio_sample_rate(hz);
    }

    fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.gb.take_audio(out);
    }

    fn reset(&mut self) {
        self.gb.reset();
    }

    fn save_state(&self) -> Vec<u8> {
        self.gb.save_state()
    }

    /// A state carries its model; one saved on the other kind of
    /// hardware (DMG vs Color) is refused, keeping the running game,
    /// rather than switching the machine under the palette setting.
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let color = self.gb.model().is_cgb();
        let before = self.gb.save_state();
        self.gb.load_state(data).map_err(|e| e.to_string())?;
        if self.gb.model().is_cgb() != color {
            // A snapshot of this machine a moment ago always loads back.
            let _ = self.gb.load_state(&before);
            return Err(gb_mode_mismatch(!color));
        }
        Ok(())
    }

    /// The cartridge RAM when the header names a battery (MBC types
    /// with BATTERY and a RAM size, or MBC2's built-in RAM); empty
    /// otherwise, so carts without one never get a `.sav`. The core
    /// keeps it across [`System::reset`].
    fn battery(&self) -> &[u8] {
        self.gb.battery_ram().unwrap_or_default()
    }

    fn load_battery(&mut self, data: &[u8]) -> Result<(), String> {
        self.gb.load_battery_ram(data).map_err(|e| e.to_string())?;
        self.saved = data.to_vec();
        Ok(())
    }

    fn battery_dirty(&self) -> bool {
        self.battery() != self.saved
    }

    fn clear_battery_dirty(&mut self) {
        self.saved = self.battery().to_vec();
    }

    /// MBC3 cartridges with TIMER in the header (types `$0F`, `$10`).
    fn has_rtc(&self) -> bool {
        self.gb.has_rtc()
    }

    fn rtc_footer(&self, now_unix: u64) -> Option<[u8; 48]> {
        self.gb.rtc_footer(now_unix)
    }

    fn load_rtc_footer(&mut self, footer: &[u8], now_unix: u64) -> Result<(), String> {
        self.gb
            .load_rtc_footer(footer, now_unix)
            .map_err(|e| e.to_string())
    }
}

/// SNES joypad bits (`snes_core::buttons`) for a [`pad`] mask.
pub fn snes_buttons(mask: u16) -> u16 {
    use snes_core::buttons as snes;
    [
        (pad::A, snes::A),
        (pad::B, snes::B),
        (pad::X, snes::X),
        (pad::Y, snes::Y),
        (pad::L, snes::L),
        (pad::R, snes::R),
        (pad::SELECT, snes::SELECT),
        (pad::START, snes::START),
        (pad::UP, snes::UP),
        (pad::DOWN, snes::DOWN),
        (pad::LEFT, snes::LEFT),
        (pad::RIGHT, snes::RIGHT),
    ]
    .iter()
    .filter(|&&(bit, _)| mask & bit != 0)
    .fold(0, |out, &(_, snes)| out | snes)
}

/// [`System`] over `snes_core::Snes` (two pads, all 12 buttons).
pub struct SnesSystem {
    snes: Snes,
}

impl SnesSystem {
    /// Boards with a coprocessor (Super FX, SA-1, DSP-n) are rejected with
    /// the core's message.
    pub fn load(rom: &[u8]) -> Result<Self, String> {
        Snes::new(rom)
            .map(|snes| Self { snes })
            .map_err(|e| e.to_string())
    }
}

impl System for SnesSystem {
    fn name(&self) -> &'static str {
        "snes"
    }

    fn screen_size(&self) -> (usize, usize) {
        (self.snes.width(), self.snes.height())
    }

    fn frame_rate(&self) -> f64 {
        self.snes.frame_rate()
    }

    fn buttons(&self) -> u16 {
        pad::BASIC | pad::X | pad::Y | pad::L | pad::R
    }

    fn run_frame(&mut self) -> Result<(), String> {
        // `false` means VBlank did not come within two frame times; the
        // core stays consistent and the next frame carries on.
        self.snes.run_frame();
        Ok(())
    }

    fn frame_rgb(&self, out: &mut [u32]) {
        out.copy_from_slice(self.snes.framebuffer());
    }

    fn set_buttons(&mut self, port: usize, mask: u16) {
        self.snes.set_buttons(port, snes_buttons(mask));
    }

    fn set_audio_sample_rate(&mut self, hz: f64) {
        self.snes.set_sample_rate(hz);
    }

    fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.snes.take_samples_mono(out);
    }

    fn reset(&mut self) {
        self.snes.reset();
    }

    fn save_state(&self) -> Vec<u8> {
        self.snes.save_state()
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.snes.load_state(data).map_err(|e| e.to_string())
    }
}

/// Game Boy Advance keypad bits (`gba_core::keypad`: A, B, Select,
/// Start, Right, Left, Up, Down, R, L from bit 0) for a [`pad`] mask; X
/// and Y are dropped.
pub fn gba_buttons(mask: u16) -> u16 {
    use gba_core::keypad as gba;
    [
        (pad::A, gba::A),
        (pad::B, gba::B),
        (pad::SELECT, gba::SELECT),
        (pad::START, gba::START),
        (pad::RIGHT, gba::RIGHT),
        (pad::LEFT, gba::LEFT),
        (pad::UP, gba::UP),
        (pad::DOWN, gba::DOWN),
        (pad::R, gba::R),
        (pad::L, gba::L),
    ]
    .iter()
    .filter(|&&(bit, _)| mask & bit != 0)
    .fold(0, |out, &(_, gba)| out | gba)
}

/// [`System`] over `gba_core::Gba`: one player with A, B, L and R, and
/// the cartridge's battery save.
pub struct GbaSystem {
    gba: Gba,
}

impl GbaSystem {
    /// Loads a `.gba` image and boots through `bios` (a 16 KiB BIOS image)
    /// when given, else straight into the game with BIOS calls emulated.
    pub fn load(rom: &[u8], bios: Option<&[u8]>) -> Result<Self, String> {
        match bios {
            Some(bios) => Gba::with_bios(rom, bios),
            None => Gba::new(rom),
        }
        .map(|gba| Self { gba })
        .map_err(|e| e.to_string())
    }
}

impl System for GbaSystem {
    fn name(&self) -> &'static str {
        "gba"
    }

    fn screen_size(&self) -> (usize, usize) {
        (Gba::WIDTH, Gba::HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        self.gba.frame_rate()
    }

    fn buttons(&self) -> u16 {
        pad::BASIC | pad::L | pad::R
    }

    fn run_frame(&mut self) -> Result<(), String> {
        // The core caps a frame at two frame times without VBlank and
        // carries on; there is no error to report.
        self.gba.run_frame();
        Ok(())
    }

    fn frame_rgb(&self, out: &mut [u32]) {
        out.copy_from_slice(self.gba.framebuffer());
    }

    fn set_buttons(&mut self, port: usize, mask: u16) {
        // A single keypad: player 2 has nothing to press.
        if port == 0 {
            self.gba.set_buttons(gba_buttons(mask));
        }
    }

    fn set_audio_sample_rate(&mut self, hz: f64) {
        self.gba.set_audio_sample_rate(hz);
    }

    fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.gba.take_audio(out);
    }

    fn reset(&mut self) {
        self.gba.reset();
    }

    fn save_state(&self) -> Vec<u8> {
        self.gba.save_state()
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.gba.load_state(data).map_err(|e| e.to_string())
    }

    fn battery(&self) -> &[u8] {
        self.gba.save_data()
    }

    fn load_battery(&mut self, data: &[u8]) -> Result<(), String> {
        self.gba.load_save_data(data).map_err(|e| e.to_string())
    }

    fn battery_dirty(&self) -> bool {
        self.gba.save_dirty()
    }

    fn clear_battery_dirty(&mut self) {
        self.gba.clear_save_dirty();
    }
}

/// Test images built in code, shared with the other modules' tests.
#[cfg(test)]
pub mod test_roms {
    /// Minimal `.gba` image: the header branch lands on ARM code at
    /// `0xC0` that writes `0x5A` to the first byte of the 32 KiB SRAM
    /// (the `SRAM_V113` id string picks the chip) and loops forever. A
    /// wrong header checksum is accepted by the core. `fill` makes the
    /// ROM (and so its state fingerprint) differ per game.
    pub fn sram_gba(fill: u8) -> Vec<u8> {
        let mut rom = vec![fill; 0x400];
        let mut put = |at: usize, words: &[u32]| {
            for (i, w) in words.iter().enumerate() {
                rom[at + 4 * i..at + 4 * i + 4].copy_from_slice(&w.to_le_bytes());
            }
        };
        put(0, &[0xEA00_002E]); // b 0xC0
        put(
            0xC0,
            &[
                0xE3A0_040E, // mov r0, #0x0E000000 (SRAM)
                0xE3A0_105A, // mov r1, #0x5A
                0xE5C0_1000, // strb r1, [r0]
                0xEAFF_FFFE, // b .
            ],
        );
        rom[0x200..0x209].copy_from_slice(b"SRAM_V113");
        rom
    }

    /// 32 KiB Game Boy image of header `cart_type` with 8 KiB of RAM
    /// whose code enables the RAM, adds one to its first byte (a boot
    /// counter) and loops forever. `0x03` is MBC1+RAM+BATTERY, `0x02`
    /// the same without the battery.
    pub fn counter_gb(cart_type: u8) -> Vec<u8> {
        gb_with_ram(cart_type, 0x02) // 8 KiB RAM
    }

    /// [`counter_gb`] with header RAM size code `ram_size` (`0x00` for
    /// none, as on the RAM-less MBC3+TIMER+BATTERY type `0x0F`).
    pub fn gb_with_ram(cart_type: u8, ram_size: u8) -> Vec<u8> {
        let mut rom = vec![0u8; 0x8000];
        rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]); // NOP; JP $0150
        rom[0x147] = cart_type;
        rom[0x149] = ram_size;
        rom[0x150..0x15B].copy_from_slice(&[
            0x3E, 0x0A, // LD A, $0A
            0xEA, 0x00, 0x00, // LD ($0000), A: RAM enable
            0x21, 0x00, 0xA0, // LD HL, $A000
            0x34, // INC (HL)
            0x18, 0xFE, // JR -2
        ]);
        let checksum = rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        rom[0x14D] = checksum;
        rom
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
    fn display_size_halves_hires_and_interlace() {
        // Base pictures are shown as they are.
        assert_eq!(display_size(256, 240), (256, 240));
        assert_eq!(display_size(160, 144), (160, 144));
        assert_eq!(display_size(256, 224), (256, 224));
        assert_eq!(display_size(256, 239), (256, 239));
        // SNES hi-res and interlace keep the base aspect.
        assert_eq!(display_size(512, 224), (256, 224));
        assert_eq!(display_size(512, 239), (256, 239));
        assert_eq!(display_size(256, 448), (256, 224));
        assert_eq!(display_size(512, 448), (256, 224));
        assert_eq!(display_size(512, 478), (256, 239));
    }

    #[test]
    fn kind_from_extension() {
        assert_eq!(Kind::from_path("roms/smb3.nes"), Kind::Nes);
        assert_eq!(Kind::from_path("Tetris.GB"), Kind::GameBoy);
        assert_eq!(Kind::from_path("a.gb/zelda.gbc"), Kind::GameBoyColor);
        assert_eq!(Kind::from_path("mario.sfc"), Kind::Snes);
        assert_eq!(Kind::from_path("mario.SMC"), Kind::Snes);
        assert_eq!(Kind::from_path("roms/gba/zelda.gba"), Kind::GameBoyAdvance);
        assert_eq!(Kind::from_path("ZELDA.GBA"), Kind::GameBoyAdvance);
        assert_eq!(Kind::from_path("dump.bin"), Kind::Nes);
        assert_eq!(Kind::from_path("gb"), Kind::Nes);
    }

    #[test]
    fn bad_images_are_rejected() {
        assert!(load(Kind::Nes, b"junk").is_err());
        assert!(load(Kind::GameBoy, b"junk").is_err());
        let err = load(Kind::Snes, b"junk").err().unwrap();
        assert!(err.contains("too small"), "{err}");
        let err = load(Kind::GameBoyAdvance, b"junk").err().unwrap();
        assert!(err.contains("too small for a GBA header"), "{err}");
    }

    #[test]
    fn bios_is_only_for_the_gba() {
        use test_roms::sram_gba;
        let bios = vec![0u8; 0x4000];
        let err = load_with_bios(Kind::Nes, &idle_rom(), Some(&bios), GbPalette::DMG)
            .err()
            .unwrap();
        assert!(err.contains("--bios"), "{err}");
        assert!(
            load_with_bios(
                Kind::GameBoyAdvance,
                &sram_gba(0),
                Some(&bios),
                GbPalette::DMG
            )
            .is_ok()
        );
        let err = load_with_bios(
            Kind::GameBoyAdvance,
            &sram_gba(0),
            Some(&bios[..100]),
            GbPalette::DMG,
        )
        .err()
        .unwrap();
        assert!(err.contains("BIOS image is 100 bytes"), "{err}");
    }

    #[test]
    fn gba_buttons_follow_keypad_bits() {
        use gba_core::keypad as gba;
        assert_eq!(gba_buttons(0), 0);
        assert_eq!(gba_buttons(pad::A | pad::START), gba::A | gba::START);
        assert_eq!(gba_buttons(pad::L | pad::RIGHT), gba::L | gba::RIGHT);
        assert_eq!(gba_buttons(pad::R | pad::DOWN), gba::R | gba::DOWN);
        assert_eq!(gba_buttons(pad::X | pad::Y), 0);
        assert_eq!(gba_buttons(0x0FFF), gba::ALL);
    }

    #[test]
    fn gba_system_runs_frames_and_keeps_its_battery() {
        let mut sys = load(Kind::GameBoyAdvance, &test_roms::sram_gba(0)).unwrap();
        assert_eq!(sys.name(), "gba");
        assert_eq!(sys.screen_size(), (240, 160));
        assert_eq!(sys.display_size(), (240, 160));
        assert!((sys.frame_rate() - 59.7275).abs() < 1e-3);
        assert_eq!(sys.buttons(), pad::BASIC | pad::L | pad::R);
        assert_eq!(sys.battery().len(), 0x8000, "32 KiB SRAM");
        assert!(!sys.battery_dirty());
        sys.set_audio_sample_rate(48_000.0);
        sys.set_buttons(0, pad::START | pad::L);
        sys.set_buttons(1, pad::A);
        let mut samples = Vec::new();
        for _ in 0..3 {
            samples.clear();
            sys.run_frame().unwrap();
            sys.take_audio(&mut samples);
        }
        assert!((780..=830).contains(&samples.len()), "{}", samples.len());
        let mut rgb = vec![0xDEAD_BEEF; 240 * 160];
        sys.frame_rgb(&mut rgb);
        assert!(rgb.iter().all(|&p| p <= 0xFF_FFFF));

        // The game wrote its save: dirty until the frontend stores it.
        assert!(sys.battery_dirty());
        assert_eq!(sys.battery()[0], 0x5A);
        let saved = sys.battery().to_vec();
        sys.clear_battery_dirty();
        assert!(!sys.battery_dirty());

        // A fresh power-on gets the save back before its first frame.
        let mut next = load(Kind::GameBoyAdvance, &test_roms::sram_gba(0)).unwrap();
        next.load_battery(&saved).unwrap();
        assert_eq!(next.battery(), &saved[..]);
        assert!(next.load_battery(b"short").is_err());
        sys.reset();
        sys.run_frame().unwrap();
    }

    #[test]
    fn machines_without_a_battery_refuse_a_save() {
        let mut sys = load(Kind::Nes, &idle_rom()).unwrap();
        assert!(sys.battery().is_empty());
        assert!(!sys.battery_dirty());
        assert!(sys.load_battery(&[0; 8192]).is_err());
    }

    #[test]
    fn snes_buttons_follow_joypad_bits() {
        use snes_core::buttons as snes;
        assert_eq!(snes_buttons(0), 0);
        assert_eq!(snes_buttons(pad::A | pad::Y), snes::A | snes::Y);
        assert_eq!(snes_buttons(pad::L | pad::RIGHT), snes::L | snes::RIGHT);
        assert_eq!(snes_buttons(0x0FFF), snes::ALL);
    }

    /// 32 KiB LoROM image with a valid header whose reset handler loops
    /// forever (`BRA -2`).
    fn idle_snes_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x8000];
        rom[0..2].copy_from_slice(&[0x80, 0xFE]); // $8000: BRA $8000
        rom[0x7FC0..0x7FD5].copy_from_slice(b"IDLE TEST            ");
        rom[0x7FD5] = 0x20; // LoROM, slow
        rom[0x7FD7] = 0x08; // 256 KiB declared (any sane size)
        rom[0x7FD9] = 0x01; // North America: NTSC
        rom[0x7FDC..0x7FDE].copy_from_slice(&0xFFFFu16.to_le_bytes()); // complement
        rom[0x7FFC..0x7FFE].copy_from_slice(&0x8000u16.to_le_bytes()); // reset vector
        rom
    }

    #[test]
    fn snes_system_runs_frames() {
        let mut sys = load(Kind::Snes, &idle_snes_rom()).unwrap();
        assert_eq!(sys.name(), "snes");
        assert_eq!(sys.screen_size(), (256, 224));
        assert!((sys.frame_rate() - 60.0988).abs() < 1e-3);
        assert_eq!(sys.buttons(), 0x0FFF);
        sys.set_audio_sample_rate(48_000.0);
        sys.set_buttons(1, pad::X | pad::R);
        let mut samples = Vec::new();
        for _ in 0..3 {
            samples.clear();
            sys.run_frame().unwrap();
            sys.take_audio(&mut samples);
        }
        assert!((700..=900).contains(&samples.len()), "{}", samples.len());
        let (w, h) = sys.screen_size();
        let mut rgb = vec![0xDEAD_BEEF; w * h];
        sys.frame_rgb(&mut rgb);
        assert!(rgb.iter().all(|&p| p <= 0xFF_FFFF));
        sys.reset();
        sys.run_frame().unwrap();
    }

    #[test]
    fn gb_buttons_follow_joypad_order() {
        use gb_core::buttons as gb;
        assert_eq!(gb_buttons(0), 0);
        assert_eq!(gb_buttons(pad::A | pad::START), gb::A | gb::START);
        assert_eq!(gb_buttons(pad::RIGHT | pad::UP), gb::RIGHT | gb::UP);
        assert_eq!(gb_buttons(pad::X | pad::Y | pad::L | pad::R), 0);
        assert_eq!(gb_buttons(0x0FFF), 0xFF);
    }

    /// 32 KiB ROM-only cartridge with a valid header whose entry point
    /// loops forever (`JR -2`).
    fn idle_gb_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x8000];
        rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]); // NOP; JP $0150
        rom[0x150..0x152].copy_from_slice(&[0x18, 0xFE]); // JR -2
        let checksum = rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        rom[0x14D] = checksum;
        rom
    }

    #[test]
    fn gb_battery_cart_keeps_its_ram() {
        use test_roms::counter_gb;
        for palette in [GbPalette::DMG, GbPalette::parse("cgb-up").unwrap()] {
            let mut sys = load_with_bios(Kind::GameBoy, &counter_gb(0x03), None, palette).unwrap();
            assert_eq!(sys.battery().len(), 0x2000, "8 KiB battery RAM");
            assert!(!sys.battery_dirty(), "fresh RAM is clean");
            sys.run_frame().unwrap();
            assert_eq!(sys.battery()[0], 1);
            assert!(sys.battery_dirty());
            sys.clear_battery_dirty();
            assert!(!sys.battery_dirty());
            // Reset keeps the RAM and boots again: the counter goes on.
            sys.reset();
            sys.run_frame().unwrap();
            assert_eq!(sys.battery()[0], 2);
            assert!(sys.battery_dirty());

            // A new machine (a restart, maybe with another palette)
            // gets the RAM back from the save and is clean until it runs.
            let saved = sys.battery().to_vec();
            let mut next = load(Kind::GameBoy, &counter_gb(0x03)).unwrap();
            next.load_battery(&saved).unwrap();
            assert!(!next.battery_dirty());
            next.run_frame().unwrap();
            assert_eq!(next.battery()[0], 3);
            assert!(next.load_battery(b"short").is_err());
        }
    }

    #[test]
    fn gb_cart_without_battery_has_no_save() {
        let mut sys = load(Kind::GameBoy, &test_roms::counter_gb(0x02)).unwrap();
        sys.run_frame().unwrap();
        assert!(sys.battery().is_empty());
        assert!(!sys.battery_dirty());
        assert!(sys.load_battery(&[0; 0x2000]).is_err());
        let mut idle = load(Kind::GameBoy, &idle_gb_rom()).unwrap();
        assert!(idle.battery().is_empty());
        assert!(idle.load_battery(&[0; 0x2000]).is_err());
    }

    #[test]
    fn gb_system_runs_frames() {
        let mut sys = load(Kind::GameBoy, &idle_gb_rom()).unwrap();
        assert_eq!(sys.name(), "gb");
        assert_eq!(sys.screen_size(), (160, 144));
        assert!((sys.frame_rate() - 59.7275).abs() < 1e-3);
        assert_eq!(sys.buttons(), pad::BASIC);
        sys.set_audio_sample_rate(48_000.0);
        sys.set_buttons(0, pad::START);
        sys.set_buttons(1, pad::A);
        let mut samples = Vec::new();
        for _ in 0..3 {
            samples.clear();
            sys.run_frame().unwrap();
            sys.take_audio(&mut samples);
        }
        assert!((780..=830).contains(&samples.len()), "{}", samples.len());
        let mut rgb = vec![0xDEAD; 160 * 144];
        sys.frame_rgb(&mut rgb);
        assert!(rgb.iter().all(|&p| p <= 0xFF_FFFF));
        sys.reset();
        sys.run_frame().unwrap();
    }

    #[test]
    fn gb_palettes_parse_and_pick_the_model() {
        use gb_core::buttons as gb;
        assert_eq!(GbPalette::default(), GbPalette::DMG);
        assert_eq!(GbPalette::parse("dmg"), Ok(GbPalette::DMG));
        assert_eq!(GbPalette::parse(" CGB "), Ok(GbPalette::CGB));
        let up_a = GbPalette::parse("cgb-up-a").unwrap();
        assert_eq!(up_a.label, "Color: Up+A");
        assert_eq!(up_a.boot_buttons, gb::UP | gb::A);
        let err = GbPalette::parse("sepia").unwrap_err();
        assert!(
            err.contains("sepia") && err.contains("cgb-right-b"),
            "{err}"
        );
        // Names are unique; each combo is one direction, alone or with A
        // or B.
        for (i, p) in GB_PALETTES.iter().enumerate() {
            assert_eq!(GbPalette::parse(p.name), Ok(*p));
            assert!(p.label.is_ascii());
            if i >= 2 {
                let dirs = p.boot_buttons & (gb::UP | gb::DOWN | gb::LEFT | gb::RIGHT);
                assert_eq!(dirs.count_ones(), 1, "{}", p.name);
                assert_ne!(p.boot_buttons & (gb::A | gb::B), gb::A | gb::B);
            }
        }
        use CgbSupport::*;
        assert_eq!(GbPalette::DMG.model_for(DmgOnly), (Model::Dmg, 0));
        assert_eq!(GbPalette::CGB.model_for(DmgOnly), (Model::Cgb, 0));
        assert_eq!(up_a.model_for(DmgOnly), (Model::Cgb, gb::UP | gb::A));
        // CGB-aware cartridges keep CGB mode, without boot buttons.
        for p in [GbPalette::DMG, GbPalette::CGB, up_a] {
            assert_eq!(p.model_for(CgbCompatible), (Model::Cgb, 0));
            assert_eq!(p.model_for(CgbOnly), (Model::Cgb, 0));
        }
    }

    fn gb_frame(sys: &mut dyn System) -> Vec<u32> {
        for _ in 0..3 {
            sys.run_frame().unwrap();
        }
        let mut rgb = vec![0; 160 * 144];
        sys.frame_rgb(&mut rgb);
        rgb
    }

    #[test]
    fn color_palette_runs_dmg_carts_on_a_cgb() {
        let rom = idle_gb_rom();
        let mut dmg = load(Kind::GameBoy, &rom).unwrap();
        assert_eq!(dmg.name(), "gb");
        let grey = gb_frame(dmg.as_mut());
        assert!(grey.iter().all(|p| gb_core::DMG_GREEN.contains(p)));
        for palette in [GbPalette::CGB, GB_PALETTES[13]] {
            let mut sys = load_with_bios(Kind::GameBoy, &rom, None, palette).unwrap();
            assert_eq!(sys.name(), "gbc", "{}", palette.name);
            assert_ne!(gb_frame(sys.as_mut()), grey, "{}", palette.name);
            sys.reset();
            assert_eq!(sys.name(), "gbc");
        }
        // A CGB-aware cartridge is a Color game whatever the setting.
        let mut cgb_rom = rom.clone();
        cgb_rom[0x143] = 0x80;
        cgb_rom[0x14D] = cgb_rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        let sys = load_with_bios(Kind::GameBoy, &cgb_rom, None, GbPalette::DMG).unwrap();
        assert_eq!(sys.name(), "gbc");
        // Other machines ignore the setting.
        let nes = load_with_bios(Kind::Nes, &idle_rom(), None, GbPalette::CGB).unwrap();
        assert_eq!(nes.name(), "nes");
    }

    #[test]
    fn gb_states_keep_their_model() {
        let rom = idle_gb_rom();
        let mut dmg = load(Kind::GameBoy, &rom).unwrap();
        let mut color = load_with_bios(Kind::GameBoy, &rom, None, GbPalette::CGB).unwrap();
        dmg.run_frame().unwrap();
        color.run_frame().unwrap();
        let (dmg_state, color_state) = (dmg.save_state(), color.save_state());
        let err = dmg.load_state(&color_state).unwrap_err();
        assert_eq!(err, gb_mode_mismatch(true));
        let err = color.load_state(&dmg_state).unwrap_err();
        assert_eq!(err, gb_mode_mismatch(false));
        // Both keep running as they were.
        assert_eq!(dmg.save_state(), dmg_state);
        assert_eq!(color.save_state(), color_state);
        assert_eq!((dmg.name(), color.name()), ("gb", "gbc"));
        dmg.run_frame().unwrap();
        color.run_frame().unwrap();
        // A state of the same mode loads, also across combo palettes.
        let mut up = load_with_bios(Kind::GameBoy, &rom, None, GB_PALETTES[2]).unwrap();
        up.load_state(&color_state).unwrap();
        assert_eq!(up.save_state(), color_state);
    }

    #[test]
    fn save_states_per_machine() {
        let mut machines = [
            load(Kind::Nes, &idle_rom()).unwrap(),
            load(Kind::GameBoy, &idle_gb_rom()).unwrap(),
            load(Kind::Snes, &idle_snes_rom()).unwrap(),
            load(Kind::GameBoyAdvance, &test_roms::sram_gba(0)).unwrap(),
        ];
        let mut states = Vec::new();
        for sys in &mut machines {
            sys.run_frame().unwrap();
            let saved = sys.save_state();
            sys.run_frame().unwrap();
            sys.load_state(&saved).unwrap();
            assert_eq!(sys.save_state(), saved, "{}", sys.name());
            states.push(saved);
        }
        // Each machine refuses the others' states with the core's reason
        // and keeps running.
        for (i, sys) in machines.iter_mut().enumerate() {
            for (j, state) in states.iter().enumerate() {
                if i != j {
                    let err = sys.load_state(state).unwrap_err();
                    assert!(!err.is_empty(), "{}", sys.name());
                }
            }
            assert!(sys.load_state(b"junk").is_err());
            assert_eq!(sys.save_state(), states[i]);
            sys.run_frame().unwrap();
        }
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
    fn nes_cpu_names_parse_and_survive_reset_and_state_loads() {
        assert_eq!(parse_nes_cpu("early"), Ok(CpuRevision::EarlyG));
        assert_eq!(parse_nes_cpu(" LATE "), Ok(CpuRevision::LateGOrH));
        let err = parse_nes_cpu("h").unwrap_err();
        assert!(err.contains("`h`") && err.contains("early, late"), "{err}");
        for &(name, revision, chips) in &NES_CPUS {
            assert_eq!(parse_nes_cpu(name), Ok(revision));
            assert_eq!(nes_cpu_label(revision), (name, chips));
        }
        let mut sys = NesSystem::load(&idle_rom()).unwrap();
        assert_eq!(sys.nes.cpu_revision(), CpuRevision::EarlyG);
        sys.run_frame().unwrap();
        let early_state = sys.save_state();
        sys.set_nes_cpu(CpuRevision::LateGOrH);
        assert_eq!(sys.nes.cpu_revision(), CpuRevision::LateGOrH);
        sys.reset();
        sys.run_frame().unwrap();
        assert_eq!(sys.nes.cpu_revision(), CpuRevision::LateGOrH);
        sys.load_state(&early_state).unwrap();
        assert_eq!(sys.nes.cpu_revision(), CpuRevision::LateGOrH);
        // Other machines ignore it.
        let mut gb = load(Kind::GameBoy, &idle_gb_rom()).unwrap();
        gb.set_nes_cpu(CpuRevision::LateGOrH);
        gb.run_frame().unwrap();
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
