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
//! - all unofficial opcodes except the twelve `JAM`s, which return
//!   [`Error::IllegalOpcode`] (see [`decode`]). The unstable ones follow
//!   the model of Tom Harte's SingleStepTests: `XAA` and `LAX #imm` use
//!   the constant `$EE` (`A = (A | $EE) & ...`), and `AHX`/`SHX`/`SHY`/
//!   `TAS` store `value & (base high byte + 1)`, replacing the target's
//!   high byte with that value when indexing crosses a page (a DMA
//!   halting the read before the write drops the `AND` from the stored
//!   value). Real chips vary on these, so software should not rely on
//!   them;
//! - decimal mode, which can be disabled with [`Config::RP2A03`] for the
//!   NES CPU (the D flag is still stored, but `ADC`/`SBC`/`ARR` stay
//!   binary);
//! - cycle counts per instruction, including page-cross and branch
//!   penalties, and every bus access of the instruction in hardware
//!   order: dummy reads (implied operand byte, unindexed zero-page base,
//!   unfixed indexed address, stack pointer before pulls, branch
//!   targets) and the dummy write of read-modify-write instructions.
//!   Accesses are not cycle-timed: all of them happen inside one
//!   [`Cpu::step`] call;
//! - interrupt polling as on hardware (NESdev wiki, "CPU interrupts"):
//!   after every bus access the CPU samples its inputs (from
//!   [`Bus::interrupt_lines`], or the levels set with [`Cpu::set_irq`]
//!   and [`Cpu::trigger_nmi`]), latching NMI edges, and an interrupt
//!   follows an instruction only if it was requested by the end of the
//!   instruction's second-to-last cycle. So `CLI`, `SEI` and `PLP`
//!   change the IRQ mask one instruction late while `RTI` does not, a
//!   taken branch polls before its second cycle and, across a page,
//!   before its fixup cycle, but never before its third, an NMI that arrives while `BRK` or an IRQ pushes the
//!   return address takes over the vector, and an interrupt sequence
//!   does not poll, so a handler's first instruction always runs;
//! - DMA that halts the CPU on read cycles ([`Bus::dma_cycle`]): the
//!   stolen cycles count in [`Cpu::step`]'s result and poll interrupts
//!   like any other cycle.
//!
//! Validated against Klaus Dormann's 6502 functional test, Bruce Clark's
//! decimal mode test, Tom Harte's SingleStepTests (`nes6502` and `6502`:
//! registers, RAM, cycle counts and bus access order) and nestest (see
//! the README).
//!
//! References: the NESdev wiki ("CPU", "Status flags", "CPU unofficial
//! opcodes"), 6502.org's opcode tables, "64doc" by John West and Marko
//! Makela (cycle-by-cycle bus activity, `ARR` in decimal mode) and Bruce
//! Clark's decimal mode tutorial.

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

/// Constant ORed into `A` by the unstable `XAA` and `LAX #imm`. It varies
/// between chips and with temperature; `$EE` matches SingleStepTests.
const UNSTABLE_MAGIC: u8 = 0xEE;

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

    /// Levels of the interrupt inputs at the end of the bus cycle just
    /// made, where the CPU samples them; called after every
    /// [`Bus::read`] and [`Bus::write`] of [`Cpu::step`]. The default
    /// returns `None`: the bus has no interrupt sources of its own, and
    /// the CPU keeps the levels set with [`Cpu::set_irq`] and
    /// [`Cpu::trigger_nmi`].
    fn interrupt_lines(&mut self) -> Option<InterruptLines> {
        None
    }

    /// Called before every read cycle of [`Cpu::step`], with the address
    /// the CPU is about to read. A DMA unit that wants the bus (the NES
    /// DMC sample fetch and OAM DMA) halts the CPU on a read: the bus
    /// then runs one stolen cycle (repeating the read of `addr`, an
    /// alignment cycle or the DMA's own access) and returns `true`, and
    /// the CPU samples its interrupt inputs as after any cycle, counts
    /// the cycle and calls again. Writes are never halted, so a DMA
    /// waits for the CPU's next read. The default returns `false`.
    fn dma_cycle(&mut self, addr: u16) -> bool {
        let _ = addr;
        false
    }
}

/// Interrupt input levels, `true` meaning asserted (the pins are active
/// low on the chip).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InterruptLines {
    /// IRQ, level triggered.
    pub irq: bool,
    /// NMI, edge triggered: the CPU latches a request when it sees the
    /// line asserted on a cycle after one where it was not.
    pub nmi: bool,
}

/// Interrupt state kept between [`Cpu::step`] calls (for save states).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InterruptState {
    /// An NMI edge was latched and not serviced yet.
    pub nmi_pending: bool,
    /// NMI level as last sampled, for the edge detector.
    pub nmi_line: bool,
    /// IRQ level as last sampled or set.
    pub irq_line: bool,
    /// The last instruction's poll requested an interrupt, so the next
    /// [`Cpu::step`] services one.
    pub due: bool,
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
    nmi_line: bool,
    irq_line: bool,
    /// Interrupt requested (NMI latched, or IRQ asserted with I clear)
    /// as sampled after the second-to-last and the last bus access so
    /// far. When an instruction ends, `polls[0]` decides whether an
    /// interrupt follows it.
    polls: [bool; 2],
    /// Cycles stolen by [`Bus::dma_cycle`] during the current step.
    stolen: u32,
    /// Whether a DMA halted the latest read (`SHX` and friends drop
    /// their `AND` when it halted the dummy read before the write).
    halted: bool,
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
            nmi_line: false,
            irq_line: false,
            polls: [false; 2],
            stolen: 0,
            halted: false,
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
        self.polls = [false; 2];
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

    /// Latches an NMI (edge triggered), as if it arrived in time for the
    /// last instruction's poll: it is serviced by the next [`Cpu::step`].
    /// For buses without [`Bus::interrupt_lines`].
    pub fn trigger_nmi(&mut self) {
        self.nmi_pending = true;
        self.polls[0] = true;
    }

    /// Sets the level of the IRQ line, as if it had that level at the last
    /// instruction's poll (judged with the current I flag): while it is
    /// asserted and I is clear, the next [`Cpu::step`] services an IRQ.
    /// For buses without [`Bus::interrupt_lines`], which overrides it on
    /// every bus access.
    pub fn set_irq(&mut self, asserted: bool) {
        self.irq_line = asserted;
        self.polls[0] = self.request();
    }

    /// Whether an NMI is latched and not yet serviced (for save states).
    pub fn nmi_pending(&self) -> bool {
        self.nmi_pending
    }

    /// Sets or clears the latched NMI and recomputes whether the next
    /// step services an interrupt, like [`Cpu::set_irq`] (use
    /// [`Cpu::trigger_nmi`] to raise one).
    pub fn set_nmi_pending(&mut self, pending: bool) {
        self.nmi_pending = pending;
        self.polls[0] = self.request();
    }

    /// Interrupt latches and input levels between steps (for save
    /// states).
    pub fn interrupt_state(&self) -> InterruptState {
        InterruptState {
            nmi_pending: self.nmi_pending,
            nmi_line: self.nmi_line,
            irq_line: self.irq_line,
            due: self.polls[0],
        }
    }

    /// Restores what [`Cpu::interrupt_state`] returned.
    pub fn set_interrupt_state(&mut self, state: InterruptState) {
        self.nmi_pending = state.nmi_pending;
        self.nmi_line = state.nmi_line;
        self.irq_line = state.irq_line;
        self.polls = [state.due; 2];
    }

    /// Level of the IRQ line as last set by [`Cpu::set_irq`].
    pub fn irq_line(&self) -> bool {
        self.irq_line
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

    /// Runs one instruction, or the interrupt sequence (NMI or IRQ) that
    /// the previous instruction's poll requested, and returns the cycles
    /// taken, including cycles stolen by DMA ([`Bus::dma_cycle`]).
    pub fn step(&mut self, bus: &mut impl Bus) -> Result<u32, Error> {
        self.stolen = 0;
        let result = self.run_one(bus);
        let stolen = self.stolen;
        self.cycles += u64::from(stolen);
        result.map(|cycles| cycles + stolen)
    }

    /// [`Cpu::step`] without the stolen DMA cycles.
    fn run_one(&mut self, bus: &mut impl Bus) -> Result<u32, Error> {
        if self.polls[0] {
            return Ok(self.hardware_interrupt(bus));
        }

        let addr = self.pc;
        let opcode = self.read(bus, addr);
        let Some(instr) = decode(opcode) else {
            return Err(Error::IllegalOpcode { opcode, addr });
        };
        self.pc = addr.wrapping_add(1);
        // JSR fetches its high address byte after pushing the return
        // address, so it does its own operand fetch.
        let (operand, crossed) = if instr.op == Op::Jsr {
            (0, false)
        } else {
            self.resolve(bus, instr)
        };
        let mut cycles = u32::from(instr.cycles);
        if crossed && instr.op.page_cross_penalty() {
            cycles += 1;
        }
        cycles += self.execute(bus, instr, operand, crossed);
        self.cycles += u64::from(cycles);
        Ok(cycles)
    }

    // ---- Bus cycles and interrupt polling ----

    /// Whether the interrupt inputs request an interrupt right now: an
    /// NMI is latched, or IRQ is asserted and not masked by I.
    fn request(&self) -> bool {
        self.nmi_pending || (self.irq_line && !self.flag(INTERRUPT))
    }

    /// One read cycle, then the interrupt sample at its end. A DMA
    /// halts the CPU here first; its stolen cycles sample the inputs too.
    fn read(&mut self, bus: &mut impl Bus, addr: u16) -> u8 {
        self.halted = false;
        while bus.dma_cycle(addr) {
            self.end_cycle(bus);
            self.stolen += 1;
            self.halted = true;
        }
        let value = bus.read(addr);
        self.end_cycle(bus);
        value
    }

    /// One write cycle, then the interrupt sample at its end.
    fn write(&mut self, bus: &mut impl Bus, addr: u16, value: u8) {
        bus.write(addr, value);
        self.end_cycle(bus);
    }

    /// Samples the interrupt inputs at the end of a cycle: the NMI edge
    /// detector latches a rising NMI level, and the request (with the I
    /// flag as it is now) is shifted into `polls`. Instructions change I
    /// after their last access, so `CLI`, `SEI` and `PLP` take effect
    /// after the poll on the second-to-last cycle, and `RTI`, which pulls
    /// P on its fourth of six cycles, before it.
    fn end_cycle(&mut self, bus: &mut impl Bus) {
        if let Some(lines) = bus.interrupt_lines() {
            if lines.nmi && !self.nmi_line {
                self.nmi_pending = true;
            }
            self.nmi_line = lines.nmi;
            self.irq_line = lines.irq;
        }
        self.polls = [self.polls[1], self.request()];
    }

    // ---- Helpers ----

    fn read16(&mut self, bus: &mut impl Bus, addr: u16) -> u16 {
        let lo = self.read(bus, addr);
        let hi = self.read(bus, addr.wrapping_add(1));
        u16::from_le_bytes([lo, hi])
    }

    /// Reads a little-endian pointer from the zero page; the high byte
    /// wraps from `$FF` to `$00`.
    fn read16_zp(&mut self, bus: &mut impl Bus, ptr: u8) -> u16 {
        let lo = self.read(bus, u16::from(ptr));
        let hi = self.read(bus, u16::from(ptr.wrapping_add(1)));
        u16::from_le_bytes([lo, hi])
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

    fn push(&mut self, bus: &mut impl Bus, value: u8) {
        self.write(bus, 0x0100 | u16::from(self.sp), value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        self.read(bus, 0x0100 | u16::from(self.sp))
    }

    fn push16(&mut self, bus: &mut impl Bus, value: u16) {
        let [lo, hi] = value.to_le_bytes();
        self.push(bus, hi);
        self.push(bus, lo);
    }

    /// The dummy read of the stack before a pull: the CPU reads `$0100 | SP`
    /// while it increments `SP`.
    fn stack_dummy_read(&mut self, bus: &mut impl Bus) {
        self.read(bus, 0x0100 | u16::from(self.sp));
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

    /// Pushes `PC` and `P` and jumps through the IRQ/BRK vector, or the
    /// NMI vector when an NMI has been latched by the time `PC` is pushed
    /// (it takes over a `BRK` or IRQ sequence and is then serviced;
    /// blargg's `cpu_interrupts_v2`). `brk` selects the B bit in the
    /// pushed copy of `P`.
    fn enter_interrupt(&mut self, bus: &mut impl Bus, brk: bool) {
        self.push16(bus, self.pc);
        let vector = if self.nmi_pending {
            self.nmi_pending = false;
            NMI_VECTOR
        } else {
            IRQ_VECTOR
        };
        let pushed = if brk { self.p | BREAK } else { self.p & !BREAK };
        self.push(bus, pushed | UNUSED);
        self.p |= INTERRUPT;
        self.pc = self.read16(bus, vector);
        // The sequence does not poll: the handler's first instruction
        // always runs, even when an NMI arrived after the vector was
        // chosen (it stays latched for that instruction's poll).
        self.polls = [false; 2];
    }

    fn hardware_interrupt(&mut self, bus: &mut impl Bus) -> u32 {
        // Two dummy reads of the next opcode byte, then the BRK sequence.
        self.read(bus, self.pc);
        self.read(bus, self.pc);
        self.enter_interrupt(bus, false);
        self.cycles += u64::from(INTERRUPT_CYCLES);
        INTERRUPT_CYCLES
    }

    /// Fetches the operand, performs the addressing mode's dummy reads and
    /// returns the effective address (for `Immediate`, the address of the
    /// operand byte; for `Relative`, the branch target) and whether
    /// indexing or branching crossed a page.
    fn resolve(&mut self, bus: &mut impl Bus, instr: Instr) -> (u16, bool) {
        let read_op = instr.op.page_cross_penalty();
        match instr.mode {
            Mode::Implied | Mode::Accumulator => {
                // One-byte instructions still read the next byte (for BRK
                // this is the padding byte).
                self.read(bus, self.pc);
                (0, false)
            }
            Mode::Immediate => {
                let addr = self.pc;
                self.pc = self.pc.wrapping_add(1);
                (addr, false)
            }
            Mode::ZeroPage => (u16::from(self.fetch(bus)), false),
            Mode::ZeroPageX | Mode::ZeroPageY => {
                let base = self.fetch(bus);
                // Dummy read of the base while the index is added.
                self.read(bus, u16::from(base));
                let index = if instr.mode == Mode::ZeroPageX {
                    self.x
                } else {
                    self.y
                };
                (u16::from(base.wrapping_add(index)), false)
            }
            Mode::Absolute => (self.fetch16(bus), false),
            Mode::AbsoluteX => {
                let base = self.fetch16(bus);
                self.index(bus, base, self.x, read_op)
            }
            Mode::AbsoluteY => {
                let base = self.fetch16(bus);
                self.index(bus, base, self.y, read_op)
            }
            Mode::Indirect => {
                let ptr = self.fetch16(bus);
                // Hardware bug: the high byte is fetched without carrying
                // into the pointer's high byte, so JMP ($10FF) reads $10FF
                // and $1000.
                let lo = self.read(bus, ptr);
                let hi = self.read(bus, (ptr & 0xFF00) | (ptr.wrapping_add(1) & 0x00FF));
                (u16::from_le_bytes([lo, hi]), false)
            }
            Mode::IndirectX => {
                let base = self.fetch(bus);
                self.read(bus, u16::from(base));
                (self.read16_zp(bus, base.wrapping_add(self.x)), false)
            }
            Mode::IndirectY => {
                let ptr = self.fetch(bus);
                let base = self.read16_zp(bus, ptr);
                self.index(bus, base, self.y, read_op)
            }
            Mode::Relative => {
                let offset = self.fetch(bus) as i8;
                let target = self.pc.wrapping_add_signed(i16::from(offset));
                (target, (target ^ self.pc) & 0xFF00 != 0)
            }
        }
    }

    /// Indexes `base` and performs the dummy read from the address with
    /// the unfixed high byte: only on a page cross for read instructions,
    /// always for stores and read-modify-write instructions.
    fn index(&mut self, bus: &mut impl Bus, base: u16, index: u8, read_op: bool) -> (u16, bool) {
        let (addr, crossed) = indexed(base, index);
        if crossed || !read_op {
            self.read(bus, (base & 0xFF00) | (addr & 0x00FF));
        }
        (addr, crossed)
    }

    /// Executes a decoded instruction. Returns extra cycles beyond the base
    /// count and the read page-cross penalty (only branches have any).
    fn execute(&mut self, bus: &mut impl Bus, instr: Instr, addr: u16, crossed: bool) -> u32 {
        let mode = instr.mode;
        match instr.op {
            // Loads and stores.
            Op::Lda => {
                self.a = self.read(bus, addr);
                self.set_zn(self.a);
            }
            Op::Ldx => {
                self.x = self.read(bus, addr);
                self.set_zn(self.x);
            }
            Op::Ldy => {
                self.y = self.read(bus, addr);
                self.set_zn(self.y);
            }
            Op::Lax => {
                let mut value = self.read(bus, addr);
                if mode == Mode::Immediate {
                    // Unstable `$AB` (LXA).
                    value &= self.a | UNSTABLE_MAGIC;
                }
                self.a = value;
                self.x = value;
                self.set_zn(value);
            }
            Op::Sta => self.write(bus, addr, self.a),
            Op::Stx => self.write(bus, addr, self.x),
            Op::Sty => self.write(bus, addr, self.y),
            Op::Sax => self.write(bus, addr, self.a & self.x),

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
                self.stack_dummy_read(bus);
                self.a = self.pull(bus);
                self.set_zn(self.a);
            }
            Op::Plp => {
                self.stack_dummy_read(bus);
                let value = self.pull(bus);
                self.set_p_from_stack(value);
            }

            // Logic and arithmetic.
            Op::And => {
                self.a &= self.read(bus, addr);
                self.set_zn(self.a);
            }
            Op::Ora => {
                self.a |= self.read(bus, addr);
                self.set_zn(self.a);
            }
            Op::Eor => {
                self.a ^= self.read(bus, addr);
                self.set_zn(self.a);
            }
            Op::Bit => {
                let value = self.read(bus, addr);
                self.set_flag(ZERO, self.a & value == 0);
                self.set_flag(OVERFLOW, value & 0x40 != 0);
                self.set_flag(NEGATIVE, value & 0x80 != 0);
            }
            Op::Adc => {
                let value = self.read(bus, addr);
                self.adc(value);
            }
            Op::Sbc => {
                let value = self.read(bus, addr);
                self.sbc(value);
            }
            Op::Cmp => {
                let value = self.read(bus, addr);
                self.compare(self.a, value);
            }
            Op::Cpx => {
                let value = self.read(bus, addr);
                self.compare(self.x, value);
            }
            Op::Cpy => {
                let value = self.read(bus, addr);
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

            // Unofficial immediate and stack-pointer combos.
            Op::Anc => {
                self.a &= self.read(bus, addr);
                self.set_zn(self.a);
                self.set_flag(CARRY, self.a & 0x80 != 0);
            }
            Op::Alr => {
                let value = self.a & self.read(bus, addr);
                self.a = self.lsr(value);
                self.set_zn(self.a);
            }
            Op::Arr => {
                let value = self.read(bus, addr);
                self.arr(value);
            }
            Op::Axs => {
                let value = self.read(bus, addr);
                let ax = self.a & self.x;
                self.set_flag(CARRY, ax >= value);
                self.x = ax.wrapping_sub(value);
                self.set_zn(self.x);
            }
            Op::Las => {
                let value = self.read(bus, addr) & self.sp;
                self.a = value;
                self.x = value;
                self.sp = value;
                self.set_zn(value);
            }
            Op::Xaa => {
                let value = self.read(bus, addr);
                self.a = (self.a | UNSTABLE_MAGIC) & self.x & value;
                self.set_zn(self.a);
            }

            // Unofficial unstable stores.
            Op::Ahx => self.unstable_store(bus, addr, self.y, crossed, self.a & self.x),
            Op::Shx => self.unstable_store(bus, addr, self.y, crossed, self.x),
            Op::Shy => self.unstable_store(bus, addr, self.x, crossed, self.y),
            Op::Tas => {
                self.sp = self.a & self.x;
                self.unstable_store(bus, addr, self.y, crossed, self.sp);
            }

            // Jumps and calls.
            Op::Jmp => self.pc = addr,
            Op::Jsr => {
                // Bus order: low byte, dummy stack read, push PCH and PCL
                // (the address of the high byte, i.e. the last byte of the
                // JSR), then fetch the high byte.
                let lo = self.fetch(bus);
                self.stack_dummy_read(bus);
                self.push16(bus, self.pc);
                let hi = self.read(bus, self.pc);
                self.pc = u16::from_le_bytes([lo, hi]);
            }
            Op::Rts => {
                self.stack_dummy_read(bus);
                let ret = self.pull16(bus);
                // Dummy read of the pulled address while PC increments.
                self.read(bus, ret);
                self.pc = ret.wrapping_add(1);
            }
            Op::Rti => {
                self.stack_dummy_read(bus);
                let value = self.pull(bus);
                self.set_p_from_stack(value);
                self.pc = self.pull16(bus);
            }
            Op::Brk => {
                // BRK has a padding byte (already read by `resolve`): the
                // pushed return address is the opcode address + 2.
                self.pc = self.pc.wrapping_add(1);
                self.enter_interrupt(bus, true);
            }

            // Branches.
            Op::Bcc => return self.branch(bus, !self.flag(CARRY), addr, crossed),
            Op::Bcs => return self.branch(bus, self.flag(CARRY), addr, crossed),
            Op::Bne => return self.branch(bus, !self.flag(ZERO), addr, crossed),
            Op::Beq => return self.branch(bus, self.flag(ZERO), addr, crossed),
            Op::Bpl => return self.branch(bus, !self.flag(NEGATIVE), addr, crossed),
            Op::Bmi => return self.branch(bus, self.flag(NEGATIVE), addr, crossed),
            Op::Bvc => return self.branch(bus, !self.flag(OVERFLOW), addr, crossed),
            Op::Bvs => return self.branch(bus, self.flag(OVERFLOW), addr, crossed),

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
                    self.read(bus, addr);
                }
            }
        }
        0
    }

    /// Taken branches cost one extra cycle, two when crossing a page. Each
    /// extra cycle is a dummy read: first of the next opcode, then of the
    /// target with the unfixed high byte.
    ///
    /// Branches poll interrupts before their second cycle (the operand
    /// fetch) and, when taken across a page, again before the fixup
    /// cycle, never before the third cycle (NESdev wiki, "CPU
    /// interrupts"). So a request that first shows up on the operand
    /// fetch, or on DMA cycles halting the third cycle, waits for the
    /// next instruction unless the page-cross poll sees it (blargg's
    /// `5-branch_delays_irq`, AccuracyCoin's "Interrupt flag latency"
    /// errors A and B), and a request seen by the first poll is kept
    /// even if it is gone by the second (error E).
    fn branch(&mut self, bus: &mut impl Bus, taken: bool, target: u16, crossed: bool) -> u32 {
        if !taken {
            return 0;
        }
        // The poll before the operand fetch (after any DMA cycles
        // halting it).
        let first = self.polls[0];
        self.read(bus, self.pc);
        if crossed {
            self.read(bus, (self.pc & 0xFF00) | (target & 0x00FF));
            self.polls[0] |= first;
        } else {
            self.polls[0] = first;
        }
        self.pc = target;
        if crossed { 2 } else { 1 }
    }

    /// `AHX`/`SHX`/`SHY`/`TAS`: stores `value & (H + 1)`, where `H` is the
    /// high byte of the unindexed base address. When indexing crosses a
    /// page, `value & (H + 1)` also replaces the target's high byte.
    ///
    /// When a DMA halted the dummy read just before the write (RDY low
    /// two cycles before it), the stored value is the plain register,
    /// without the `AND`; the high byte of a page-crossing target is
    /// still corrupted (NESdev wiki, "Programming with unofficial
    /// opcodes"; lidnariq's `shxdma` test on the NESdev forum;
    /// AccuracyCoin's SH* RDY subtests; Mesen 2's `SyaSxaAxa`).
    fn unstable_store(
        &mut self,
        bus: &mut impl Bus,
        addr: u16,
        index: u8,
        crossed: bool,
        value: u8,
    ) {
        let base_hi = (addr.wrapping_sub(u16::from(index)) >> 8) as u8;
        let masked = value & base_hi.wrapping_add(1);
        let target = if crossed {
            (u16::from(masked) << 8) | (addr & 0x00FF)
        } else {
            addr
        };
        let stored = if self.halted { value } else { masked };
        self.write(bus, target, stored);
    }

    /// Read-modify-write on memory, including the dummy write of the
    /// unmodified value that NMOS parts perform. Returns the new value.
    fn rmw(&mut self, bus: &mut impl Bus, addr: u16, f: impl FnOnce(&mut Self, u8) -> u8) -> u8 {
        let old = self.read(bus, addr);
        self.write(bus, addr, old);
        let new = f(self, old);
        self.write(bus, addr, new);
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

    /// `ARR`: `AND #imm` then `ROR A`, with C and V taken from bits 6 and
    /// 5 of the result. In NMOS decimal mode it also applies a BCD fixup
    /// (64doc).
    fn arr(&mut self, value: u8) {
        let and = self.a & value;
        let carry_in = u8::from(self.flag(CARRY));
        let result = (and >> 1) | (carry_in << 7);
        if !self.decimal_active() {
            self.a = result;
            self.set_zn(result);
            self.set_flag(CARRY, result & 0x40 != 0);
            self.set_flag(OVERFLOW, ((result >> 6) ^ (result >> 5)) & 1 != 0);
            return;
        }
        // N reflects the old carry and Z the rotated value, both before
        // the fixup.
        self.set_zn(result);
        self.set_flag(OVERFLOW, (and ^ result) & 0x40 != 0);
        let (lo, hi) = (and & 0x0F, and >> 4);
        let mut a = result;
        if lo + (lo & 1) > 5 {
            a = (a & 0xF0) | (a.wrapping_add(6) & 0x0F);
        }
        let carry = hi + (hi & 1) > 5;
        if carry {
            a = a.wrapping_add(0x60);
        }
        self.set_flag(CARRY, carry);
        self.a = a;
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
