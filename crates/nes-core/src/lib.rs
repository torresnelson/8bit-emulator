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
//!
//! DMA (NESdev wiki, "DMA"; Mesen 2's `NesCpu::ProcessPendingDma`): an
//! OAM DMA (`$4014`) or a DMC sample fetch halts the CPU on its next
//! read cycle, inside the instruction ([`Bus::dma_cycle`]); writes are
//! never halted. The halt cycle and the dummy and alignment cycles that
//! follow repeat the CPU's pending read, with its side effects (an
//! extra `$2007` increment, a `$4015` frame IRQ acknowledge, one extra
//! controller shift). DMA reads take get cycles and OAM writes put
//! cycles; a DMC fetch takes 4 cycles after a reload and 3 after a
//! `$4015` start, and wins a get cycle over OAM DMA (2 more cycles in
//! the middle of one).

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

pub use apu::{Apu, CPU_CLOCK_NTSC, CpuRevision, DEFAULT_SAMPLE_RATE};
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
/// pins the parity, and `sprdma_and_dmc_dma` the DMC's (see
/// [`Apu`]'s DMC timer).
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
/// changes. Version 2 added the CPU's NMI line level and poll result,
/// version 3 a pending DMC DMA request, the DMC's start delay and
/// whether the last cycle read `PPUDATA`, in place of the DMC stall
/// cycles, version 4 the DMC's `$4015` disable delay, version 5 the
/// `$4016` output register (a write reaches the controllers on the next
/// put cycle), version 6 the 2A03's internal data bus (bit 5 of
/// `$4015` reads), version 7 the PPU's sprite evaluation, fetch and
/// output state in place of the sprites selected at dot 257, version 8
/// the PPU's pending `PPUADDR` and `PPUDATA` effects and address bus
/// latches, version 9 the age of each bit of the PPU's I/O latch (it
/// decays) and a `PPUDATA` read waiting for its /RD strobe, version 10
/// whether the PPU skipped the pre-render line's last dot this frame,
/// version 11 a `PPUDATA` write waiting to increment `v`; versions 1
/// to 10 still load.
pub const SAVE_STATE_VERSION: u16 = 11;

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

/// An OAM DMA in progress: 256 read/write pairs from `page`.
#[derive(Debug, Clone, Copy)]
struct OamDma {
    page: u8,
    /// Reads plus writes done so far (0-511); odd while a byte read on
    /// a get cycle waits for its put cycle.
    count: u16,
    /// Byte read, written to OAM on the next put cycle.
    value: u8,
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
    /// Last value driven on the external data bus, returned for
    /// unmapped reads. A CPU read of `$4015` leaves it alone: that
    /// register sits on the 2A03's internal bus only.
    open_bus: u8,
    /// Last value on the 2A03's internal data bus, the source of bit 5
    /// of a `$4015` read. Every CPU read and write sets it, `$4015`
    /// reads included; a DMA read conflicting with `$4015` does not
    /// (AccuracyCoin's "Internal Data Bus"). Without that conflict its
    /// bit 5 always equals `open_bus`'s.
    internal_bus: u8,
    /// Page written to `$4014`: an OAM DMA waits to halt the CPU.
    dma_page: Option<u8>,
    /// The DMC wants a sample byte: a DMC DMA is requested or running.
    dmc_dma: bool,
    /// A DMA still needs its halt cycle (Mesen 2's `_needHalt`).
    dma_halt: bool,
    /// The DMC DMA still needs its dummy cycle (`_needDummyRead`).
    dma_dummy: bool,
    /// A `$4015` disable caught the DMC DMA on or after its halt cycle
    /// (`_abortDmcDma`): it stops before its next cycle.
    dmc_abort: bool,
    /// The CPU is halted: the DMA unit runs the cycles.
    dma_active: bool,
    /// OAM DMA in progress.
    oam_dma: Option<OamDma>,
    /// The 2A03's `$4016` output register, set by every write. Its
    /// bits reach the OUT pins (bit 0, OUT0, strobes the controllers)
    /// only at the start of a put cycle; see [`NesBus::start_cycle`].
    out_register: u8,
    /// Internal register the last DMA cycle read, starting at the
    /// halted CPU read (Mesen 2's `prevReadAddress`): a controller port
    /// read right after another one is no new read to it.
    dma_last_read: u16,
    /// Controller port (`$4016` or `$4017`) and CPU cycle of the last
    /// read of a port, including DMA repeats that did not clock it: a
    /// port read on the next cycle is part of the same read to the
    /// controller (see [`NesBus::read_port`]).
    port_read: Option<(u16, u64)>,
    /// CPU cycles started in the current instruction: its bus accesses
    /// and the cycles stolen by DMA.
    cycle: u32,
    /// CPU cycle counter when the current instruction started; with
    /// `cycle` it gives the parity of a DMA cycle.
    step_start: u64,
    /// CPU cycle of the last `PPUDATA` read that reached the PPU.
    ppudata_read: Option<u64>,
    /// PPU dots of the current instruction already clocked by
    /// [`NesBus::sync_ppu_to`].
    ppu_synced: u32,
    /// Set while [`Nes::step`] runs a CPU instruction; direct bus accesses
    /// from outside (tests, debuggers) never move the PPU or run DMA.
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
            internal_bus: 0,
            dma_page: None,
            dmc_dma: false,
            dma_halt: false,
            dma_dummy: false,
            dmc_abort: false,
            dma_active: false,
            oam_dma: None,
            out_register: 0,
            dma_last_read: 0,
            port_read: None,
            cycle: 0,
            step_start: 0,
            ppudata_read: None,
            ppu_synced: 0,
            in_instruction: false,
        }
    }

    /// Catches the PPU up to `dot` dots into the current CPU cycle (0
    /// for reads, [`WRITE_DOT`] for writes), so a PPU register access
    /// lands on the right dot instead of seeing the PPU as of the previous
    /// instruction's end. The earlier cycles of the instruction, DMA
    /// cycles included, are clocked; [`Nes::step`] clocks the rest after
    /// the instruction.
    fn sync_ppu(&mut self, dot: u32) {
        if !self.in_instruction {
            return;
        }
        let target = self.cycle.saturating_sub(1);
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
            0x4015 => (self.internal_bus & 0x20) | self.apu.peek_status(),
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

    /// Clocks the APU one CPU cycle. When the DMC's sample buffer is
    /// empty and bytes remain, it requests a DMC DMA, which halts the CPU
    /// on its next read (NESdev wiki, "APU DMC" and "DMA").
    fn tick_apu(&mut self) {
        self.apu.clock();
        if self.apu.take_dmc_dma_stop() {
            self.stop_dmc_dma();
        }
        if !self.dmc_dma && self.apu.dmc_fetch_address().is_some() {
            self.dmc_dma = true;
            self.dma_halt = true;
            self.dma_dummy = true;
        }
    }

    /// A `$4015` disable, or the implicit stop of a 1-byte sample,
    /// taking effect (Mesen 2's `StopDmcTransfer`): a
    /// DMC DMA that has not halted the CPU yet, because the CPU is
    /// writing or has not reached a read, is dropped; one that has (the
    /// disable landed on its halt cycle, or later) is aborted before its
    /// next cycle. Only an abort on the halt cycle cuts it short: later,
    /// its fetch happens but the byte is dropped (no bytes remain).
    fn stop_dmc_dma(&mut self) {
        if !self.dmc_dma {
            return;
        }
        if self.dma_halt {
            self.dmc_dma = false;
            self.dma_dummy = false;
            // A pending OAM DMA still needs the halt.
            self.dma_halt = self.dma_page.is_some();
        } else {
            self.dmc_abort = true;
        }
    }

    /// Starts a CPU cycle: the APU is clocked first, like on the 2A03.
    /// A put cycle (odd here, see [`OAM_DMA_CYCLES`]) then copies the
    /// `$4016` register to the OUT pins, before the cycle's bus access:
    /// the pins sit behind a latch open only in the first half of
    /// every other CPU cycle (NESdev wiki, "Expansion port": "updated
    /// every APU cycle"). A write on a get cycle reaches the controllers
    /// one cycle later, a write on a put cycle two; when a put write is
    /// followed by a get write (`DEC $4016`), the pins only ever see
    /// the second value (AccuracyCoin's "Controller Strobing"; Mesen 2's
    /// `NesControlManager::ProcessWrites`).
    fn start_cycle(&mut self) {
        self.tick_apu();
        if self.now() & 1 == 1 {
            self.update_out_pins();
        }
        self.cycle += 1;
    }

    /// Copies OUT0 from the `$4016` register to the controllers.
    fn update_out_pins(&mut self) {
        let strobe = self.out_register & 1 != 0;
        for pad in &mut self.controllers {
            if pad.strobe() != strobe {
                pad.write_strobe(self.out_register);
            }
        }
    }

    /// CPU cycles started so far: the number of the next cycle.
    fn now(&self) -> u64 {
        self.step_start + u64::from(self.cycle)
    }

    /// A read on the current cycle, with its side effects.
    fn read_cycle(&mut self, addr: u16) -> u8 {
        let value = match addr {
            // A `PPUDATA` read on the cycle right after another one (an
            // indexed dummy read then the real one, or a DMA repeating a
            // read) is ignored: the PPU is still busy with the first, so
            // its I/O latch comes back and nothing advances. Hardware
            // ignores it or not depending on the CPU-PPU alignment; this
            // is Mesen 2's 6-dot window, which gives accepted results in
            // blargg's `double_2007_read` and `dma_2007_read`.
            0x2000..=0x3FFF
                if addr & 7 == 7
                    && self.in_instruction
                    && self.ppudata_read.is_some_and(|c| c + 2 == self.now()) =>
            {
                self.ppu.io_latch()
            }
            0x2000..=0x3FFF => {
                self.sync_ppu(0);
                if addr & 7 == 7 && self.in_instruction {
                    self.ppudata_read = Some(self.now() - 1);
                }
                self.ppu.read_register(addr, &mut self.cartridge)
            }
            0x4016 | 0x4017 => self.read_port(addr),
            0x4015 => (self.internal_bus & 0x20) | self.apu.read_status(),
            _ => self.peek(addr),
        };
        // `$4015` is read over the internal bus only; the external bus
        // keeps its value (NESdev wiki, "APU": "the returned value
        // cannot be seen by the cartridge and so the value does not
        // affect open bus").
        if addr != 0x4015 {
            self.open_bus = value;
        }
        self.internal_bus = value;
        value
    }

    /// Marks the current cycle as a read of controller port `addr`;
    /// returns whether the previous cycle read it too.
    fn mark_port_read(&mut self, addr: u16) -> bool {
        let cycle = self.now().wrapping_sub(1);
        let last = self.port_read.replace((addr, cycle));
        last == Some((addr, cycle.wrapping_sub(1)))
    }

    /// A CPU read of controller port `addr` (`$4016` or `$4017`). Only
    /// bit 0 is driven (standard pads); bits 5-7 are open bus. The
    /// pad's clock is the port's `/OE` line, which stays low across
    /// back-to-back reads of the same port (an indexed dummy read then
    /// the real one, `LDA $4016,X` crossing a page or `SLO $4016,X`),
    /// so the pad shifts once at the end and every read of the run
    /// sees the same bit (NESdev wiki, "DMA": "controllers only see a
    /// single read for each contiguous set of reads of a joypad
    /// register", confirmed on the NES-001 and AV Famicom; the RF
    /// Famicom clocks on every read). AccuracyCoin's "Controller
    /// Clocking" counts the RF Famicom's behavior as a failure.
    fn read_port(&mut self, addr: u16) -> u8 {
        if self.mark_port_read(addr) {
            return self.open_bus;
        }
        (self.open_bus & 0xE0) | self.controllers[usize::from(addr & 1)].read()
    }

    /// The CPU's read of `addr` repeated on a halt, dummy or alignment
    /// cycle of a DMA. Every repeat reaches the PPU and `$4015`, but the
    /// controller ports see back-to-back reads as one (their clock comes
    /// from the `/OE` edge, which stays low), so only the halt cycle's
    /// read clocks them (Mesen 2's NES behavior; blargg's
    /// `dma_4016_read`).
    fn repeat_read(&mut self, addr: u16, halt: bool) {
        if halt || !matches!(addr, 0x4016 | 0x4017) {
            self.read_cycle(addr);
        } else {
            self.mark_port_read(addr);
        }
    }

    /// A DMA read of `addr` while the CPU is halted on a read of
    /// `cpu_addr`. The 2A03 selects its internal registers
    /// (`$4000-$401F`) from bits 15-5 of the CPU's address but bits 4-0
    /// of the address it drives, the DMA's during a DMA (NESdev wiki,
    /// "DMA", register conflicts). So while the CPU is not halted on
    /// `$40xx` the registers never answer and a DMA read of them sees
    /// open bus. While it is, the DMA's read also reads register
    /// `$4000 | (addr & $1F)` (AccuracyCoin's "DMC DMA Bus Conflicts"):
    /// - `$4015`: its side effects happen (the frame IRQ flag clears)
    ///   and the DMA gets its value, but a `$4015` read drives only the
    ///   internal bus, so the external read's byte stays on the bus;
    /// - `$4016`, `$4017`: the port's driven bits 0-4 replace the
    ///   external byte's, bits 5-7 stay. The port is clocked unless the
    ///   previous read was of it too (see [`NesBus::repeat_read`]); it
    ///   then keeps driving the bits on the bus.
    fn dma_read(&mut self, addr: u16, cpu_addr: u16) -> u8 {
        if cpu_addr & 0xFFE0 != 0x4000 {
            if addr & 0xFFE0 == 0x4000 {
                return self.open_bus;
            }
            return self.read_cycle(addr);
        }
        let internal = 0x4000 | (addr & 0x1F);
        let last = core::mem::replace(&mut self.dma_last_read, internal);
        match internal {
            0x4015 => {
                let status = (self.internal_bus & 0x20) | self.apu.read_status();
                if internal != addr {
                    // The external byte reaches the external bus only:
                    // the 2A03 reads `$4015` over its internal bus.
                    let internal_bus = self.internal_bus;
                    self.read_cycle(addr);
                    self.internal_bus = internal_bus;
                }
                status
            }
            0x4016 | 0x4017 => {
                self.mark_port_read(internal);
                let port = if last == internal {
                    self.open_bus & 0x1F
                } else {
                    self.controllers[usize::from(internal & 1)].read()
                };
                let bus = if internal == addr {
                    self.open_bus
                } else {
                    self.read_cycle(addr)
                };
                self.open_bus = (bus & 0xE0) | port;
                self.internal_bus = self.open_bus;
                self.open_bus
            }
            _ => self.read_cycle(addr),
        }
    }

    /// One cycle of a running DMA (Mesen 2's `NesCpu::ProcessPendingDma`
    /// loop). DMA reads need a get cycle (an even CPU cycle here, see
    /// [`OAM_DMA_CYCLES`]); OAM writes take put cycles. The DMC fetch
    /// waits for its halt and dummy cycles, which OAM DMA cycles also
    /// count as, and wins a get cycle over OAM DMA. Other cycles repeat
    /// the CPU's read.
    ///
    /// An OAM write is a `$2004` write on the external bus: like a CPU
    /// write it drives the byte onto the data bus, so the next open
    /// bus read sees it. This matters when the byte was read from an
    /// internal register (`$4015` drives only the internal bus): with
    /// the CPU halted on `$40xx`, a copy from an undriven page reads
    /// the status, then a port read takes bits 5-7 from it
    /// (AccuracyCoin's "APU Register Activation" answer key). The PPU
    /// cannot tell it from a CPU write either, so its I/O latch takes
    /// the byte (the 2A03 drives `$2004` and R/W low on put cycles:
    /// Breaks `HDL/APU/dma.v` and `dmabuf.v`).
    fn run_dma_cycle(&mut self, addr: u16) {
        let get = (self.step_start + u64::from(self.cycle)) & 1 == 0;
        let dmc_ready = self.dmc_dma && !self.dma_halt && !self.dma_dummy;
        // The cycle starts: it serves as the halt or dummy cycle. An
        // aborted DMC DMA stops, though a fetch it was ready for still
        // happens.
        if self.dmc_abort {
            self.dmc_abort = false;
            self.dmc_dma = false;
            self.dma_dummy = false;
            self.dma_halt = false;
        } else if self.dma_halt {
            self.dma_halt = false;
        } else {
            self.dma_dummy = false;
        }
        self.start_cycle();
        match self.oam_dma {
            _ if get && dmc_ready => {
                let fetch = self.apu.dmc_address();
                let value = self.dma_read(fetch, addr);
                self.apu.dmc_fill(value);
                self.dmc_abort = false;
                // A late CPU's extra reload DMA (see `CpuRevision`)
                // follows this one at once: halt, dummy, alignment and
                // read, 4 cycles.
                self.dmc_dma = self.apu.dmc_fetch_address().is_some();
                if self.dmc_dma {
                    self.dma_halt = true;
                    self.dma_dummy = true;
                }
            }
            Some(mut oam) if get || oam.count & 1 == 1 => {
                if get {
                    let src = u16::from(oam.page) << 8 | (oam.count >> 1);
                    oam.value = self.dma_read(src, addr);
                } else {
                    self.sync_ppu(WRITE_DOT);
                    self.open_bus = oam.value;
                    self.internal_bus = oam.value;
                    self.ppu
                        .write_register(0x2004, oam.value, &mut self.cartridge);
                }
                oam.count += 1;
                self.oam_dma = (oam.count < 512).then_some(oam);
            }
            _ => self.repeat_read(addr, false),
        }
    }
}

impl Bus for NesBus {
    fn read(&mut self, addr: u16) -> u8 {
        self.start_cycle();
        self.read_cycle(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.start_cycle();
        self.open_bus = value;
        self.internal_bus = value;
        match addr {
            0x0000..=0x1FFF => self.ram[usize::from(addr) & (RAM_SIZE - 1)] = value,
            0x2000..=0x3FFF => {
                self.sync_ppu(WRITE_DOT);
                self.ppu.write_register(addr, value, &mut self.cartridge);
            }
            0x4014 => {
                self.dma_page = Some(value);
                self.dma_halt = true;
            }
            0x4016 => self.out_register = value,
            0x4000..=0x4013 | 0x4015 | 0x4017 => {
                self.apu.write_register(addr, value);
            }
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
        let cycle = self.cycle.saturating_sub(1);
        self.sync_ppu_to(cycle * DOTS_PER_CPU_CYCLE + IRQ_SAMPLE_DOT);
        Some(InterruptLines {
            irq: self.cartridge.irq_pending() || self.apu.irq(),
            nmi: self.ppu.nmi_line(),
        })
    }

    /// Runs the DMA cycles before a CPU read, one per call: a pending
    /// OAM DMA (`$4014`) or DMC DMA halts the CPU on its next read, the
    /// halt cycle repeating that read, then runs until both are done.
    fn dma_cycle(&mut self, addr: u16) -> bool {
        if !self.in_instruction {
            return false;
        }
        if !self.dma_active {
            if !self.dma_halt {
                return false;
            }
            // The halt cycle.
            self.dma_active = true;
            self.dma_halt = false;
            if let Some(page) = self.dma_page.take() {
                self.oam_dma = Some(OamDma {
                    page,
                    count: 0,
                    value: 0,
                });
            }
            self.dma_last_read = addr;
            self.start_cycle();
            // A DMC DMA aborted on its halt cycle leaves just that cycle;
            // the controller ports skip its read, as the CPU's read
            // follows at once and they see both as one.
            if !(self.dmc_abort && matches!(addr, 0x4016 | 0x4017)) {
                self.repeat_read(addr, true);
            }
            if self.dmc_abort {
                self.dmc_abort = false;
                self.dmc_dma = false;
                self.dma_dummy = false;
            }
            return true;
        }
        if !self.dmc_dma && self.oam_dma.is_none() {
            self.dma_active = false;
            return false;
        }
        self.run_dma_cycle(addr);
        true
    }
}

impl NesBus {
    /// [`Snapshot::load`] for a state of layout `version`. Versions 1
    /// and 2 stored the DMC stall cycles not yet added to the CPU, always
    /// 0 between steps; their DMC fetches never waited for the CPU.
    /// `cpu_cycles` is the loaded CPU's cycle counter.
    fn load_version(
        &mut self,
        r: &mut StateReader<'_>,
        version: u16,
        cpu_cycles: u64,
    ) -> Result<(), StateError> {
        r.read_array_into(&mut self.ram)?;
        self.open_bus = r.read_u8()?;
        let dma = r.read_bool()?;
        let page = r.read_u8()?;
        self.dma_page = dma.then_some(page);
        let (dmc_dma, start_delay, ppudata_read) = if version >= 3 {
            (r.read_bool()?, r.read_u8()?, r.read_bool()?)
        } else {
            ensure(r.read_u32()? <= 16, "DMC stall")?;
            (false, 0, false)
        };
        let disable_delay = if version >= 4 { r.read_u8()? } else { 0 };
        let out_register = if version >= 5 {
            Some(r.read_u8()?)
        } else {
            None
        };
        // Before version 6 both buses were one latch.
        self.internal_bus = if version >= 6 {
            r.read_u8()?
        } else {
            self.open_bus
        };
        ensure(start_delay <= 3, "DMC start delay")?;
        ensure(disable_delay <= 3, "DMC disable delay")?;
        self.dmc_dma = dmc_dma;
        // Between steps a DMA can only be waiting for its halt cycle.
        self.dma_halt = self.dmc_dma || dma;
        self.dma_dummy = self.dmc_dma;
        self.dmc_abort = false;
        self.dma_active = false;
        self.oam_dma = None;
        self.ppu.load_version(r, version)?;
        self.apu.load(r)?;
        self.apu.set_dmc_start_delay(start_delay);
        self.apu.set_dmc_disable_delay(disable_delay);
        for pad in &mut self.controllers {
            pad.load(r)?;
        }
        // Before version 5 a `$4016` write reached the pins at once.
        self.out_register = out_register.unwrap_or(u8::from(self.controllers[0].strobe()));
        self.cartridge.load(r)?;
        self.ppu
            .load_v8(if version >= 8 { Some(r) } else { None })?;
        self.ppu
            .load_v9(if version >= 9 { Some(r) } else { None })?;
        self.ppu
            .load_v10(if version >= 10 { Some(r) } else { None })?;
        self.ppu
            .load_v11(if version >= 11 { Some(r) } else { None })?;
        self.cycle = 0;
        self.step_start = cpu_cycles;
        self.ppudata_read = ppudata_read.then(|| cpu_cycles.wrapping_sub(1));
        self.ppu_synced = 0;
        self.in_instruction = false;
        // Not saved: a step never starts with a read of a port.
        self.port_read = None;
        Ok(())
    }
}

/// Saves RAM, the bus latches, PPU, APU, controllers and the cartridge
/// (RAM and mapper). Meant to run between [`Nes::step`] calls, when no
/// DMA is running (one may be waiting to halt the CPU); the
/// per-instruction PPU catch-up counters are not saved.
impl Snapshot for NesBus {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.ram);
        w.write_u8(self.open_bus);
        w.write_bool(self.dma_page.is_some());
        w.write_u8(self.dma_page.unwrap_or(0));
        // Version 3.
        w.write_bool(self.dmc_dma);
        w.write_u8(self.apu.dmc_start_delay());
        w.write_bool(self.ppudata_read.is_some_and(|c| c + 1 == self.now()));
        // Version 4.
        w.write_u8(self.apu.dmc_disable_delay());
        // Version 5.
        w.write_u8(self.out_register);
        // Version 6.
        w.write_u8(self.internal_bus);
        self.ppu.save(w);
        self.apu.save(w);
        for pad in &self.controllers {
            pad.save(w);
        }
        self.cartridge.save(w);
        // Version 8.
        self.ppu.save_v8(w);
        // Version 9.
        self.ppu.save_v9(w);
        // Version 10.
        self.ppu.save_v10(w);
        // Version 11.
        self.ppu.save_v11(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let cpu_cycles = self.now();
        self.load_version(r, SAVE_STATE_VERSION, cpu_cycles)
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

    /// Clocks the APU up to the CPU cycle count (the reset sequence's
    /// cycles do not all access the bus).
    fn sync_apu(&mut self) {
        while self.bus.apu.cycles() < self.cpu.cycles {
            self.bus.tick_apu();
        }
    }

    /// Runs one CPU instruction (or interrupt sequence) and catches the
    /// PPU and APU up. Returns the CPU cycles taken, including the
    /// cycles DMA stole from it: an OAM DMA (`$4014`) or DMC sample
    /// fetch halts the CPU on its next read cycle, inside the
    /// instruction (see [`NesBus`]'s [`Bus::dma_cycle`]).
    pub fn step(&mut self) -> Result<u32, Error> {
        self.bus.cartridge.begin_instruction(self.cpu.cycles);
        self.bus.cycle = 0;
        self.bus.step_start = self.cpu.cycles;
        self.bus.ppu_synced = 0;
        self.bus.in_instruction = true;
        let result = self.cpu.step(&mut self.bus);
        self.bus.in_instruction = false;
        let cycles = result?;
        self.sync_apu();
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

    /// Sets the CPU revision (default [`CpuRevision::EarlyG`]). It is a
    /// hardware setting like the audio rate: [`Nes::load_state`] keeps
    /// it.
    pub fn set_cpu_revision(&mut self, revision: CpuRevision) {
        self.bus.apu.set_cpu_revision(revision);
    }

    /// The CPU revision set by [`Nes::set_cpu_revision`].
    pub fn cpu_revision(&self) -> CpuRevision {
        self.bus.apu.cpu_revision()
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
        next.bus
            .load_version(&mut r, header.version, next.cpu.cycles)?;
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
