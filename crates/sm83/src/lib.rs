//! Sharp SM83 CPU core (the CPU of the Game Boy and Game Boy Color).
//!
//! This crate has no dependencies and performs no I/O, so it is `no_std`.
//! Memory, devices and interrupt lines live behind the [`Bus`] trait;
//! [`Cpu::step`] runs one instruction (or dispatches one interrupt, or
//! idles one M-cycle while halted or stopped) and returns the number of
//! M-cycles it took (one M-cycle is 4 T-cycles, or clock ticks, at normal
//! speed).
//!
//! # Timing model
//!
//! Every M-cycle of an instruction is reported to the bus, in hardware
//! order:
//!
//! - a memory cycle calls [`Bus::tick`] and then [`Bus::read`] or
//!   [`Bus::write`] once;
//! - an internal cycle (no memory access, for example the extra cycle of
//!   `PUSH`, a taken `JR` or a 16-bit `INC`) calls only [`Bus::tick`].
//!
//! So `tick` is called exactly once per M-cycle and the system can advance
//! its timer, PPU, DMA and serial port there, and see the access that
//! ends the cycle right after. The number of `tick` calls in one
//! [`Cpu::step`] equals its return value.
//!
//! # Interrupts
//!
//! `IE` (`$FFFF`) and `IF` (`$FF0F`) belong to the system, not the CPU.
//! The CPU asks for [`Bus::pending_interrupts`] (`IE & IF & $1F`) and
//! calls [`Bus::acknowledge_interrupt`] with the single bit it dispatches
//! so the system clears it in `IF`. These queries are not memory cycles
//! and do not call `tick`.
//!
//! Interrupts are sampled at the end of the opcode fetch M-cycle, the
//! moment the opcode would be read: [`Cpu::step`] ticks the fetch cycle,
//! then either reads the opcode or turns the cycle into the first of the
//! 5 dispatch cycles. So an interrupt raised during the fetch cycle is
//! taken before that instruction. While halted the CPU samples
//! [`Bus::halt_pending_interrupts`] instead (a DMG samples in the middle
//! of each M-cycle); the timing follows SameBoy and Mooneye's
//! `di_timing`, `halt_ime*_timing*` and `ppu/intr_*` tests.
//!
//! Behavior implemented:
//!
//! - `EI` enables `IME` after the following instruction (`EI; DI` keeps
//!   interrupts off); `RETI` enables it at once; `DI` cancels a pending
//!   `EI`.
//! - Dispatch takes 5 M-cycles: the aborted opcode fetch, two internal
//!   cycles and the push of `PC` (high byte first). Priority is the
//!   lowest bit: VBlank `$40`, LCD STAT `$48`, Timer `$50`, Serial `$58`,
//!   Joypad `$60`. The vector is chosen after the high byte is pushed, so
//!   a push that overwrites `IE` can cancel the dispatch (`PC = $0000`), as
//!   Mooneye's `ie_push` test expects.
//! - `HALT` stops fetching until `IE & IF` is non-zero. Each halted
//!   [`Cpu::step`] is one M-cycle; the one that sees the interrupt
//!   continues with the dispatch (`IME` set, 4 more cycles) or the next
//!   instruction (`IME` clear, its fetch read ends the cycle). The first
//!   halted cycle samples at its end (the end of `HALT`), the second does
//!   not sample, later ones use [`Bus::halt_pending_interrupts`]. With
//!   `IME` clear and
//!   an interrupt already pending, `HALT` does not halt and the next opcode
//!   byte is read twice (the HALT bug). After `EI; HALT` with an interrupt
//!   pending, the interrupt returns to the `HALT` itself.
//! - `STOP` is two bytes long (the second byte is skipped without a bus
//!   access). It first calls [`Bus::stop`]: on the Game Boy Color the
//!   system performs the speed switch there when `KEY1` bit 0 is armed and
//!   returns `true`, and execution continues. Otherwise the CPU sets
//!   [`Cpu::stopped`]; each [`Cpu::step`] then idles one M-cycle until the
//!   system clears the flag (for example on a joypad press).
//!
//! The eleven unused opcodes (`D3 DB DD E3 E4 EB EC ED F4 FC FD`) lock up
//! real hardware. Here they return [`Error::IllegalOpcode`] with `PC` left
//! at the opcode, so every further `step` reports the same error.
//!
//! Validated against SingleStepTests/sm83 (registers, RAM, M-cycle counts
//! and bus access order) and Blargg's `cpu_instrs`. References: Pan Docs
//! ("CPU Instruction Set", "Interrupts", "halt", "Power Up Sequence") and
//! Gekkio's "Game Boy: Complete Technical Reference" (M-cycle breakdown
//! per instruction).

#![no_std]

mod exec;

#[cfg(test)]
mod tests;

use core::fmt;

/// Bit masks for the flag register `F` (the low nibble is always zero).
pub mod flags {
    /// Zero.
    pub const ZERO: u8 = 0x80;
    /// Subtract (BCD).
    pub const SUBTRACT: u8 = 0x40;
    /// Half carry (BCD).
    pub const HALF_CARRY: u8 = 0x20;
    /// Carry.
    pub const CARRY: u8 = 0x10;
}

/// Interrupt bits in `IE`/`IF`, in priority order (lowest bit first).
pub mod interrupts {
    pub const VBLANK: u8 = 0x01;
    pub const LCD_STAT: u8 = 0x02;
    pub const TIMER: u8 = 0x04;
    pub const SERIAL: u8 = 0x08;
    pub const JOYPAD: u8 = 0x10;
    /// All five sources.
    pub const ALL: u8 = 0x1F;
}

/// M-cycles taken by an interrupt dispatch, including the aborted opcode
/// fetch (or the halted cycle that woke the CPU).
pub const INTERRUPT_MCYCLES: u32 = 5;

/// Memory, devices and interrupt lines as seen by the CPU.
///
/// See the crate documentation for the timing model: the CPU calls
/// [`Bus::tick`] once per M-cycle, immediately before the access of that
/// cycle if it has one.
pub trait Bus {
    /// Reads one byte (the access of a memory M-cycle). Takes `&mut self`
    /// because reads can have side effects.
    fn read(&mut self, addr: u16) -> u8;

    /// Writes one byte (the access of a memory M-cycle).
    fn write(&mut self, addr: u16, value: u8);

    /// Advances the rest of the system by one M-cycle (4 clock ticks at
    /// normal speed, which the system scales for CGB double speed).
    fn tick(&mut self);

    /// Requested and enabled interrupts: `IE & IF & $1F`.
    fn pending_interrupts(&mut self) -> u8;

    /// `IE & IF & $1F` as a halted CPU samples it during the M-cycle that
    /// was just ticked. A DMG samples in the middle of the cycle, a CGB at
    /// its start. Defaults to [`Bus::pending_interrupts`] (the end of the
    /// cycle).
    fn halt_pending_interrupts(&mut self) -> u8 {
        self.pending_interrupts()
    }

    /// Clears the given single bit in `IF`: the CPU is dispatching it.
    fn acknowledge_interrupt(&mut self, mask: u8);

    /// Called when `STOP` executes. Return `true` when the system handled
    /// it as a CGB speed switch (`KEY1` bit 0 armed): the CPU then simply
    /// continues. Return `false` (the default) to enter stop mode
    /// ([`Cpu::stopped`]).
    fn stop(&mut self) -> bool {
        false
    }
}

/// Errors reported by the CPU. The core never panics on bad program data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// `opcode` at `addr` is one of the eleven unused opcodes, which hang
    /// real hardware. `pc` is left pointing at the opcode.
    IllegalOpcode { opcode: u8, addr: u16 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::IllegalOpcode { opcode, addr } => {
                write!(f, "illegal opcode {opcode:02X} at {addr:04X}")
            }
        }
    }
}

impl core::error::Error for Error {}

/// SM83 state.
///
/// Fields are public so debuggers, tests, save states and the system can
/// inspect and poke the state directly. The low nibble of `f` is kept at
/// zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cpu {
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    pub sp: u16,
    pub pc: u16,
    /// Interrupt master enable.
    pub ime: bool,
    /// An `EI` ran: `IME` is set after the next instruction.
    pub ei_pending: bool,
    /// In `HALT`, waiting for `IE & IF != 0`.
    pub halted: bool,
    /// HALT bug armed: the next opcode fetch does not increment `PC`.
    pub halt_bug: bool,
    /// Halted M-cycles since `HALT`, saturating at 2 (picks how the
    /// halted CPU samples interrupts).
    pub halt_cycles: u8,
    /// In `STOP` mode. The system clears it to resume (for example on a
    /// joypad press); while set, [`Cpu::step`] idles one M-cycle.
    pub stopped: bool,
    /// Total M-cycles executed since construction.
    pub mcycles: u64,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Cpu {
    /// All registers zero, `IME` off, `PC = $0000`: the state the boot ROM
    /// starts from.
    pub fn new() -> Self {
        Cpu {
            a: 0,
            f: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            h: 0,
            l: 0,
            sp: 0,
            pc: 0,
            ime: false,
            ei_pending: false,
            halted: false,
            halt_bug: false,
            halt_cycles: 0,
            stopped: false,
            mcycles: 0,
        }
    }

    /// State after the DMG boot ROM hands over at `$0100` (Pan Docs
    /// "Power Up Sequence"): `A = $01`, `F = $B0` (H and C are clear when
    /// the cartridge header checksum at `$014D` is `$00`), `BC = $0013`,
    /// `DE = $00D8`, `HL = $014D`, `SP = $FFFE`.
    pub fn post_boot_dmg(header_checksum: u8) -> Self {
        let f = if header_checksum == 0 {
            flags::ZERO
        } else {
            flags::ZERO | flags::HALF_CARRY | flags::CARRY
        };
        Self::post_boot([0x01, f, 0x00, 0x13, 0x00, 0xD8, 0x01, 0x4D])
    }

    /// State after the CGB boot ROM hands over at `$0100` for a CGB game:
    /// `A = $11`, `F = $80`, `BC = $0000`, `DE = $FF56`, `HL = $000D`,
    /// `SP = $FFFE`. `A = $11` is how games detect a Game Boy Color.
    pub fn post_boot_cgb() -> Self {
        Self::post_boot([0x11, flags::ZERO, 0x00, 0x00, 0xFF, 0x56, 0x00, 0x0D])
    }

    /// State after the CGB boot ROM hands over for a DMG game
    /// (compatibility mode): `A = $11`, `F = $80`, `C = $00`, `DE = $0008`,
    /// `SP = $FFFE`. `b` is computed by the system: the sum of the 16
    /// title bytes (`$0134-$0143`) when the old licensee code is `$01`, or
    /// it is `$33` and the new licensee code is `"01"`; `$00` otherwise.
    /// `HL` is `$991A` when `b` is `$43` or `$58`, `$007C` otherwise.
    pub fn post_boot_cgb_dmg_mode(b: u8) -> Self {
        let (h, l) = if b == 0x43 || b == 0x58 {
            (0x99, 0x1A)
        } else {
            (0x00, 0x7C)
        };
        Self::post_boot([0x11, flags::ZERO, b, 0x00, 0x00, 0x08, h, l])
    }

    fn post_boot([a, f, b, c, d, e, h, l]: [u8; 8]) -> Self {
        Cpu {
            a,
            f,
            b,
            c,
            d,
            e,
            h,
            l,
            sp: 0xFFFE,
            pc: 0x0100,
            ..Self::new()
        }
    }

    pub fn af(&self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }

    pub fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }

    pub fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }

    pub fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }

    /// Sets `AF`; the low nibble of `F` is forced to zero.
    pub fn set_af(&mut self, v: u16) {
        let [a, f] = v.to_be_bytes();
        self.a = a;
        self.f = f & 0xF0;
    }

    pub fn set_bc(&mut self, v: u16) {
        [self.b, self.c] = v.to_be_bytes();
    }

    pub fn set_de(&mut self, v: u16) {
        [self.d, self.e] = v.to_be_bytes();
    }

    pub fn set_hl(&mut self, v: u16) {
        [self.h, self.l] = v.to_be_bytes();
    }

    /// Returns whether the given flag mask is set in `F`.
    pub fn flag(&self, mask: u8) -> bool {
        self.f & mask != 0
    }

    /// Sets or clears the given flag mask in `F`.
    pub fn set_flag(&mut self, mask: u8, on: bool) {
        if on {
            self.f |= mask;
        } else {
            self.f &= !mask;
        }
    }

    /// Runs one instruction, dispatches one pending interrupt, or idles
    /// one M-cycle while halted or stopped. Returns the M-cycles taken.
    pub fn step(&mut self, bus: &mut impl Bus) -> Result<u32, Error> {
        let start = self.mcycles;
        if self.stopped {
            self.idle(bus);
            return Ok(1);
        }
        // The opcode fetch cycle (or one halted cycle). Interrupts are
        // sampled where its read would happen.
        self.idle(bus);
        if self.halted {
            let pending = match self.halt_cycles {
                // The end of `HALT` itself.
                0 => bus.pending_interrupts(),
                // Nothing new to see until the next cycle's sample.
                1 => 0,
                _ => bus.halt_pending_interrupts(),
            };
            self.halt_cycles = self.halt_cycles.saturating_add(1).min(2);
            if pending & interrupts::ALL == 0 {
                return Ok(1);
            }
            self.halted = false;
        }
        if self.ime && bus.pending_interrupts() & interrupts::ALL != 0 {
            self.dispatch(bus);
            return Ok(self.elapsed(start));
        }
        let ei_applied = self.ei_pending;
        if ei_applied {
            self.ei_pending = false;
            self.ime = true;
        }
        let opcode_addr = self.pc;
        let opcode = self.read_opcode(bus);
        if let Err(e) = self.execute(bus, opcode, ei_applied) {
            self.pc = opcode_addr;
            return Err(e);
        }
        Ok(self.elapsed(start))
    }

    fn elapsed(&self, start: u64) -> u32 {
        // One step is at most 6 M-cycles, so this never truncates.
        (self.mcycles - start) as u32
    }

    /// Interrupt dispatch after the aborted opcode fetch cycle: 2 internal
    /// cycles, then push PC (high byte first); the next step fetches from
    /// the vector. The vector is picked after the high byte is pushed: if
    /// that write cleared the request (a push into `IE`), no interrupt is
    /// acknowledged and PC becomes `$0000`.
    fn dispatch(&mut self, bus: &mut impl Bus) {
        self.ime = false;
        self.idle(bus);
        self.idle(bus);
        let [hi, lo] = self.pc.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        self.write_cycle(bus, self.sp, hi);
        let pending = bus.pending_interrupts() & interrupts::ALL;
        self.sp = self.sp.wrapping_sub(1);
        self.write_cycle(bus, self.sp, lo);
        self.pc = if pending == 0 {
            0x0000
        } else {
            // Lowest set bit = highest priority.
            let index = pending.trailing_zeros();
            bus.acknowledge_interrupt(1 << index);
            0x0040 + 8 * index as u16
        };
    }

    // Cycle helpers: each is exactly one M-cycle.

    fn idle(&mut self, bus: &mut impl Bus) {
        self.mcycles += 1;
        bus.tick();
    }

    fn read_cycle(&mut self, bus: &mut impl Bus, addr: u16) -> u8 {
        self.mcycles += 1;
        bus.tick();
        bus.read(addr)
    }

    fn write_cycle(&mut self, bus: &mut impl Bus, addr: u16, value: u8) {
        self.mcycles += 1;
        bus.tick();
        bus.write(addr, value);
    }

    /// Reads the opcode at the end of the fetch cycle [`Cpu::step`]
    /// already ticked.
    fn read_opcode(&mut self, bus: &mut impl Bus) -> u8 {
        let op = bus.read(self.pc);
        if self.halt_bug {
            self.halt_bug = false;
        } else {
            self.pc = self.pc.wrapping_add(1);
        }
        op
    }
}
