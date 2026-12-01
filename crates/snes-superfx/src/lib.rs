//! Super FX (GSU-1/GSU-2, "Mario Chip") coprocessor of the SNES Star
//! Fox, Yoshi's Island, Doom and a few other cartridges.
//!
//! The GSU is a 16-bit RISC CPU with sixteen registers, a 512-byte code
//! cache, a one-byte ROM read buffer, a RAM write buffer and a bitmap
//! unit (`PLOT`/`RPIX`) that draws pixels into SNES character data in
//! the Game Pak RAM. This crate emulates it instruction by instruction:
//! no I/O, no dependencies except `retro-state` for save states
//! ([`Gsu`] implements `retro_state::Snapshot`), and no panics on any
//! program, register write or state.
//!
//! References: fullsnes ("SNES Cart GSU-n", all chapters), the SNESdev
//! wiki Super FX pages, and the bsnes/ares GSU core as a behavioral
//! reference for the cases the documents leave open (cache indexing,
//! pixel cache flushing, the ROM/RAM buffer delays).
//!
//! # Interface
//!
//! The cartridge side supplies the ROM and RAM through [`GsuBus`]; the
//! GSU decodes its own banks:
//!
//! | GSU bank | Memory | Offset passed to [`GsuBus`] |
//! |----------|--------|-----------------------------|
//! | `$00-$3F` | ROM, LoROM style (`$0000-$7FFF` mirrors `$8000-$FFFF`) | `(bank << 15) \| (addr & $7FFF)` |
//! | `$40-$5F` | ROM, linear | `((bank & $1F) << 16) \| addr` |
//! | `$60-$7F` | Game Pak RAM | `((bank & 1) << 16) \| addr` |
//!
//! The SNES talks to the chip through [`Gsu::read_io`] / [`Gsu::write_io`]
//! (`$3000-$34FF`, cache RAM at `$3100-$32FF`), and the caller runs it
//! with [`Gsu::run`], in master clock cycles (21.477 MHz), before each
//! access (catch-up). [`Gsu::irq_line`] is the IRQ output and
//! [`Gsu::rom_owned`] / [`Gsu::ram_owned`] tell when the SNES loses the
//! Game Pak buses (SCMR `RON`/`RAN` while `GO` is set).
//!
//! # Timing
//!
//! Costs are in master cycles. With `CLSR` = 0 (10.74 MHz) a GSU cycle
//! is 2 master cycles, with `CLSR` = 1 (21.48 MHz) it is 1. A cached
//! opcode fetch takes one GSU cycle; a ROM or RAM byte access takes 6
//! (10.74 MHz) or 5 (21.48 MHz) master cycles. Filling a cache line
//! fetches all 16 bytes. The ROM buffer (`GETB`, `GETC`) is reloaded a
//! memory access after every write to R14 and a `GETxx` waits for it;
//! RAM stores go to a write buffer that completes a memory access later
//! and the next RAM access waits for it. `FMULT`/`LMULT` take 7 (or 3
//! with `CFGR.MS0`) extra cycles, `MULT`/`UMULT` 1 (or 0). Pixel cache
//! flushes cost a memory access per bitplane byte (two when a partial
//! row is merged with RAM).
//!
//! # Not modeled
//!
//! - Bus ownership waits on the GSU side: a GSU access to ROM or RAM
//!   while the SNES owns that bus (`RON`/`RAN` clear) proceeds instead
//!   of stalling.
//! - The `IL`/`IH` SFR bits (always read 0) and the MC1 `STOP` after RAM
//!   write hang.
//! - Exact cycle counts are approximate (the documents disagree with
//!   each other); the order of events is right.

#![no_std]

mod ops;
mod plot;
mod state;

#[cfg(test)]
mod tests;

/// Status/flag register (`SFR`, `$3030-$3031`) bits.
pub mod sfr {
    /// Zero flag.
    pub const Z: u16 = 1 << 1;
    /// Carry flag (set = carry / no borrow).
    pub const CY: u16 = 1 << 2;
    /// Sign flag.
    pub const S: u16 = 1 << 3;
    /// Overflow flag.
    pub const OV: u16 = 1 << 4;
    /// The GSU is running.
    pub const GO: u16 = 1 << 5;
    /// A ROM buffer read through R14 is in progress (read only).
    pub const R: u16 = 1 << 6;
    /// `ALT1` prefix seen.
    pub const ALT1: u16 = 1 << 8;
    /// `ALT2` prefix seen.
    pub const ALT2: u16 = 1 << 9;
    /// Immediate low byte flag (not modeled, reads 0).
    pub const IL: u16 = 1 << 10;
    /// Immediate high byte flag (not modeled, reads 0).
    pub const IH: u16 = 1 << 11;
    /// `WITH` prefix seen.
    pub const B: u16 = 1 << 12;
    /// Interrupt flag: set by `STOP`, cleared by reading `$3031`.
    pub const IRQ: u16 = 1 << 15;
}

/// Screen mode register (`SCMR`, `$303A`) bits.
pub mod scmr {
    /// Color depth: 0 = 4 colors, 1 = 16, 2 = 16 (reserved), 3 = 256.
    pub const MD: u8 = 0x03;
    /// Screen height bit 0.
    pub const HT0: u8 = 0x04;
    /// The GSU owns the Game Pak RAM bus.
    pub const RAN: u8 = 0x08;
    /// The GSU owns the Game Pak ROM bus.
    pub const RON: u8 = 0x10;
    /// Screen height bit 1.
    pub const HT1: u8 = 0x20;
}

/// Plot option register (`POR`, set by `CMODE`) bits.
pub mod por {
    /// Plot color 0 too (otherwise it is transparent).
    pub const TRANSPARENT: u8 = 0x01;
    /// Dither 4/16-color plots with the high nibble of `COLR`.
    pub const DITHER: u8 = 0x02;
    /// `COLOR`/`GETC` take the high nibble of the source as low nibble.
    pub const HIGH_NIBBLE: u8 = 0x04;
    /// `COLOR`/`GETC` keep the high nibble of `COLR`.
    pub const FREEZE_HIGH: u8 = 0x08;
    /// OBJ layout regardless of the `SCMR` height.
    pub const OBJ: u8 = 0x10;
}

/// Config register (`CFGR`, `$3037`) bits.
pub mod cfgr {
    /// Fast multiplier.
    pub const MS0: u8 = 0x20;
    /// Mask the IRQ raised by `STOP`.
    pub const IRQ_MASK: u8 = 0x80;
}

/// Code cache size in bytes (32 lines of 16).
pub const CACHE_SIZE: usize = 512;
/// `VCR` value of a GSU-2.
pub const VERSION_GSU2: u8 = 4;

/// What the SNES reads from Game Pak ROM while the GSU owns it: the
/// low address nibble selects a byte, so the 65816 vectors point into
/// WRAM (`$0100`, IRQ `$010C`, NMI `$0108`, COP `$0104`).
pub const ROM_VECTORS: [u8; 16] = [
    0x00, 0x01, 0x00, 0x01, 0x04, 0x01, 0x00, 0x01, 0x00, 0x01, 0x08, 0x01, 0x00, 0x01, 0x0C, 0x01,
];

const NOP: u8 = 0x01;

/// The Game Pak memory as the GSU sees it (see the crate docs for the
/// offsets). Implementations mirror offsets past the end of their
/// memory and must not panic on any offset.
pub trait GsuBus {
    /// Reads ROM byte `offset` (`0..$20_0000`).
    fn rom_read(&mut self, offset: u32) -> u8;
    /// Reads RAM byte `offset` (`0..$2_0000`).
    fn ram_read(&mut self, offset: u32) -> u8;
    /// Writes RAM byte `offset` (`0..$2_0000`).
    fn ram_write(&mut self, offset: u32, value: u8);
}

/// A [`GsuBus`] over plain slices: offsets wrap around each slice (an
/// empty slice reads `$FF` and ignores writes).
#[derive(Debug)]
pub struct GamePak<'a> {
    pub rom: &'a [u8],
    pub ram: &'a mut [u8],
}

#[inline]
fn wrap(offset: u32, len: usize) -> usize {
    let offset = offset as usize;
    if len.is_power_of_two() {
        offset & (len - 1)
    } else {
        offset % len
    }
}

impl GsuBus for GamePak<'_> {
    #[inline]
    fn rom_read(&mut self, offset: u32) -> u8 {
        if self.rom.is_empty() {
            return 0xFF;
        }
        self.rom[wrap(offset, self.rom.len())]
    }

    #[inline]
    fn ram_read(&mut self, offset: u32) -> u8 {
        if self.ram.is_empty() {
            return 0xFF;
        }
        self.ram[wrap(offset, self.ram.len())]
    }

    #[inline]
    fn ram_write(&mut self, offset: u32, value: u8) {
        if !self.ram.is_empty() {
            let i = wrap(offset, self.ram.len());
            self.ram[i] = value;
        }
    }
}

/// One 8-pixel row of the pixel write cache.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PixelCache {
    /// `(y << 5) + (x >> 3)` of the row.
    pub(crate) offset: u16,
    /// Bit `7 - (x & 7)` set for every plotted pixel.
    pub(crate) bitpend: u8,
    /// Colors, indexed like `bitpend`.
    pub(crate) data: [u8; 8],
}

/// The GSU: registers, caches and buffers. Memory lives outside, behind
/// [`GsuBus`].
#[derive(Debug, Clone)]
pub struct Gsu {
    r: [u16; 16],
    // SFR flags.
    z: bool,
    cy: bool,
    s: bool,
    ov: bool,
    go: bool,
    irq: bool,
    alt1: bool,
    alt2: bool,
    b: bool,
    /// Source and destination register selected by `FROM`/`TO`/`WITH`.
    sreg: u8,
    dreg: u8,

    pbr: u8,
    rombr: u8,
    rambr: u8,
    cbr: u16,
    bramr: u8,
    cfgr: u8,
    scbr: u8,
    clsr: u8,
    scmr: u8,
    vcr: u8,
    colr: u8,
    por: u8,

    /// Opcode byte fetched ahead (the one after the executing opcode).
    pipeline: u8,
    /// R14 / R15 written by the executing instruction.
    r14_modified: bool,
    r15_modified: bool,
    /// Last RAM address used by a load or store (`SBK`).
    ramaddr: u16,

    /// Master cycles until the ROM buffer read completes (0 = idle).
    rom_wait: u32,
    /// ROM buffer contents.
    romdr: u8,
    /// Master cycles until the buffered RAM write completes (0 = idle).
    ram_wait: u32,
    ram_wait_addr: u16,
    ramdr: u8,

    cache: [u8; CACHE_SIZE],
    /// Bit `n` set when cache line `n` holds code.
    cache_valid: u32,
    /// Primary (`[0]`, written by `PLOT`) and secondary pixel caches.
    pixel: [PixelCache; 2],

    /// Master cycles the GSU may still run (negative: overshoot of the
    /// last instruction, paid on the next [`Gsu::run`]).
    budget: i64,
    /// Master cycles counted by the current [`Gsu::step`] (scratch).
    elapsed: u32,
}

impl Default for Gsu {
    fn default() -> Self {
        Self::new()
    }
}

impl Gsu {
    /// A powered-on GSU-2: registers clear, stopped, cache empty.
    pub fn new() -> Self {
        Gsu {
            r: [0; 16],
            z: false,
            cy: false,
            s: false,
            ov: false,
            go: false,
            irq: false,
            alt1: false,
            alt2: false,
            b: false,
            sreg: 0,
            dreg: 0,
            pbr: 0,
            rombr: 0,
            rambr: 0,
            cbr: 0,
            bramr: 0,
            cfgr: 0,
            scbr: 0,
            clsr: 0,
            scmr: 0,
            vcr: VERSION_GSU2,
            colr: 0,
            por: 0,
            pipeline: NOP,
            r14_modified: false,
            r15_modified: false,
            ramaddr: 0,
            rom_wait: 0,
            romdr: 0,
            ram_wait: 0,
            ram_wait_addr: 0,
            ramdr: 0,
            cache: [0; CACHE_SIZE],
            cache_valid: 0,
            pixel: [PixelCache::default(); 2],
            budget: 0,
            elapsed: 0,
        }
    }

    /// Reset pin: back to the power-on state (the Game Pak RAM is not
    /// part of the chip and keeps its contents).
    pub fn reset(&mut self) {
        let vcr = self.vcr;
        *self = Self::new();
        self.vcr = vcr;
    }

    // ---- State accessors -------------------------------------------------

    /// Register `R0-R15` (`n` wraps at 16).
    pub fn reg(&self, n: usize) -> u16 {
        self.r[n & 15]
    }

    /// Status/flag register ([`sfr`] bits).
    pub fn sfr(&self) -> u16 {
        (u16::from(self.z) << 1)
            | (u16::from(self.cy) << 2)
            | (u16::from(self.s) << 3)
            | (u16::from(self.ov) << 4)
            | (u16::from(self.go) << 5)
            | (u16::from(self.rom_wait != 0) << 6)
            | (u16::from(self.alt1) << 8)
            | (u16::from(self.alt2) << 9)
            | (u16::from(self.b) << 12)
            | (u16::from(self.irq) << 15)
    }

    fn set_sfr(&mut self, v: u16) {
        self.z = v & sfr::Z != 0;
        self.cy = v & sfr::CY != 0;
        self.s = v & sfr::S != 0;
        self.ov = v & sfr::OV != 0;
        self.go = v & sfr::GO != 0;
        self.alt1 = v & sfr::ALT1 != 0;
        self.alt2 = v & sfr::ALT2 != 0;
        self.b = v & sfr::B != 0;
        self.irq = v & sfr::IRQ != 0;
    }

    /// Program bank register.
    pub fn pbr(&self) -> u8 {
        self.pbr
    }

    /// ROM bank register (`GETxx`).
    pub fn rombr(&self) -> u8 {
        self.rombr
    }

    /// RAM bank register (loads and stores).
    pub fn rambr(&self) -> u8 {
        self.rambr
    }

    /// Cache base register.
    pub fn cbr(&self) -> u16 {
        self.cbr
    }

    /// Screen base register (character data at `SCBR * $400` in RAM).
    pub fn scbr(&self) -> u8 {
        self.scbr
    }

    /// Screen mode register ([`scmr`] bits).
    pub fn scmr(&self) -> u8 {
        self.scmr
    }

    /// Config register ([`cfgr`] bits).
    pub fn cfgr(&self) -> u8 {
        self.cfgr
    }

    /// Clock select: `true` for 21.48 MHz, `false` for 10.74 MHz.
    pub fn fast_clock(&self) -> bool {
        self.clsr & 1 != 0
    }

    /// Color register (`COLOR`, `GETC`).
    pub fn colr(&self) -> u8 {
        self.colr
    }

    /// Plot option register ([`por`] bits, set by `CMODE`).
    pub fn por(&self) -> u8 {
        self.por
    }

    /// The code cache RAM, indexed by GSU address `& $1FF`.
    pub fn cache(&self) -> &[u8; CACHE_SIZE] {
        &self.cache
    }

    /// `GO`: the GSU is running.
    pub fn running(&self) -> bool {
        self.go
    }

    /// IRQ output: `STOP` set the `IRQ` flag (with `CFGR` bit 7 clear)
    /// and the SNES has not read `$3031` since.
    pub fn irq_line(&self) -> bool {
        self.irq
    }

    /// The GSU owns the Game Pak ROM bus: SNES ROM reads return
    /// [`ROM_VECTORS`].
    pub fn rom_owned(&self) -> bool {
        self.go && self.scmr & scmr::RON != 0
    }

    /// The GSU owns the Game Pak RAM bus: SNES RAM reads are open bus
    /// and writes are dropped.
    pub fn ram_owned(&self) -> bool {
        self.go && self.scmr & scmr::RAN != 0
    }

    /// Master cycles of one GSU clock cycle.
    #[inline]
    fn cycle_cost(&self) -> u32 {
        if self.clsr & 1 != 0 { 1 } else { 2 }
    }

    /// Master cycles of one ROM or RAM byte access.
    #[inline]
    fn mem_cost(&self) -> u32 {
        if self.clsr & 1 != 0 { 5 } else { 6 }
    }

    // ---- SNES side: $3000-$34FF -----------------------------------------

    /// Register number (`$00-$3F`) an I/O address selects, or `None` for
    /// the cache window `$3100-$32FF`. Follows the GSU-2 mirroring:
    /// `$3040-$30FF` and `$3300-$34FF` repeat `$3000-$303F`, and
    /// `$3020-$302F` repeats `$3030-$303F`.
    fn io_reg(addr: u16) -> Option<u8> {
        let off = addr.wrapping_sub(0x3000) & 0x0FFF;
        if (0x100..0x300).contains(&off) {
            return None;
        }
        let reg = (off & 0x3F) as u8;
        Some(if (0x20..0x30).contains(&reg) {
            reg | 0x10
        } else {
            reg
        })
    }

    /// SNES read of `$3000-$34FF` (bank `$00-$3F`/`$80-$BF`). Reading
    /// `$3031` clears the `IRQ` flag. Write-only and unused registers
    /// read `$00`.
    pub fn read_io(&mut self, addr: u16) -> u8 {
        let v = self.peek_io(addr);
        if Self::io_reg(addr) == Some(0x31) {
            self.irq = false;
        }
        v
    }

    /// Like [`Gsu::read_io`] without side effects.
    pub fn peek_io(&self, addr: u16) -> u8 {
        let Some(reg) = Self::io_reg(addr) else {
            let off = usize::from(addr.wrapping_sub(0x3100)) & (CACHE_SIZE - 1);
            return self.cache[off];
        };
        match reg {
            0x00..=0x1F => {
                let r = self.r[usize::from(reg >> 1)];
                if reg & 1 == 0 {
                    r as u8
                } else {
                    (r >> 8) as u8
                }
            }
            0x30 => self.sfr() as u8,
            0x31 => (self.sfr() >> 8) as u8,
            0x34 => self.pbr,
            0x36 => self.rombr,
            0x3B => self.vcr,
            0x3C => self.rambr,
            0x3E => self.cbr as u8,
            0x3F => (self.cbr >> 8) as u8,
            _ => 0,
        }
    }

    /// SNES write of `$3000-$34FF`. Writing `$301F` (R15 high) sets `GO`
    /// and starts the GSU at R15; clearing `GO` through `$3030` aborts
    /// it, sets `CBR` to 0 and empties the code cache.
    pub fn write_io(&mut self, addr: u16, value: u8) {
        let Some(reg) = Self::io_reg(addr) else {
            let i = usize::from(addr.wrapping_sub(0x3100)) & (CACHE_SIZE - 1);
            self.cache[i] = value;
            // Writing the last byte of a line marks it as loaded.
            if i & 15 == 15 {
                self.cache_valid |= 1 << (i >> 4);
            }
            return;
        };
        match reg {
            0x00..=0x1F => {
                let n = usize::from(reg >> 1);
                self.r[n] = if reg & 1 == 0 {
                    (self.r[n] & 0xFF00) | u16::from(value)
                } else {
                    (self.r[n] & 0x00FF) | (u16::from(value) << 8)
                };
                if n == 14 {
                    self.start_rom_read();
                }
                if reg == 0x1F {
                    self.go = true;
                }
            }
            0x30 => {
                let was_running = self.go;
                self.set_sfr((self.sfr() & 0xFF00) | u16::from(value));
                if was_running && !self.go {
                    self.abort();
                }
            }
            0x31 => self.set_sfr((self.sfr() & 0x00FF) | (u16::from(value) << 8)),
            0x33 => self.bramr = value & 1,
            0x34 => {
                self.pbr = value & 0x7F;
                self.cache_valid = 0;
            }
            0x37 => self.cfgr = value,
            0x38 => self.scbr = value,
            0x39 => self.clsr = value & 1,
            0x3A => self.scmr = value,
            _ => {}
        }
    }

    /// The SNES cleared `GO`: `CBR` = 0, cache empty, and the next start
    /// begins with an empty pipeline.
    fn abort(&mut self) {
        self.cbr = 0;
        self.cache_valid = 0;
        self.pipeline = NOP;
    }

    // ---- Execution -------------------------------------------------------

    /// Runs the GSU for `cycles` master cycles (catch-up). A stopped GSU
    /// only completes its pending ROM/RAM buffer accesses. An instruction
    /// that overshoots is paid for on the next call.
    pub fn run<M: GsuBus>(&mut self, mem: &mut M, cycles: u64) {
        if self.go {
            let add = i64::try_from(cycles).unwrap_or(i64::MAX);
            self.budget = self.budget.saturating_add(add);
            while self.budget > 0 && self.go {
                let spent = self.step(mem);
                self.budget -= i64::from(spent);
            }
        }
        if !self.go {
            self.sync_rom_buffer(mem);
            self.sync_ram_buffer(mem);
            self.budget = 0;
        }
    }

    /// Executes the opcode byte in the pipeline (a prefix counts as one)
    /// and fetches the next one, whether or not `GO` is set. Returns the
    /// master cycles it took.
    pub fn step<M: GsuBus>(&mut self, mem: &mut M) -> u32 {
        self.elapsed = 0;
        let op = self.pipeline;
        self.pipeline = self.fetch(mem, self.r[15]);
        self.r15_modified = false;
        self.execute(mem, op);
        if self.r14_modified {
            self.r14_modified = false;
            self.start_rom_read();
        }
        if self.r15_modified {
            self.r15_modified = false;
        } else {
            self.r[15] = self.r[15].wrapping_add(1);
        }
        self.elapsed
    }

    /// Fetches the opcode byte at `PBR:addr`, through the code cache when
    /// `addr` is within 512 bytes of `CBR`.
    #[inline]
    fn fetch<M: GsuBus>(&mut self, mem: &mut M, addr: u16) -> u8 {
        if addr.wrapping_sub(self.cbr) < CACHE_SIZE as u16 {
            let i = usize::from(addr) & (CACHE_SIZE - 1);
            let line = i >> 4;
            if self.cache_valid & (1 << line) == 0 {
                let base = addr & 0xFFF0;
                let cost = self.mem_cost();
                for k in 0..16u16 {
                    self.tick(mem, cost);
                    let v = self.read_bus(mem, self.pbr, base.wrapping_add(k));
                    self.cache[(i & !15) + usize::from(k)] = v;
                }
                self.cache_valid |= 1 << line;
            } else {
                self.tick(mem, self.cycle_cost());
            }
            return self.cache[i];
        }
        if self.pbr < 0x60 {
            self.sync_rom_buffer(mem);
        } else {
            self.sync_ram_buffer(mem);
        }
        self.tick(mem, self.mem_cost());
        self.read_bus(mem, self.pbr, addr)
    }

    /// Reads `bank:addr` on the GSU side (ROM or RAM by bank).
    #[inline]
    fn read_bus<M: GsuBus>(&self, mem: &mut M, bank: u8, addr: u16) -> u8 {
        let bank = u32::from(bank & 0x7F);
        let addr = u32::from(addr);
        match bank {
            0x00..=0x3F => mem.rom_read((bank << 15) | (addr & 0x7FFF)),
            0x40..=0x5F => mem.rom_read(((bank & 0x1F) << 16) | addr),
            _ => mem.ram_read(((bank & 1) << 16) | addr),
        }
    }

    /// Lets `n` master cycles pass: counts them for [`Gsu::step`] and
    /// completes the ROM/RAM buffer accesses that come due.
    #[inline]
    fn tick<M: GsuBus>(&mut self, mem: &mut M, n: u32) {
        self.elapsed = self.elapsed.wrapping_add(n);
        if self.rom_wait != 0 {
            if self.rom_wait <= n {
                self.rom_wait = 0;
                self.romdr = self.read_bus(mem, self.rombr, self.r[14]);
            } else {
                self.rom_wait -= n;
            }
        }
        if self.ram_wait != 0 {
            if self.ram_wait <= n {
                self.ram_wait = 0;
                let off = self.ram_offset(self.ram_wait_addr);
                mem.ram_write(off, self.ramdr);
            } else {
                self.ram_wait -= n;
            }
        }
    }

    /// RAM offset of `addr` in the bank `RAMBR` selects.
    #[inline]
    fn ram_offset(&self, addr: u16) -> u32 {
        (u32::from(self.rambr & 1) << 16) | u32::from(addr)
    }

    /// Starts reloading the ROM buffer from `ROMBR:R14`.
    fn start_rom_read(&mut self) {
        self.rom_wait = self.mem_cost();
    }

    /// Waits for the ROM buffer.
    fn sync_rom_buffer<M: GsuBus>(&mut self, mem: &mut M) {
        if self.rom_wait != 0 {
            self.tick(mem, self.rom_wait);
        }
    }

    /// Waits for the RAM write buffer.
    fn sync_ram_buffer<M: GsuBus>(&mut self, mem: &mut M) {
        if self.ram_wait != 0 {
            self.tick(mem, self.ram_wait);
        }
    }

    /// `GETxx`: the ROM buffer, after waiting for it.
    fn read_rom_buffer<M: GsuBus>(&mut self, mem: &mut M) -> u8 {
        self.sync_rom_buffer(mem);
        self.romdr
    }

    /// Data read of RAM byte `RAMBR:addr`.
    fn read_ram<M: GsuBus>(&mut self, mem: &mut M, addr: u16) -> u8 {
        self.sync_ram_buffer(mem);
        self.tick(mem, self.mem_cost());
        mem.ram_read(self.ram_offset(addr))
    }

    /// Data write of RAM byte `RAMBR:addr` through the write buffer.
    fn write_ram<M: GsuBus>(&mut self, mem: &mut M, addr: u16, value: u8) {
        self.sync_ram_buffer(mem);
        self.ram_wait = self.mem_cost();
        self.ram_wait_addr = addr;
        self.ramdr = value;
    }
}
