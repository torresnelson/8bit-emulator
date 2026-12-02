//! Emulator cores for the browser.
//!
//! A [`Machine`] is what a page needs per frame: the picture as RGBA
//! pixels ready for `ImageData`, its size, and the audio samples of that
//! frame. [`WebNes`] is the NES machine, [`WebGb`] the Game Boy (DMG and
//! CGB), [`WebSnes`] the SNES and [`WebGba`] the Game Boy Advance, built
//! by [`load_machine`]. The `nes_*`
//! functions (the prefix is historical, they serve every machine) expose
//! one global machine through a plain C ABI so `web/main.js` can drive the
//! `.wasm` built for `wasm32-unknown-unknown` without bindings generators:
//!
//! 1. `nes_rom_buffer(len)` returns a buffer the page copies the ROM into,
//!    then `nes_load_system(system)` (one of the `SYSTEM_*` ids) or
//!    `nes_load()` (NES) parses it (0 = ok, else see `nes_message_*`).
//! 2. After loading: `nes_frame_width()` x `nes_frame_height()` pixels
//!    (the SNES size can change between frames, 256 or 512 wide and 224,
//!    239, 448 or 478 lines: read it again after each `nes_run_frame()`),
//!    shown at `nes_display_width()` x `nes_display_height()` (the base
//!    size, see [`display_size`]),
//!    `nes_frame_rate()` frames per second, `nes_button_mask()` the
//!    [`pad`] buttons the machine reads.
//! 3. Per frame: `nes_set_buttons(port, mask)` (a [`pad`] mask),
//!    `nes_run_frame()`, then read width x height RGBA words at
//!    `nes_frame_ptr()` and `nes_audio_len()` `f32` samples at
//!    `nes_audio_ptr()`.
//! 4. Save states: `nes_save_state()` (0 = ok) leaves the snapshot at
//!    `nes_state_ptr()`, `nes_state_len()` bytes; to restore one, copy it
//!    into `nes_state_buffer(len)` and call `nes_load_state()` (0 = ok,
//!    else see `nes_message_*`: another game's state, a damaged file).
//! 5. Battery saves (GBA and battery Game Boy carts, a `.sav` file): right
//!    after loading the game, copy a stored save into
//!    `nes_state_buffer(len)` and call `nes_load_battery(now)` (0 = ok).
//!    `nes_battery_len()` is 0 when the cartridge has none; while it
//!    runs, `nes_battery_dirty()` turns 1 when the game wrote to it, then
//!    read `nes_battery_len()` bytes at `nes_battery_ptr(now)`, store
//!    them and call `nes_battery_clear_dirty()`. `now` is the wall clock
//!    in Unix seconds (`Date.now() / 1000`; wasm has no clock): Game Boy
//!    MBC3 clock carts (`nes_battery_clock()` = 1) end their save with
//!    the clock footer stamped with it, so the page stores their save
//!    again when it is hidden, dirty or not.
//!    The cartridge clock runs whenever the console is on, as on
//!    hardware, also while the page stops emulating (a hidden tab, the
//!    STATE menu): call `nes_clock_stop(now)` when frames stop and
//!    `nes_clock_start(now)` when they run again, and the clock catches
//!    up by the time in between, to the microsecond and with its
//!    sub-second phase kept (no frames run). Both are no-ops without a
//!    clock and may repeat.
//! 6. DMG-only Game Boy cartridges: copy a [`DMG_MODES`] id (UTF-8)
//!    into `nes_state_buffer(len)` and call `nes_set_dmg_mode()` (0 =
//!    stored, 3 = stored and the running DMG-only game restarted with
//!    it, 1 = unknown id). Later Game Boy loads use it.
//! 7. NES CPU revision: `nes_set_cpu_revision(id)` ([`CPU_REVISION_EARLY`]
//!    or [`CPU_REVISION_LATE`]; 0 = stored, 3 = stored and applied to the
//!    running NES game, 1 = unknown id). Later NES loads use it, and
//!    resets and save state loads keep it. `nes_cpu_revision()` reads it
//!    back (from the running NES game when there is one).
//!
//! Pointers stay valid until the next call that mutates the instance.

use std::cell::RefCell;

use std::cell::Cell;

use gb_core::mbc::{RTC_FOOTER_SIZE, RTC_FOOTER_SIZE_32};
use gb_core::{CgbSupport, GameBoy, Model};
use gba_core::Gba;
use nes_core::{CpuRevision, Error, NES_PALETTE, Nes, SCREEN_HEIGHT, SCREEN_WIDTH};
use snes_core::Snes;

/// Generic controller buttons, the superset of the NES, Game Boy, SNES
/// and Game Boy Advance pads (the same bits as the desktop frontend). The low byte has the NES
/// report order (`nes_core::buttons`).
pub mod pad {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const SELECT: u32 = 1 << 2;
    pub const START: u32 = 1 << 3;
    pub const UP: u32 = 1 << 4;
    pub const DOWN: u32 = 1 << 5;
    pub const LEFT: u32 = 1 << 6;
    pub const RIGHT: u32 = 1 << 7;
    pub const X: u32 = 1 << 8;
    pub const Y: u32 = 1 << 9;
    pub const L: u32 = 1 << 10;
    pub const R: u32 = 1 << 11;
    /// The eight buttons of the NES and Game Boy pads.
    pub const BASIC: u32 = 0x00FF;
}

/// System ids for `nes_load_system`, picked by the page from the file
/// extension (`.nes`, `.gb`, `.gbc`, `.sfc`/`.smc`, `.gba`).
pub const SYSTEM_NES: u32 = 0;
pub const SYSTEM_GB: u32 = 1;
pub const SYSTEM_GBC: u32 = 2;
pub const SYSTEM_SNES: u32 = 3;
pub const SYSTEM_GBA: u32 = 4;

/// Logical size of a `width` x `height` picture, which sets the screen
/// aspect on the page: the SNES doubles its width in hi-res modes (512 for
/// 256) and its lines when interlaced (448 or 478 for 224 or 239), so a
/// dimension above the base 256x240 is halved. The canvas keeps every
/// pixel; only its shown aspect follows this size.
pub fn display_size(width: usize, height: usize) -> (usize, usize) {
    let width = if width > 256 { width / 2 } else { width };
    let height = if height > 240 { height / 2 } else { height };
    (width, height)
}

/// A running game as the page sees it.
pub trait Machine {
    /// Size of the last frame in pixels: NES 256x240, Game Boy 160x144,
    /// Game Boy Advance 240x160, SNES 256x224 or 256x239 (overscan; it can change between frames),
    /// 512 wide in hi-res modes and 448 or 478 lines when interlaced.
    fn frame_size(&self) -> (usize, usize);
    /// Size the picture is shown at, see [`display_size`].
    fn display_size(&self) -> (usize, usize) {
        let (width, height) = self.frame_size();
        display_size(width, height)
    }
    /// Frames per second.
    fn frame_rate(&self) -> f64;
    /// The [`pad`] buttons the machine reads; the others are ignored.
    fn buttons(&self) -> u32;
    /// Runs one frame, refreshing [`Machine::rgba`] and replacing
    /// [`Machine::audio`] with the samples of that frame.
    fn run_frame(&mut self) -> Result<(), String>;
    /// The last frame, width x height little-endian RGBA words, row major.
    fn rgba(&self) -> &[u32];
    /// Mono samples generated by the last [`Machine::run_frame`].
    fn audio(&self) -> &[f32];
    /// Output rate in Hz; `0` turns sample generation off.
    fn set_sample_rate(&mut self, hz: f64);
    /// Pressed [`pad`] buttons of `port` (0 or 1).
    fn set_buttons(&mut self, port: usize, mask: u32);
    /// Presses the reset button.
    fn reset(&mut self);
    /// Snapshot of the whole machine: the core's save state blob, tagged
    /// with the machine and a fingerprint of the ROM it belongs to
    /// (NES about 76 KB, SNES 0.5 to 1.3 MB).
    fn save_state(&self) -> Vec<u8>;
    /// Restores a [`Machine::save_state`] blob. A blob from another game,
    /// another machine or a damaged file is rejected with the core's
    /// reason and leaves the running game untouched. Sound the core had
    /// buffered is dropped.
    fn load_state(&mut self, data: &[u8]) -> Result<(), String>;
    /// The battery save (the cartridge's save memory, a `.sav` file);
    /// empty when the cartridge has none. A cartridge clock appends its
    /// footer stamped with `now_unix`, the wall clock in Unix seconds.
    fn battery(&mut self, _now_unix: u64) -> &[u8] {
        &[]
    }
    /// Size of [`Machine::battery`] in bytes, 0 without a save.
    fn battery_len(&self) -> usize {
        0
    }
    /// Whether the battery save ends with a clock footer, whose stamp
    /// goes stale as time passes (store it when the page is hidden).
    fn battery_clock(&self) -> bool {
        false
    }
    /// Restores a battery save. Call it before the first frame: games
    /// read their save when they boot. A clock footer advances by the
    /// time between its stamp and `now_unix`.
    fn load_battery(&mut self, _data: &[u8], _now_unix: u64) -> Result<(), String> {
        Err("this cartridge has no battery save".to_string())
    }
    /// Whether the battery save changed since
    /// [`Machine::clear_battery_dirty`].
    fn battery_dirty(&self) -> bool {
        false
    }
    /// Marks the battery save as stored.
    fn clear_battery_dirty(&mut self) {}
    /// The page stopped running frames at `now_unix` (Unix seconds,
    /// fractional): remember when. Repeated calls keep the first time.
    fn stop_clock(&mut self, _now_unix: f64) {}
    /// Frames run again at `now_unix`: advance the cartridge clock by
    /// the wall time since [`Machine::stop_clock`] (unless the game
    /// halted it). No-op when not stopped.
    fn start_clock(&mut self, _now_unix: f64) {}
    /// Switches a DMG-only Game Boy cartridge to the hardware and boot
    /// buttons of a [`dmg_mode`], restarting it (the cartridge RAM is
    /// kept) when they differ from the running ones. Returns whether it
    /// restarted; other machines and cartridges ignore it.
    fn set_dmg_mode(&mut self, _model: Model, _buttons: u8) -> bool {
        false
    }
    /// Sets the NES CPU revision of a running NES game, returning
    /// whether it applied; other machines ignore it.
    fn set_cpu_revision(&mut self, _revision: CpuRevision) -> bool {
        false
    }
    /// The running NES game's CPU revision, `None` on other machines.
    fn cpu_revision(&self) -> Option<CpuRevision> {
        None
    }
}

/// `nes_set_cpu_revision` id of [`CpuRevision::EarlyG`] (letterless,
/// RP2A03E, an RP2A03G before 1990; the default), `early` on the page
/// and for the desktop `--nes-cpu`.
pub const CPU_REVISION_EARLY: u32 = 0;
/// `nes_set_cpu_revision` id of [`CpuRevision::LateGOrH`] (an RP2A03G
/// from 1990 on, an RP2A03H), `late` on the page and the desktop.
pub const CPU_REVISION_LATE: u32 = 1;

/// The revision of a `CPU_REVISION_*` id, `None` for an unknown one.
pub fn cpu_revision(id: u32) -> Option<CpuRevision> {
    match id {
        CPU_REVISION_EARLY => Some(CpuRevision::EarlyG),
        CPU_REVISION_LATE => Some(CpuRevision::LateGOrH),
        _ => None,
    }
}

/// The `CPU_REVISION_*` id of a revision.
pub fn cpu_revision_id(revision: CpuRevision) -> u32 {
    match revision {
        CpuRevision::EarlyG => CPU_REVISION_EARLY,
        CpuRevision::LateGOrH => CPU_REVISION_LATE,
    }
}

/// Settings ids for DMG-only Game Boy cartridges, the same as the
/// desktop `nes` binary's: `dmg` runs them on a DMG (green shades, the
/// default); `cgb` on a CGB, coloured with the palette its boot ROM
/// picks from the title checksum; `cgb-<direction>[-a|-b]` on a CGB
/// with that boot ROM button combination held, which picks one of its
/// 12 override palettes. CGB-aware cartridges run on a CGB whatever the
/// setting.
pub const DMG_MODES: [&str; 14] = [
    "dmg",
    "cgb",
    "cgb-up",
    "cgb-up-a",
    "cgb-up-b",
    "cgb-left",
    "cgb-left-a",
    "cgb-left-b",
    "cgb-down",
    "cgb-down-a",
    "cgb-down-b",
    "cgb-right",
    "cgb-right-a",
    "cgb-right-b",
];

/// The model and boot buttons (`gb_core::buttons` mask) of a
/// [`DMG_MODES`] id, `None` for an unknown one.
pub fn dmg_mode(id: &str) -> Option<(Model, u8)> {
    use gb_core::buttons::{A, B, DOWN, LEFT, RIGHT, UP};
    match id {
        "dmg" => return Some((Model::Dmg, 0)),
        "cgb" => return Some((Model::Cgb, 0)),
        _ => {}
    }
    let combo = id.strip_prefix("cgb-")?;
    let (direction, extra) = match combo.split_once('-') {
        Some((direction, "a")) => (direction, A),
        Some((direction, "b")) => (direction, B),
        Some(_) => return None,
        None => (combo, 0),
    };
    let direction = match direction {
        "up" => UP,
        "left" => LEFT,
        "down" => DOWN,
        "right" => RIGHT,
        _ => return None,
    };
    Some((Model::Cgb, direction | extra))
}

/// Builds the machine for a `SYSTEM_*` id from ROM bytes.
pub fn load_machine(system: u32, rom: &[u8]) -> Result<Box<dyn Machine>, String> {
    match system {
        SYSTEM_NES => {
            let mut nes = WebNes::load(rom).map_err(|e| e.to_string())?;
            nes.set_cpu_revision(NES_CPU.get());
            Ok(Box::new(nes))
        }
        // The header and the DMG mode pick the model, whatever the
        // extension says.
        SYSTEM_GB | SYSTEM_GBC => {
            let (model, buttons) = DMG_MODE.get();
            Ok(Box::new(WebGb::load_with(rom, model, buttons)?))
        }
        SYSTEM_SNES => Ok(Box::new(WebSnes::load(rom)?)),
        SYSTEM_GBA => Ok(Box::new(WebGba::load(rom)?)),
        _ => Err(format!("unknown system id {system}")),
    }
}

/// NTSC NES: 39375000 / 655171 Hz, from the 21.477 MHz master clock.
pub const NES_FRAME_RATE: f64 = 39_375_000.0 / 655_171.0;

/// Pixels per frame.
pub const FRAME_PIXELS: usize = SCREEN_WIDTH * SCREEN_HEIGHT;

/// [`NES_PALETTE`] (`0x00RRGGBB`) as little-endian RGBA words, the byte
/// order of a canvas `ImageData` (R, G, B, A in memory).
const RGBA_PALETTE: [u32; 64] = {
    let mut out = [0u32; 64];
    let mut i = 0;
    while i < 64 {
        out[i] = rgb_to_rgba(NES_PALETTE[i]);
        i += 1;
    }
    out
};

/// A console plus the per-frame output buffers of the page.
pub struct WebNes {
    nes: Nes,
    rgba: Vec<u32>,
    audio: Vec<f32>,
}

impl WebNes {
    /// Parses an iNES image and powers on, with sound off until
    /// [`WebNes::set_sample_rate`].
    pub fn load(rom: &[u8]) -> Result<Self, Error> {
        let mut nes = Nes::from_ines(rom)?;
        nes.set_audio_sample_rate(0.0);
        Ok(WebNes {
            nes,
            rgba: vec![RGBA_PALETTE[0x0F]; FRAME_PIXELS],
            audio: Vec::new(),
        })
    }

    /// Runs one frame, then refreshes [`WebNes::rgba`] and replaces
    /// [`WebNes::audio`] with the samples of that frame.
    pub fn run_frame(&mut self) -> Result<(), Error> {
        self.nes.run_frame()?;
        for (out, &index) in self.rgba.iter_mut().zip(self.nes.frame_buffer()) {
            *out = RGBA_PALETTE[usize::from(index & 0x3F)];
        }
        self.audio.clear();
        self.nes.take_audio(&mut self.audio);
        Ok(())
    }

    /// The last frame, [`FRAME_PIXELS`] RGBA words, row major.
    pub fn rgba(&self) -> &[u32] {
        &self.rgba
    }

    /// Mono samples generated by the last [`WebNes::run_frame`].
    pub fn audio(&self) -> &[f32] {
        &self.audio
    }

    /// Output rate in Hz; `0` turns sample generation off.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.nes.set_audio_sample_rate(hz);
    }

    /// Pressed buttons of `port` (0 or 1), a mask of
    /// [`nes_core::buttons`] constants.
    pub fn set_buttons(&mut self, port: usize, mask: u8) {
        self.nes.set_buttons(port, mask);
    }

    /// Presses the reset button.
    pub fn reset(&mut self) {
        self.nes.reset();
    }

    /// Sets the CPU revision; resets and save state loads keep it.
    pub fn set_cpu_revision(&mut self, revision: CpuRevision) {
        self.nes.set_cpu_revision(revision);
    }

    /// The CPU revision in use.
    pub fn cpu_revision(&self) -> CpuRevision {
        self.nes.cpu_revision()
    }
}

impl Machine for WebNes {
    fn frame_size(&self) -> (usize, usize) {
        (SCREEN_WIDTH, SCREEN_HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        NES_FRAME_RATE
    }

    fn buttons(&self) -> u32 {
        pad::BASIC
    }

    fn run_frame(&mut self) -> Result<(), String> {
        WebNes::run_frame(self).map_err(|e| e.to_string())
    }

    fn rgba(&self) -> &[u32] {
        WebNes::rgba(self)
    }

    fn audio(&self) -> &[f32] {
        WebNes::audio(self)
    }

    fn set_sample_rate(&mut self, hz: f64) {
        WebNes::set_sample_rate(self, hz);
    }

    fn set_buttons(&mut self, port: usize, mask: u32) {
        // The low byte is in `nes_core::buttons` order; X, Y, L and R do
        // not exist on the NES pad.
        WebNes::set_buttons(self, port, (mask & pad::BASIC) as u8);
    }

    fn reset(&mut self) {
        WebNes::reset(self);
    }

    fn save_state(&self) -> Vec<u8> {
        self.nes.save_state()
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        self.nes.load_state(data).map_err(|e| e.to_string())
    }

    fn set_cpu_revision(&mut self, revision: CpuRevision) -> bool {
        WebNes::set_cpu_revision(self, revision);
        true
    }

    fn cpu_revision(&self) -> Option<CpuRevision> {
        Some(WebNes::cpu_revision(self))
    }
}

/// `0x00RRGGBB` as a little-endian RGBA word (R, G, B, A in memory).
const fn rgb_to_rgba(c: u32) -> u32 {
    let (r, g, b) = ((c >> 16) & 0xFF, (c >> 8) & 0xFF, c & 0xFF);
    0xFF00_0000 | (b << 16) | (g << 8) | r
}

/// Game Boy joypad bits (`gb_core::buttons`: Right, Left, Up, Down, A,
/// B, Select, Start from bit 0) for a [`pad`] mask; X, Y, L and R are
/// dropped.
pub fn gb_buttons(mask: u32) -> u8 {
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

/// A Game Boy (DMG or CGB: CGB-aware cartridges always run on a CGB,
/// DMG-only ones on the model of the [`dmg_mode`]) plus the page's
/// per-frame buffers. One joypad; DMG shades stay the core's green.
/// Cartridges with a battery expose their RAM as the battery save.
pub struct WebGb {
    gb: GameBoy,
    rgba: Vec<u32>,
    audio: Vec<f32>,
    /// The battery RAM as the page last stored or uploaded it (empty
    /// without a battery). The core keeps no dirty flag, so
    /// [`Machine::battery_dirty`] compares against this copy; the page
    /// asks once a second at most, not per frame.
    stored: Vec<u8>,
    /// The save as [`Machine::battery`] last built it: the battery RAM
    /// plus the MBC3 clock footer.
    save: Vec<u8>,
    /// When the page stopped running frames ([`Machine::stop_clock`]),
    /// in fractional Unix seconds; `None` while frames run or without
    /// a clock. While stopped, [`Machine::battery`] stamps the footer
    /// with this time: the core's clock is frozen at it, so a fresh
    /// stamp would drop the stopped time.
    stopped: Option<f64>,
}

impl WebGb {
    /// Parses a `.gb`/`.gbc` image and powers on (no boot ROM) as the
    /// header says (DMG for DMG-only cartridges), with sound off until
    /// [`Machine::set_sample_rate`].
    pub fn load(rom: &[u8]) -> Result<Self, String> {
        Self::load_with(rom, Model::Dmg, 0)
    }

    /// Like [`WebGb::load`], with DMG-only cartridges on `model` with
    /// `buttons` held at boot (a [`dmg_mode`]); a CGB `model` colours
    /// them with the boot ROM's compatibility palettes.
    pub fn load_with(rom: &[u8], model: Model, buttons: u8) -> Result<Self, String> {
        let gb = if model.is_cgb() {
            GameBoy::with_model_and_boot_buttons(rom, model, buttons)
        } else {
            GameBoy::new(rom)
        };
        let mut gb = gb.map_err(|e| e.to_string())?;
        gb.set_audio_sample_rate(0.0);
        let stored = gb.battery_ram().unwrap_or_default().to_vec();
        Ok(WebGb {
            gb,
            rgba: vec![0xFF00_0000; GameBoy::WIDTH * GameBoy::HEIGHT],
            audio: Vec::new(),
            stored,
            save: Vec::new(),
            stopped: None,
        })
    }

    /// Hardware the game runs on.
    pub fn model(&self) -> Model {
        self.gb.model()
    }
}

/// Unix seconds from the page's `Date.now() / 1000` (fractions dropped;
/// negative or NaN times read as 0).
fn unix_seconds(now: f64) -> u64 {
    now as u64
}

/// Whole microseconds from `from` to `to` (fractional Unix seconds),
/// rounded (an f64 near 1.8e9 s resolves about 0.24 us, so a 0.4 s gap
/// reads 399999.76 us) and 0 when `to` is earlier or either is NaN.
fn elapsed_micros(from: f64, to: f64) -> u64 {
    // `as` saturates: NaN and negative give 0.
    ((to - from) * 1e6).round() as u64
}

/// The player-facing name of a Game Boy model in save state messages.
fn model_name(model: Model) -> &'static str {
    if model.is_cgb() { "Color" } else { "DMG" }
}

impl Machine for WebGb {
    fn frame_size(&self) -> (usize, usize) {
        (GameBoy::WIDTH, GameBoy::HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        self.gb.frame_rate()
    }

    fn buttons(&self) -> u32 {
        pad::BASIC
    }

    fn run_frame(&mut self) -> Result<(), String> {
        self.gb.run_frame().map_err(|e| e.to_string())?;
        for (out, &rgb) in self.rgba.iter_mut().zip(self.gb.framebuffer()) {
            *out = rgb_to_rgba(rgb);
        }
        self.audio.clear();
        self.gb.take_audio(&mut self.audio);
        Ok(())
    }

    fn rgba(&self) -> &[u32] {
        &self.rgba
    }

    fn audio(&self) -> &[f32] {
        &self.audio
    }

    fn set_sample_rate(&mut self, hz: f64) {
        self.gb.set_audio_sample_rate(hz);
    }

    fn set_buttons(&mut self, port: usize, mask: u32) {
        if port == 0 {
            self.gb.set_buttons(gb_buttons(mask));
        }
    }

    /// A power cycle; the core keeps the battery RAM and the MBC3
    /// clock.
    fn reset(&mut self) {
        self.gb.reset();
    }

    fn save_state(&self) -> Vec<u8> {
        self.gb.save_state()
    }

    /// A state saved on the other model (a DMG-only game as a DMG and in
    /// colour) is refused: the core would switch the hardware with it.
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let mut next = self.gb.clone();
        next.load_state(data).map_err(|e| e.to_string())?;
        let (saved, running) = (next.model(), self.gb.model());
        if saved.is_cgb() != running.is_cgb() {
            return Err(format!(
                "this state was saved in {} mode; set GB (DMG) games to {} to load it",
                model_name(saved),
                model_name(saved),
            ));
        }
        self.gb = next;
        self.audio.clear();
        // The state's clock replaces the stopped one; the page stops it
        // again from now.
        self.stopped = None;
        Ok(())
    }

    fn set_dmg_mode(&mut self, model: Model, buttons: u8) -> bool {
        let cartridge = &self.gb.bus.cartridge;
        let model = if model.is_cgb() { model } else { Model::Dmg };
        if cartridge.header().cgb != CgbSupport::DmgOnly
            || (self.gb.model(), self.gb.bus.boot_buttons()) == (model, buttons)
        {
            return false;
        }
        let Ok(mut next) = WebGb::load_with(cartridge.rom(), model, buttons) else {
            return false;
        };
        // `next` is a new machine, not a reset one, so its cartridge is
        // fresh. Insert the running cartridge and power cycle: the
        // core's reset keeps the battery RAM and the MBC3 clock (with
        // its sub-second phase), restarts banking, and keeps the new
        // model and boot buttons.
        next.gb.bus.cartridge = cartridge.clone();
        next.gb.reset();
        next.gb.set_audio_sample_rate(self.gb.bus.apu.sample_rate());
        // Unsaved writes stay dirty across the restart.
        next.stored = std::mem::take(&mut self.stored);
        next.stopped = self.stopped.take();
        *self = next;
        true
    }

    /// The battery RAM, then the clock footer on MBC3 clock carts (a
    /// footer-only save without RAM).
    fn battery(&mut self, now_unix: u64) -> &[u8] {
        self.save.clear();
        self.save
            .extend_from_slice(self.gb.battery_ram().unwrap_or_default());
        let stamp = self.stopped.map_or(now_unix, unix_seconds);
        if let Some(footer) = self.gb.rtc_footer(stamp) {
            self.save.extend_from_slice(&footer);
        }
        &self.save
    }

    fn battery_len(&self) -> usize {
        let ram = self.gb.battery_ram().map_or(0, <[u8]>::len);
        ram + if self.gb.has_rtc() {
            RTC_FOOTER_SIZE
        } else {
            0
        }
    }

    fn battery_clock(&self) -> bool {
        self.gb.has_rtc()
    }

    /// Splits `data` at the RAM size: on a clock cart a 48 or 44 byte
    /// rest is the clock footer, and a RAM-only save (an older one)
    /// keeps the running clock. Other sizes are refused; a refused save
    /// changes nothing.
    fn load_battery(&mut self, data: &[u8], now_unix: u64) -> Result<(), String> {
        let ram_len = self.gb.battery_ram().map_or(0, <[u8]>::len);
        let clock = self.gb.has_rtc();
        let (ram, footer) = match data.len().checked_sub(ram_len) {
            Some(RTC_FOOTER_SIZE | RTC_FOOTER_SIZE_32) if clock => data.split_at(ram_len),
            _ => (data, &[][..]),
        };
        if footer.is_empty() {
            if clock && ram_len == 0 {
                return Err(format!(
                    "save is {} bytes, the cartridge clock is {RTC_FOOTER_SIZE} (or {RTC_FOOTER_SIZE_32})",
                    data.len()
                ));
            }
            return match self.gb.load_battery_ram(data) {
                Ok(()) => {
                    self.stored = data.to_vec();
                    Ok(())
                }
                Err(e) if clock => Err(format!(
                    "{e}, plus {RTC_FOOTER_SIZE} (or {RTC_FOOTER_SIZE_32}) for the clock"
                )),
                Err(e) => Err(e.to_string()),
            };
        }
        self.gb
            .load_rtc_footer(footer, now_unix)
            .map_err(|e| e.to_string())?;
        // The footer set the clock as of `now_unix`; the page stops it
        // again from then.
        self.stopped = None;
        if ram_len > 0 {
            self.gb.load_battery_ram(ram).map_err(|e| e.to_string())?;
        }
        self.stored = ram.to_vec();
        Ok(())
    }

    fn battery_dirty(&self) -> bool {
        self.gb.battery_ram().unwrap_or_default() != self.stored.as_slice()
    }

    fn clear_battery_dirty(&mut self) {
        self.stored = self.gb.battery_ram().unwrap_or_default().to_vec();
    }

    fn stop_clock(&mut self, now_unix: f64) {
        if self.stopped.is_none() && self.gb.has_rtc() {
            self.stopped = Some(now_unix);
        }
    }

    /// Advances the clock by the microseconds since the stop, carrying
    /// its sub-second phase, so stops of any length lose no time (a
    /// footer round trip would round to whole seconds and restart the
    /// phase). A wall clock that went back counts as no time.
    fn start_clock(&mut self, now_unix: f64) {
        if let Some(stopped_at) = self.stopped.take() {
            self.gb.advance_rtc(elapsed_micros(stopped_at, now_unix));
        }
    }
}

/// SNES joypad bits (`snes_core::buttons`) for a [`pad`] mask.
pub fn snes_buttons(mask: u32) -> u16 {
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

/// A SNES plus the page's per-frame buffers; two pads, 12 buttons.
pub struct WebSnes {
    snes: Snes,
    rgba: Vec<u32>,
    audio: Vec<f32>,
}

impl WebSnes {
    /// Parses a `.sfc`/`.smc` image (copier header allowed) and powers on,
    /// with sound off until [`Machine::set_sample_rate`]. Boards with a
    /// coprocessor are rejected with the core's message.
    pub fn load(rom: &[u8]) -> Result<Self, String> {
        let mut snes = Snes::new(rom).map_err(|e| e.to_string())?;
        snes.set_sample_rate(0.0);
        let rgba = vec![0xFF00_0000; snes.width() * snes.height()];
        Ok(WebSnes {
            snes,
            rgba,
            audio: Vec::new(),
        })
    }
}

impl Machine for WebSnes {
    fn frame_size(&self) -> (usize, usize) {
        (self.snes.width(), self.rgba.len() / self.snes.width())
    }

    fn frame_rate(&self) -> f64 {
        self.snes.frame_rate()
    }

    fn buttons(&self) -> u32 {
        pad::BASIC | pad::X | pad::Y | pad::L | pad::R
    }

    fn run_frame(&mut self) -> Result<(), String> {
        // `false` means VBlank did not come within two frame times; the
        // core stays consistent and the next frame carries on.
        self.snes.run_frame();
        let frame = self.snes.framebuffer();
        self.rgba.clear();
        self.rgba.extend(frame.iter().map(|&rgb| rgb_to_rgba(rgb)));
        self.audio.clear();
        self.snes.take_samples_mono(&mut self.audio);
        Ok(())
    }

    fn rgba(&self) -> &[u32] {
        &self.rgba
    }

    fn audio(&self) -> &[f32] {
        &self.audio
    }

    fn set_sample_rate(&mut self, hz: f64) {
        self.snes.set_sample_rate(hz);
    }

    fn set_buttons(&mut self, port: usize, mask: u32) {
        self.snes.set_buttons(port, snes_buttons(mask));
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
pub fn gba_buttons(mask: u32) -> u16 {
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

/// A Game Boy Advance (BIOS calls emulated, no BIOS image) plus the
/// page's per-frame buffers; one keypad with A, B, L and R, and the
/// cartridge's battery save.
pub struct WebGba {
    gba: Gba,
    rgba: Vec<u32>,
    audio: Vec<f32>,
}

impl WebGba {
    /// Parses a `.gba` image and powers on straight into the game, with
    /// sound off until [`Machine::set_sample_rate`].
    pub fn load(rom: &[u8]) -> Result<Self, String> {
        let mut gba = Gba::new(rom).map_err(|e| e.to_string())?;
        gba.set_audio_sample_rate(0.0);
        Ok(WebGba {
            gba,
            rgba: vec![0xFF00_0000; Gba::WIDTH * Gba::HEIGHT],
            audio: Vec::new(),
        })
    }
}

impl Machine for WebGba {
    fn frame_size(&self) -> (usize, usize) {
        (Gba::WIDTH, Gba::HEIGHT)
    }

    fn frame_rate(&self) -> f64 {
        self.gba.frame_rate()
    }

    fn buttons(&self) -> u32 {
        pad::BASIC | pad::L | pad::R
    }

    fn run_frame(&mut self) -> Result<(), String> {
        // The core caps a frame at two frame times without VBlank and
        // carries on; there is no error to report.
        self.gba.run_frame();
        for (out, &rgb) in self.rgba.iter_mut().zip(self.gba.framebuffer()) {
            *out = rgb_to_rgba(rgb);
        }
        self.audio.clear();
        self.gba.take_audio(&mut self.audio);
        Ok(())
    }

    fn rgba(&self) -> &[u32] {
        &self.rgba
    }

    fn audio(&self) -> &[f32] {
        &self.audio
    }

    fn set_sample_rate(&mut self, hz: f64) {
        self.gba.set_audio_sample_rate(hz);
    }

    fn set_buttons(&mut self, port: usize, mask: u32) {
        if port == 0 {
            self.gba.set_buttons(gba_buttons(mask));
        }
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

    fn battery(&mut self, _now_unix: u64) -> &[u8] {
        self.gba.save_data()
    }

    fn battery_len(&self) -> usize {
        self.gba.save_data().len()
    }

    fn load_battery(&mut self, data: &[u8], _now_unix: u64) -> Result<(), String> {
        self.gba.load_save_data(data).map_err(|e| e.to_string())
    }

    fn battery_dirty(&self) -> bool {
        self.gba.save_dirty()
    }

    fn clear_battery_dirty(&mut self) {
        self.gba.clear_save_dirty();
    }
}

thread_local! {
    static ROM: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static MACHINE: RefCell<Option<Box<dyn Machine>>> = const { RefCell::new(None) };
    static MESSAGE: RefCell<String> = const { RefCell::new(String::new()) };
    /// Save state exchange buffer: the last `nes_save_state` snapshot, or
    /// the blob the page uploads for `nes_load_state`.
    static STATE: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    /// Model and boot buttons for DMG-only Game Boy cartridges
    /// ([`dmg_mode`]), set by `nes_set_dmg_mode`.
    static DMG_MODE: Cell<(Model, u8)> = const { Cell::new((Model::Dmg, 0)) };
    /// CPU revision for NES games, set by `nes_set_cpu_revision`.
    static NES_CPU: Cell<CpuRevision> = const { Cell::new(CpuRevision::EarlyG) };
}

fn set_message(msg: String) -> i32 {
    MESSAGE.with_borrow_mut(|m| *m = msg);
    1
}

fn with_machine<T>(default: T, f: impl FnOnce(&mut (dyn Machine + 'static)) -> T) -> T {
    MACHINE.with_borrow_mut(|machine| machine.as_deref_mut().map_or(default, f))
}

/// Resizes the ROM upload buffer to `len` bytes and returns its address.
#[unsafe(no_mangle)]
pub extern "C" fn nes_rom_buffer(len: usize) -> *mut u8 {
    ROM.with_borrow_mut(|rom| {
        rom.clear();
        rom.resize(len, 0);
        rom.as_mut_ptr()
    })
}

/// Loads the ROM upload buffer as the machine `system` (a `SYSTEM_*` id),
/// replacing the running game on success. Returns 0, or 1 with the reason
/// in `nes_message_*` (a bad image, an unsupported SNES coprocessor).
#[unsafe(no_mangle)]
pub extern "C" fn nes_load_system(system: u32) -> i32 {
    let loaded = ROM.with_borrow(|rom| load_machine(system, rom));
    match loaded {
        Ok(machine) => {
            MACHINE.with_borrow_mut(|slot| *slot = Some(machine));
            0
        }
        Err(e) => set_message(e),
    }
}

/// Loads the ROM upload buffer as an NES game, see `nes_load_system`.
#[unsafe(no_mangle)]
pub extern "C" fn nes_load() -> i32 {
    nes_load_system(SYSTEM_NES)
}

/// Picture width in pixels of the loaded machine, 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_frame_width() -> u32 {
    with_machine(0, |m| m.frame_size().0 as u32)
}

/// Picture height in pixels of the loaded machine, 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_frame_height() -> u32 {
    with_machine(0, |m| m.frame_size().1 as u32)
}

/// Shown width of the loaded machine's picture (see [`display_size`]),
/// 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_display_width() -> u32 {
    with_machine(0, |m| m.display_size().0 as u32)
}

/// Shown height of the loaded machine's picture (see [`display_size`]),
/// 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_display_height() -> u32 {
    with_machine(0, |m| m.display_size().1 as u32)
}

/// Frames per second of the loaded machine, 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_frame_rate() -> f64 {
    with_machine(0.0, |m| m.frame_rate())
}

/// The [`pad`] buttons the loaded machine reads, 0 without a game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_button_mask() -> u32 {
    with_machine(0, |m| m.buttons())
}

/// Runs one frame. Returns 0, 1 when emulation stopped (the reason is in
/// `nes_message_*`), or 2 without a loaded game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_run_frame() -> i32 {
    match with_machine(None, |m| Some(m.run_frame())) {
        Some(Ok(())) => 0,
        Some(Err(e)) => set_message(format!("emulation stopped: {e}")),
        None => 2,
    }
}

/// Address of the last frame (width x height RGBA words), or null.
#[unsafe(no_mangle)]
pub extern "C" fn nes_frame_ptr() -> *const u32 {
    with_machine(std::ptr::null(), |m| m.rgba().as_ptr())
}

/// Address of the last frame's audio samples, or null.
#[unsafe(no_mangle)]
pub extern "C" fn nes_audio_ptr() -> *const f32 {
    with_machine(std::ptr::null(), |m| m.audio().as_ptr())
}

/// Number of samples at `nes_audio_ptr`.
#[unsafe(no_mangle)]
pub extern "C" fn nes_audio_len() -> usize {
    with_machine(0, |m| m.audio().len())
}

/// Sets the audio output rate in Hz (0 = silent).
#[unsafe(no_mangle)]
pub extern "C" fn nes_set_sample_rate(hz: f64) {
    with_machine((), |m| m.set_sample_rate(hz));
}

/// Sets the pressed buttons of controller `port`, a [`pad`] mask (12
/// bits; machines ignore the buttons they do not have).
#[unsafe(no_mangle)]
pub extern "C" fn nes_set_buttons(port: u32, mask: u32) {
    with_machine((), |m| m.set_buttons(port as usize, mask));
}

/// Presses the reset button.
#[unsafe(no_mangle)]
pub extern "C" fn nes_reset() {
    with_machine((), |m| m.reset());
}

/// Snapshots the running game into the state buffer (`nes_state_ptr`,
/// `nes_state_len`). Returns 0, or 2 without a loaded game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_save_state() -> i32 {
    match with_machine(None, |m| Some(m.save_state())) {
        Some(data) => {
            STATE.with_borrow_mut(|state| *state = data);
            0
        }
        None => 2,
    }
}

/// Address of the state buffer.
#[unsafe(no_mangle)]
pub extern "C" fn nes_state_ptr() -> *const u8 {
    STATE.with_borrow(|state| state.as_ptr())
}

/// Length in bytes of the state buffer.
#[unsafe(no_mangle)]
pub extern "C" fn nes_state_len() -> usize {
    STATE.with_borrow(Vec::len)
}

/// Resizes the state buffer to `len` bytes for an upload and returns its
/// address.
#[unsafe(no_mangle)]
pub extern "C" fn nes_state_buffer(len: usize) -> *mut u8 {
    STATE.with_borrow_mut(|state| {
        state.clear();
        state.resize(len, 0);
        state.as_mut_ptr()
    })
}

/// Restores the state buffer into the running game. Returns 0, 1 with
/// the reason in `nes_message_*` (a state of another game, a damaged
/// blob; the game keeps running as it was), or 2 without a loaded game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_load_state() -> i32 {
    let result = STATE.with_borrow(|state| with_machine(None, |m| Some(m.load_state(state))));
    match result {
        Some(Ok(())) => 0,
        Some(Err(e)) => set_message(e),
        None => 2,
    }
}

/// Restores the state buffer (see `nes_state_buffer`) as the game's
/// battery save; call it right after loading the game. `now` is the
/// wall clock in Unix seconds: a clock footer in the save advances by
/// the time since it was stamped. Returns 0, 1 with the reason in
/// `nes_message_*` (no battery, wrong size), or 2 without a loaded game.
#[unsafe(no_mangle)]
pub extern "C" fn nes_load_battery(now: f64) -> i32 {
    let now = unix_seconds(now);
    let result = STATE.with_borrow(|data| with_machine(None, |m| Some(m.load_battery(data, now))));
    match result {
        Some(Ok(())) => 0,
        Some(Err(e)) => set_message(e),
        None => 2,
    }
}

/// Size in bytes of the battery save, 0 when the cartridge has none (or
/// without a game).
#[unsafe(no_mangle)]
pub extern "C" fn nes_battery_len() -> usize {
    with_machine(0, |m| m.battery_len())
}

/// Address of the battery save (`nes_battery_len()` bytes), or null. A
/// clock footer at its end is stamped with `now`, the wall clock in Unix
/// seconds. It may grow wasm memory: take views after the call.
#[unsafe(no_mangle)]
pub extern "C" fn nes_battery_ptr(now: f64) -> *const u8 {
    let now = unix_seconds(now);
    with_machine(std::ptr::null(), |m| m.battery(now).as_ptr())
}

/// 1 when the battery save ends with a cartridge clock footer (Game Boy
/// MBC3 clock carts), which the page stores again when it is hidden so
/// the stamp stays current; else 0.
#[unsafe(no_mangle)]
pub extern "C" fn nes_battery_clock() -> i32 {
    with_machine(0, |m| i32::from(m.battery_clock()))
}

/// 1 when the game wrote to its battery save since the last
/// `nes_battery_clear_dirty()`, else 0.
#[unsafe(no_mangle)]
pub extern "C" fn nes_battery_dirty() -> i32 {
    with_machine(0, |m| i32::from(m.battery_dirty()))
}

/// Marks the battery save as stored by the page.
#[unsafe(no_mangle)]
pub extern "C" fn nes_battery_clear_dirty() {
    with_machine((), |m| m.clear_battery_dirty());
}

/// The page stopped running frames (hidden tab, STATE menu) at `now`,
/// the wall clock in Unix seconds: the cartridge clock keeps time from
/// here. Repeated calls keep the first time; no-op without a clock.
#[unsafe(no_mangle)]
pub extern "C" fn nes_clock_stop(now: f64) {
    with_machine((), |m| m.stop_clock(now));
}

/// Frames run again at `now` (Unix seconds): the cartridge clock moves
/// on by the time since `nes_clock_stop` (microseconds, sub-second
/// phase kept), unless the game
/// halted it. No frames run; no-op when not stopped or without a clock.
#[unsafe(no_mangle)]
pub extern "C" fn nes_clock_start(now: f64) {
    with_machine((), |m| m.start_clock(now));
}

/// Sets how DMG-only Game Boy cartridges run from the [`DMG_MODES`] id
/// (UTF-8) in the state buffer (see `nes_state_buffer`). Later Game Boy
/// loads use it; a running DMG-only game restarts with it at once,
/// keeping its cartridge RAM. Returns 0, 3 when the running game
/// restarted, or 1 with the reason in `nes_message_*` (an unknown id;
/// the setting is kept).
#[unsafe(no_mangle)]
pub extern "C" fn nes_set_dmg_mode() -> i32 {
    let mode = STATE.with_borrow(|id| std::str::from_utf8(id).ok().and_then(dmg_mode));
    let Some((model, buttons)) = mode else {
        let id = STATE.with_borrow(|id| String::from_utf8_lossy(id).into_owned());
        return set_message(format!("unknown Game Boy mode {id:?}"));
    };
    DMG_MODE.set((model, buttons));
    if with_machine(false, |m| m.set_dmg_mode(model, buttons)) {
        3
    } else {
        0
    }
}

/// Sets the CPU revision of NES games from a `CPU_REVISION_*` id
/// (`CPU_REVISION_EARLY` 0, `CPU_REVISION_LATE` 1). Later NES loads use
/// it, and a running NES game switches at once (no restart: it is the
/// chip the game runs on from here). Returns 0, 3 when the running game
/// took it, or 1 with the reason in `nes_message_*` (an unknown id; the
/// setting is kept).
#[unsafe(no_mangle)]
pub extern "C" fn nes_set_cpu_revision(id: u32) -> i32 {
    let Some(revision) = cpu_revision(id) else {
        return set_message(format!("unknown CPU revision id {id}"));
    };
    NES_CPU.set(revision);
    if with_machine(false, |m| m.set_cpu_revision(revision)) {
        3
    } else {
        0
    }
}

/// The `CPU_REVISION_*` id of the running NES game, or of the setting
/// later NES loads use when no NES game runs.
#[unsafe(no_mangle)]
pub extern "C" fn nes_cpu_revision() -> u32 {
    let running = with_machine(None, |m| m.cpu_revision());
    cpu_revision_id(running.unwrap_or(NES_CPU.get()))
}

/// Address of the last error message (UTF-8).
#[unsafe(no_mangle)]
pub extern "C" fn nes_message_ptr() -> *const u8 {
    MESSAGE.with_borrow(|m| m.as_ptr())
}

/// Length in bytes of the last error message.
#[unsafe(no_mangle)]
pub extern "C" fn nes_message_len() -> usize {
    MESSAGE.with_borrow(String::len)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NROM-128 image whose reset handler sets the backdrop color to `$16`
    /// (red) and loops forever.
    fn red_screen_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 16 + 0x4000 + 0x2000];
        rom[..6].copy_from_slice(b"NES\x1A\x01\x01");
        let code = [
            0xA9, 0x3F, 0x8D, 0x06, 0x20, // LDA #$3F; STA $2006
            0xA9, 0x00, 0x8D, 0x06, 0x20, // LDA #$00; STA $2006
            0xA9, 0x16, 0x8D, 0x07, 0x20, // LDA #$16; STA $2007
            0xA9, 0x00, 0x8D, 0x06, 0x20, // LDA #$00; STA $2006 (v = $0000)
            0x8D, 0x06, 0x20, // STA $2006
            0x4C, 0x17, 0x80, // loop: JMP loop
        ];
        rom[16..16 + code.len()].copy_from_slice(&code);
        // Reset vector at $FFFC (mirrored from $BFFC) -> $8000.
        rom[16 + 0x3FFC] = 0x00;
        rom[16 + 0x3FFD] = 0x80;
        rom
    }

    #[test]
    fn palette_is_rgba_bytes() {
        // $16 is 0xB53120 in NES_PALETTE.
        let red = NES_PALETTE[0x16];
        let bytes = RGBA_PALETTE[0x16].to_le_bytes();
        assert_eq!(
            bytes,
            [(red >> 16) as u8, (red >> 8) as u8, red as u8, 0xFF]
        );
    }

    #[test]
    fn cpu_revision_ids_and_the_nes_machine() {
        assert_eq!(cpu_revision(CPU_REVISION_EARLY), Some(CpuRevision::EarlyG));
        assert_eq!(cpu_revision(CPU_REVISION_LATE), Some(CpuRevision::LateGOrH));
        assert_eq!(cpu_revision(2), None);
        for revision in [CpuRevision::EarlyG, CpuRevision::LateGOrH] {
            assert_eq!(cpu_revision(cpu_revision_id(revision)), Some(revision));
        }
        let mut nes = WebNes::load(&red_screen_rom()).unwrap();
        assert_eq!(nes.cpu_revision(), CpuRevision::EarlyG);
        nes.run_frame().unwrap();
        let state = Machine::save_state(&nes);
        assert!(Machine::set_cpu_revision(&mut nes, CpuRevision::LateGOrH));
        nes.reset();
        nes.run_frame().unwrap();
        Machine::load_state(&mut nes, &state).unwrap();
        assert_eq!(Machine::cpu_revision(&nes), Some(CpuRevision::LateGOrH));
        // Other machines do not take it.
        let mut snes = load_machine(SYSTEM_SNES, &idle_snes_rom()).unwrap();
        assert!(!snes.set_cpu_revision(CpuRevision::LateGOrH));
        assert_eq!(snes.cpu_revision(), None);
    }

    #[test]
    fn renders_backdrop_and_audio() {
        let mut nes = WebNes::load(&red_screen_rom()).unwrap();
        nes.set_sample_rate(48_000.0);
        for _ in 0..3 {
            nes.run_frame().unwrap();
        }
        assert_eq!(nes.rgba().len(), FRAME_PIXELS);
        assert!(nes.rgba().iter().all(|&p| p == RGBA_PALETTE[0x16]));
        // About 48000 / 60.1 samples per frame.
        assert!(
            (790..=810).contains(&nes.audio().len()),
            "{}",
            nes.audio().len()
        );
    }

    fn message() -> String {
        // SAFETY: the message buffer holds `nes_message_len()` bytes.
        let bytes = unsafe { std::slice::from_raw_parts(nes_message_ptr(), nes_message_len()) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    #[test]
    fn pad_low_byte_is_nes_order() {
        use nes_core::buttons;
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
            assert_eq!(generic, u32::from(nes));
        }
        assert_eq!(pad::X | pad::Y | pad::L | pad::R, 0x0F00);
    }

    #[test]
    fn nes_machine_reports_its_shape() {
        let mut m = load_machine(SYSTEM_NES, &red_screen_rom()).unwrap();
        assert_eq!(m.frame_size(), (256, 240));
        assert!((m.frame_rate() - 60.0988).abs() < 1e-3);
        assert_eq!(m.buttons(), pad::BASIC);
        // X, Y, L and R are dropped, not folded into NES buttons.
        m.set_buttons(0, pad::X | pad::Y | pad::L | pad::R);
        m.run_frame().unwrap();
        assert_eq!(m.rgba().len(), 256 * 240);
    }

    #[test]
    fn bad_images_are_rejected() {
        let err = load_machine(SYSTEM_SNES, &[0; 64]).err().unwrap();
        assert!(err.contains("too small"), "{err}");
        assert!(load_machine(SYSTEM_GB, &[0; 64]).is_err());
        assert!(load_machine(99, &[]).is_err());
    }

    /// 32 KiB LoROM image with a valid header whose reset handler loops
    /// forever (`BRA -2`).
    fn idle_snes_rom() -> Vec<u8> {
        let mut rom = vec![0u8; 0x8000];
        rom[0..2].copy_from_slice(&[0x80, 0xFE]); // $8000: BRA $8000
        rom[0x7FC0..0x7FD5].copy_from_slice(b"IDLE TEST            ");
        rom[0x7FD5] = 0x20; // LoROM, slow
        rom[0x7FD7] = 0x08; // 256 KiB declared
        rom[0x7FD9] = 0x01; // North America: NTSC
        rom[0x7FDC..0x7FDE].copy_from_slice(&0xFFFFu16.to_le_bytes()); // complement
        rom[0x7FFC..0x7FFE].copy_from_slice(&0x8000u16.to_le_bytes()); // reset vector
        rom
    }

    #[test]
    fn snes_machine_reports_its_shape() {
        let mut m = load_machine(SYSTEM_SNES, &idle_snes_rom()).unwrap();
        assert_eq!(m.frame_size(), (256, 224));
        assert!((m.frame_rate() - 60.0988).abs() < 1e-3);
        assert_eq!(m.buttons(), 0x0FFF);
        m.set_sample_rate(48_000.0);
        m.set_buttons(0, pad::Y | pad::L);
        for _ in 0..3 {
            m.run_frame().unwrap();
        }
        assert_eq!(m.rgba().len(), 256 * 224);
        assert!(m.rgba().iter().all(|&p| p >> 24 == 0xFF), "opaque pixels");
        assert!(
            (700..=900).contains(&m.audio().len()),
            "{}",
            m.audio().len()
        );
    }

    #[test]
    fn snes_buttons_follow_joypad_bits() {
        use snes_core::buttons as snes;
        assert_eq!(snes_buttons(pad::B | pad::X), snes::B | snes::X);
        assert_eq!(snes_buttons(0x0FFF), snes::ALL);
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
    fn gb_machine_reports_its_shape() {
        for id in [SYSTEM_GB, SYSTEM_GBC] {
            let mut m = load_machine(id, &idle_gb_rom()).unwrap();
            assert_eq!(m.frame_size(), (160, 144));
            assert!((m.frame_rate() - 59.7275).abs() < 1e-3);
            assert_eq!(m.buttons(), pad::BASIC);
            m.set_sample_rate(48_000.0);
            m.set_buttons(0, pad::START | pad::X);
            for _ in 0..3 {
                m.run_frame().unwrap();
            }
            assert_eq!(m.rgba().len(), 160 * 144);
            assert!(m.rgba().iter().all(|&p| p >> 24 == 0xFF), "opaque pixels");
            assert!(
                (780..=830).contains(&m.audio().len()),
                "{}",
                m.audio().len()
            );
        }
    }

    #[test]
    fn dmg_modes_map_to_model_and_boot_buttons() {
        use gb_core::buttons::{A, B, DOWN, LEFT, RIGHT, UP};
        assert_eq!(dmg_mode("dmg"), Some((Model::Dmg, 0)));
        assert_eq!(dmg_mode("cgb"), Some((Model::Cgb, 0)));
        let combos = [
            ("cgb-up", UP),
            ("cgb-up-a", UP | A),
            ("cgb-up-b", UP | B),
            ("cgb-left", LEFT),
            ("cgb-left-a", LEFT | A),
            ("cgb-left-b", LEFT | B),
            ("cgb-down", DOWN),
            ("cgb-down-a", DOWN | A),
            ("cgb-down-b", DOWN | B),
            ("cgb-right", RIGHT),
            ("cgb-right-a", RIGHT | A),
            ("cgb-right-b", RIGHT | B),
        ];
        for (id, buttons) in combos {
            assert_eq!(dmg_mode(id), Some((Model::Cgb, buttons)), "{id}");
        }
        assert!(DMG_MODES.iter().all(|id| dmg_mode(id).is_some()));
        assert_eq!(DMG_MODES.len(), 2 + combos.len());
        for bad in [
            "",
            "CGB",
            "cgb-",
            "cgb-up-ab",
            "cgb-up-c",
            "cgb-a",
            "dmg-up",
        ] {
            assert_eq!(dmg_mode(bad), None, "{bad}");
        }
    }

    /// [`idle_gb_rom`] flagged CGB-aware (header `$0143`).
    fn idle_cgb_rom() -> Vec<u8> {
        let mut rom = idle_gb_rom();
        rom[0x143] = 0x80;
        rom[0x14D] = rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        rom
    }

    #[test]
    fn dmg_mode_picks_the_model_of_dmg_only_carts() {
        let rom = idle_gb_rom();
        let mut dmg = WebGb::load_with(&rom, Model::Dmg, 0).unwrap();
        let mut color = WebGb::load_with(&rom, Model::Cgb, gb_core::buttons::LEFT).unwrap();
        assert_eq!((dmg.model(), color.model()), (Model::Dmg, Model::Cgb));
        dmg.run_frame().unwrap();
        color.run_frame().unwrap();
        assert_ne!(dmg.rgba(), color.rgba(), "compatibility palette");
        // CGB-aware cartridges run on a CGB whatever the setting.
        for model in [Model::Dmg, Model::Cgb] {
            let gb = WebGb::load_with(&idle_cgb_rom(), model, 0).unwrap();
            assert_eq!(gb.model(), Model::Cgb);
        }
    }

    #[test]
    fn dmg_mode_change_restarts_only_dmg_only_carts() {
        let mut gb = WebGb::load_with(&idle_gb_rom(), Model::Dmg, 0).unwrap();
        gb.set_sample_rate(48_000.0);
        assert!(!gb.set_dmg_mode(Model::Dmg, 0), "unchanged");
        assert!(gb.set_dmg_mode(Model::Cgb, gb_core::buttons::UP));
        assert_eq!(gb.model(), Model::Cgb);
        gb.run_frame().unwrap();
        assert!(!gb.audio().is_empty(), "the sample rate is kept");
        assert!(!gb.set_dmg_mode(Model::Cgb, gb_core::buttons::UP));
        assert!(gb.set_dmg_mode(Model::Dmg, 0));
        assert_eq!(gb.model(), Model::Dmg);
        let mut cgb = WebGb::load_with(&idle_cgb_rom(), Model::Dmg, 0).unwrap();
        assert!(!cgb.set_dmg_mode(Model::Cgb, gb_core::buttons::UP));
        let mut nes = load_machine(SYSTEM_NES, &red_screen_rom()).unwrap();
        assert!(!nes.set_dmg_mode(Model::Cgb, 0));
    }

    #[test]
    fn gb_states_of_the_other_model_are_refused() {
        let rom = idle_gb_rom();
        let mut dmg = WebGb::load_with(&rom, Model::Dmg, 0).unwrap();
        let mut color = WebGb::load_with(&rom, Model::Cgb, 0).unwrap();
        dmg.run_frame().unwrap();
        color.run_frame().unwrap();
        let (dmg_state, color_state) = (dmg.save_state(), color.save_state());
        let err = dmg.load_state(&color_state).unwrap_err();
        assert!(err.contains("saved in Color mode"), "{err}");
        let err = color.load_state(&dmg_state).unwrap_err();
        assert!(err.contains("saved in DMG mode"), "{err}");
        assert_eq!((dmg.model(), color.model()), (Model::Dmg, Model::Cgb));
        assert_eq!(dmg.save_state(), dmg_state, "the game is kept");
        // Another combination on the same model loads.
        let mut up = WebGb::load_with(&rom, Model::Cgb, gb_core::buttons::UP).unwrap();
        up.load_state(&color_state).unwrap();
        dmg.load_state(&dmg_state).unwrap();
        dmg.run_frame().unwrap();
    }

    #[test]
    fn c_abi_dmg_mode() {
        fn set(id: &str) -> i32 {
            let buf = nes_state_buffer(id.len());
            // SAFETY: `buf` points to `id.len()` writable bytes.
            unsafe { std::ptr::copy_nonoverlapping(id.as_ptr(), buf, id.len()) };
            nes_set_dmg_mode()
        }
        assert_eq!(set("cgb-down-b"), 0, "no game: stored");
        let rom = idle_gb_rom();
        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load_system(SYSTEM_GB), 0);
        let state = || MACHINE.with_borrow(|m| m.as_ref().unwrap().save_state());
        let colored = state();
        assert_eq!(set("cgb-down-b"), 0, "already in that mode");
        assert_eq!(set("dmg"), 3, "restarted as a DMG");
        assert_ne!(state(), colored);
        assert_eq!(set("nope"), 1);
        assert!(message().contains("unknown Game Boy mode"));
        assert_eq!(nes_run_frame(), 0);
    }

    #[test]
    fn gb_buttons_and_rgba_conversion() {
        use gb_core::buttons as gb;
        assert_eq!(gb_buttons(pad::A | pad::LEFT), gb::A | gb::LEFT);
        assert_eq!(gb_buttons(pad::X | pad::Y | pad::L | pad::R), 0);
        assert_eq!(gb_buttons(0x0FFF), 0xFF);
        assert_eq!(
            rgb_to_rgba(0x123456).to_le_bytes(),
            [0x12, 0x34, 0x56, 0xFF]
        );
    }

    #[test]
    fn display_size_halves_hires_and_interlace() {
        assert_eq!(display_size(256, 240), (256, 240));
        assert_eq!(display_size(160, 144), (160, 144));
        assert_eq!(display_size(256, 224), (256, 224));
        assert_eq!(display_size(256, 239), (256, 239));
        assert_eq!(display_size(512, 224), (256, 224));
        assert_eq!(display_size(512, 239), (256, 239));
        assert_eq!(display_size(256, 448), (256, 224));
        assert_eq!(display_size(512, 448), (256, 224));
        assert_eq!(display_size(512, 478), (256, 239));
    }

    /// NROM image whose reset handler counts in zero page `$00` forever;
    /// `fill` makes the PRG (and so the ROM fingerprint) differ per game.
    fn counter_rom(fill: u8) -> Vec<u8> {
        let mut rom = vec![fill; 16 + 0x4000 + 0x2000];
        rom[..16].copy_from_slice(b"NES\x1A\x01\x01\0\0\0\0\0\0\0\0\0\0");
        // $8000: INC $00; JMP $8000
        rom[16..21].copy_from_slice(&[0xE6, 0x00, 0x4C, 0x00, 0x80]);
        rom[16 + 0x3FFC] = 0x00; // reset vector -> $8000
        rom[16 + 0x3FFD] = 0x80;
        rom
    }

    #[test]
    fn save_states_per_machine() {
        let mut machines = [
            load_machine(SYSTEM_NES, &counter_rom(0)).unwrap(),
            load_machine(SYSTEM_GB, &idle_gb_rom()).unwrap(),
            load_machine(SYSTEM_SNES, &idle_snes_rom()).unwrap(),
            load_machine(SYSTEM_GBA, &sram_gba()).unwrap(),
        ];
        let mut states = Vec::new();
        for m in &mut machines {
            m.run_frame().unwrap();
            let saved = m.save_state();
            for _ in 0..3 {
                m.run_frame().unwrap();
            }
            m.load_state(&saved).unwrap();
            assert_eq!(m.save_state(), saved);
            states.push(saved);
        }
        // The counter ROM changes RAM every frame: a load really rewinds.
        machines[0].run_frame().unwrap();
        assert_ne!(machines[0].save_state(), states[0]);
        machines[0].load_state(&states[0]).unwrap();
        // Another game's state, other machines' states and junk are
        // refused; the game is kept.
        let other = load_machine(SYSTEM_NES, &counter_rom(0xEA))
            .unwrap()
            .save_state();
        assert!(machines[0].load_state(&other).is_err());
        for (i, m) in machines.iter_mut().enumerate() {
            for (j, state) in states.iter().enumerate() {
                if i != j {
                    assert!(!m.load_state(state).unwrap_err().is_empty());
                }
            }
            assert!(m.load_state(b"junk").is_err());
            assert_eq!(m.save_state(), states[i]);
            m.run_frame().unwrap();
        }
    }

    /// Minimal `.gba` image: the header branch lands on ARM code at
    /// `0xC0` that writes `0x5A` to the first byte of the 32 KiB SRAM
    /// (picked by the `SRAM_V113` id string) and loops forever.
    fn sram_gba() -> Vec<u8> {
        let mut rom = vec![0u8; 0x400];
        let words: [(usize, u32); 5] = [
            (0x00, 0xEA00_002E), // b 0xC0
            (0xC0, 0xE3A0_040E), // mov r0, #0x0E000000 (SRAM)
            (0xC4, 0xE3A0_105A), // mov r1, #0x5A
            (0xC8, 0xE5C0_1000), // strb r1, [r0]
            (0xCC, 0xEAFF_FFFE), // b .
        ];
        for (at, word) in words {
            rom[at..at + 4].copy_from_slice(&word.to_le_bytes());
        }
        rom[0x200..0x209].copy_from_slice(b"SRAM_V113");
        rom
    }

    #[test]
    fn gba_machine_reports_its_shape() {
        let mut m = load_machine(SYSTEM_GBA, &sram_gba()).unwrap();
        assert_eq!(m.frame_size(), (240, 160));
        assert_eq!(m.display_size(), (240, 160));
        assert!((m.frame_rate() - 59.7275).abs() < 1e-3);
        assert_eq!(m.buttons(), pad::BASIC | pad::L | pad::R);
        m.set_sample_rate(48_000.0);
        m.set_buttons(0, pad::START | pad::R);
        m.set_buttons(1, pad::A);
        for _ in 0..3 {
            m.run_frame().unwrap();
        }
        assert_eq!(m.rgba().len(), 240 * 160);
        assert!(m.rgba().iter().all(|&p| p >> 24 == 0xFF), "opaque pixels");
        assert!(
            (780..=830).contains(&m.audio().len()),
            "{}",
            m.audio().len()
        );
        let err = load_machine(SYSTEM_GBA, &[0; 64]).err().unwrap();
        assert!(err.contains("too small for a GBA header"), "{err}");
    }

    #[test]
    fn gba_buttons_follow_keypad_bits() {
        use gba_core::keypad as gba;
        assert_eq!(gba_buttons(pad::B | pad::L), gba::B | gba::L);
        assert_eq!(gba_buttons(pad::X | pad::Y), 0);
        assert_eq!(gba_buttons(0x0FFF), gba::ALL);
    }

    #[test]
    fn battery_saves_per_machine() {
        let mut gba = load_machine(SYSTEM_GBA, &sram_gba()).unwrap();
        assert_eq!(gba.battery(0).len(), 0x8000);
        assert!(!gba.battery_dirty());
        gba.run_frame().unwrap();
        assert!(gba.battery_dirty(), "the game wrote its save");
        assert_eq!(gba.battery(0)[0], 0x5A);
        let saved = gba.battery(0).to_vec();
        gba.clear_battery_dirty();
        assert!(!gba.battery_dirty());
        let mut next = load_machine(SYSTEM_GBA, &sram_gba()).unwrap();
        next.load_battery(&saved, 0).unwrap();
        assert_eq!(next.battery(0), &saved[..]);
        assert!(next.load_battery(b"short", 0).is_err());
        // The other machines have none and refuse one.
        let mut nes = load_machine(SYSTEM_NES, &red_screen_rom()).unwrap();
        assert!(nes.battery(0).is_empty() && !nes.battery_dirty());
        assert!(nes.load_battery(&saved, 0).is_err());
    }

    /// [`idle_gb_rom`] on an MBC1 with 8 KiB battery RAM (or without
    /// the battery) that counts its boots in `$A000` and writes "SAV" at
    /// `$A001`; DMG-only, like the browser check's ROM.
    fn battery_gb_rom(battery: bool) -> Vec<u8> {
        let mut rom = idle_gb_rom();
        rom[0x147] = if battery { 0x03 } else { 0x02 }; // MBC1+RAM(+BATTERY)
        rom[0x149] = 0x02; // 8 KiB
        #[rustfmt::skip]
        let code = [
            0x3E, 0x0A, 0xEA, 0x00, 0x00, // LD A,$0A; LD ($0000),A: RAM on
            0x21, 0x00, 0xA0, 0x34,       // LD HL,$A000; INC (HL)
            0x3E, b'S', 0xEA, 0x01, 0xA0, // LD A,'S'; LD ($A001),A
            0x3E, b'A', 0xEA, 0x02, 0xA0,
            0x3E, b'V', 0xEA, 0x03, 0xA0,
            0x18, 0xFE,                   // JR -2
        ];
        rom[0x150..0x150 + code.len()].copy_from_slice(&code);
        rom[0x14D] = rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        rom
    }

    #[test]
    fn gb_battery_saves_survive_reloads_and_mode_changes() {
        let rom = battery_gb_rom(true);
        let mut gb = load_machine(SYSTEM_GB, &rom).unwrap();
        assert_eq!(gb.battery(0).len(), 0x2000);
        assert!(!gb.battery_dirty());
        gb.run_frame().unwrap();
        assert!(gb.battery_dirty(), "the game wrote its save");
        assert_eq!(&gb.battery(0)[..4], b"\x01SAV");
        let saved = gb.battery(0).to_vec();
        gb.clear_battery_dirty();
        assert!(!gb.battery_dirty());
        // A reload: the page uploads the stored save before frame one.
        let mut next = load_machine(SYSTEM_GB, &rom).unwrap();
        next.load_battery(&saved, 0).unwrap();
        assert!(!next.battery_dirty(), "restored, not changed");
        next.run_frame().unwrap();
        assert_eq!(next.battery(0)[0], 2, "booted on the restored save");
        assert!(next.load_battery(b"short", 0).is_err());
        // A mode change restarts the game on its RAM; the unsaved boot
        // count stays dirty.
        assert!(next.set_dmg_mode(Model::Cgb, 0));
        assert!(next.battery_dirty());
        next.run_frame().unwrap();
        assert_eq!(next.battery(0)[0], 3);
        next.clear_battery_dirty();
        assert!(next.set_dmg_mode(Model::Dmg, 0));
        assert!(!next.battery_dirty(), "the restart alone writes nothing");
    }

    #[test]
    fn gb_carts_without_a_battery_have_no_save() {
        for rom in [battery_gb_rom(false), idle_gb_rom()] {
            let mut gb = load_machine(SYSTEM_GB, &rom).unwrap();
            gb.run_frame().unwrap();
            assert!(gb.battery(0).is_empty() && !gb.battery_dirty());
            assert!(gb.load_battery(&[0; 0x2000], 0).is_err());
        }
    }

    /// [`battery_gb_rom`] on an MBC3 with the clock: `cart` $10
    /// (TIMER+RAM+BATTERY, 8 KiB) or $0F (TIMER+BATTERY, no RAM; the
    /// game's writes go nowhere).
    fn clock_gb_rom(cart: u8) -> Vec<u8> {
        let mut rom = battery_gb_rom(true);
        rom[0x147] = cart;
        rom[0x149] = if cart == 0x10 { 0x02 } else { 0x00 };
        rom[0x14D] = rom[0x134..0x14D]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        rom
    }

    /// A fixed wall clock for the tests, in Unix seconds.
    const NOW: u64 = 1_790_000_000;
    /// [`NOW`] as the page passes it to the clock calls.
    const NOW_F: f64 = NOW as f64;

    /// Seconds, minutes and hours registers of a 48-byte clock footer
    /// (little-endian 32-bit words: S, M, H, DL, DH, the latched copy,
    /// then the 64-bit time stamp).
    fn footer_time(footer: &[u8]) -> (u32, u32, u32) {
        let word = |i: usize| u32::from_le_bytes(footer[i * 4..i * 4 + 4].try_into().unwrap());
        (word(0), word(1), word(2))
    }

    #[test]
    fn gb_clock_saves_append_the_footer_and_round_trip() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        assert!(gb.battery_clock());
        assert_eq!(gb.battery_len(), 0x2000 + RTC_FOOTER_SIZE);
        gb.run_frame().unwrap();
        assert!(gb.battery_dirty(), "the game wrote its RAM");
        let saved = gb.battery(NOW).to_vec();
        assert_eq!(saved.len(), gb.battery_len());
        assert_eq!(&saved[..4], b"\x01SAV");
        let footer = &saved[0x2000..];
        assert_eq!(&footer[40..], &NOW.to_le_bytes(), "stamped with now");
        gb.clear_battery_dirty();
        assert!(!gb.battery_dirty());
        // Only RAM writes make the save dirty, not the running clock.
        gb.run_frame().unwrap();
        assert!(!gb.battery_dirty());

        // A reload at the same time: the same save, and the game boots
        // on its RAM.
        let mut next = WebGb::load(&rom).unwrap();
        next.load_battery(&saved, NOW).unwrap();
        assert!(!next.battery_dirty(), "restored, not changed");
        assert_eq!(next.battery(NOW), &saved[..]);
        next.run_frame().unwrap();
        assert_eq!(next.battery(NOW)[0], 2, "booted on the restored save");

        // A GB (DMG) GAMES restart keeps the clock.
        // The sub-second phase too, and the save survives with it.
        let phase = |gb: &WebGb| gb.gb.bus.cartridge.mbc().rtc_phase();
        let mut ticking = WebGb::load(&rom).unwrap();
        ticking.load_battery(&saved, NOW + 3_661).unwrap();
        ticking.run_frame().unwrap();
        let before = phase(&ticking);
        assert_ne!(before, 0, "a frame into the second");
        let ram = ticking.battery(NOW)[..0x2000].to_vec();
        assert!(ticking.set_dmg_mode(Model::Cgb, 0));
        assert_eq!(ticking.model(), Model::Cgb);
        assert_eq!(phase(&ticking), before);
        let footer = ticking.battery(NOW).to_vec();
        assert_eq!(footer_time(&footer[0x2000..]), (1, 1, 1));
        assert_eq!(footer[..0x2000], ram[..], "RAM kept");
        // So does the reset button (the page presses it after IMPORT).
        ticking.reset();
        assert_eq!(phase(&ticking), before);
        let footer = ticking.battery(NOW).to_vec();
        assert_eq!(footer_time(&footer[0x2000..]), (1, 1, 1));
    }

    #[test]
    fn gb_clock_runs_on_between_loads() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        let saved = gb.battery(NOW).to_vec();
        assert_eq!(footer_time(&saved[0x2000..]), (0, 0, 0));
        // Loaded an hour, a minute and a second later.
        let mut next = WebGb::load(&rom).unwrap();
        next.load_battery(&saved, NOW + 3_661).unwrap();
        let later = next.battery(NOW + 3_661).to_vec();
        assert_eq!(footer_time(&later[0x2000..]), (1, 1, 1));
        assert_eq!(&later[0x2000 + 40..], &(NOW + 3_661).to_le_bytes());
    }

    #[test]
    fn gb_clock_catches_up_after_a_stop() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        gb.stop_clock(NOW_F);
        gb.stop_clock(NOW_F + 10.0);
        // While stopped the save keeps the stop-time footer, so a page
        // closed now still catches up from the stop.
        let saved = gb.battery(NOW + 100).to_vec();
        assert_eq!(&saved[0x2000 + 40..], &NOW.to_le_bytes(), "first stop kept");
        assert_eq!(footer_time(&saved[0x2000..]), (0, 0, 0));
        // Hidden for an hour, a minute and a second.
        gb.start_clock(NOW_F + 3_661.0);
        let later = gb.battery(NOW + 3_661).to_vec();
        assert_eq!(footer_time(&later[0x2000..]), (1, 1, 1));
        assert_eq!(
            &later[0x2000 + 40..],
            &(NOW + 3_661).to_le_bytes(),
            "fresh stamp"
        );
        gb.start_clock(NOW_F + 9_999.0);
        assert_eq!(
            footer_time(&gb.battery(NOW)[0x2000..]),
            (1, 1, 1),
            "started once"
        );

        // A stop and start within one second keeps the sub-second phase.
        let phase = |gb: &WebGb| gb.gb.bus.cartridge.mbc().rtc_phase();
        gb.run_frame().unwrap();
        let before = phase(&gb);
        assert_ne!(before, 0);
        gb.stop_clock(NOW_F + 5_000.0);
        gb.start_clock(NOW_F + 5_000.0);
        assert_eq!(phase(&gb), before);

        // A state loaded while stopped sets the clock; the old stop
        // does not move it on.
        let state = gb.save_state();
        gb.stop_clock(NOW_F);
        gb.load_state(&state).unwrap();
        gb.start_clock(NOW_F + 600.0);
        assert_eq!(footer_time(&gb.battery(NOW)[0x2000..]), (1, 1, 1));
        // So does a save with a clock footer.
        gb.stop_clock(NOW_F);
        gb.load_battery(&saved, NOW).unwrap();
        gb.start_clock(NOW_F + 600.0);
        assert_eq!(footer_time(&gb.battery(NOW)[0x2000..]), (0, 0, 0));
    }

    #[test]
    fn gb_clock_stops_keep_the_sub_second_phase() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        let phase = |gb: &WebGb| gb.gb.bus.cartridge.mbc().rtc_phase();
        gb.run_frame().unwrap();
        let before = phase(&gb);
        assert_ne!(before, 0, "a frame into the second");
        // Five 0.4 s visits to the STATE menu add up to exactly 2 s; a
        // footer round trip per visit dropped the partial seconds.
        let mut now = NOW_F + 0.3;
        for _ in 0..5 {
            gb.stop_clock(now);
            now += 0.4;
            gb.start_clock(now);
        }
        assert_eq!(footer_time(&gb.battery(NOW)[0x2000..]), (2, 0, 0));
        // The core rounds each call down to a whole cycle of its 4 MHz
        // base clock (0.4 s is 1677721.6 cycles), well under 1 us.
        let after = phase(&gb);
        assert!(before - after < 5, "phase intact: {before} -> {after}");
        // A wall clock that went back adds nothing.
        gb.stop_clock(now);
        gb.start_clock(now - 30.0);
        assert_eq!(footer_time(&gb.battery(NOW)[0x2000..]), (2, 0, 0));
        assert_eq!(phase(&gb), after);
    }

    #[test]
    fn elapsed_micros_rounds_and_clamps() {
        assert_eq!(elapsed_micros(NOW_F, NOW_F + 0.4), 400_000);
        assert_eq!(
            elapsed_micros(NOW_F + 0.25, NOW_F + 3_600.75),
            3_600_500_000
        );
        assert_eq!(elapsed_micros(NOW_F, NOW_F - 1.0), 0);
        assert_eq!(elapsed_micros(f64::NAN, NOW_F), 0);
    }

    #[test]
    fn gb_halted_clock_stays_put_while_stopped() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        let mut saved = gb.battery(NOW).to_vec();
        saved[0x2000] = 5; // 5 seconds
        saved[0x2000 + 16] = 0x40; // DH: halt
        gb.load_battery(&saved, NOW).unwrap();
        gb.stop_clock(NOW_F);
        gb.start_clock(NOW_F + 3_600.0);
        assert_eq!(footer_time(&gb.battery(NOW + 3_600)[0x2000..]), (5, 0, 0));
    }

    #[test]
    fn clock_stops_are_no_ops_without_a_clock() {
        let mut plain = WebGb::load(&battery_gb_rom(true)).unwrap();
        plain.run_frame().unwrap();
        let before = plain.battery(NOW).to_vec();
        plain.stop_clock(NOW_F);
        assert_eq!(plain.battery(NOW + 60), &before[..]);
        plain.start_clock(NOW_F + 3_600.0);
        assert_eq!(plain.battery(NOW + 3_600), &before[..]);
        assert_eq!(plain.battery_len(), 0x2000);
        let mut nes = WebNes::load(&red_screen_rom()).unwrap();
        nes.stop_clock(NOW_F);
        nes.start_clock(NOW_F + 3_600.0);
        assert_eq!(nes.battery_len(), 0);
    }

    #[test]
    fn c_abi_gb_clock_catches_up() {
        // Without a game both calls do nothing.
        nes_clock_stop(NOW as f64);
        nes_clock_start(NOW as f64 + 60.0);
        let rom = clock_gb_rom(0x10);
        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load_system(SYSTEM_GB), 0);
        let len = nes_battery_len();
        nes_clock_stop(NOW as f64 + 0.25);
        nes_clock_start(NOW as f64 + 3_600.75);
        let ptr = nes_battery_ptr(NOW as f64 + 3_600.75);
        // SAFETY: the battery holds `nes_battery_len()` bytes.
        let back = unsafe { std::slice::from_raw_parts(ptr, len) };
        assert_eq!(footer_time(&back[0x2000..]), (0, 0, 1));
        assert_eq!(&back[len - 8..], &(NOW + 3_600).to_le_bytes());
    }

    #[test]
    fn gb_clock_without_ram_saves_only_the_footer() {
        let rom = clock_gb_rom(0x0F);
        let mut gb = WebGb::load(&rom).unwrap();
        assert!(gb.battery_clock());
        assert_eq!(gb.battery_len(), RTC_FOOTER_SIZE);
        gb.run_frame().unwrap();
        assert!(!gb.battery_dirty(), "no RAM to write");
        let saved = gb.battery(NOW).to_vec();
        assert_eq!(saved.len(), RTC_FOOTER_SIZE);
        let mut next = WebGb::load(&rom).unwrap();
        next.load_battery(&saved, NOW + 61).unwrap();
        assert_eq!(footer_time(next.battery(NOW + 61)), (1, 1, 0));
        let error = next.load_battery(&[], NOW).unwrap_err();
        assert!(error.contains("clock"), "{error}");
        assert!(next.load_battery(&[0; 0x2000], NOW).is_err());
    }

    #[test]
    fn gb_clock_imports_a_44_byte_footer() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        let mut saved = gb.battery(NOW).to_vec();
        // The older footer: the same registers, a 32-bit time stamp.
        saved.truncate(0x2000 + 40);
        saved.extend_from_slice(&(NOW as u32).to_le_bytes());
        saved[0] = 0x42;
        assert_eq!(saved.len(), 0x2000 + RTC_FOOTER_SIZE_32);
        let mut next = WebGb::load(&rom).unwrap();
        next.load_battery(&saved, NOW + 120).unwrap();
        let back = next.battery(NOW + 120).to_vec();
        assert_eq!(back.len(), 0x2000 + RTC_FOOTER_SIZE, "exported as 48 bytes");
        assert_eq!(back[0], 0x42);
        assert_eq!(footer_time(&back[0x2000..]), (0, 2, 0));
    }

    #[test]
    fn gb_clock_saves_refuse_other_sizes() {
        let rom = clock_gb_rom(0x10);
        let mut gb = WebGb::load(&rom).unwrap();
        let before = gb.battery(NOW).to_vec();
        for len in [
            0,
            4,
            0x2000 - 1,
            0x2000 + 10,
            0x2000 + 47,
            0x2000 + 49,
            0x4000,
        ] {
            let error = gb.load_battery(&vec![0x77; len], NOW).unwrap_err();
            assert!(error.contains("clock"), "{len} bytes: {error}");
        }
        assert_eq!(gb.battery(NOW), &before[..], "refused saves change nothing");
        // An older RAM-only save loads and keeps the running clock.
        gb.load_battery(&[0x33; 0x2000], NOW).unwrap();
        let back = gb.battery(NOW).to_vec();
        assert_eq!(back[0], 0x33);
        assert_eq!(&back[0x2000..], &before[0x2000..]);
        // A cart without the clock refuses a footer.
        let mut plain = WebGb::load(&battery_gb_rom(true)).unwrap();
        assert!(!plain.battery_clock());
        assert_eq!(plain.battery_len(), 0x2000);
        assert!(plain.load_battery(&before, NOW).is_err());
    }

    #[test]
    fn c_abi_gb_clock_save() {
        let rom = clock_gb_rom(0x10);
        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load_system(SYSTEM_GB), 0);
        assert_eq!(nes_battery_clock(), 1);
        let len = nes_battery_len();
        assert_eq!(len, 0x2000 + RTC_FOOTER_SIZE);
        let ptr = nes_battery_ptr(NOW as f64 + 0.75);
        // SAFETY: the battery holds `nes_battery_len()` bytes.
        let saved = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
        assert_eq!(&saved[len - 8..], &NOW.to_le_bytes(), "whole seconds");
        let buf = nes_state_buffer(saved.len());
        // SAFETY: `buf` points to `saved.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(saved.as_ptr(), buf, saved.len()) };
        assert_eq!(nes_load_battery(NOW as f64 + 59.0), 0);
        let ptr = nes_battery_ptr(NOW as f64 + 59.0);
        // SAFETY: as above.
        let back = unsafe { std::slice::from_raw_parts(ptr, len) };
        assert_eq!(footer_time(&back[0x2000..]), (59, 0, 0));
        let buf = nes_state_buffer(4);
        // SAFETY: `buf` points to 4 writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(b"JUNK".as_ptr(), buf, 4) };
        assert_eq!(nes_load_battery(NOW as f64), 1);
        assert!(message().contains("clock"));
        // Other machines have no clock.
        let rom = battery_gb_rom(true);
        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load_system(SYSTEM_GB), 0);
        assert_eq!((nes_battery_clock(), nes_battery_len()), (0, 0x2000));
    }

    #[test]
    fn c_abi_battery_round_trip() {
        // The page's sequence: load the game, upload the stored save,
        // run, then copy the save out when it is dirty.
        assert_eq!(nes_load_battery(0.0), 2, "no game loaded yet");
        assert_eq!((nes_battery_len(), nes_battery_dirty()), (0, 0));
        let rom = sram_gba();
        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load_system(SYSTEM_GBA), 0);
        assert_eq!((nes_frame_width(), nes_frame_height()), (240, 160));
        assert_eq!(nes_button_mask(), 0x0CFF);
        assert_eq!(nes_battery_len(), 0x8000);
        let stored = vec![0xA5; 0x8000];
        let buf = nes_state_buffer(stored.len());
        // SAFETY: `buf` points to `stored.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(stored.as_ptr(), buf, stored.len()) };
        assert_eq!(nes_load_battery(0.0), 0);
        assert_eq!(nes_battery_dirty(), 0);
        assert_eq!(nes_run_frame(), 0);
        assert_eq!(nes_battery_dirty(), 1);
        // SAFETY: the battery holds `nes_battery_len()` bytes.
        let save = unsafe { std::slice::from_raw_parts(nes_battery_ptr(0.0), nes_battery_len()) };
        assert_eq!(save[0], 0x5A, "written by the game");
        assert_eq!(save[1], 0xA5, "restored from the upload");
        nes_battery_clear_dirty();
        assert_eq!(nes_battery_dirty(), 0);
        let buf = nes_state_buffer(4);
        // SAFETY: `buf` points to 4 writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(b"JUNK".as_ptr(), buf, 4) };
        assert_eq!(nes_load_battery(0.0), 1);
        assert!(nes_message_len() > 0);
    }

    #[test]
    fn c_abi_round_trip() {
        assert_eq!(nes_run_frame(), 2, "no game loaded yet");
        assert_eq!(nes_save_state(), 2, "no game to snapshot");
        assert_eq!(nes_load_state(), 2, "no game to restore into");
        assert_eq!((nes_frame_width(), nes_frame_height()), (0, 0));
        assert_eq!((nes_display_width(), nes_display_height()), (0, 0));
        assert_eq!(nes_button_mask(), 0);
        // The CPU revision is a setting before any game: stored, and an
        // unknown id is refused without changing it.
        assert_eq!(nes_cpu_revision(), CPU_REVISION_EARLY);
        assert_eq!(nes_set_cpu_revision(CPU_REVISION_LATE), 0);
        assert_eq!(nes_set_cpu_revision(7), 1);
        assert!(message().contains("unknown CPU revision id 7"));
        assert_eq!(nes_cpu_revision(), CPU_REVISION_LATE);
        let rom = red_screen_rom();
        let buf = nes_rom_buffer(4);
        // SAFETY: `buf` points to 4 writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(b"JUNK".as_ptr(), buf, 4) };
        assert_eq!(nes_load(), 1);
        assert!(nes_message_len() > 0);

        let buf = nes_rom_buffer(rom.len());
        // SAFETY: `buf` points to `rom.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(rom.as_ptr(), buf, rom.len()) };
        assert_eq!(nes_load(), 0);
        assert_eq!(nes_cpu_revision(), CPU_REVISION_LATE, "a load applies it");
        assert_eq!(nes_set_cpu_revision(CPU_REVISION_EARLY), 3, "running game");
        assert_eq!(nes_cpu_revision(), CPU_REVISION_EARLY);
        assert_eq!(nes_set_cpu_revision(CPU_REVISION_LATE), 3);
        assert_eq!((nes_frame_width(), nes_frame_height()), (256, 240));
        assert_eq!((nes_display_width(), nes_display_height()), (256, 240));
        assert_eq!(nes_button_mask(), 0xFF);
        assert!(nes_frame_rate() > 60.0);
        nes_set_buttons(0, 0x0FFF);
        nes_reset();
        assert_eq!(nes_run_frame(), 0);
        assert!(!nes_frame_ptr().is_null());
        assert_eq!(nes_audio_len(), 0, "sound is off by default");

        // Save, copy the blob out, run on, then upload it and load it.
        assert_eq!(nes_save_state(), 0);
        // SAFETY: the state buffer holds `nes_state_len()` bytes.
        let saved =
            unsafe { std::slice::from_raw_parts(nes_state_ptr(), nes_state_len()) }.to_vec();
        assert!(!saved.is_empty());
        assert_eq!(nes_run_frame(), 0);
        let buf = nes_state_buffer(saved.len());
        // SAFETY: `buf` points to `saved.len()` writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(saved.as_ptr(), buf, saved.len()) };
        assert_eq!(nes_load_state(), 0);
        let buf = nes_state_buffer(4);
        // SAFETY: `buf` points to 4 writable bytes.
        unsafe { std::ptr::copy_nonoverlapping(b"JUNK".as_ptr(), buf, 4) };
        assert_eq!(nes_load_state(), 1);
        assert!(nes_message_len() > 0);
        assert_eq!(nes_run_frame(), 0, "a failed load keeps the game");
        assert_eq!(
            nes_cpu_revision(),
            CPU_REVISION_LATE,
            "kept by reset and loads"
        );

        // A failed load (an NES image read as SNES) reports the core's
        // message and keeps the running game.
        assert_eq!(nes_load_system(SYSTEM_SNES), 1);
        assert!(message().contains("too small for a SNES header"));
        assert_eq!(nes_run_frame(), 0);
        assert_eq!(nes_load_system(SYSTEM_NES), 0);
    }
}
