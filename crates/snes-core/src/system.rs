//! The whole machine: the [`wdc65816`] main CPU and the [`snes_apu`]
//! sound module wired to [`SnesBus`].
//!
//! [`Snes`] mirrors `nes_core::Nes` and `gb_core::GameBoy` so frontends
//! drive every system the same way: build it from a ROM image, call
//! [`Snes::run_frame`] once per host frame, show [`Snes::framebuffer`],
//! feed [`Snes::set_buttons`] and drain [`Snes::take_samples`].
//!
//! CPU timing: every 65816 bus cycle goes through [`CpuBus`], which
//! charges its cost in master cycles to the bus clock. Following bsnes
//! (`sfc/cpu/timing.cpp`), a read cycle advances the clock by its
//! length ([`SnesBus::memory_speed`]: 6, 8 or 12) minus 4, samples the
//! data, then advances the last 4; a write cycle advances its whole
//! length and then commits the value. Internal operation cycles cost 6.
//! After a write that armed `MDMAEN` the general DMA runs at once (it
//! advances the clock itself), and HDMA time collected by the bus
//! ([`SnesBus::take_stall_cycles`]) is paid after each cycle. NMI edges
//! ([`SnesBus::take_nmi`]) and the IRQ level ([`SnesBus::irq_line`]) are
//! handed to the CPU before every instruction, so interrupts are taken
//! at instruction boundaries as on hardware.
//!
//! Super FX: the GSU is caught up to the master clock before each
//! instruction (so its IRQ is seen at the next instruction boundary)
//! and before each SNES access to its registers or the Game Pak
//! ([`SnesBus::sync_gsu`]).
//!
//! Sound: [`SnesApuPort`] puts the SPC700 behind [`ApuPort`]; it catches
//! the sound module up to the master clock before each `$2140-$2143`
//! access and once per frame. The SPC700 runs from its own 24.576 MHz
//! crystal, so PAL master cycles are converted to elapsed time first.

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};
use snes_apu::SnesApu;
use wdc65816::{Cpu, RunState};

use crate::Error;
use crate::apu_port::ApuPort;
use crate::bus::{MASTER_CLOCK_NTSC, MASTER_CLOCK_PAL, MASTER_CYCLES_PER_LINE, SnesBus};
use crate::cartridge::{Cartridge, Region};
use crate::ppu::SCREEN_WIDTH;

/// Master cycles of one internal (idle) CPU cycle.
pub const IDLE_CYCLE: u32 = 6;

/// Master cycles of an NTSC frame (262 lines; one line in two frames is
/// 4 cycles shorter, ignored here).
const FRAME_CYCLES_NTSC: u64 = MASTER_CYCLES_PER_LINE as u64 * 262;
/// Master cycles of a PAL frame (312 lines).
const FRAME_CYCLES_PAL: u64 = MASTER_CYCLES_PER_LINE as u64 * 312;

/// Frames per second on an NTSC console: the master clock over an
/// average frame (262 lines of 1364 cycles, minus 2 for the short line
/// of every other frame), about 60.0988.
pub const FRAME_RATE_NTSC: f64 = MASTER_CLOCK_NTSC as f64 / (FRAME_CYCLES_NTSC as f64 - 2.0);
/// Frames per second on a PAL console, about 50.007.
pub const FRAME_RATE_PAL: f64 = MASTER_CLOCK_PAL as f64 / FRAME_CYCLES_PAL as f64;

/// [`ApuPort`] for the real sound module: tracks the master clock of
/// the previous access and runs the SPC700 for the time elapsed since.
#[derive(Debug, Clone)]
pub struct SnesApuPort {
    pub apu: SnesApu,
    region: Region,
    pub(crate) last_clock: u64,
    /// PAL only: remainder of the PAL -> NTSC master cycle conversion,
    /// in units of `1 / MASTER_CLOCK_PAL` NTSC cycles.
    pal_frac: u64,
}

impl SnesApuPort {
    /// A powered-on sound module for a console of `region`.
    pub fn new(region: Region) -> Self {
        SnesApuPort {
            apu: SnesApu::new(),
            region,
            last_clock: 0,
            pal_frac: 0,
        }
    }

    /// Runs the SPC700 up to master clock `clock` (a no-op for times
    /// already reached).
    pub fn sync(&mut self, clock: u64) {
        let delta = clock.saturating_sub(self.last_clock);
        self.last_clock = self.last_clock.max(clock);
        if delta == 0 {
            return;
        }
        // `SnesApu::catch_up` counts NTSC master cycles; rescale PAL ones
        // so the SPC700 sees the right wall-clock time.
        let ntsc = match self.region {
            Region::Ntsc => delta,
            Region::Pal => {
                let acc = self.pal_frac + delta * u64::from(MASTER_CLOCK_NTSC);
                self.pal_frac = acc % u64::from(MASTER_CLOCK_PAL);
                acc / u64::from(MASTER_CLOCK_PAL)
            }
        };
        self.apu.catch_up(ntsc);
    }
}

impl ApuPort for SnesApuPort {
    fn cpu_read(&mut self, port: u8, clock: u64) -> u8 {
        self.sync(clock);
        self.apu.cpu_read_port(port & 3)
    }

    fn cpu_write(&mut self, port: u8, value: u8, clock: u64) {
        self.sync(clock);
        self.apu.cpu_write_port(port & 3, value);
    }
}

/// Save states: the sound module and the catch-up position (the region
/// comes from the cartridge).
impl Snapshot for SnesApuPort {
    fn save(&self, w: &mut StateWriter) {
        self.apu.save(w);
        w.write_u64(self.last_clock);
        w.write_u64(self.pal_frac);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.apu.load(r)?;
        self.last_clock = r.read_u64()?;
        self.pal_frac = r.read_u64()?;
        ensure(
            self.pal_frac < u64::from(MASTER_CLOCK_PAL),
            "PAL APU clock remainder",
        )
    }
}

/// [`wdc65816::Bus`] view of a [`SnesBus`]: charges each CPU cycle to
/// the master clock (see the module docs for the order).
struct CpuBus<'a, A: ApuPort> {
    bus: &'a mut SnesBus<A>,
}

impl<A: ApuPort> CpuBus<'_, A> {
    /// Advances the clock and pays any HDMA time that came due.
    fn advance(&mut self, cycles: u32) {
        let mut left = cycles;
        while left > 0 {
            self.bus.step(left);
            left = self.bus.take_stall_cycles();
        }
    }
}

impl<A: ApuPort> wdc65816::Bus for CpuBus<'_, A> {
    fn read(&mut self, addr: u32) -> u8 {
        let speed = self.bus.memory_speed(addr);
        self.advance(speed - 4);
        let value = self.bus.read(addr);
        self.advance(4);
        value
    }

    fn write(&mut self, addr: u32, value: u8) {
        let speed = self.bus.memory_speed(addr);
        self.advance(speed);
        self.bus.write(addr, value);
        if self.bus.dma_pending() {
            self.bus.run_pending_dma();
            let stall = self.bus.take_stall_cycles();
            self.advance(stall);
        }
    }

    fn idle(&mut self, _addr: u32) {
        self.advance(IDLE_CYCLE);
    }
}

/// A SNES: the 65816 CPU and the sound module wired to [`SnesBus`].
#[derive(Debug, Clone)]
pub struct Snes {
    pub cpu: Cpu,
    pub bus: SnesBus<SnesApuPort>,
}

impl Snes {
    /// Usual frame width in pixels; hi-res frames are [`crate::MAX_WIDTH`]
    /// wide, see [`Snes::width`].
    pub const WIDTH: usize = SCREEN_WIDTH;

    /// Parses a ROM image (`.sfc` / `.smc`, with or without a copier
    /// header) and powers on. Boards with a coprocessor other than DSP-1
    /// and Super FX (SA-1, DSP-2/3/4, ...) are rejected with
    /// [`Error::UnsupportedCoprocessor`]; DSP-1 boards run with the
    /// `snes-dsp1` high-level emulation, Super FX boards with the
    /// `snes-superfx` GSU.
    pub fn new(rom: &[u8]) -> Result<Self, Error> {
        let cart = Cartridge::from_bytes(rom)?;
        cart.require_supported()?;
        Ok(Self::from_cartridge(cart))
    }

    /// Powers on with `cart` inserted (no coprocessor check).
    pub fn from_cartridge(cart: Cartridge) -> Self {
        let region = cart.header.region;
        let mut snes = Snes {
            cpu: Cpu::new(),
            bus: SnesBus::with_apu(cart, SnesApuPort::new(region)),
        };
        snes.cpu.reset(&mut CpuBus { bus: &mut snes.bus });
        snes
    }

    /// Presses the reset button: the CPU, the CPU I/O registers and the
    /// sound module reset ([`SnesBus::reset_io`]); WRAM, VRAM and SRAM
    /// keep their contents (games and test ROMs rely on this, for
    /// example krom's `CPUMSC` checks a WRAM flag after `STP`). This is
    /// also the only way out of `STP`.
    pub fn reset(&mut self) {
        self.bus.reset_io();
        self.bus.apu.apu.reset();
        self.cpu.reset(&mut CpuBus { bus: &mut self.bus });
    }

    /// Power cycle with the same cartridge. SRAM (the save) is kept;
    /// WRAM, the PPU, the sound module and all registers start over.
    pub fn power_cycle(&mut self) {
        let cart = self.bus.cart.clone();
        let rate = self.bus.apu.apu.sample_rate();
        *self = Self::from_cartridge(cart);
        self.bus.apu.apu.set_sample_rate(rate);
    }

    /// Video standard of the cartridge.
    pub fn region(&self) -> Region {
        self.bus.region
    }

    /// Runs one CPU instruction (one byte of `MVN`/`MVP`, an interrupt
    /// entry, or one idle cycle while in `WAI`/`STP`), including the DMA
    /// it started. Returns the master cycles that elapsed.
    pub fn step(&mut self) -> u64 {
        let start = self.bus.master_clock();
        if self.bus.take_nmi() {
            self.cpu.trigger_nmi();
        }
        self.bus.sync_gsu();
        self.cpu.set_irq(self.bus.irq_line());
        self.cpu.step(&mut CpuBus { bus: &mut self.bus });
        self.bus.master_clock() - start
    }

    /// Runs until the PPU finishes a frame (VBlank starts), so
    /// [`Snes::framebuffer`] holds a whole picture, then catches the
    /// sound module up. Capped at two frame times in case VBlank never
    /// comes; returns `false` if the cap was hit.
    pub fn run_frame(&mut self) -> bool {
        let frame = match self.bus.region {
            Region::Ntsc => FRAME_CYCLES_NTSC,
            Region::Pal => FRAME_CYCLES_PAL,
        };
        let limit = self.bus.master_clock() + 2 * frame;
        let mut done = false;
        while self.bus.master_clock() < limit {
            self.step();
            if self.bus.ppu.take_frame_ready() {
                done = true;
                break;
            }
        }
        let now = self.bus.master_clock();
        self.bus.apu.sync(now);
        self.bus.sync_gsu();
        done
    }

    /// Execution state of the CPU (`WAI` / `STP`).
    pub fn run_state(&self) -> RunState {
        self.cpu.run_state()
    }

    /// The visible frame: [`Snes::width`] x [`Snes::height`] pixels,
    /// `0x00RRGGBB`, row-major. The size can change between frames, so
    /// frontends must re-read [`Snes::width`] and [`Snes::height`] after
    /// every [`Snes::run_frame`].
    pub fn framebuffer(&self) -> &[u32] {
        self.bus.ppu.frame_buffer()
    }

    /// Frame width: 256, or 512 when a line of the frame was hi-res
    /// (BG modes 5/6 or pseudo hi-res); at most [`crate::MAX_WIDTH`].
    pub fn width(&self) -> usize {
        self.bus.ppu.width()
    }

    /// Frame height: 224, or 239 with overscan (`SETINI` bit 2); twice
    /// that (both fields woven) when the frame is interlaced (`SETINI`
    /// bit 0); at most [`crate::MAX_HEIGHT`].
    pub fn height(&self) -> usize {
        self.bus.ppu.height()
    }

    /// Sets the pressed buttons of pad `port` (0 or 1; others ignored)
    /// as a mask of [`crate::buttons`] constants.
    pub fn set_buttons(&mut self, port: usize, pressed: u16) {
        self.bus.set_buttons(port, pressed);
    }

    /// Battery-backed SRAM contents (empty when the cartridge has none).
    pub fn sram(&self) -> &[u8] {
        self.bus.cart.sram()
    }

    /// Restores SRAM from a save; extra bytes are ignored.
    pub fn load_sram(&mut self, data: &[u8]) {
        self.bus.cart.load_sram(data);
    }

    /// Frames per second: [`FRAME_RATE_NTSC`] or [`FRAME_RATE_PAL`].
    pub fn frame_rate(&self) -> f64 {
        match self.bus.region {
            Region::Ntsc => FRAME_RATE_NTSC,
            Region::Pal => FRAME_RATE_PAL,
        }
    }

    /// The sound module (SPC700, DSP, ARAM).
    pub fn audio(&self) -> &SnesApu {
        &self.bus.apu.apu
    }

    /// Mutable access to the sound module.
    pub fn audio_mut(&mut self) -> &mut SnesApu {
        &mut self.bus.apu.apu
    }

    /// Sets the audio output rate in Hz.
    pub fn set_sample_rate(&mut self, hz: f64) {
        self.bus.apu.apu.set_sample_rate(hz);
    }

    /// Moves the audio produced so far, stereo interleaved `L, R` in
    /// about `-1.0..=1.0`, to the end of `out`.
    pub fn take_samples(&mut self, out: &mut Vec<f32>) {
        self.bus.apu.apu.take_samples(out);
    }

    /// Like [`Snes::take_samples`], mixed down to mono.
    pub fn take_samples_mono(&mut self, out: &mut Vec<f32>) {
        self.bus.apu.apu.take_samples_mono(out);
    }
}
