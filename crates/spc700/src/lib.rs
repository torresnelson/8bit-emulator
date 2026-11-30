//! Sony SPC700 CPU core, the sound CPU of the SNES (inside the S-SMP).
//!
//! This crate has no dependencies and performs no I/O, so it is `no_std`.
//! Memory and devices live behind the [`Bus`] trait; [`Cpu::step`] runs one
//! instruction and returns the number of CPU cycles it took. Every cycle is
//! exactly one call to [`Bus::read`], [`Bus::write`] or [`Bus::idle`], in
//! hardware order, so a system can advance its timers and DSP from inside
//! those calls and stay cycle-accurate.
//!
//! Scope:
//!
//! - all 256 opcodes (the SPC700 has no undefined ones), including the
//!   16-bit `YA` instructions (`MOVW`, `ADDW`, `SUBW`, `CMPW`, `INCW`,
//!   `DECW`, `MUL`, `DIV` with its out-of-range quotient behavior), the
//!   memory bit instructions (`SET1`, `CLR1`, `BBS`, `BBC`, `TSET1`,
//!   `TCLR1`, `AND1`, `OR1`, `EOR1`, `NOT1`, `MOV1`), `DAA`/`DAS`,
//!   `TCALL`, `PCALL` and `BRK`/`RETI`;
//! - the direct page selected by the `P` flag (`$00xx` or `$01xx`), with
//!   direct-page indexing and 16-bit direct-page pointers wrapping inside
//!   the page;
//! - `SLEEP` and `STOP`: the CPU enters [`RunState::Sleeping`] or
//!   [`RunState::Stopped`] and each further [`Cpu::step`] burns two cycles
//!   (a dummy read of `PC` and an idle cycle) until [`Cpu::wake`]. The
//!   SNES never wakes it: neither state has a wake-up source there;
//! - exact cycle counts and the bus access pattern of each instruction,
//!   dummy reads (of `PC`, and of the target before most stores) and idle
//!   cycles included.
//!
//! The SPC700 has no interrupt inputs on the SNES, so there is no IRQ or
//! NMI entry point; `BRK` is the only vectored entry.
//!
//! Validated against Tom Harte's SingleStepTests `spc700/v1` (registers,
//! RAM, cycle counts and every bus cycle; see the README). References:
//! the ares/higan SPC700 core (cycle patterns and the `DIV` overflow
//! formula), anomie's "SPC700 doc" and the fullsnes SPC700 chapter.

#![no_std]

mod opcodes;

#[cfg(test)]
mod tests;

pub use opcodes::mnemonic;

/// Vector read by `BRK` (and `TCALL 0`).
pub const BRK_VECTOR: u16 = 0xFFDE;
/// Reset vector (in the S-SMP this points into the IPL ROM).
pub const RESET_VECTOR: u16 = 0xFFFE;

/// Bit masks for the program status word `PSW`.
pub mod flags {
    /// Carry (also the bit accumulator of the `*1` bit instructions).
    pub const CARRY: u8 = 0x01;
    /// Zero.
    pub const ZERO: u8 = 0x02;
    /// Interrupt enable. Set by `EI`, cleared by `DI` and `BRK`; there are
    /// no interrupt sources on the SNES.
    pub const INTERRUPT: u8 = 0x04;
    /// Half carry (carry out of bit 3).
    pub const HALF_CARRY: u8 = 0x08;
    /// Break, set by `BRK`.
    pub const BREAK: u8 = 0x10;
    /// Direct page select: 0 => `$0000-$00FF`, 1 => `$0100-$01FF`.
    pub const DIRECT_PAGE: u8 = 0x20;
    /// Overflow.
    pub const OVERFLOW: u8 = 0x40;
    /// Negative.
    pub const NEGATIVE: u8 = 0x80;
}

use flags::*;

/// Memory and devices as seen by the SPC700.
///
/// One method call is one CPU cycle. `read` takes `&mut self` because
/// reads can have side effects (the S-SMP timer counters clear on read).
/// Dummy reads are real reads and go through `read` too.
pub trait Bus {
    /// Reads one byte (one cycle).
    fn read(&mut self, addr: u16) -> u8;
    /// Writes one byte (one cycle).
    fn write(&mut self, addr: u16, value: u8);
    /// An internal cycle with no observable bus access (one cycle). A
    /// system bus should advance its timers and DSP here exactly as in
    /// `read`/`write`; the default does nothing, which suits flat-RAM test
    /// buses.
    fn idle(&mut self) {}
}

/// Execution state, changed by `SLEEP` and `STOP`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RunState {
    /// Executing instructions.
    #[default]
    Running,
    /// Halted by `SLEEP`.
    Sleeping,
    /// Halted by `STOP`.
    Stopped,
}

/// SPC700 registers and execution state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    /// Stack pointer; the stack lives in page 1 (`$0100-$01FF`).
    pub sp: u8,
    pub pc: u16,
    /// Program status word, see [`flags`].
    pub psw: u8,
    pub state: RunState,
    /// Total cycles executed (wrapping).
    pub cycles: u64,
}

impl Default for Cpu {
    fn default() -> Self {
        Cpu::new()
    }
}

/// Byte ALU operations shared by many addressing modes. The order matches
/// bits 5-7 of the opcode in rows `$0x`-`$Bx`.
#[derive(Clone, Copy)]
enum Alu {
    Or,
    And,
    Eor,
    Cmp,
    Adc,
    Sbc,
    /// `MOV reg, src`: loads with N/Z.
    Mov,
}

impl Alu {
    fn from_row(opcode: u8) -> Alu {
        match opcode >> 5 {
            0 => Alu::Or,
            1 => Alu::And,
            2 => Alu::Eor,
            3 => Alu::Cmp,
            4 => Alu::Adc,
            _ => Alu::Sbc,
        }
    }
}

/// Read-modify-write operations; the order matches bits 5-7 of the
/// opcode in columns `$xB` and `$xC`.
#[derive(Clone, Copy)]
enum Rmw {
    Asl,
    Rol,
    Lsr,
    Ror,
    Dec,
    Inc,
}

impl Rmw {
    fn from_row(opcode: u8) -> Rmw {
        match opcode >> 5 {
            0 => Rmw::Asl,
            1 => Rmw::Rol,
            2 => Rmw::Lsr,
            3 => Rmw::Ror,
            4 => Rmw::Dec,
            _ => Rmw::Inc,
        }
    }
}

#[derive(Clone, Copy)]
enum Reg {
    A,
    X,
    Y,
}

impl Cpu {
    /// A CPU with the power-on register values used by bsnes/ares
    /// (`SP = $EF`, `PSW = $02`, everything else zero). Call
    /// [`Cpu::reset`] to load `PC` from the reset vector.
    pub const fn new() -> Self {
        Cpu {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xEF,
            pc: 0,
            psw: ZERO,
            state: RunState::Running,
            cycles: 0,
        }
    }

    /// Resets the registers as in [`Cpu::new`] and loads `PC` from
    /// [`RESET_VECTOR`] with two bus reads. The reset sequence is not
    /// cycle-exact; it returns the two read cycles.
    pub fn reset(&mut self, bus: &mut impl Bus) -> u32 {
        *self = Cpu {
            cycles: self.cycles,
            ..Cpu::new()
        };
        let start = self.cycles;
        let lo = self.read(bus, RESET_VECTOR);
        let hi = self.read(bus, RESET_VECTOR.wrapping_add(1));
        self.pc = u16::from_le_bytes([lo, hi]);
        self.cycles.wrapping_sub(start) as u32
    }

    /// The 16-bit `YA` register pair (`Y` high, `A` low).
    pub fn ya(&self) -> u16 {
        u16::from_le_bytes([self.a, self.y])
    }

    /// Sets the `YA` register pair.
    pub fn set_ya(&mut self, value: u16) {
        [self.a, self.y] = value.to_le_bytes();
    }

    /// Whether every bit of `mask` is set in `PSW`.
    pub fn flag(&self, mask: u8) -> bool {
        self.psw & mask == mask
    }

    /// Sets or clears the bits of `mask` in `PSW`.
    pub fn set_flag(&mut self, mask: u8, on: bool) {
        if on {
            self.psw |= mask;
        } else {
            self.psw &= !mask;
        }
    }

    /// Leaves `SLEEP`/`STOP`: the next [`Cpu::step`] runs the instruction
    /// after the halting one.
    pub fn wake(&mut self) {
        self.state = RunState::Running;
    }

    /// Runs one instruction and returns the cycles it took. While halted
    /// by `SLEEP`/`STOP` it performs one halted loop iteration instead (a
    /// dummy read of `PC` and an idle cycle: 2 cycles).
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let start = self.cycles;
        if self.state == RunState::Running {
            let opcode = self.fetch(bus);
            self.execute(bus, opcode);
        } else {
            self.halted_cycle(bus);
        }
        self.cycles.wrapping_sub(start) as u32
    }

    // Bus access, one cycle each.

    fn read(&mut self, bus: &mut impl Bus, addr: u16) -> u8 {
        self.cycles = self.cycles.wrapping_add(1);
        bus.read(addr)
    }

    fn write(&mut self, bus: &mut impl Bus, addr: u16, value: u8) {
        self.cycles = self.cycles.wrapping_add(1);
        bus.write(addr, value);
    }

    fn idle(&mut self, bus: &mut impl Bus) {
        self.cycles = self.cycles.wrapping_add(1);
        bus.idle();
    }

    /// Dummy read of the byte at `PC` (the next opcode), without advancing.
    fn dummy(&mut self, bus: &mut impl Bus) {
        self.read(bus, self.pc);
    }

    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let value = self.read(bus, self.pc);
        self.pc = self.pc.wrapping_add(1);
        value
    }

    fn fetch16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.fetch(bus);
        let hi = self.fetch(bus);
        u16::from_le_bytes([lo, hi])
    }

    /// Full address of direct-page offset `offset`.
    fn dp(&self, offset: u8) -> u16 {
        if self.psw & DIRECT_PAGE != 0 {
            0x0100 | u16::from(offset)
        } else {
            u16::from(offset)
        }
    }

    fn load(&mut self, bus: &mut impl Bus, offset: u8) -> u8 {
        let addr = self.dp(offset);
        self.read(bus, addr)
    }

    fn store(&mut self, bus: &mut impl Bus, offset: u8, value: u8) {
        let addr = self.dp(offset);
        self.write(bus, addr, value);
    }

    /// Reads a little-endian pointer from the direct page; the high byte
    /// wraps inside the page.
    fn load16(&mut self, bus: &mut impl Bus, offset: u8) -> u16 {
        let lo = self.load(bus, offset);
        let hi = self.load(bus, offset.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }

    fn push(&mut self, bus: &mut impl Bus, value: u8) {
        self.write(bus, 0x0100 | u16::from(self.sp), value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        self.read(bus, 0x0100 | u16::from(self.sp))
    }

    fn push_pc(&mut self, bus: &mut impl Bus) {
        let [lo, hi] = self.pc.to_le_bytes();
        self.push(bus, hi);
        self.push(bus, lo);
    }

    fn pull_pc(&mut self, bus: &mut impl Bus) {
        let lo = self.pull(bus);
        let hi = self.pull(bus);
        self.pc = u16::from_le_bytes([lo, hi]);
    }

    fn halted_cycle(&mut self, bus: &mut impl Bus) {
        self.dummy(bus);
        self.idle(bus);
    }

    // Registers and flags.

    fn reg(&self, reg: Reg) -> u8 {
        match reg {
            Reg::A => self.a,
            Reg::X => self.x,
            Reg::Y => self.y,
        }
    }

    fn set_reg(&mut self, reg: Reg, value: u8) {
        match reg {
            Reg::A => self.a = value,
            Reg::X => self.x = value,
            Reg::Y => self.y = value,
        }
    }

    fn set_nz(&mut self, value: u8) {
        self.set_flag(ZERO, value == 0);
        self.set_flag(NEGATIVE, value & 0x80 != 0);
    }

    fn set_nz16(&mut self, value: u16) {
        self.set_flag(ZERO, value == 0);
        self.set_flag(NEGATIVE, value & 0x8000 != 0);
    }

    // ALU.

    fn adc(&mut self, x: u8, y: u8) -> u8 {
        let sum = u16::from(x) + u16::from(y) + u16::from(self.psw & CARRY);
        let result = sum as u8;
        self.set_flag(CARRY, sum > 0xFF);
        self.set_flag(HALF_CARRY, (x ^ y ^ result) & 0x10 != 0);
        self.set_flag(OVERFLOW, !(x ^ y) & (x ^ result) & 0x80 != 0);
        self.set_nz(result);
        result
    }

    fn sbc(&mut self, x: u8, y: u8) -> u8 {
        self.adc(x, !y)
    }

    fn cmp(&mut self, x: u8, y: u8) {
        let diff = x.wrapping_sub(y);
        self.set_flag(CARRY, x >= y);
        self.set_nz(diff);
    }

    /// Applies `op` to `x` and `y` and returns the new value of `x` (`x`
    /// itself for `CMP`).
    fn alu(&mut self, op: Alu, x: u8, y: u8) -> u8 {
        let result = match op {
            Alu::Or => x | y,
            Alu::And => x & y,
            Alu::Eor => x ^ y,
            Alu::Cmp => {
                self.cmp(x, y);
                return x;
            }
            Alu::Adc => return self.adc(x, y),
            Alu::Sbc => return self.sbc(x, y),
            Alu::Mov => y,
        };
        self.set_nz(result);
        result
    }

    fn rmw(&mut self, op: Rmw, value: u8) -> u8 {
        let carry_in = self.psw & CARRY;
        let result = match op {
            Rmw::Asl => {
                self.set_flag(CARRY, value & 0x80 != 0);
                value << 1
            }
            Rmw::Rol => {
                self.set_flag(CARRY, value & 0x80 != 0);
                (value << 1) | carry_in
            }
            Rmw::Lsr => {
                self.set_flag(CARRY, value & 0x01 != 0);
                value >> 1
            }
            Rmw::Ror => {
                self.set_flag(CARRY, value & 0x01 != 0);
                (value >> 1) | (carry_in << 7)
            }
            Rmw::Dec => value.wrapping_sub(1),
            Rmw::Inc => value.wrapping_add(1),
        };
        self.set_nz(result);
        result
    }

    // Addressing-mode helpers for the byte ALU rows.

    /// Effective address of `[dp+X]`.
    fn indexed_indirect(&mut self, bus: &mut impl Bus) -> u16 {
        let offset = self.fetch(bus);
        self.idle(bus);
        self.load16(bus, offset.wrapping_add(self.x))
    }

    /// Effective address of `abs+index` (with its idle cycle).
    fn absolute_indexed(&mut self, bus: &mut impl Bus, index: u8) -> u16 {
        let base = self.fetch16(bus);
        self.idle(bus);
        base.wrapping_add(u16::from(index))
    }

    /// Effective direct-page offset of `dp+index` (with its idle cycle).
    fn direct_indexed(&mut self, bus: &mut impl Bus, index: u8) -> u8 {
        let offset = self.fetch(bus);
        self.idle(bus);
        offset.wrapping_add(index)
    }

    /// `op reg, src` where the source byte is read from `addr`.
    fn read_into(&mut self, bus: &mut impl Bus, op: Alu, reg: Reg, addr: u16) {
        let value = self.read(bus, addr);
        let result = self.alu(op, self.reg(reg), value);
        self.set_reg(reg, result);
    }

    /// Stores with the dummy read of the target that most SPC700 stores do.
    fn read_then_write(&mut self, bus: &mut impl Bus, addr: u16, value: u8) {
        self.read(bus, addr);
        self.write(bus, addr, value);
    }

    /// Runs the ALU row instruction for columns `$x4`-`$x9`, rows
    /// `$0x`-`$Bx`.
    fn alu_column(&mut self, bus: &mut impl Bus, opcode: u8) {
        let op = Alu::from_row(opcode);
        let odd_row = opcode & 0x10 != 0;
        match (opcode & 0x0F, odd_row) {
            // op A, dp
            (0x4, false) => {
                let offset = self.fetch(bus);
                let addr = self.dp(offset);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, abs
            (0x5, false) => {
                let addr = self.fetch16(bus);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, (X)
            (0x6, false) => {
                self.dummy(bus);
                let addr = self.dp(self.x);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, [dp+X]
            (0x7, false) => {
                let addr = self.indexed_indirect(bus);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, #imm
            (0x8, false) => {
                let value = self.fetch(bus);
                self.a = self.alu(op, self.a, value);
            }
            // op dd, ds
            (0x9, false) => {
                let src = self.fetch(bus);
                let rhs = self.load(bus, src);
                let dst = self.fetch(bus);
                let lhs = self.load(bus, dst);
                let result = self.alu(op, lhs, rhs);
                self.finish_modify(bus, op, dst, result);
            }
            // op A, dp+X
            (0x4, true) => {
                let offset = self.direct_indexed(bus, self.x);
                let addr = self.dp(offset);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, abs+X / abs+Y
            (0x5, true) | (0x6, true) => {
                let index = if opcode & 0x0F == 0x5 { self.x } else { self.y };
                let addr = self.absolute_indexed(bus, index);
                self.read_into(bus, op, Reg::A, addr);
            }
            // op A, [dp]+Y
            (0x7, true) => {
                let offset = self.fetch(bus);
                self.idle(bus);
                let addr = self.load16(bus, offset).wrapping_add(u16::from(self.y));
                self.read_into(bus, op, Reg::A, addr);
            }
            // op dp, #imm
            (0x8, true) => {
                let imm = self.fetch(bus);
                let dst = self.fetch(bus);
                let lhs = self.load(bus, dst);
                let result = self.alu(op, lhs, imm);
                self.finish_modify(bus, op, dst, result);
            }
            // op (X), (Y)
            _ => {
                self.dummy(bus);
                let rhs = self.load(bus, self.y);
                let lhs = self.load(bus, self.x);
                let result = self.alu(op, lhs, rhs);
                self.finish_modify(bus, op, self.x, result);
            }
        }
    }

    /// Last cycle of the memory-destination ALU forms: compares only spend
    /// an idle cycle, everything else writes the result back.
    fn finish_modify(&mut self, bus: &mut impl Bus, op: Alu, offset: u8, result: u8) {
        if matches!(op, Alu::Cmp) {
            self.idle(bus);
        } else {
            self.store(bus, offset, result);
        }
    }

    /// `TCALL n`: calls the address stored at `$FFDE - 2n`.
    fn tcall(&mut self, bus: &mut impl Bus, n: u8) {
        self.dummy(bus);
        self.idle(bus);
        self.push_pc(bus);
        self.idle(bus);
        let vector = BRK_VECTOR.wrapping_sub(u16::from(n) * 2);
        let lo = self.read(bus, vector);
        let hi = self.read(bus, vector.wrapping_add(1));
        self.pc = u16::from_le_bytes([lo, hi]);
    }

    /// Takes a relative branch: two idle cycles, then `PC += rel`.
    fn branch_to(&mut self, bus: &mut impl Bus, rel: u8) {
        self.idle(bus);
        self.idle(bus);
        self.pc = self.pc.wrapping_add(rel as i8 as u16);
    }

    fn branch_if(&mut self, bus: &mut impl Bus, take: bool) {
        let rel = self.fetch(bus);
        if take {
            self.branch_to(bus, rel);
        }
    }

    /// The memory bit instructions with an `abs.bit` operand (`m.b`: 13-bit
    /// address, bit number in the top 3 bits).
    fn bit_op(&mut self, bus: &mut impl Bus, opcode: u8) {
        let operand = self.fetch16(bus);
        let bit = (operand >> 13) as u8;
        let addr = operand & 0x1FFF;
        let value = self.read(bus, addr);
        let set = value & (1 << bit) != 0;
        let carry = self.flag(CARRY);
        match opcode {
            // OR1 C, m.b
            0x0A => {
                self.idle(bus);
                self.set_flag(CARRY, carry | set);
            }
            // OR1 C, /m.b
            0x2A => {
                self.idle(bus);
                self.set_flag(CARRY, carry | !set);
            }
            // AND1 C, m.b
            0x4A => self.set_flag(CARRY, carry & set),
            // AND1 C, /m.b
            0x6A => self.set_flag(CARRY, carry & !set),
            // EOR1 C, m.b
            0x8A => {
                self.idle(bus);
                self.set_flag(CARRY, carry ^ set);
            }
            // MOV1 C, m.b
            0xAA => self.set_flag(CARRY, set),
            // MOV1 m.b, C
            0xCA => {
                self.idle(bus);
                let value = (value & !(1 << bit)) | (u8::from(carry) << bit);
                self.write(bus, addr, value);
            }
            // NOT1 m.b
            _ => self.write(bus, addr, value ^ (1 << bit)),
        }
    }

    /// `DIV YA, X`: 9-bit quotient into `V:A`, remainder into `Y`. When the
    /// quotient does not fit in 9 bits the hardware's iterative divider
    /// produces the out-of-range values computed in the second branch
    /// (formula from bsnes/ares, verified by SingleStepTests).
    fn div(&mut self) {
        let ya = u32::from(self.ya());
        let x = u32::from(self.x);
        let y = u32::from(self.y);
        self.set_flag(HALF_CARRY, (y & 0x0F) >= (x & 0x0F));
        self.set_flag(OVERFLOW, y >= x);
        let (quotient, remainder) = if y < (x << 1) {
            (ya / x, ya % x)
        } else {
            let rest = ya - (x << 9);
            (255 - rest / (256 - x), x + rest % (256 - x))
        };
        self.a = quotient as u8;
        self.y = remainder as u8;
        self.set_nz(self.a);
    }

    fn execute(&mut self, bus: &mut impl Bus, opcode: u8) {
        let lo = opcode & 0x0F;
        let hi = opcode >> 4;
        // Regular groups first.
        match lo {
            // TCALL n
            0x1 => return self.tcall(bus, hi),
            // SET1 dp.b / CLR1 dp.b
            0x2 => {
                let offset = self.fetch(bus);
                let value = self.load(bus, offset);
                let mask = 1 << (opcode >> 5);
                let value = if hi & 1 == 0 {
                    value | mask
                } else {
                    value & !mask
                };
                return self.store(bus, offset, value);
            }
            // BBS dp.b, rel / BBC dp.b, rel
            0x3 => {
                let offset = self.fetch(bus);
                let value = self.load(bus, offset);
                self.idle(bus);
                let rel = self.fetch(bus);
                let set = value & (1 << (opcode >> 5)) != 0;
                if set == (hi & 1 == 0) {
                    self.branch_to(bus, rel);
                }
                return;
            }
            0x4..=0x9 if hi <= 0xB => return self.alu_column(bus, opcode),
            _ => {}
        }

        match opcode {
            // NOP
            0x00 => self.dummy(bus),

            // Conditional branches: BPL BMI BVC BVS BCC BCS BNE BEQ.
            0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => {
                let mask = [NEGATIVE, OVERFLOW, CARRY, ZERO][usize::from(opcode >> 6)];
                let want = opcode & 0x20 != 0;
                let take = (self.psw & mask != 0) == want;
                self.branch_if(bus, take);
            }
            // BRA rel
            0x2F => self.branch_if(bus, true),

            // CLRP SETP CLRC SETC
            0x20 | 0x40 | 0x60 | 0x80 => {
                self.dummy(bus);
                let (mask, on) = match opcode {
                    0x20 => (DIRECT_PAGE, false),
                    0x40 => (DIRECT_PAGE, true),
                    0x60 => (CARRY, false),
                    _ => (CARRY, true),
                };
                self.set_flag(mask, on);
            }
            // EI / DI
            0xA0 | 0xC0 => {
                self.dummy(bus);
                self.idle(bus);
                self.set_flag(INTERRUPT, opcode == 0xA0);
            }
            // CLRV
            0xE0 => {
                self.dummy(bus);
                self.set_flag(OVERFLOW | HALF_CARRY, false);
            }

            // MOV dp, A / MOV dp, X / MOV dp, Y
            0xC4 | 0xD8 | 0xCB => {
                let value = match opcode {
                    0xC4 => self.a,
                    0xD8 => self.x,
                    _ => self.y,
                };
                let offset = self.fetch(bus);
                let addr = self.dp(offset);
                self.read_then_write(bus, addr, value);
            }
            // MOV abs, A / MOV abs, X / MOV abs, Y
            0xC5 | 0xC9 | 0xCC => {
                let value = match opcode {
                    0xC5 => self.a,
                    0xC9 => self.x,
                    _ => self.y,
                };
                let addr = self.fetch16(bus);
                self.read_then_write(bus, addr, value);
            }
            // MOV (X), A
            0xC6 => {
                self.dummy(bus);
                let addr = self.dp(self.x);
                self.read_then_write(bus, addr, self.a);
            }
            // MOV [dp+X], A
            0xC7 => {
                let addr = self.indexed_indirect(bus);
                self.read_then_write(bus, addr, self.a);
            }
            // MOV dp+X, A / MOV dp+Y, X / MOV dp+X, Y
            0xD4 | 0xD9 | 0xDB => {
                let (value, index) = match opcode {
                    0xD4 => (self.a, self.x),
                    0xD9 => (self.x, self.y),
                    _ => (self.y, self.x),
                };
                let offset = self.direct_indexed(bus, index);
                let addr = self.dp(offset);
                self.read_then_write(bus, addr, value);
            }
            // MOV abs+X, A / MOV abs+Y, A
            0xD5 | 0xD6 => {
                let index = if opcode == 0xD5 { self.x } else { self.y };
                let addr = self.absolute_indexed(bus, index);
                self.read_then_write(bus, addr, self.a);
            }
            // MOV [dp]+Y, A
            0xD7 => {
                let offset = self.fetch(bus);
                let base = self.load16(bus, offset);
                self.idle(bus);
                let addr = base.wrapping_add(u16::from(self.y));
                self.read_then_write(bus, addr, self.a);
            }

            // MOV reg, #imm / CMP reg, #imm
            0xE8 | 0xCD | 0x8D | 0xC8 | 0xAD => {
                let (op, reg) = match opcode {
                    0xE8 => (Alu::Mov, Reg::A),
                    0xCD => (Alu::Mov, Reg::X),
                    0x8D => (Alu::Mov, Reg::Y),
                    0xC8 => (Alu::Cmp, Reg::X),
                    _ => (Alu::Cmp, Reg::Y),
                };
                let value = self.fetch(bus);
                let result = self.alu(op, self.reg(reg), value);
                self.set_reg(reg, result);
            }
            // MOV reg, dp / CMP reg, dp
            0xE4 | 0xF8 | 0xEB | 0x3E | 0x7E => {
                let (op, reg) = match opcode {
                    0xE4 => (Alu::Mov, Reg::A),
                    0xF8 => (Alu::Mov, Reg::X),
                    0xEB => (Alu::Mov, Reg::Y),
                    0x3E => (Alu::Cmp, Reg::X),
                    _ => (Alu::Cmp, Reg::Y),
                };
                let offset = self.fetch(bus);
                let addr = self.dp(offset);
                self.read_into(bus, op, reg, addr);
            }
            // MOV reg, abs / CMP reg, abs
            0xE5 | 0xE9 | 0xEC | 0x1E | 0x5E => {
                let (op, reg) = match opcode {
                    0xE5 => (Alu::Mov, Reg::A),
                    0xE9 => (Alu::Mov, Reg::X),
                    0xEC => (Alu::Mov, Reg::Y),
                    0x1E => (Alu::Cmp, Reg::X),
                    _ => (Alu::Cmp, Reg::Y),
                };
                let addr = self.fetch16(bus);
                self.read_into(bus, op, reg, addr);
            }
            // MOV A, (X)
            0xE6 => {
                self.dummy(bus);
                let addr = self.dp(self.x);
                self.read_into(bus, Alu::Mov, Reg::A, addr);
            }
            // MOV A, [dp+X]
            0xE7 => {
                let addr = self.indexed_indirect(bus);
                self.read_into(bus, Alu::Mov, Reg::A, addr);
            }
            // MOV A, dp+X / MOV X, dp+Y / MOV Y, dp+X
            0xF4 | 0xF9 | 0xFB => {
                let (reg, index) = match opcode {
                    0xF4 => (Reg::A, self.x),
                    0xF9 => (Reg::X, self.y),
                    _ => (Reg::Y, self.x),
                };
                let offset = self.direct_indexed(bus, index);
                let addr = self.dp(offset);
                self.read_into(bus, Alu::Mov, reg, addr);
            }
            // MOV A, abs+X / MOV A, abs+Y
            0xF5 | 0xF6 => {
                let index = if opcode == 0xF5 { self.x } else { self.y };
                let addr = self.absolute_indexed(bus, index);
                self.read_into(bus, Alu::Mov, Reg::A, addr);
            }
            // MOV A, [dp]+Y
            0xF7 => {
                let offset = self.fetch(bus);
                self.idle(bus);
                let addr = self.load16(bus, offset).wrapping_add(u16::from(self.y));
                self.read_into(bus, Alu::Mov, Reg::A, addr);
            }
            // MOV A, (X)+
            0xBF => {
                self.dummy(bus);
                let value = self.load(bus, self.x);
                self.x = self.x.wrapping_add(1);
                self.idle(bus);
                self.a = value;
                self.set_nz(value);
            }
            // MOV (X)+, A
            0xAF => {
                self.dummy(bus);
                self.idle(bus);
                self.store(bus, self.x, self.a);
                self.x = self.x.wrapping_add(1);
            }
            // MOV dd, ds
            0xFA => {
                let src = self.fetch(bus);
                let value = self.load(bus, src);
                let dst = self.fetch(bus);
                self.store(bus, dst, value);
            }
            // MOV dp, #imm
            0x8F => {
                let imm = self.fetch(bus);
                let offset = self.fetch(bus);
                let addr = self.dp(offset);
                self.read_then_write(bus, addr, imm);
            }

            // Register transfers: MOV X,A  MOV A,X  MOV X,SP  MOV SP,X
            // MOV A,Y  MOV Y,A
            0x5D | 0x7D | 0x9D | 0xBD | 0xDD | 0xFD => {
                self.dummy(bus);
                let value = match opcode {
                    0x5D | 0xFD => self.a,
                    0x7D | 0xBD => self.x,
                    0x9D => self.sp,
                    _ => self.y,
                };
                match opcode {
                    0x5D | 0x9D => self.x = value,
                    0x7D | 0xDD => self.a = value,
                    0xFD => self.y = value,
                    _ => {
                        // MOV SP, X does not touch the flags.
                        self.sp = value;
                        return;
                    }
                }
                self.set_nz(value);
            }

            // ASL/ROL/LSR/ROR/DEC/INC dp
            0x0B | 0x2B | 0x4B | 0x6B | 0x8B | 0xAB => {
                let offset = self.fetch(bus);
                let value = self.load(bus, offset);
                let result = self.rmw(Rmw::from_row(opcode), value);
                self.store(bus, offset, result);
            }
            // ASL/ROL/LSR/ROR/DEC/INC dp+X
            0x1B | 0x3B | 0x5B | 0x7B | 0x9B | 0xBB => {
                let offset = self.direct_indexed(bus, self.x);
                let value = self.load(bus, offset);
                let result = self.rmw(Rmw::from_row(opcode), value);
                self.store(bus, offset, result);
            }
            // ASL/ROL/LSR/ROR/DEC/INC abs
            0x0C | 0x2C | 0x4C | 0x6C | 0x8C | 0xAC => {
                let addr = self.fetch16(bus);
                let value = self.read(bus, addr);
                let result = self.rmw(Rmw::from_row(opcode), value);
                self.write(bus, addr, result);
            }
            // ASL/ROL/LSR/ROR/DEC/INC A
            0x1C | 0x3C | 0x5C | 0x7C | 0x9C | 0xBC => {
                self.dummy(bus);
                self.a = self.rmw(Rmw::from_row(opcode), self.a);
            }
            // DEC X / INC X / DEC Y / INC Y
            0x1D | 0x3D | 0xDC | 0xFC => {
                self.dummy(bus);
                let (op, reg) = match opcode {
                    0x1D => (Rmw::Dec, Reg::X),
                    0x3D => (Rmw::Inc, Reg::X),
                    0xDC => (Rmw::Dec, Reg::Y),
                    _ => (Rmw::Inc, Reg::Y),
                };
                let result = self.rmw(op, self.reg(reg));
                self.set_reg(reg, result);
            }

            // Memory bit operations on abs.bit
            0x0A | 0x2A | 0x4A | 0x6A | 0x8A | 0xAA | 0xCA | 0xEA => self.bit_op(bus, opcode),

            // TSET1 abs / TCLR1 abs
            0x0E | 0x4E => {
                let addr = self.fetch16(bus);
                let value = self.read(bus, addr);
                self.set_nz(self.a.wrapping_sub(value));
                self.read(bus, addr);
                let result = if opcode == 0x0E {
                    value | self.a
                } else {
                    value & !self.a
                };
                self.write(bus, addr, result);
            }

            // DECW dp / INCW dp
            0x1A | 0x3A => {
                let offset = self.fetch(bus);
                let lo = self.load(bus, offset);
                let word = if opcode == 0x3A {
                    u16::from(lo).wrapping_add(1)
                } else {
                    u16::from(lo).wrapping_sub(1)
                };
                self.store(bus, offset, word as u8);
                let next = offset.wrapping_add(1);
                let hi = self.load(bus, next);
                let word = word.wrapping_add(u16::from(hi) << 8);
                self.store(bus, next, (word >> 8) as u8);
                self.set_nz16(word);
            }
            // CMPW YA, dp
            0x5A => {
                let offset = self.fetch(bus);
                let value = self.load16(bus, offset);
                let ya = self.ya();
                self.set_flag(CARRY, ya >= value);
                self.set_nz16(ya.wrapping_sub(value));
            }
            // ADDW YA, dp / SUBW YA, dp / MOVW YA, dp
            0x7A | 0x9A | 0xBA => {
                let offset = self.fetch(bus);
                let lo = self.load(bus, offset);
                self.idle(bus);
                let hi = self.load(bus, offset.wrapping_add(1));
                let [a, y] = [self.a, self.y];
                let result = match opcode {
                    0x7A => {
                        self.set_flag(CARRY, false);
                        let rlo = self.adc(a, lo);
                        let rhi = self.adc(y, hi);
                        u16::from_le_bytes([rlo, rhi])
                    }
                    0x9A => {
                        self.set_flag(CARRY, true);
                        let rlo = self.sbc(a, lo);
                        let rhi = self.sbc(y, hi);
                        u16::from_le_bytes([rlo, rhi])
                    }
                    _ => u16::from_le_bytes([lo, hi]),
                };
                self.set_ya(result);
                self.set_nz16(result);
            }
            // MOVW dp, YA
            0xDA => {
                let offset = self.fetch(bus);
                self.load(bus, offset);
                self.store(bus, offset, self.a);
                self.store(bus, offset.wrapping_add(1), self.y);
            }

            // PUSH PSW/A/X/Y
            0x0D | 0x2D | 0x4D | 0x6D => {
                self.dummy(bus);
                let value = match opcode {
                    0x0D => self.psw,
                    0x2D => self.a,
                    0x4D => self.x,
                    _ => self.y,
                };
                self.push(bus, value);
                self.idle(bus);
            }
            // POP PSW/A/X/Y
            0x8E | 0xAE | 0xCE | 0xEE => {
                self.dummy(bus);
                self.idle(bus);
                let value = self.pull(bus);
                match opcode {
                    0x8E => self.psw = value,
                    0xAE => self.a = value,
                    0xCE => self.x = value,
                    _ => self.y = value,
                }
            }

            // CBNE dp, rel
            0x2E => {
                let offset = self.fetch(bus);
                let value = self.load(bus, offset);
                self.idle(bus);
                let rel = self.fetch(bus);
                if self.a != value {
                    self.branch_to(bus, rel);
                }
            }
            // CBNE dp+X, rel
            0xDE => {
                let offset = self.direct_indexed(bus, self.x);
                let value = self.load(bus, offset);
                self.idle(bus);
                let rel = self.fetch(bus);
                if self.a != value {
                    self.branch_to(bus, rel);
                }
            }
            // DBNZ dp, rel
            0x6E => {
                let offset = self.fetch(bus);
                let value = self.load(bus, offset).wrapping_sub(1);
                self.store(bus, offset, value);
                let rel = self.fetch(bus);
                if value != 0 {
                    self.branch_to(bus, rel);
                }
            }
            // DBNZ Y, rel
            0xFE => {
                self.dummy(bus);
                self.idle(bus);
                let rel = self.fetch(bus);
                self.y = self.y.wrapping_sub(1);
                if self.y != 0 {
                    self.branch_to(bus, rel);
                }
            }

            // BRK
            0x0F => {
                self.dummy(bus);
                self.push_pc(bus);
                self.push(bus, self.psw);
                self.idle(bus);
                let lo = self.read(bus, BRK_VECTOR);
                let hi = self.read(bus, BRK_VECTOR + 1);
                self.pc = u16::from_le_bytes([lo, hi]);
                self.set_flag(INTERRUPT, false);
                self.set_flag(BREAK, true);
            }
            // JMP [abs+X]
            0x1F => {
                let addr = self.absolute_indexed(bus, self.x);
                let lo = self.read(bus, addr);
                let hi = self.read(bus, addr.wrapping_add(1));
                self.pc = u16::from_le_bytes([lo, hi]);
            }
            // CALL abs
            0x3F => {
                let addr = self.fetch16(bus);
                self.idle(bus);
                self.push_pc(bus);
                self.idle(bus);
                self.idle(bus);
                self.pc = addr;
            }
            // PCALL up
            0x4F => {
                let offset = self.fetch(bus);
                self.idle(bus);
                self.push_pc(bus);
                self.idle(bus);
                self.pc = 0xFF00 | u16::from(offset);
            }
            // JMP abs
            0x5F => self.pc = self.fetch16(bus),
            // RET
            0x6F => {
                self.dummy(bus);
                self.idle(bus);
                self.pull_pc(bus);
            }
            // RETI
            0x7F => {
                self.dummy(bus);
                self.idle(bus);
                self.psw = self.pull(bus);
                self.pull_pc(bus);
            }

            // XCN A
            0x9F => {
                self.dummy(bus);
                self.idle(bus);
                self.idle(bus);
                self.idle(bus);
                self.a = self.a.rotate_left(4);
                self.set_nz(self.a);
            }
            // MUL YA
            0xCF => {
                self.dummy(bus);
                for _ in 0..7 {
                    self.idle(bus);
                }
                let product = u16::from(self.y) * u16::from(self.a);
                self.set_ya(product);
                // N and Z reflect Y (the high byte) only.
                self.set_nz(self.y);
            }
            // DIV YA, X
            0x9E => {
                self.dummy(bus);
                for _ in 0..10 {
                    self.idle(bus);
                }
                self.div();
            }
            // DAA A
            0xDF => {
                self.dummy(bus);
                self.idle(bus);
                if self.flag(CARRY) || self.a > 0x99 {
                    self.a = self.a.wrapping_add(0x60);
                    self.set_flag(CARRY, true);
                }
                if self.flag(HALF_CARRY) || self.a & 0x0F > 0x09 {
                    self.a = self.a.wrapping_add(0x06);
                }
                self.set_nz(self.a);
            }
            // DAS A
            0xBE => {
                self.dummy(bus);
                self.idle(bus);
                if !self.flag(CARRY) || self.a > 0x99 {
                    self.a = self.a.wrapping_sub(0x60);
                    self.set_flag(CARRY, false);
                }
                if !self.flag(HALF_CARRY) || self.a & 0x0F > 0x09 {
                    self.a = self.a.wrapping_sub(0x06);
                }
                self.set_nz(self.a);
            }
            // NOTC
            0xED => {
                self.dummy(bus);
                self.idle(bus);
                self.psw ^= CARRY;
            }
            // SLEEP / STOP
            0xEF | 0xFF => {
                self.state = if opcode == 0xEF {
                    RunState::Sleeping
                } else {
                    RunState::Stopped
                };
                self.halted_cycle(bus);
            }

            // The regular groups (columns 1-3 and the ALU block) returned
            // before this match, so nothing reaches this arm.
            _ => {}
        }
    }
}
