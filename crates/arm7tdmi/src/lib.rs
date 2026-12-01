//! ARM7TDMI CPU core (ARMv4T, the CPU of the Game Boy Advance).
//!
//! This crate has no dependencies and performs no I/O, so it is `no_std`.
//! Memory and devices live behind the [`Bus`] trait; [`Cpu::step`] runs
//! one instruction (or enters one interrupt, or idles one cycle while
//! halted) and returns the number of cycles it took at zero waitstates.
//!
//! # Bus and timing model
//!
//! The six required [`Bus`] methods are plain data accesses. The CPU
//! always passes aligned addresses: `read16`/`write16` get `addr & !1`
//! and `read32`/`write32` get `addr & !3`. Misaligned loads are fixed up
//! inside the CPU (rotated words, rotated or sign-extended halfwords), as
//! on hardware.
//!
//! Five provided methods let a system see more detail; their defaults
//! make a flat-RAM bus work without them:
//!
//! - [`Bus::fetch16`] and [`Bus::fetch32`] are instruction fetches
//!   (default: `read16`/`read32`). A GBA bus uses them for BIOS read
//!   protection, open bus (the last fetched opcode) and the prefetch
//!   buffer.
//! - [`Bus::store16`] and [`Bus::store32`] are the stores of store
//!   instructions with the address as computed, possibly misaligned
//!   (default: aligned `write16`/`write32`), for memory that decodes
//!   the low address bits.
//! - [`Bus::idle`] reports internal (I) cycles, for example the extra
//!   cycle of a load or the multiplier cycles.
//!
//! Every access counts as one cycle in the value [`Cpu::step`] returns,
//! and every idle cycle as one more, so the return value is the number of
//! S + N + I cycles with no waitstates. A system that models waitstates
//! adds them itself for each access it sees; it can tell sequential from
//! non-sequential accesses by address continuity (a fetch is sequential
//! when it follows the previous fetch with no data access in between, and
//! the words of `LDM`/`STM` follow each other).
//!
//! # Pipeline
//!
//! The three-stage pipeline is modeled as on hardware: the CPU holds two
//! prefetched opcodes ([`Cpu::pipeline`]) and `R15` is the address of the
//! instruction being executed plus 8 (ARM) or 4 (Thumb). Every
//! instruction first fetches the next opcode at `R15`; an instruction that
//! writes `R15` (branches, ALU or loads into the PC, exceptions) then
//! refills the pipeline from the new address (two more fetches). So `PC`
//! reads as `+8`/`+4`, and as `+12` where hardware reads it after the
//! first cycle (`STR`/`STM` of `PC`, data processing with a register
//! specified shift).
//!
//! [`Cpu::set_pc`], [`Cpu::reset`] and [`Cpu::skip_bios`] do not need a
//! bus: they mark the pipeline empty and the next [`Cpu::step`] refills it
//! from the new `PC` first.
//!
//! # Interrupts and halt
//!
//! [`Cpu::set_irq_line`] and [`Cpu::set_fiq_line`] are level inputs,
//! sampled before each instruction and taken when `CPSR.I` (or `CPSR.F`)
//! is clear. [`Cpu::halt`] stops execution (the GBA `HALTCNT` write);
//! each halted [`Cpu::step`] idles one cycle until the IRQ or FIQ line is
//! high or the system calls [`Cpu::wake`] (the GBA wakes on `IE & IF`
//! even with `IME` clear, so `gba-core` should call `wake` then).
//!
//! # Accuracy
//!
//! Validated against SingleStepTests/ARM7TDMI (generated from
//! NanoBoyAdvance): registers of every mode, `CPSR`, `SPSR`s, the
//! pipeline and the order of every bus access. Undefined instructions
//! (including the coprocessor ones, the GBA has no coprocessor) take the
//! undefined instruction exception. References: ARM7TDMI Technical
//! Reference Manual (ARM DDI 0210), ARM Architecture Reference Manual
//! (ARMv4T), GBATEK "ARM CPU Reference".

#![no_std]

mod alu;
mod arm;
mod mul_carry;
mod thumb;

#[cfg(test)]
mod tests;

/// Memory and devices as seen by the CPU.
///
/// Addresses are always aligned to the access size (see the crate docs).
pub trait Bus {
    /// Reads one byte.
    fn read8(&mut self, addr: u32) -> u8;
    /// Reads one halfword (`addr` is halfword aligned).
    fn read16(&mut self, addr: u32) -> u16;
    /// Reads one word (`addr` is word aligned).
    fn read32(&mut self, addr: u32) -> u32;
    /// Writes one byte.
    fn write8(&mut self, addr: u32, v: u8);
    /// Writes one halfword (`addr` is halfword aligned).
    fn write16(&mut self, addr: u32, v: u16);
    /// Writes one word (`addr` is word aligned).
    fn write32(&mut self, addr: u32, v: u32);

    /// Fetches one Thumb opcode. Default: [`Bus::read16`].
    fn fetch16(&mut self, addr: u32) -> u16 {
        self.read16(addr)
    }

    /// Fetches one ARM opcode. Default: [`Bus::read32`].
    fn fetch32(&mut self, addr: u32) -> u32 {
        self.read32(addr)
    }

    /// Stores a halfword for a store instruction; `addr` is the address
    /// the instruction computed, possibly misaligned. Default:
    /// [`Bus::write16`] at `addr & !1`. A bus whose memory sees the low
    /// address bits (the GBA's 8-bit SRAM stores the byte lane they
    /// select) overrides it.
    fn store16(&mut self, addr: u32, v: u16) {
        self.write16(addr & !1, v);
    }

    /// Stores a word for a store instruction (`STR`, `STM`, `SWP`);
    /// `addr` may be misaligned. Default: [`Bus::write32`] at
    /// `addr & !3`.
    fn store32(&mut self, addr: u32, v: u32) {
        self.write32(addr & !3, v);
    }

    /// Reports `cycles` internal cycles (no bus access). Default: nothing.
    fn idle(&mut self, cycles: u32) {
        let _ = cycles;
    }
}

/// Processor modes (`CPSR` bits 0-4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Mode {
    User = 0x10,
    Fiq = 0x11,
    Irq = 0x12,
    Supervisor = 0x13,
    Abort = 0x17,
    Undefined = 0x1B,
    System = 0x1F,
}

impl Mode {
    /// Decodes `CPSR` mode bits; `None` for the reserved values.
    pub fn from_bits(bits: u32) -> Option<Mode> {
        Some(match bits & 0x1F {
            0x10 => Mode::User,
            0x11 => Mode::Fiq,
            0x12 => Mode::Irq,
            0x13 => Mode::Supervisor,
            0x17 => Mode::Abort,
            0x1B => Mode::Undefined,
            0x1F => Mode::System,
            _ => return None,
        })
    }
}

/// Exceptions, with their vector, mode and return address rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exception {
    Reset,
    Undefined,
    SoftwareInterrupt,
    PrefetchAbort,
    DataAbort,
    Irq,
    Fiq,
}

impl Exception {
    /// The exception vector address.
    pub fn vector(self) -> u32 {
        match self {
            Exception::Reset => 0x00,
            Exception::Undefined => 0x04,
            Exception::SoftwareInterrupt => 0x08,
            Exception::PrefetchAbort => 0x0C,
            Exception::DataAbort => 0x10,
            Exception::Irq => 0x18,
            Exception::Fiq => 0x1C,
        }
    }

    /// The mode the exception enters.
    pub fn mode(self) -> Mode {
        match self {
            Exception::Reset | Exception::SoftwareInterrupt => Mode::Supervisor,
            Exception::Undefined => Mode::Undefined,
            Exception::PrefetchAbort | Exception::DataAbort => Mode::Abort,
            Exception::Irq => Mode::Irq,
            Exception::Fiq => Mode::Fiq,
        }
    }
}

/// `CPSR`/`SPSR` bit masks.
pub mod psr {
    /// Negative.
    pub const N: u32 = 1 << 31;
    /// Zero.
    pub const Z: u32 = 1 << 30;
    /// Carry.
    pub const C: u32 = 1 << 29;
    /// Overflow.
    pub const V: u32 = 1 << 28;
    /// IRQ disable.
    pub const I: u32 = 1 << 7;
    /// FIQ disable.
    pub const F: u32 = 1 << 6;
    /// Thumb state.
    pub const T: u32 = 1 << 5;
    /// Mode bits.
    pub const MODE: u32 = 0x1F;
}

/// Register banks: index into the banked `R13`/`R14` and `SPSR` storage.
/// Reserved mode values use the user bank (and have no `SPSR`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bank {
    User = 0,
    Fiq = 1,
    Supervisor = 2,
    Abort = 3,
    Irq = 4,
    Undefined = 5,
}

fn bank_of(mode_bits: u32) -> Bank {
    match Mode::from_bits(mode_bits) {
        Some(Mode::Fiq) => Bank::Fiq,
        Some(Mode::Irq) => Bank::Irq,
        Some(Mode::Supervisor) => Bank::Supervisor,
        Some(Mode::Abort) => Bank::Abort,
        Some(Mode::Undefined) => Bank::Undefined,
        _ => Bank::User,
    }
}

/// The ARM7TDMI: registers, banks, pipeline and interrupt inputs.
#[derive(Clone, Debug)]
pub struct Cpu {
    /// Registers of the current mode; `r[15]` is the pipeline `PC`.
    r: [u32; 16],
    cpsr: u32,
    /// `SPSR` per [`Bank`] (index 0 is unused).
    spsr: [u32; 6],
    /// Saved `R13`, `R14` per [`Bank`]; the current bank's slot is stale.
    bank_sp_lr: [[u32; 2]; 6],
    /// Saved `R8`-`R12` of the user bank (stale while not in FIQ mode).
    usr_r8_12: [u32; 5],
    /// Saved `R8`-`R12` of the FIQ bank (stale while in FIQ mode).
    fiq_r8_12: [u32; 5],
    pipeline: [u32; 2],
    /// The pipeline is empty: the next step refills it from `r[15]`.
    flush_pending: bool,
    /// Set by an instruction that refilled the pipeline.
    flushed: bool,
    /// Set by an instruction that wrote `R15` without refilling yet.
    pc_written: bool,
    irq_line: bool,
    fiq_line: bool,
    halted: bool,
    /// Cycles of the current step.
    cycles: u32,
}

impl Default for Cpu {
    fn default() -> Self {
        Cpu::new()
    }
}

impl Cpu {
    /// A CPU in the reset state (see [`Cpu::reset`]).
    pub fn new() -> Cpu {
        let mut cpu = Cpu {
            r: [0; 16],
            cpsr: 0,
            spsr: [0; 6],
            bank_sp_lr: [[0; 2]; 6],
            usr_r8_12: [0; 5],
            fiq_r8_12: [0; 5],
            pipeline: [0; 2],
            flush_pending: true,
            flushed: false,
            pc_written: false,
            irq_line: false,
            fiq_line: false,
            halted: false,
            cycles: 0,
        };
        cpu.reset();
        cpu
    }

    /// Hardware reset: Supervisor mode, ARM state, IRQ and FIQ disabled,
    /// `PC = 0`. Other registers keep their values (they are undefined
    /// after reset on hardware).
    pub fn reset(&mut self) {
        self.set_cpsr(psr::I | psr::F | Mode::Supervisor as u32);
        self.halted = false;
        self.set_pc(0);
    }

    /// State after the GBA BIOS boot, for running a cartridge without a
    /// BIOS image: System mode, ARM state, IRQs enabled, `SP` set for
    /// User/System `0x03007F00`, IRQ `0x03007FA0` and Supervisor
    /// `0x03007FE0`, `PC = 0x08000000`, other registers zero.
    pub fn skip_bios(&mut self) {
        self.r = [0; 16];
        self.spsr = [0; 6];
        self.bank_sp_lr = [[0; 2]; 6];
        self.usr_r8_12 = [0; 5];
        self.fiq_r8_12 = [0; 5];
        self.cpsr = Mode::System as u32;
        self.r[13] = 0x0300_7F00;
        self.bank_sp_lr[Bank::Irq as usize][0] = 0x0300_7FA0;
        self.bank_sp_lr[Bank::Supervisor as usize][0] = 0x0300_7FE0;
        self.halted = false;
        self.set_pc(0x0800_0000);
    }

    /// Runs one instruction (or enters a pending interrupt, or idles one
    /// cycle while halted) and returns the cycles taken, counting each
    /// bus access and internal cycle as one (see the crate docs).
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        self.cycles = 0;
        if self.flush_pending {
            self.reload(bus);
        }
        if self.halted {
            if self.irq_line || self.fiq_line {
                self.halted = false;
            } else {
                self.idle(bus, 1);
                return self.cycles;
            }
        }
        if self.fiq_line && self.cpsr & psr::F == 0 {
            self.interrupt(bus, Exception::Fiq);
        } else if self.irq_line && self.cpsr & psr::I == 0 {
            self.interrupt(bus, Exception::Irq);
        } else if self.thumb() {
            self.flushed = false;
            self.pc_written = false;
            let op = self.pipeline[0] as u16;
            self.pipeline[0] = self.pipeline[1];
            self.pipeline[1] = u32::from(self.fetch16(bus, self.r[15]));
            self.execute_thumb(bus, op);
            if !self.flushed {
                self.r[15] = self.r[15].wrapping_add(2);
            }
        } else {
            self.flushed = false;
            self.pc_written = false;
            let op = self.pipeline[0];
            self.pipeline[0] = self.pipeline[1];
            self.pipeline[1] = self.fetch32(bus, self.r[15]);
            if self.condition(op >> 28) {
                self.execute_arm(bus, op);
            }
            if self.pc_written && !self.flushed {
                let pc = self.r[15];
                self.branch(bus, pc);
            }
            if !self.flushed {
                self.r[15] = self.r[15].wrapping_add(4);
            }
        }
        self.cycles
    }

    /// Sets the IRQ input level (the GBA's `IME && (IE & IF)`).
    pub fn set_irq_line(&mut self, level: bool) {
        self.irq_line = level;
    }

    /// Sets the FIQ input level (unused on the GBA).
    pub fn set_fiq_line(&mut self, level: bool) {
        self.fiq_line = level;
    }

    /// Stops executing until an interrupt line is high or [`Cpu::wake`].
    pub fn halt(&mut self) {
        self.halted = true;
    }

    /// Leaves the halted state.
    pub fn wake(&mut self) {
        self.halted = false;
    }

    /// Whether the CPU is halted.
    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// Enters `exception` now, between instructions, without a bus: the
    /// pipeline is refilled from the vector by the next [`Cpu::step`].
    /// The return address in `R14` follows the IRQ rule (address of the
    /// next instruction + 4), or + 8 for [`Exception::DataAbort`].
    pub fn raise(&mut self, exception: Exception) {
        let next = self.next_pc();
        let lr = match exception {
            Exception::DataAbort => next.wrapping_add(8),
            Exception::Reset => 0,
            _ => next.wrapping_add(4),
        };
        self.enter_exception(exception, lr);
        self.flush_pending = true;
        self.r[15] = exception.vector();
    }

    /// Register `n` (0-15) of the current mode. `R15` reads as the
    /// pipeline `PC` (the executing instruction + 8 or + 4).
    pub fn reg(&self, n: usize) -> u32 {
        self.r[n & 15]
    }

    /// Writes register `n` of the current mode. Writing `R15` is
    /// [`Cpu::set_pc`].
    pub fn set_reg(&mut self, n: usize, v: u32) {
        if n & 15 == 15 {
            self.set_pc(v);
        } else {
            self.r[n & 15] = v;
        }
    }

    /// Register `n` as seen from `mode` (banked registers of any mode).
    pub fn reg_in_mode(&self, mode: Mode, n: usize) -> u32 {
        let n = n & 15;
        let bank = bank_of(mode as u32);
        let cur = bank_of(self.cpsr);
        match n {
            8..=12 => {
                if (bank == Bank::Fiq) == (cur == Bank::Fiq) {
                    self.r[n]
                } else if bank == Bank::Fiq {
                    self.fiq_r8_12[n - 8]
                } else {
                    self.usr_r8_12[n - 8]
                }
            }
            13 | 14 if bank != cur => self.bank_sp_lr[bank as usize][n - 13],
            _ => self.r[n],
        }
    }

    /// Writes register `n` as seen from `mode`. `R15` is written raw
    /// (see [`Cpu::set_pc`] to also empty the pipeline).
    pub fn set_reg_in_mode(&mut self, mode: Mode, n: usize, v: u32) {
        let n = n & 15;
        let bank = bank_of(mode as u32);
        let cur = bank_of(self.cpsr);
        match n {
            8..=12 => {
                if (bank == Bank::Fiq) == (cur == Bank::Fiq) {
                    self.r[n] = v;
                } else if bank == Bank::Fiq {
                    self.fiq_r8_12[n - 8] = v;
                } else {
                    self.usr_r8_12[n - 8] = v;
                }
            }
            13 | 14 if bank != cur => self.bank_sp_lr[bank as usize][n - 13] = v,
            _ => self.r[n] = v,
        }
    }

    /// Jumps to `addr` (aligned to the current state): the pipeline is
    /// refilled by the next [`Cpu::step`].
    pub fn set_pc(&mut self, addr: u32) {
        self.r[15] = if self.thumb() { addr & !1 } else { addr & !3 };
        self.flush_pending = true;
    }

    /// Address of the next instruction to execute.
    pub fn next_pc(&self) -> u32 {
        if self.flush_pending {
            self.r[15]
        } else {
            self.r[15].wrapping_sub(if self.thumb() { 4 } else { 8 })
        }
    }

    /// `CPSR`.
    pub fn cpsr(&self) -> u32 {
        self.cpsr
    }

    /// Writes `CPSR`, switching register banks when the mode changes.
    pub fn set_cpsr(&mut self, v: u32) {
        self.switch_mode(v);
        self.cpsr = v;
    }

    /// The current mode, or `None` for a reserved mode value.
    pub fn mode(&self) -> Option<Mode> {
        Mode::from_bits(self.cpsr)
    }

    /// Whether the CPU is in Thumb state (`CPSR.T`).
    pub fn thumb(&self) -> bool {
        self.cpsr & psr::T != 0
    }

    /// `SPSR` of `mode`; `None` for User and System.
    pub fn spsr(&self, mode: Mode) -> Option<u32> {
        match bank_of(mode as u32) {
            Bank::User => None,
            b => Some(self.spsr[b as usize]),
        }
    }

    /// Writes the `SPSR` of `mode` (ignored for User and System).
    pub fn set_spsr(&mut self, mode: Mode, v: u32) {
        let b = bank_of(mode as u32);
        if b != Bank::User {
            self.spsr[b as usize] = v;
        }
    }

    /// The two prefetched opcodes: `[decoded, fetched]`, executed next
    /// in that order (Thumb opcodes in the low 16 bits).
    pub fn pipeline(&self) -> [u32; 2] {
        self.pipeline
    }

    /// Sets the pipeline contents and marks it full, so the next step
    /// executes `p[0]` with `R15` as it is (for tests and save states).
    pub fn set_pipeline(&mut self, p: [u32; 2]) {
        self.pipeline = p;
        self.flush_pending = false;
    }

    // ---- internals -------------------------------------------------------

    fn switch_mode(&mut self, new_bits: u32) {
        let old = bank_of(self.cpsr);
        let new = bank_of(new_bits);
        self.cpsr = (self.cpsr & !psr::MODE) | (new_bits & psr::MODE);
        if old == new {
            return;
        }
        if old == Bank::Fiq {
            self.fiq_r8_12.copy_from_slice(&self.r[8..13]);
            self.r[8..13].copy_from_slice(&self.usr_r8_12);
        } else if new == Bank::Fiq {
            self.usr_r8_12.copy_from_slice(&self.r[8..13]);
            self.r[8..13].copy_from_slice(&self.fiq_r8_12);
        }
        self.bank_sp_lr[old as usize] = [self.r[13], self.r[14]];
        [self.r[13], self.r[14]] = self.bank_sp_lr[new as usize];
    }

    /// `SPSR` of the current mode; modes without one read `CPSR`.
    fn current_spsr(&self) -> u32 {
        match bank_of(self.cpsr) {
            Bank::User => self.cpsr,
            b => self.spsr[b as usize],
        }
    }

    fn set_current_spsr(&mut self, v: u32) {
        let b = bank_of(self.cpsr);
        if b != Bank::User {
            self.spsr[b as usize] = v;
        }
    }

    /// Copies `SPSR` to `CPSR` (exception return).
    fn restore_cpsr(&mut self) {
        let spsr = self.current_spsr();
        self.set_cpsr(spsr);
    }

    fn enter_exception(&mut self, e: Exception, lr: u32) {
        let old = self.cpsr;
        let mut new = (old & !(psr::MODE | psr::T)) | psr::I | e.mode() as u32;
        if matches!(e, Exception::Reset | Exception::Fiq) {
            new |= psr::F;
        }
        self.set_cpsr(new);
        self.set_current_spsr(old);
        self.r[14] = lr;
    }

    /// Takes an exception from inside an instruction (after its fetch).
    fn exception(&mut self, bus: &mut impl Bus, e: Exception) {
        let lr = self.r[15].wrapping_sub(if self.thumb() { 2 } else { 4 });
        self.enter_exception(e, lr);
        self.branch(bus, e.vector());
    }

    /// IRQ/FIQ entry between instructions: one dummy fetch, then the
    /// pipeline refill at the vector.
    fn interrupt(&mut self, bus: &mut impl Bus, e: Exception) {
        if self.thumb() {
            self.fetch16(bus, self.r[15]);
        } else {
            self.fetch32(bus, self.r[15]);
        }
        let lr = self.next_pc().wrapping_add(4);
        self.enter_exception(e, lr);
        self.branch(bus, e.vector());
    }

    /// Writes `R15` and refills the pipeline in the current state.
    fn branch(&mut self, bus: &mut impl Bus, addr: u32) {
        self.r[15] = addr;
        self.reload(bus);
    }

    fn reload(&mut self, bus: &mut impl Bus) {
        if self.thumb() {
            let pc = self.r[15];
            self.pipeline[0] = u32::from(self.fetch16(bus, pc));
            self.pipeline[1] = u32::from(self.fetch16(bus, pc.wrapping_add(2)));
            self.r[15] = pc.wrapping_add(4);
        } else {
            let pc = self.r[15];
            self.pipeline[0] = self.fetch32(bus, pc);
            self.pipeline[1] = self.fetch32(bus, pc.wrapping_add(4));
            self.r[15] = pc.wrapping_add(8);
        }
        self.flush_pending = false;
        self.flushed = true;
    }

    fn condition(&self, cond: u32) -> bool {
        let f = self.cpsr;
        let n = f & psr::N != 0;
        let z = f & psr::Z != 0;
        let c = f & psr::C != 0;
        let v = f & psr::V != 0;
        match cond & 15 {
            0x0 => z,
            0x1 => !z,
            0x2 => c,
            0x3 => !c,
            0x4 => n,
            0x5 => !n,
            0x6 => v,
            0x7 => !v,
            0x8 => c && !z,
            0x9 => !c || z,
            0xA => n == v,
            0xB => n != v,
            0xC => !z && n == v,
            0xD => z || n != v,
            0xE => true,
            // 1111 is "never" on ARMv4 (reserved).
            _ => false,
        }
    }

    fn carry(&self) -> bool {
        self.cpsr & psr::C != 0
    }

    fn set_nz(&mut self, v: u32) {
        self.cpsr &= !(psr::N | psr::Z);
        self.cpsr |= v & psr::N;
        if v == 0 {
            self.cpsr |= psr::Z;
        }
    }

    fn set_c(&mut self, c: bool) {
        if c {
            self.cpsr |= psr::C;
        } else {
            self.cpsr &= !psr::C;
        }
    }

    fn set_v(&mut self, v: bool) {
        if v {
            self.cpsr |= psr::V;
        } else {
            self.cpsr &= !psr::V;
        }
    }

    // ---- counted bus accesses ---------------------------------------------

    fn fetch32(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        self.cycles += 1;
        bus.fetch32(addr & !3)
    }

    fn fetch16(&mut self, bus: &mut impl Bus, addr: u32) -> u16 {
        self.cycles += 1;
        bus.fetch16(addr & !1)
    }

    fn read8(&mut self, bus: &mut impl Bus, addr: u32) -> u8 {
        self.cycles += 1;
        bus.read8(addr)
    }

    fn read16(&mut self, bus: &mut impl Bus, addr: u32) -> u16 {
        self.cycles += 1;
        bus.read16(addr & !1)
    }

    fn read32(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        self.cycles += 1;
        bus.read32(addr & !3)
    }

    fn write8(&mut self, bus: &mut impl Bus, addr: u32, v: u8) {
        self.cycles += 1;
        bus.write8(addr, v);
    }

    fn write16(&mut self, bus: &mut impl Bus, addr: u32, v: u16) {
        self.cycles += 1;
        bus.store16(addr, v);
    }

    fn write32(&mut self, bus: &mut impl Bus, addr: u32, v: u32) {
        self.cycles += 1;
        bus.store32(addr, v);
    }

    fn idle(&mut self, bus: &mut impl Bus, n: u32) {
        self.cycles += n;
        bus.idle(n);
    }

    /// `LDR`: aligned word read rotated by the misalignment.
    fn read_word_rotated(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        self.read32(bus, addr).rotate_right((addr & 3) * 8)
    }

    /// `LDRH`: aligned halfword, rotated by 8 when misaligned.
    fn read_half_rotated(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        u32::from(self.read16(bus, addr)).rotate_right((addr & 1) * 8)
    }

    /// `LDRSH`: a misaligned address loads the sign-extended high byte
    /// of the aligned halfword (the byte at `addr`).
    fn read_half_signed(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        let v = self.read16(bus, addr);
        if addr & 1 != 0 {
            (v >> 8) as u8 as i8 as u32
        } else {
            v as i16 as u32
        }
    }

    fn read_byte_signed(&mut self, bus: &mut impl Bus, addr: u32) -> u32 {
        self.read8(bus, addr) as i8 as u32
    }

    /// Internal multiplier cycles for multiplier `rs` (1 to 4): early
    /// termination when the upper bytes are all zeros (or all ones when
    /// `signed`).
    fn multiply_cycles(rs: u32, signed: bool) -> u32 {
        let mut m = 4;
        for (i, mask) in [0xFFFF_FF00u32, 0xFFFF_0000, 0xFF00_0000]
            .iter()
            .enumerate()
        {
            let top = rs & mask;
            if top == 0 || (signed && top == *mask) {
                m = i as u32 + 1;
                break;
            }
        }
        m
    }
}
