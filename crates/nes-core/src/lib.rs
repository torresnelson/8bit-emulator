//! NES core: cartridge loading, the CPU memory map, the PPU, the APU and
//! the controllers.
//!
//! This crate performs no I/O and is `no_std` (it needs `alloc` for the
//! ROM buffers and the frame buffer). Scope (milestone 3): the 2A03 CPU (a
//! [`mos6502::Cpu`] with decimal mode disabled), 2K of work RAM, iNES /
//! NES 2.0 header parsing, the mappers in [`mapper::SUPPORTED_MAPPERS`]
//! (NROM, MMC1, UxROM, CNROM) with CHR ROM or CHR RAM, the 2C02 PPU ([`Ppu`]), OAM DMA, two standard
//! controllers and the 2A03 APU ([`Apu`], sound and frame/DMC IRQs).
//!
//! CPU memory map (NESdev wiki, "CPU memory map"):
//!
//! | Range         | Device                                          |
//! |---------------|-------------------------------------------------|
//! | `$0000-$07FF` | 2K work RAM, mirrored up to `$1FFF`             |
//! | `$2000-$2007` | PPU registers, mirrored up to `$3FFF`           |
//! | `$4014`       | OAM DMA                                         |
//! | `$4016`       | controller strobe (write), port 1 (read)        |
//! | `$4017`       | port 2 (read); APU frame counter (write)        |
//! | `$4000-$4013` | APU channels (write only)                       |
//! | `$4015`       | APU status (read) and channel enable (write)    |
//! | `$4018-$401F` | test-mode registers (open bus)                  |
//! | `$4020-$5FFF` | cartridge expansion (open bus)                  |
//! | `$6000-$7FFF` | PRG RAM (mapper dependent)                      |
//! | `$8000-$FFFF` | PRG ROM and mapper registers                    |
//!
//! Timing: [`Nes::step`] runs one CPU instruction, then catches the PPU up
//! by 3 dots per CPU cycle. The CPU makes one bus access per cycle, so
//! before an access to a PPU register the bus first catches the PPU up
//! to the start of that access's cycle; a `BIT $2002` therefore sees a
//! vblank flag set during its first three cycles, before the NMI is
//! taken. After every access the PPU is caught up one more dot
//! ([`IRQ_SAMPLE_DOT`]) and the bus reports the IRQ line (mapper or APU)
//! and the PPU's NMI output to the CPU ([`Bus::interrupt_lines`]), which
//! latches NMI edges and, like the 6502, polls on an instruction's
//! second-to-last cycle (see [`mos6502`]). The APU is clocked once per
//! CPU bus access, so its registers are accessed on the right cycle, and
//! caught up to the CPU cycle count after each step; its IRQ output is
//! OR-ed into the CPU IRQ line.

#![no_std]

extern crate alloc;

mod apu;
mod cartridge;
mod controller;
pub mod mapper;
mod ppu;

#[cfg(test)]
mod tests;

use alloc::vec::Vec;
use core::fmt;

pub use apu::{Apu, CPU_CLOCK_NTSC, DEFAULT_SAMPLE_RATE, DMC_STALL_CYCLES};
pub use cartridge::{
    CHR_RAM_SIZE, CHR_UNIT, Cartridge, Format, HEADER_SIZE, Header, Mirroring, PRG_RAM_SIZE,
    PRG_UNIT, TRAINER_SIZE,
};
pub use controller::{Controller, buttons};
pub use mos6502;
use mos6502::{Bus, Config, Cpu, InterruptLines, InterruptState};
pub use ppu::{
    DOTS_PER_SCANLINE, NES_PALETTE, PRE_RENDER_SCANLINE, Ppu, SCANLINES_PER_FRAME, SCREEN_HEIGHT,
    SCREEN_WIDTH, VBLANK_SCANLINE, ctrl, mask, status,
};
pub use retro_state;
pub use retro_state::StateError;
use retro_state::{Snapshot, StateReader, StateWriter, ensure};

/// Size of the CPU work RAM.
pub const RAM_SIZE: usize = 2048;
/// Entry point of nestest's automation mode (no PPU needed).
pub const NESTEST_START: u16 = 0xC000;
/// PPU dots per CPU cycle (NTSC).
pub const DOTS_PER_CPU_CYCLE: u32 = 3;
/// CPU cycles an OAM DMA stalls the CPU when its first cycle (the halt)
/// has an odd number, counting the first cycle after power-on as 7; one
/// more for an alignment cycle when it is even. DMA reads happen on
/// "get" cycles, the even-numbered ones here; blargg's `4-irq_and_dma`
/// pins the parity.
pub const OAM_DMA_CYCLES: u32 = 513;
/// PPU dots of a CPU cycle that run before the CPU samples its IRQ and
/// NMI inputs on that cycle. Register reads reach the PPU at the start
/// of their cycle (dot 0), so the inputs are sampled one dot later than
/// a read would see the PPU; Mesen 2 has the same one-dot gap between
/// its read (5 of 12 master clocks into the cycle) and its end-of-cycle
/// IRQ sample (11 of 12). blargg's `mmc3_test_2/4-scanline_timing` pins
/// this to the dot: 0 or 2 fail it.
pub const IRQ_SAMPLE_DOT: u32 = 1;
/// PPU dots of a CPU cycle that run before a register write reaches the
/// PPU. The CPU drives write data later in the cycle than it latches
/// read data (Mesen 2: 7 versus 5 of 12 master clocks), so a write lands
/// one dot after a read would. blargg's `ppu_vbl_nmi` pins it: 0 fails
/// `10-even_odd_timing` (a `PPUMASK` write against the odd-frame skipped
/// dot), 2 also fails `07-nmi_on_timing`.
pub const WRITE_DOT: u32 = 1;
/// Layout version of [`Nes::save_state`]; bump it when the layout
/// changes. Version 2 added the CPU's NMI line level and poll result;
/// version 1 states still load.
pub const SAVE_STATE_VERSION: u16 = 2;

/// Errors from loading or running a ROM. The core never panics on bad ROM
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The file does not start with `NES\x1A`.
    BadMagic,
    /// The file is shorter than its header says.
    Truncated { expected: usize, actual: usize },
    /// The mapper is not implemented.
    UnsupportedMapper { mapper: u16 },
    /// The PRG ROM size is not valid for the mapper.
    UnsupportedPrgSize { size: usize },
    /// NES 2.0 exponent-multiplier ROM size notation.
    UnsupportedSizeEncoding,
    /// The CPU hit an opcode it cannot execute.
    Cpu(mos6502::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::BadMagic => write!(f, "not an iNES file (bad magic)"),
            Error::Truncated { expected, actual } => {
                write!(f, "file is {actual} bytes, header needs {expected}")
            }
            Error::UnsupportedMapper { mapper } => {
                write!(f, "mapper {mapper} is not supported (supported:")?;
                for (i, (number, name)) in mapper::SUPPORTED_MAPPERS.iter().enumerate() {
                    let sep = if i == 0 { " " } else { ", " };
                    write!(f, "{sep}{number} {name}")?;
                }
                write!(f, ")")
            }
            Error::UnsupportedPrgSize { size } => {
                write!(f, "PRG ROM size {size} is not valid for this mapper")
            }
            Error::UnsupportedSizeEncoding => {
                write!(f, "NES 2.0 exponent ROM size notation is not supported")
            }
            Error::Cpu(e) => write!(f, "CPU: {e}"),
        }
    }
}

impl core::error::Error for Error {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Error::Cpu(e) => Some(e),
            _ => None,
        }
    }
}

impl From<mos6502::Error> for Error {
    fn from(e: mos6502::Error) -> Self {
        Error::Cpu(e)
    }
}

/// The CPU address space: work RAM, PPU, APU, controllers and the
/// cartridge.
#[derive(Debug, Clone)]
pub struct NesBus {
    pub ram: [u8; RAM_SIZE],
    pub cartridge: Cartridge,
    pub ppu: Ppu,
    pub controllers: [Controller; 2],
    pub apu: Apu,
    /// Last value driven on the data bus, returned for unmapped reads.
    open_bus: u8,
    /// Page written to `$4014`, waiting for [`Nes::step`] to run the DMA.
    dma_page: Option<u8>,
    /// CPU cycles stolen by DMC sample fetches, not yet added to the CPU.
    dmc_stall: u32,
    /// Bus accesses (CPU cycles) made by the current instruction.
    accesses: u32,
    /// PPU dots of the current instruction already clocked by
    /// [`NesBus::sync_ppu_to`].
    ppu_synced: u32,
    /// Set while [`Nes::step`] runs a CPU instruction; direct bus accesses
    /// from outside (tests, debuggers) and OAM DMA never move the PPU.
    in_instruction: bool,
}

impl NesBus {
    pub fn new(cartridge: Cartridge) -> Self {
        NesBus {
            ram: [0; RAM_SIZE],
            cartridge,
            ppu: Ppu::new(),
            controllers: [Controller::new(); 2],
            apu: Apu::new(),
            open_bus: 0,
            dma_page: None,
            dmc_stall: 0,
            accesses: 0,
            ppu_synced: 0,
            in_instruction: false,
        }
    }

    /// Catches the PPU up to `dot` dots into the current bus access (0
    /// for reads, [`WRITE_DOT`] for writes), so a PPU register access
    /// lands on the right dot instead of seeing the PPU as of the previous
    /// instruction's end. The cycles of earlier accesses and of DMC stalls
    /// so far are clocked; [`Nes::step`] clocks the rest after the
    /// instruction.
    fn sync_ppu(&mut self, dot: u32) {
        if !self.in_instruction {
            return;
        }
        let target = self.accesses.saturating_sub(1) + self.dmc_stall;
        self.sync_ppu_to(target * DOTS_PER_CPU_CYCLE + dot);
    }

    /// Clocks the PPU up to `dots` dots into the current instruction.
    fn sync_ppu_to(&mut self, dots: u32) {
        while self.ppu_synced < dots {
            self.ppu.tick(&mut self.cartridge);
            self.ppu_synced += 1;
        }
    }

    /// Reads without side effects (for debuggers and trace formatting).
    /// Controller ports read as open bus here.
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1FFF => self.ram[usize::from(addr) & (RAM_SIZE - 1)],
            0x2000..=0x3FFF => self.ppu.peek_register(addr),
            0x4015 => (self.open_bus & 0x20) | self.apu.peek_status(),
            0x4000..=0x5FFF => self.open_bus,
            _ => self.cartridge.cpu_read(addr).unwrap_or(self.open_bus),
        }
    }

    /// Advances the PPU by `cpu_cycles` CPU cycles (3 dots each).
    fn clock_ppu(&mut self, cpu_cycles: u32) {
        for _ in 0..cpu_cycles * DOTS_PER_CPU_CYCLE {
            self.ppu.tick(&mut self.cartridge);
        }
    }

    /// Clocks the APU one CPU cycle and serves its DMC sample fetch, if
    /// any (the fetch stall is collected in `dmc_stall`).
    fn tick_apu(&mut self) {
        self.apu.clock();
        if let Some(addr) = self.apu.dmc_fetch_address() {
            let value = self.peek(addr);
            self.apu.dmc_fill(value);
            self.dmc_stall += DMC_STALL_CYCLES;
        }
    }

    /// Copies page `page` (`$XX00-$XXFF`) to OAM starting at `OAMADDR`.
    fn oam_dma(&mut self, page: u8) {
        let base = u16::from(page) << 8;
        for offset in 0..=0xFF {
            let value = self.read(base | offset);
            self.ppu.write_oam(value);
        }
    }
}

impl Bus for NesBus {
    fn read(&mut self, addr: u16) -> u8 {
        self.tick_apu();
        self.accesses += 1;
        let value = match addr {
            0x2000..=0x3FFF => {
                self.sync_ppu(0);
                self.ppu.read_register(addr, &mut self.cartridge)
            }
            // Only bit 0 is driven (standard pads); bits 5-7 are open bus.
            0x4016 => (self.open_bus & 0xE0) | self.controllers[0].read(),
            0x4017 => (self.open_bus & 0xE0) | self.controllers[1].read(),
            0x4015 => (self.open_bus & 0x20) | self.apu.read_status(),
            _ => self.peek(addr),
        };
        self.open_bus = value;
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.tick_apu();
        self.accesses += 1;
        self.open_bus = value;
        match addr {
            0x0000..=0x1FFF => self.ram[usize::from(addr) & (RAM_SIZE - 1)] = value,
            0x2000..=0x3FFF => {
                self.sync_ppu(WRITE_DOT);
                self.ppu.write_register(addr, value, &mut self.cartridge);
            }
            0x4014 => self.dma_page = Some(value),
            0x4016 => {
                for pad in &mut self.controllers {
                    pad.write_strobe(value);
                }
            }
            0x4000..=0x4013 | 0x4015 | 0x4017 => self.apu.write_register(addr, value),
            0x4000..=0x5FFF => {}
            _ => self.cartridge.cpu_write(addr, value),
        }
    }

    /// The interrupt inputs at [`IRQ_SAMPLE_DOT`] of the current bus
    /// cycle, after catching the PPU up to it (a mapper IRQ comes from
    /// PPU A12 and NMI from the vblank flag, so both can change
    /// mid-instruction). Outside [`Nes::step`] the CPU keeps its levels.
    fn interrupt_lines(&mut self) -> Option<InterruptLines> {
        if !self.in_instruction {
            return None;
        }
        let cycle = self.accesses.saturating_sub(1) + self.dmc_stall;
        self.sync_ppu_to(cycle * DOTS_PER_CPU_CYCLE + IRQ_SAMPLE_DOT);
        Some(InterruptLines {
            irq: self.cartridge.irq_pending() || self.apu.irq(),
            nmi: self.ppu.nmi_line(),
        })
    }
}

/// Saves RAM, the bus latches, PPU, APU, controllers and the cartridge
/// (RAM and mapper). Meant to run between [`Nes::step`] calls; the
/// per-instruction PPU catch-up counters are not saved.
impl Snapshot for NesBus {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.ram);
        w.write_u8(self.open_bus);
        w.write_bool(self.dma_page.is_some());
        w.write_u8(self.dma_page.unwrap_or(0));
        w.write_u32(self.dmc_stall);
        self.ppu.save(w);
        self.apu.save(w);
        for pad in &self.controllers {
            pad.save(w);
        }
        self.cartridge.save(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_array_into(&mut self.ram)?;
        self.open_bus = r.read_u8()?;
        let dma = r.read_bool()?;
        let page = r.read_u8()?;
        self.dma_page = dma.then_some(page);
        self.dmc_stall = r.read_u32()?;
        ensure(self.dmc_stall <= 4 * DMC_STALL_CYCLES, "DMC stall")?;
        self.ppu.load(r)?;
        self.apu.load(r)?;
        for pad in &mut self.controllers {
            pad.load(r)?;
        }
        self.cartridge.load(r)?;
        self.accesses = 0;
        self.ppu_synced = 0;
        self.in_instruction = false;
        Ok(())
    }
}

/// A NES: the 2A03 CPU wired to [`NesBus`].
#[derive(Debug, Clone)]
pub struct Nes {
    pub cpu: Cpu,
    pub bus: NesBus,
}

impl Nes {
    /// Powers on with `cartridge` inserted and runs the reset sequence, so
    /// `PC` holds the reset vector, `SP = $FD`, `P = $24`, the cycle
    /// counter is 7 and the PPU is at scanline 0, dot 21.
    pub fn new(cartridge: Cartridge) -> Self {
        let mut nes = Nes {
            cpu: Cpu::with_config(Config::RP2A03),
            bus: NesBus::new(cartridge),
        };
        nes.cpu.reset(&mut nes.bus);
        nes.bus.clock_ppu(mos6502::INTERRUPT_CYCLES);
        nes.sync_apu();
        nes
    }

    /// Parses an iNES image and powers on.
    pub fn from_ines(data: &[u8]) -> Result<Self, Error> {
        Ok(Nes::new(Cartridge::from_ines(data)?))
    }

    /// Presses the reset button.
    pub fn reset(&mut self) {
        self.bus.cartridge.reset();
        self.bus.ppu.reset();
        self.bus.apu.reset();
        self.cpu.reset(&mut self.bus);
        self.bus.clock_ppu(mos6502::INTERRUPT_CYCLES);
        self.sync_apu();
    }

    /// Clocks the APU up to the CPU cycle count. DMC fetches stall the
    /// CPU: their cycles are added to the CPU counter (and the APU runs
    /// through them too). Returns the stall cycles added.
    fn sync_apu(&mut self) -> u32 {
        let mut stall = 0;
        loop {
            let pending = core::mem::take(&mut self.bus.dmc_stall);
            self.cpu.cycles += u64::from(pending);
            stall += pending;
            if self.bus.apu.cycles() >= self.cpu.cycles {
                return stall;
            }
            self.bus.tick_apu();
        }
    }

    /// Runs one CPU instruction (or interrupt sequence), plus the OAM DMA
    /// it triggered if any, and catches the PPU and APU up. Returns the
    /// CPU cycles taken, including DMA stalls.
    pub fn step(&mut self) -> Result<u32, Error> {
        self.bus.cartridge.begin_instruction(self.cpu.cycles);
        self.bus.accesses = 0;
        self.bus.ppu_synced = 0;
        self.bus.in_instruction = true;
        let result = self.cpu.step(&mut self.bus);
        self.bus.in_instruction = false;
        let mut cycles = result?;
        // The DMA halts the CPU before its next cycle. Whether an
        // interrupt follows was already polled; one raised during the DMA
        // is seen by the next instruction's poll (blargg's
        // `4-irq_and_dma`).
        if let Some(page) = self.bus.dma_page.take() {
            // 1 dummy cycle, +1 for alignment when starting on an odd
            // cycle, then 256 read/write pairs.
            let stall = OAM_DMA_CYCLES + ((self.cpu.cycles & 1) ^ 1) as u32;
            self.bus.oam_dma(page);
            self.cpu.cycles += u64::from(stall);
            cycles += stall;
        }
        cycles += self.sync_apu();
        self.bus.sync_ppu_to(cycles * DOTS_PER_CPU_CYCLE);
        Ok(cycles)
    }

    /// Runs until the PPU finishes the current frame (the start of the
    /// next vblank), so [`Nes::frame_buffer`] holds a complete picture.
    pub fn run_frame(&mut self) -> Result<(), Error> {
        let frame = self.bus.ppu.frame_count();
        while self.bus.ppu.frame_count() == frame {
            self.step()?;
        }
        Ok(())
    }

    /// 256x240 palette indices (`$00-$3F`); map through [`NES_PALETTE`].
    pub fn frame_buffer(&self) -> &[u8] {
        self.bus.ppu.frame_buffer()
    }

    /// Moves the audio samples generated so far (mono, about
    /// `-1.0..=1.0`, at [`Nes::set_audio_sample_rate`]) to the end of
    /// `out`.
    pub fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.bus.apu.take_samples(out);
    }

    /// Sets the audio output rate in Hz (default [`DEFAULT_SAMPLE_RATE`]);
    /// `0` turns sample generation off.
    pub fn set_audio_sample_rate(&mut self, hz: f64) {
        self.bus.apu.set_sample_rate(hz);
    }

    /// Encodes the whole machine state (see [`retro_state`] for the
    /// header): CPU registers and interrupt latches, work RAM, PPU, APU,
    /// controllers, PRG RAM, CHR RAM and the mapper registers. The ROM
    /// itself is not included; its CRC-32
    /// ([`Cartridge::rom_fingerprint`]) is, so the state only loads into
    /// the same game. Call it between [`Nes::step`] or
    /// [`Nes::run_frame`] calls.
    pub fn save_state(&self) -> Vec<u8> {
        let mut w = StateWriter::with_header(
            retro_state::system::NES,
            SAVE_STATE_VERSION,
            self.bus.cartridge.rom_fingerprint(),
        );
        let cpu = &self.cpu;
        w.write_u16(cpu.pc);
        w.write_u8(cpu.a);
        w.write_u8(cpu.x);
        w.write_u8(cpu.y);
        w.write_u8(cpu.sp);
        w.write_u8(cpu.p);
        w.write_u64(cpu.cycles);
        let irq = cpu.interrupt_state();
        w.write_bool(irq.nmi_pending);
        w.write_bool(irq.irq_line);
        // Version 2.
        w.write_bool(irq.nmi_line);
        w.write_bool(irq.due);
        self.bus.save(&mut w);
        w.finish()
    }

    /// Restores a state made by [`Nes::save_state`] with the same ROM.
    /// The state is decoded into a copy of the machine first, so on any
    /// error (wrong system or ROM, newer version, truncated or corrupt
    /// data) the running machine is left untouched. The audio output rate
    /// is kept and samples not taken yet are dropped.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let (mut r, header) = StateReader::open(
            data,
            retro_state::system::NES,
            SAVE_STATE_VERSION,
            self.bus.cartridge.rom_fingerprint(),
        )?;
        let mut next = self.clone();
        let cpu = &mut next.cpu;
        cpu.pc = r.read_u16()?;
        cpu.a = r.read_u8()?;
        cpu.x = r.read_u8()?;
        cpu.y = r.read_u8()?;
        cpu.sp = r.read_u8()?;
        cpu.p = (r.read_u8()? | mos6502::flags::UNUSED) & !mos6502::flags::BREAK;
        cpu.cycles = r.read_u64()?;
        let nmi_pending = r.read_bool()?;
        let irq_line = r.read_bool()?;
        let polled = if header.version >= 2 {
            Some((r.read_bool()?, r.read_bool()?))
        } else {
            None
        };
        next.bus.load(&mut r)?;
        r.finish()?;
        // Version 1 polled at the start of each step: the NMI latch
        // and an unmasked IRQ are due, and the NMI line is taken as
        // it is, so the PPU's level does not count as a new edge.
        let (nmi_line, due) = polled.unwrap_or((
            next.bus.ppu.nmi_line(),
            nmi_pending || (irq_line && !next.cpu.flag(mos6502::flags::INTERRUPT)),
        ));
        next.cpu.set_interrupt_state(InterruptState {
            nmi_pending,
            nmi_line,
            irq_line,
            due,
        });
        // `sync_apu` would otherwise clock the APU up to a far-away CPU
        // cycle count.
        let lag = next.cpu.cycles.saturating_sub(next.bus.apu.cycles());
        ensure(lag <= u64::from(OAM_DMA_CYCLES) + 16, "APU behind CPU")?;
        *self = next;
        Ok(())
    }

    /// Sets the pressed buttons of controller `port` (0 or 1; other values
    /// are ignored), as a mask of [`buttons`] constants.
    pub fn set_buttons(&mut self, port: usize, pressed: u8) {
        if let Some(pad) = self.bus.controllers.get_mut(port) {
            pad.set_buttons(pressed);
        }
    }
}
