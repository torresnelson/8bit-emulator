//! NMOS 6502 CPU core.
//!
//! This crate has no dependencies and performs no I/O, so it is `no_std`.
//! Memory and devices live behind the [`Bus`] trait; [`Cpu::step`] runs one
//! instruction (or services one pending interrupt) and returns the number
//! of CPU cycles it took.
//!
//! Scope:
//!
//! - all 151 official opcodes;
//! - the stable unofficial opcodes exercised by nestest: `LAX`, `SAX`,
//!   `DCP`, `ISB`, `SLO`, `RLA`, `SRE`, `RRA`, the unofficial `NOP`s and
//!   `SBC #imm` at `$EB` (see [`decode`] for what is left out);
//! - decimal mode, which can be disabled with [`Config::RP2A03`] for the
//!   NES CPU (the D flag is still stored, but `ADC`/`SBC` stay binary);
//! - cycle counts per instruction, including page-cross and branch
//!   penalties. Bus accesses are not cycle-timed and most dummy reads are
//!   not performed; read-modify-write instructions do perform the dummy
//!   write of the unmodified value.
//!
//! References: the NESdev wiki ("CPU", "Status flags", "CPU unofficial
//! opcodes"), 6502.org's opcode tables and Bruce Clark's decimal mode
//! tutorial.

#![no_std]

mod opcodes;

#[cfg(test)]
mod tests;

use core::fmt;

pub use opcodes::{Instr, Mode, Op, decode};

/// Address of the NMI vector.
pub const NMI_VECTOR: u16 = 0xFFFA;
/// Address of the reset vector.
pub const RESET_VECTOR: u16 = 0xFFFC;
/// Address of the IRQ/BRK vector.
pub const IRQ_VECTOR: u16 = 0xFFFE;
/// Cycles taken by reset, NMI and IRQ sequences.
pub const INTERRUPT_CYCLES: u32 = 7;

/// Bit masks for the status register `P`.
pub mod flags {
    /// Carry.
    pub const CARRY: u8 = 0x01;
    /// Zero.
    pub const ZERO: u8 = 0x02;
    /// Interrupt disable.
    pub const INTERRUPT: u8 = 0x04;
    /// Decimal mode.
    pub const DECIMAL: u8 = 0x08;
    /// Break. Not a real flag: only set in copies pushed by `BRK`/`PHP`.
    pub const BREAK: u8 = 0x10;
    /// Unused bit 5. Always reads as 1.
    pub const UNUSED: u8 = 0x20;
    /// Overflow.
    pub const OVERFLOW: u8 = 0x40;
    /// Negative.
    pub const NEGATIVE: u8 = 0x80;
}

use flags::*;

/// Memory and devices as seen by the CPU.
///
/// `read` takes `&mut self` because reads can have side effects (I/O
/// registers, open bus latches, mapper state).
pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, value: u8);
}

/// Errors reported by the CPU. The core never panics on bad program data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The opcode at `addr` is a `JAM` or an unofficial opcode this core
    /// does not implement. `pc` is left pointing at the opcode.
    IllegalOpcode { opcode: u8, addr: u16 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::IllegalOpcode { opcode, addr } => {
                write!(f, "unsupported opcode {opcode:02X} at {addr:04X}")
            }
        }
    }
}

impl core::error::Error for Error {}

/// CPU variant options.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    /// When `true`, `ADC`/`SBC` honor the D flag (NMOS BCD behavior).
    pub decimal_mode: bool,
}

impl Config {
    /// Stock NMOS 6502 with working decimal mode.
    pub const NMOS: Config = Config { decimal_mode: true };
    /// Ricoh 2A03/2A07 (NES): BCD circuitry disabled.
    pub const RP2A03: Config = Config {
        decimal_mode: false,
    };
}

impl Default for Config {
    fn default() -> Self {
        Config::NMOS
    }
}

/// Snapshot of the programmer-visible registers and the cycle counter,
/// for tracing (for example nestest-style log lines) and comparisons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Registers {
    pub pc: u16,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub p: u8,
    pub sp: u8,
    pub cycles: u64,
}

/// NMOS 6502 state.
///
/// Fields are public so debuggers, tests and trace formatters can inspect
/// and poke the state directly. `p` keeps `UNUSED` set and `BREAK` clear;
/// the break bit only exists on pushed copies.
#[derive(Debug, Clone)]
pub struct Cpu {
    pub pc: u16,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    /// Stack pointer; the stack lives at `$0100 | sp`.
    pub sp: u8,
    /// Status register.
    pub p: u8,
    /// Total cycles executed since construction.
    pub cycles: u64,
    pub config: Config,
    nmi_pending: bool,
    irq_line: bool,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    /// NMOS 6502 with decimal mode, in its power-on state. Call
    /// [`Cpu::reset`] before running to load the reset vector.
    pub fn new() -> Self {
        Self::with_config(Config::NMOS)
    }

    /// Power-on state for the given variant: registers cleared, `SP = $00`
    /// (reset then brings it to `$FD`), `P = $24`.
    pub fn with_config(config: Config) -> Self {
        Cpu {
            pc: 0,
            a: 0,
            x: 0,
            y: 0,
            sp: 0,
            p: UNUSED | INTERRUPT,
            cycles: 0,
            config,
            nmi_pending: false,
            irq_line: false,
        }
    }

    /// Reset sequence: `SP` decremented by 3 without writing (so `$FD` after
    /// power-on), I set, `PC` loaded from `$FFFC`, 7 cycles.
    pub fn reset(&mut self, bus: &mut impl Bus) {
        self.sp = self.sp.wrapping_sub(3);
        self.p |= INTERRUPT | UNUSED;
        self.p &= !BREAK;
        self.pc = self.read16(bus, RESET_VECTOR);
        self.nmi_pending = false;
        self.cycles += u64::from(INTERRUPT_CYCLES);
    }

    /// Registers and cycle counter, before the next instruction runs.
    pub fn registers(&self) -> Registers {
        Registers {
            pc: self.pc,
            a: self.a,
            x: self.x,
            y: self.y,
            p: self.p,
            sp: self.sp,
            cycles: self.cycles,
        }
    }

    /// Latches an NMI (edge triggered). It is serviced at the start of the
    /// next [`Cpu::step`].
    pub fn trigger_nmi(&mut self) {
        self.nmi_pending = true;
    }

    /// Sets the level of the IRQ line. While it is asserted and I is clear,
    /// each [`Cpu::step`] services an IRQ instead of an instruction.
    pub fn set_irq(&mut self, asserted: bool) {
        self.irq_line = asserted;
    }

    /// Returns whether the given status flag mask is set.
    pub fn flag(&self, mask: u8) -> bool {
        self.p & mask != 0
    }

    /// Sets or clears the given status flag mask.
    pub fn set_flag(&mut self, mask: u8, on: bool) {
        if on {
            self.p |= mask;
        } else {
            self.p &= !mask;
        }
    }

    /// Runs one instruction, or services a pending NMI (priority) or IRQ,
    /// and returns the cycles taken.
    pub fn step(&mut self, bus: &mut impl Bus) -> Result<u32, Error> {
        if self.nmi_pending {
            self.nmi_pending = false;
            return Ok(self.hardware_interrupt(bus, NMI_VECTOR));
        }
        if self.irq_line && !self.flag(INTERRUPT) {
            return Ok(self.hardware_interrupt(bus, IRQ_VECTOR));
        }

        let addr = self.pc;
        let opcode = bus.read(addr);
        let Some(instr) = decode(opcode) else {
            return Err(Error::IllegalOpcode { opcode, addr });
        };
        self.pc = addr.wrapping_add(1);
        let (operand, crossed) = self.resolve(bus, instr.mode);
        let mut cycles = u32::from(instr.cycles);
        if crossed && instr.op.page_cross_penalty() {
            cycles += 1;
        }
        cycles += self.execute(bus, instr, operand, crossed);
        self.cycles += u64::from(cycles);
        Ok(cycles)
    }

    // ---- Helpers ----

    fn read16(&mut self, bus: &mut impl Bus, addr: u16) -> u16 {
        let lo = bus.read(addr);
        let hi = bus.read(addr.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }

    /// Reads a little-endian pointer from the zero page; the high byte
    /// wraps from `$FF` to `$00`.
    fn read16_zp(&mut self, bus: &mut impl Bus, ptr: u8) -> u16 {
        let lo = bus.read(u16::from(ptr));
        let hi = bus.read(u16::from(ptr.wrapping_add(1)));
        u16::from_le_bytes([lo, hi])
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let value = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.fetch(bus);
        let hi = self.fetch(bus);
        u16::from_le_bytes([lo, hi])
    }

    fn push(&mut self, bus: &mut impl Bus, value: u8) {
        bus.write(0x0100 | u16::from(self.sp), value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | u16::from(self.sp))
    }

    fn push16(&mut self, bus: &mut impl Bus, value: u16) {
        let [lo, hi] = value.to_le_bytes();
        self.push(bus, hi);
        self.push(bus, lo);
    }

    fn pull16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.pull(bus);
        let hi = self.pull(bus);
        u16::from_le_bytes([lo, hi])
    }

    /// Restores `P` from a pulled byte: B and bit 5 are not real flags.
    fn set_p_from_stack(&mut self, value: u8) {
        self.p = (value & !BREAK) | UNUSED;
    }

    fn set_zn(&mut self, value: u8) {
        self.set_flag(ZERO, value == 0);
        self.set_flag(NEGATIVE, value & 0x80 != 0);
    }

    /// Pushes `PC` and `P` and jumps through `vector`. `brk` selects the
    /// B bit in the pushed copy of `P`.
    fn enter_interrupt(&mut self, bus: &mut impl Bus, vector: u16, brk: bool) {
        self.push16(bus, self.pc);
        let pushed = if brk { self.p | BREAK } else { self.p & !BREAK };
        self.push(bus, pushed | UNUSED);
        self.p |= INTERRUPT;
        self.pc = self.read16(bus, vector);
    }

    fn hardware_interrupt(&mut self, bus: &mut impl Bus, vector: u16) -> u32 {
        self.enter_interrupt(bus, vector, false);
        self.cycles += u64::from(INTERRUPT_CYCLES);
        INTERRUPT_CYCLES
    }

    /// Fetches the operand and returns the effective address (for
    /// `Immediate`, the address of the operand byte; for `Relative`, the
    /// branch target) and whether indexing or branching crossed a page.
    fn resolve(&mut self, bus: &mut impl Bus, mode: Mode) -> (u16, bool) {
        match mode {
            Mode::Implied | Mode::Accumulator => (0, false),
            Mode::Immediate => {
                let addr = self.pc;
                self.pc = self.pc.wrapping_add(1);
                (addr, false)
            }
            Mode::ZeroPage => (u16::from(self.fetch(bus)), false),
            Mode::ZeroPageX => (u16::from(self.fetch(bus).wrapping_add(self.x)), false),
            Mode::ZeroPageY => (u16::from(self.fetch(bus).wrapping_add(self.y)), false),
            Mode::Absolute => (self.fetch16(bus), false),
            Mode::AbsoluteX => {
                let base = self.fetch16(bus);
                indexed(base, self.x)
            }
            Mode::AbsoluteY => {
                let base = self.fetch16(bus);
                indexed(base, self.y)
            }
            Mode::Indirect => {
                let ptr = self.fetch16(bus);
                // Hardware bug: the high byte is fetched without carrying
                // into the pointer's high byte, so JMP ($10FF) reads $10FF
                // and $1000.
                let lo = bus.read(ptr);
                let hi = bus.read((ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF));
                (u16::from_le_bytes([lo, hi]), false)
            }
            Mode::IndirectX => {
                let ptr = self.fetch(bus).wrapping_add(self.x);
                (self.read16_zp(bus, ptr), false)
            }
            Mode::IndirectY => {
                let ptr = self.fetch(bus);
                let base = self.read16_zp(bus, ptr);
                indexed(base, self.y)
            }
            Mode::Relative => {
                let offset = self.fetch(bus) as i8;
                let target = self.pc.wrapping_add_signed(i16::from(offset));
                (target, (target ^ self.pc) & 0xFF00 != 0)
            }
        }
    }

    /// Executes a decoded instruction. Returns extra cycles beyond the base
    /// count and the read page-cross penalty (only branches have any).
    fn execute(&mut self, bus: &mut impl Bus, instr: Instr, addr: u16, crossed: bool) -> u32 {
        let mode = instr.mode;
        match instr.op {
            // Loads and stores.
            Op::Lda => {
                self.a = bus.read(addr);
                self.set_zn(self.a);
            }
            Op::Ldx => {
                self.x = bus.read(addr);
                self.set_zn(self.x);
            }
            Op::Ldy => {
                self.y = bus.read(addr);
                self.set_zn(self.y);
            }
            Op::Lax => {
                let value = bus.read(addr);
                self.a = value;
                self.x = value;
                self.set_zn(value);
            }
            Op::Sta => bus.write(addr, self.a),
            Op::Stx => bus.write(addr, self.x),
            Op::Sty => bus.write(addr, self.y),
            Op::Sax => bus.write(addr, self.a & self.x),

            // Transfers.
            Op::Tax => {
                self.x = self.a;
                self.set_zn(self.x);
            }
            Op::Tay => {
                self.y = self.a;
                self.set_zn(self.y);
            }
            Op::Txa => {
                self.a = self.x;
                self.set_zn(self.a);
            }
            Op::Tya => {
                self.a = self.y;
                self.set_zn(self.a);
            }
            Op::Tsx => {
                self.x = self.sp;
                self.set_zn(self.x);
            }
            Op::Txs => self.sp = self.x,

            // Stack.
            Op::Pha => self.push(bus, self.a),
            Op::Php => self.push(bus, self.p | BREAK | UNUSED),
            Op::Pla => {
                self.a = self.pull(bus);
                self.set_zn(self.a);
            }
            Op::Plp => {
                let value = self.pull(bus);
                self.set_p_from_stack(value);
            }

            // Logic and arithmetic.
            Op::And => {
                self.a &= bus.read(addr);
                self.set_zn(self.a);
            }
            Op::Ora => {
                self.a |= bus.read(addr);
                self.set_zn(self.a);
            }
            Op::Eor => {
                self.a ^= bus.read(addr);
                self.set_zn(self.a);
            }
            Op::Bit => {
                let value = bus.read(addr);
                self.set_flag(ZERO, self.a & value == 0);
                self.set_flag(OVERFLOW, value & 0x40 != 0);
                self.set_flag(NEGATIVE, value & 0x80 != 0);
            }
            Op::Adc => {
                let value = bus.read(addr);
                self.adc(value);
            }
            Op::Sbc => {
                let value = bus.read(addr);
                self.sbc(value);
            }
            Op::Cmp => {
                let value = bus.read(addr);
                self.compare(self.a, value);
            }
            Op::Cpx => {
                let value = bus.read(addr);
                self.compare(self.x, value);
            }
            Op::Cpy => {
                let value = bus.read(addr);
                self.compare(self.y, value);
            }

            // Increments and decrements.
            Op::Inc => {
                let value = self.rmw(bus, addr, |_, v| v.wrapping_add(1));
                self.set_zn(value);
            }
            Op::Dec => {
                let value = self.rmw(bus, addr, |_, v| v.wrapping_sub(1));
                self.set_zn(value);
            }
            Op::Inx => {
                self.x = self.x.wrapping_add(1);
                self.set_zn(self.x);
            }
            Op::Iny => {
                self.y = self.y.wrapping_add(1);
                self.set_zn(self.y);
            }
            Op::Dex => {
                self.x = self.x.wrapping_sub(1);
                self.set_zn(self.x);
            }
            Op::Dey => {
                self.y = self.y.wrapping_sub(1);
                self.set_zn(self.y);
            }

            // Shifts and rotates.
            Op::Asl => self.shift(bus, mode, addr, Cpu::asl),
            Op::Lsr => self.shift(bus, mode, addr, Cpu::lsr),
            Op::Rol => self.shift(bus, mode, addr, Cpu::rol),
            Op::Ror => self.shift(bus, mode, addr, Cpu::ror),

            // Unofficial read-modify-write combos.
            Op::Dcp => {
                let value = self.rmw(bus, addr, |_, v| v.wrapping_sub(1));
                self.compare(self.a, value);
            }
            Op::Isb => {
                let value = self.rmw(bus, addr, |_, v| v.wrapping_add(1));
                self.sbc(value);
            }
            Op::Slo => {
                let value = self.rmw(bus, addr, Cpu::asl);
                self.a |= value;
                self.set_zn(self.a);
            }
            Op::Rla => {
                let value = self.rmw(bus, addr, Cpu::rol);
                self.a &= value;
                self.set_zn(self.a);
            }
            Op::Sre => {
                let value = self.rmw(bus, addr, Cpu::lsr);
                self.a ^= value;
                self.set_zn(self.a);
            }
            Op::Rra => {
                let value = self.rmw(bus, addr, Cpu::ror);
                self.adc(value);
            }

            // Jumps and calls.
            Op::Jmp => self.pc = addr,
            Op::Jsr => {
                // Pushes the address of the last byte of the JSR.
                self.push16(bus, self.pc.wrapping_sub(1));
                self.pc = addr;
            }
            Op::Rts => self.pc = self.pull16(bus).wrapping_add(1),
            Op::Rti => {
                let value = self.pull(bus);
                self.set_p_from_stack(value);
                self.pc = self.pull16(bus);
            }
            Op::Brk => {
                // BRK has a padding byte: the pushed return address is the
                // opcode address + 2.
                self.pc = self.pc.wrapping_add(1);
                self.enter_interrupt(bus, IRQ_VECTOR, true);
            }

            // Branches.
            Op::Bcc => return self.branch(!self.flag(CARRY), addr, crossed),
            Op::Bcs => return self.branch(self.flag(CARRY), addr, crossed),
            Op::Bne => return self.branch(!self.flag(ZERO), addr, crossed),
            Op::Beq => return self.branch(self.flag(ZERO), addr, crossed),
            Op::Bpl => return self.branch(!self.flag(NEGATIVE), addr, crossed),
            Op::Bmi => return self.branch(self.flag(NEGATIVE), addr, crossed),
            Op::Bvc => return self.branch(!self.flag(OVERFLOW), addr, crossed),
            Op::Bvs => return self.branch(self.flag(OVERFLOW), addr, crossed),

            // Flags.
            Op::Clc => self.set_flag(CARRY, false),
            Op::Sec => self.set_flag(CARRY, true),
            Op::Cli => self.set_flag(INTERRUPT, false),
            Op::Sei => self.set_flag(INTERRUPT, true),
            Op::Cld => self.set_flag(DECIMAL, false),
            Op::Sed => self.set_flag(DECIMAL, true),
            Op::Clv => self.set_flag(OVERFLOW, false),

            Op::Nop => {
                // Unofficial NOPs with an operand still read it.
                if mode != Mode::Implied {
                    bus.read(addr);
                }
            }
        }
        0
    }

    /// Taken branches cost one extra cycle, two when crossing a page.
    fn branch(&mut self, taken: bool, target: u16, crossed: bool) -> u32 {
        if !taken {
            return 0;
        }
        self.pc = target;
        if crossed { 2 } else { 1 }
    }

    /// Read-modify-write on memory, including the dummy write of the
    /// unmodified value that NMOS parts perform. Returns the new value.
    fn rmw(&mut self, bus: &mut impl Bus, addr: u16, f: impl FnOnce(&mut Self, u8) -> u8) -> u8 {
        let old = bus.read(addr);
        bus.write(addr, old);
        let new = f(self, old);
        bus.write(addr, new);
        new
    }

    /// Shift or rotate the accumulator or memory, setting N and Z.
    fn shift(&mut self, bus: &mut impl Bus, mode: Mode, addr: u16, f: fn(&mut Self, u8) -> u8) {
        let result = if mode == Mode::Accumulator {
            let a = self.a;
            self.a = f(self, a);
            self.a
        } else {
            self.rmw(bus, addr, f)
        };
        self.set_zn(result);
    }

    fn asl(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 0x80 != 0);
        value << 1
    }

    fn lsr(&mut self, value: u8) -> u8 {
        self.set_flag(CARRY, value & 0x01 != 0);
        value >> 1
    }

    fn rol(&mut self, value: u8) -> u8 {
        let carry_in = u8::from(self.flag(CARRY));
        self.set_flag(CARRY, value & 0x80 != 0);
        (value << 1) | carry_in
    }

    fn ror(&mut self, value: u8) -> u8 {
        let carry_in = u8::from(self.flag(CARRY)) << 7;
        self.set_flag(CARRY, value & 0x01 != 0);
        (value >> 1) | carry_in
    }

    fn compare(&mut self, register: u8, value: u8) {
        self.set_flag(CARRY, register >= value);
        self.set_zn(register.wrapping_sub(value));
    }

    fn decimal_active(&self) -> bool {
        self.config.decimal_mode && self.flag(DECIMAL)
    }

    fn adc(&mut self, value: u8) {
        let a = self.a;
        let carry = u16::from(self.flag(CARRY));
        let sum = u16::from(a) + u16::from(value) + carry;
        if !self.decimal_active() {
            let result = sum as u8;
            self.set_flag(CARRY, sum > 0xFF);
            self.set_flag(OVERFLOW, (a ^ result) & (value ^ result) & 0x80 != 0);
            self.a = result;
            self.set_zn(result);
            return;
        }
        // NMOS decimal mode: Z comes from the binary sum, N and V from the
        // intermediate result after the low nibble adjust.
        let mut lo = u16::from(a & 0x0F) + u16::from(value & 0x0F) + carry;
        if lo > 0x09 {
            lo += 0x06;
        }
        let mut hi = u16::from(a >> 4) + u16::from(value >> 4) + u16::from(lo > 0x0F);
        self.set_flag(ZERO, sum & 0xFF == 0);
        self.set_flag(NEGATIVE, hi & 0x08 != 0);
        let intermediate = ((hi << 4) as u8) ^ a;
        self.set_flag(OVERFLOW, intermediate & !(a ^ value) & 0x80 != 0);
        if hi > 0x09 {
            hi += 0x06;
        }
        self.set_flag(CARRY, hi > 0x0F);
        self.a = ((hi << 4) as u8) | (lo as u8 & 0x0F);
    }

    fn sbc(&mut self, value: u8) {
        let a = self.a;
        let borrow = i16::from(!self.flag(CARRY));
        let diff = i16::from(a) - i16::from(value) - borrow;
        let result = diff as u8;
        // NMOS: all flags come from the binary subtraction, even in
        // decimal mode.
        self.set_flag(CARRY, diff >= 0);
        self.set_flag(OVERFLOW, (a ^ value) & (a ^ result) & 0x80 != 0);
        self.set_zn(result);
        if !self.decimal_active() {
            self.a = result;
            return;
        }
        let mut lo = i16::from(a & 0x0F) - i16::from(value & 0x0F) - borrow;
        let mut hi = i16::from(a >> 4) - i16::from(value >> 4);
        if lo < 0 {
            lo -= 0x06;
            hi -= 1;
        }
        if hi < 0 {
            hi -= 0x06;
        }
        self.a = ((hi << 4) as u8) | (lo as u8 & 0x0F);
    }
}

/// Adds an index to a base address, reporting whether the page changed.
fn indexed(base: u16, index: u8) -> (u16, bool) {
    let addr = base.wrapping_add(u16::from(index));
    (addr, (base ^ addr) & 0xFF00 != 0)
}
