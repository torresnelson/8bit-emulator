//! The whole machine: the [`sm83`] CPU wired to [`GbBus`].
//!
//! [`GameBoy`] mirrors `nes_core::Nes` so frontends can drive both the
//! same way: build it from a ROM image, call [`GameBoy::run_frame`] once
//! per host frame, show [`GameBoy::framebuffer`] and feed
//! [`GameBoy::set_buttons`].
//!
//! The CPU reports every M-cycle through [`sm83::Bus::tick`]; the adapter
//! forwards it to [`GbBus::tick`], which scales the PPU for CGB double
//! speed itself (2 dots per M-cycle instead of 4). After each instruction
//! the system idles the CPU for any HDMA stall ([`GbBus::take_stall`])
//! and the CGB speed-switch pause, ticking the bus meanwhile.
//!
//! `STOP` without an armed speed switch leaves the CPU in
//! [`sm83::Cpu::stopped`]; the system resumes it when a selected joypad
//! line reads pressed. The LCD keeps running while stopped (real
//! hardware blanks it), so [`GameBoy::run_frame`] still returns.
//!
//! No boot ROM: the CPU and bus start in the post-boot state of the model
//! the cartridge header asks for ([`Model::for_cartridge`]), or the one
//! given to [`GameBoy::with_model`]. Sound: [`GameBoy::take_audio`]
//! drains mono samples at [`GameBoy::set_audio_sample_rate`], like
//! `nes_core::Nes`.
//!
//! Save states: [`GameBoy::save_state`] writes the CPU and the whole bus
//! (model, cartridge RAM, MBC and RTC, VRAM, OAM, palettes, PPU timing,
//! timer, serial, joypad, APU, WRAM, HRAM, DMA, speed) after a
//! [`retro_state`] header with the ROM's CRC-32. The ROM, the serial
//! output log and buffered audio are not saved.

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure, system};

use crate::bus::{GbBus, SPEED_SWITCH_MCYCLES};
use crate::cartridge::Cartridge;
use crate::ppu::{DOTS_PER_FRAME, SCREEN_HEIGHT, SCREEN_WIDTH};
use crate::{Error, Model};

/// [`sm83::Bus`] view of a [`GbBus`]: one `tick` per CPU M-cycle.
struct CpuBus<'a> {
    bus: &'a mut GbBus,
    /// Extra M-cycles the CPU idles after this instruction (speed
    /// switch).
    pause: u32,
}

impl sm83::Bus for CpuBus<'_> {
    fn read(&mut self, addr: u16) -> u8 {
        self.bus.read(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.bus.write(addr, value);
    }

    fn tick(&mut self) {
        self.bus.tick(1);
    }

    fn pending_interrupts(&mut self) -> u8 {
        self.bus.pending_interrupts()
    }

    fn halt_pending_interrupts(&mut self) -> u8 {
        self.bus.halt_pending_interrupts()
    }

    fn acknowledge_interrupt(&mut self, mask: u8) {
        self.bus.acknowledge_interrupt(mask);
    }

    fn stop(&mut self) -> bool {
        let switched = self.bus.speed_switch();
        if switched {
            self.pause += SPEED_SWITCH_MCYCLES;
        }
        switched
    }
}

/// A Game Boy or Game Boy Color: the SM83 CPU wired to [`GbBus`].
#[derive(Debug, Clone)]
pub struct GameBoy {
    pub cpu: sm83::Cpu,
    pub bus: GbBus,
}

impl GameBoy {
    /// Frame width in pixels.
    pub const WIDTH: usize = SCREEN_WIDTH;
    /// Frame height in pixels.
    pub const HEIGHT: usize = SCREEN_HEIGHT;

    /// Parses a ROM image (`.gb` / `.gbc`) and powers on in the post-boot
    /// state: CGB for cartridges that flag CGB support, else DMG.
    pub fn new(rom: &[u8]) -> Result<Self, Error> {
        Ok(Self::from_cartridge(Cartridge::from_rom(rom)?))
    }

    /// Like [`GameBoy::new`] but on the given hardware. A DMG-only
    /// cartridge on [`Model::Cgb`] or [`Model::Cgb0`] runs in
    /// compatibility mode (CGB CPU
    /// and APU, DMG video); a CGB cartridge on [`Model::Dmg`] runs as on
    /// a DMG.
    pub fn with_model(rom: &[u8], model: Model) -> Result<Self, Error> {
        Self::with_model_and_boot_buttons(rom, model, 0)
    }

    /// Like [`GameBoy::with_model`] with `buttons` (a
    /// [`crate::buttons`] mask) held from power-on, which on a
    /// CGB-family model can pick a DMG cartridge's compatibility
    /// palettes ([`GbBus::with_model_and_boot_buttons`]). The buttons
    /// are not pressed on the joypad afterwards; use
    /// [`GameBoy::set_buttons`] for that.
    pub fn with_model_and_boot_buttons(
        rom: &[u8],
        model: Model,
        buttons: u8,
    ) -> Result<Self, Error> {
        let bus = GbBus::with_model_and_boot_buttons(Cartridge::from_rom(rom)?, model, buttons);
        Ok(Self::from_bus(bus))
    }

    /// Powers on with `cartridge` inserted (model from its header).
    pub fn from_cartridge(cartridge: Cartridge) -> Self {
        Self::from_bus(GbBus::new(cartridge))
    }

    fn from_bus(bus: GbBus) -> Self {
        let cpu = post_boot_cpu(&bus);
        GameBoy { cpu, bus }
    }

    /// Hardware model in use.
    pub fn model(&self) -> Model {
        self.bus.model()
    }

    /// Power cycle: a fresh machine with the same cartridge. External
    /// RAM (the save) and the MBC3 clock, which has its own battery,
    /// are kept; MBC banking starts over.
    pub fn reset(&mut self) {
        let old = &self.bus.cartridge;
        let mut cartridge = match Cartridge::from_rom(old.rom()) {
            Ok(c) => c,
            // The ROM parsed once already; keep the old cartridge if
            // that somehow changed.
            Err(_) => old.clone(),
        };
        cartridge.keep_battery_state(old);
        let rate = self.bus.apu.sample_rate();
        let buttons = self.bus.boot_buttons();
        *self = Self::from_bus(GbBus::with_model_and_boot_buttons(
            cartridge,
            self.bus.model(),
            buttons,
        ));
        self.bus.apu.set_sample_rate(rate);
    }

    /// Runs one CPU instruction (or interrupt dispatch, or one idle
    /// M-cycle while halted or stopped) plus any DMA stall it caused.
    /// Returns the M-cycles taken. An unused opcode (which locks up real
    /// hardware) is reported as [`Error::Cpu`] every time it is reached.
    pub fn step(&mut self) -> Result<u32, Error> {
        if self.cpu.stopped && self.bus.joypad.read() & 0x0F != 0x0F {
            self.cpu.stopped = false;
        }
        let mut wired = CpuBus {
            bus: &mut self.bus,
            pause: 0,
        };
        let mut mcycles = self.cpu.step(&mut wired).map_err(Error::Cpu)?;
        let mut idle = wired.pause;
        loop {
            idle += self.bus.take_stall();
            if idle == 0 {
                break;
            }
            self.bus.tick(idle);
            mcycles += idle;
            idle = 0;
        }
        Ok(mcycles)
    }

    /// Runs until the PPU completes a frame (VBlank starts, or one frame
    /// time passes with the LCD off), so [`GameBoy::framebuffer`] holds a
    /// whole picture. Capped at two frame times in case the PPU never
    /// signals.
    pub fn run_frame(&mut self) -> Result<(), Error> {
        let mut dots = 0;
        while dots < 2 * DOTS_PER_FRAME {
            let per_mcycle = if self.bus.double_speed() { 2 } else { 4 };
            dots += self.step()? * per_mcycle;
            if self.bus.take_frame_ready() {
                break;
            }
        }
        Ok(())
    }

    /// 160x144 colors, `0x00RRGGBB`, row-major.
    pub fn framebuffer(&self) -> &[u32] {
        self.bus.frame_buffer()
    }

    /// Sets the pressed buttons, 1 = pressed, as a mask of
    /// [`crate::buttons`] constants: bit 0 Right, 1 Left, 2 Up, 3 Down,
    /// 4 A, 5 B, 6 Select, 7 Start. A press also wakes the CPU from
    /// `STOP`.
    pub fn set_buttons(&mut self, pressed: u8) {
        self.bus.set_buttons(pressed);
    }

    /// Battery-backed cartridge RAM to save, or `None` when the cartridge
    /// has no battery.
    pub fn battery_ram(&self) -> Option<&[u8]> {
        self.bus.cartridge.battery_ram()
    }

    /// Restores battery RAM from a save file of exactly the RAM size.
    pub fn load_battery_ram(&mut self, data: &[u8]) -> Result<(), Error> {
        self.bus.cartridge.load_battery_ram(data)
    }

    /// True if the cartridge has an MBC3 clock (cart types `$0F`/`$10`).
    pub fn has_rtc(&self) -> bool {
        self.bus.cartridge.has_rtc()
    }

    /// The 48-byte RTC footer to append to a `.sav` (VBA-M / BGB /
    /// mGBA / SameBoy layout), or `None` without a clock. `now_unix` is
    /// the host time in seconds since the epoch.
    pub fn rtc_footer(&self, now_unix: u64) -> Option<[u8; 48]> {
        self.bus.cartridge.rtc_footer(now_unix)
    }

    /// Restores the clock from a 48-byte or 44-byte (32-bit timestamp)
    /// footer and advances it by `now_unix` minus the saved time,
    /// unless halted. A saved time in the future advances nothing; a
    /// gap of 512 days or more wraps the day counter and sets its
    /// carry flag, as on hardware.
    pub fn load_rtc_footer(&mut self, footer: &[u8], now_unix: u64) -> Result<(), Error> {
        self.bus.cartridge.load_rtc_footer(footer, now_unix)
    }

    /// Advances the cartridge's MBC3 clock by `micros` microseconds of
    /// real time without running the CPU, carrying the sub-second
    /// phase (no rounding to whole seconds). No-op without a clock or
    /// while halted. Never panics; huge values are handled in
    /// constant time like `load_rtc_footer`'s gap.
    ///
    /// The phase counts base-clock cycles ([`crate::CLOCK_HZ`] per
    /// second); the fraction of a second in `micros` is rounded down
    /// to whole cycles, so each call drops less than one cycle (about
    /// 238 ns). Whole seconds and exact multiples of 15.625 ms
    /// (65536 cycles) are exact. Day overflow sets the DH carry as in
    /// [`crate::mbc::Rtc::advance_seconds`].
    pub fn advance_rtc(&mut self, micros: u64) {
        self.bus.cartridge.advance_rtc(micros);
    }

    /// Frames per second: 4194304 Hz / 70224 dots, about 59.7275.
    pub fn frame_rate(&self) -> f64 {
        FRAME_RATE
    }

    /// Moves the audio samples generated so far (mono, about
    /// `-1.0..=1.0`, at [`GameBoy::set_audio_sample_rate`]) to the end of
    /// `out`.
    pub fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.bus.apu.take_samples(out);
    }

    /// Like [`GameBoy::take_audio`] but stereo: interleaved left/right
    /// pairs.
    pub fn take_stereo_audio(&mut self, out: &mut Vec<f32>) {
        self.bus.apu.take_stereo_samples(out);
    }

    /// Sets the audio output rate in Hz (default
    /// [`gb_apu::DEFAULT_SAMPLE_RATE`]); `0` turns sample generation off.
    pub fn set_audio_sample_rate(&mut self, hz: f64) {
        self.bus.apu.set_sample_rate(hz);
    }

    /// Bytes sent over the serial port (Blargg's test ROMs print here).
    pub fn serial_output(&self) -> &[u8] {
        self.bus.serial.output()
    }

    /// Moves the serial bytes sent so far to the end of `out`.
    pub fn take_serial_output(&mut self, out: &mut Vec<u8>) {
        self.bus.serial.take_output(out);
    }

    /// Encodes the whole machine state (CPU, memories, devices,
    /// cartridge RAM, MBC and RTC, the current frame) as a save state.
    /// The ROM is not included; the header holds its CRC-32 instead.
    pub fn save_state(&self) -> Vec<u8> {
        let mut w =
            StateWriter::with_header(system::GB, STATE_VERSION, self.bus.cartridge.fingerprint());
        save_cpu(&self.cpu, &mut w);
        self.bus.save(&mut w);
        w.finish()
    }

    /// Restores a state from [`GameBoy::save_state`]. Fails, leaving the
    /// machine untouched, when the data is not a Game Boy state of this
    /// or an older layout version, was saved with another ROM, or is truncated or
    /// corrupt. Host settings (audio sample rate, DMG shades) and the
    /// serial output log are kept; buffered audio is dropped.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let (mut r, header) = StateReader::open(
            data,
            system::GB,
            STATE_VERSION,
            self.bus.cartridge.fingerprint(),
        )?;
        // Decode into a copy (without the ROM, which can be megabytes)
        // and swap it in only when everything parsed.
        let rom = self.bus.cartridge.take_rom();
        let mut next = self.clone();
        let result = load_cpu(&mut next.cpu, &mut r)
            .and_then(|()| next.bus.load_version(&mut r, header.version))
            .and_then(|()| r.finish());
        match result {
            Ok(()) => {
                next.bus.cartridge.put_rom(rom);
                next.bus.reload_compat_palettes();
                *self = next;
            }
            Err(_) => self.bus.cartridge.put_rom(rom),
        }
        result
    }
}

/// Save-state layout version for [`GameBoy::save_state`]; bump it when
/// the layout changes. Version 2 added the CGB registers `$FF72-$FF75`;
/// version 1 states still load.
pub const STATE_VERSION: u16 = 2;

fn save_cpu(cpu: &sm83::Cpu, w: &mut StateWriter) {
    for v in [cpu.a, cpu.f, cpu.b, cpu.c, cpu.d, cpu.e, cpu.h, cpu.l] {
        w.write_u8(v);
    }
    w.write_u16(cpu.sp);
    w.write_u16(cpu.pc);
    for v in [
        cpu.ime,
        cpu.ei_pending,
        cpu.halted,
        cpu.halt_bug,
        cpu.stopped,
    ] {
        w.write_bool(v);
    }
    w.write_u8(cpu.halt_cycles);
    w.write_u64(cpu.mcycles);
}

fn load_cpu(cpu: &mut sm83::Cpu, r: &mut StateReader<'_>) -> Result<(), StateError> {
    for v in [
        &mut cpu.a, &mut cpu.f, &mut cpu.b, &mut cpu.c, &mut cpu.d, &mut cpu.e, &mut cpu.h,
        &mut cpu.l,
    ] {
        *v = r.read_u8()?;
    }
    cpu.sp = r.read_u16()?;
    cpu.pc = r.read_u16()?;
    for v in [
        &mut cpu.ime,
        &mut cpu.ei_pending,
        &mut cpu.halted,
        &mut cpu.halt_bug,
        &mut cpu.stopped,
    ] {
        *v = r.read_bool()?;
    }
    cpu.halt_cycles = r.read_u8()?;
    cpu.mcycles = r.read_u64()?;
    ensure(
        cpu.f & 0x0F == 0 && cpu.halt_cycles <= 2,
        "CPU flags out of range",
    )
}

/// `B` after the CGB boot ROM set up a DMG cartridge: the sum of the
/// 16 title bytes for a Nintendo cartridge (old licensee `$01`, or `$33`
/// with new licensee `"01"`), else 0 (Pan Docs "Power Up Sequence").
pub(crate) fn compat_b(rom: &[u8]) -> u8 {
    let byte = |addr: usize| rom.get(addr).copied().unwrap_or(0);
    let nintendo = match byte(0x014B) {
        0x01 => true,
        0x33 => byte(0x0144) == b'0' && byte(0x0145) == b'1',
        _ => false,
    };
    if !nintendo {
        return 0;
    }
    (0x0134..0x0144).fold(0u8, |sum, addr| sum.wrapping_add(byte(addr)))
}

/// Frames per second (4194304 / 70224).
pub const FRAME_RATE: f64 = crate::CLOCK_HZ as f64 / DOTS_PER_FRAME as f64;

/// The CPU state the boot ROM of the bus's model leaves behind (Pan
/// Docs "Power Up Sequence", Mooneye `boot_regs-*`).
fn post_boot_cpu(bus: &GbBus) -> sm83::Cpu {
    post_boot_cpu_for(bus, bus.model())
}

/// [`post_boot_cpu`] for the boot ROM of `model`.
fn post_boot_cpu_for(bus: &GbBus, model: Model) -> sm83::Cpu {
    let checksum = bus.cartridge.rom().get(0x014D).copied().unwrap_or(0);
    let mut cpu = sm83::Cpu::post_boot_dmg(checksum);
    let regs = match model {
        Model::Dmg => return cpu,
        Model::Mgb => {
            cpu.a = 0xFF;
            return cpu;
        }
        Model::Cgb | Model::Cgb0 if bus.cgb_mode() => return sm83::Cpu::post_boot_cgb(),
        // A DMG cartridge on a CGB (compatibility mode).
        Model::Cgb | Model::Cgb0 => {
            return sm83::Cpu::post_boot_cgb_dmg_mode(compat_b(bus.cartridge.rom()));
        }
        Model::Dmg0 => [0x01, 0x00, 0xFF, 0x13, 0x00, 0xC1, 0x84, 0x03],
        Model::Sgb => [0x01, 0x00, 0x00, 0x14, 0x00, 0x00, 0xC0, 0x60],
        Model::Sgb2 => [0xFF, 0x00, 0x00, 0x14, 0x00, 0x00, 0xC0, 0x60],
        Model::Agb => return agb_inc_b(post_boot_cpu_for(bus, Model::Cgb)),
    };
    [cpu.a, cpu.f, cpu.b, cpu.c, cpu.d, cpu.e, cpu.h, cpu.l] = regs;
    cpu
}

/// The AGB boot ROM is the CGB one plus a final `INC B`, so software
/// can tell a GBA apart: `B` is one more than on a CGB and `F` holds
/// that increment's flags (Z and H from the result, N and C clear; Pan
/// Docs "Power Up Sequence", Mooneye `boot_regs-A`).
fn agb_inc_b(mut cpu: sm83::Cpu) -> sm83::Cpu {
    use sm83::flags::{HALF_CARRY, ZERO};
    let b = cpu.b.wrapping_add(1);
    cpu.f = if b == 0 { ZERO } else { 0 } | if b & 0x0F == 0 { HALF_CARRY } else { 0 };
    cpu.b = b;
    cpu
}
