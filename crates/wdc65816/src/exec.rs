//! Addressing modes and the opcode decoder/executor.
//!
//! Internal (`IO`) cycle addresses follow the bus traces of the
//! SingleStepTests: the operand byte for direct page and stack-relative
//! penalties, the next program byte for implied instructions, and the
//! unfixed `bank:hi:(lo + index)` address for indexed penalties.

use super::flags::*;
use super::{ADDR_MASK, Bus, Cpu, RunState, vectors};

/// Data addressing modes (everything that yields a memory operand).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// `dp`
    Dp,
    /// `dp,X`
    DpX,
    /// `dp,Y`
    DpY,
    /// `(dp)`
    DpInd,
    /// `(dp,X)`
    DpIndX,
    /// `(dp),Y`
    DpIndY,
    /// `[dp]`
    DpIndLong,
    /// `[dp],Y`
    DpIndLongY,
    /// `abs`
    Abs,
    /// `abs,X`
    AbsX,
    /// `abs,Y`
    AbsY,
    /// `long`
    Long,
    /// `long,X`
    LongX,
    /// `sr,S`
    Sr,
    /// `(sr,S),Y`
    SrIndY,
}

/// Effective address. `bank0` addresses (direct page, stack relative)
/// wrap at 16 bits when the second byte of a 16-bit operand is accessed;
/// other data addresses carry into the next bank.
#[derive(Debug, Clone, Copy)]
struct Ea {
    addr: u32,
    bank0: bool,
}

impl Ea {
    fn data(addr: u32) -> Self {
        Ea {
            addr: addr & ADDR_MASK,
            bank0: false,
        }
    }

    fn bank0(addr: u16) -> Self {
        Ea {
            addr: u32::from(addr),
            bank0: true,
        }
    }

    fn next(self) -> u32 {
        if self.bank0 {
            (self.addr + 1) & 0xFFFF
        } else {
            (self.addr + 1) & ADDR_MASK
        }
    }
}

/// Group-1 operations (`ORA` .. `SBC`), selected by opcode bits 5-7.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alu {
    Ora,
    And,
    Eor,
    Adc,
    Sta,
    Lda,
    Cmp,
    Sbc,
}

/// Read-modify-write operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rmw {
    Asl,
    Rol,
    Lsr,
    Ror,
    Inc,
    Dec,
    Tsb,
    Trb,
}

/// Mode of a group-1 opcode (low five bits); `None` for immediate.
fn group1_mode(opcode: u8) -> Option<Mode> {
    Some(match opcode & 0x1F {
        0x01 => Mode::DpIndX,
        0x03 => Mode::Sr,
        0x05 => Mode::Dp,
        0x07 => Mode::DpIndLong,
        0x0D => Mode::Abs,
        0x0F => Mode::Long,
        0x11 => Mode::DpIndY,
        0x12 => Mode::DpInd,
        0x13 => Mode::SrIndY,
        0x15 => Mode::DpX,
        0x17 => Mode::DpIndLongY,
        0x19 => Mode::AbsY,
        0x1D => Mode::AbsX,
        0x1F => Mode::LongX,
        _ => return None,
    })
}

/// Width masks for 8 or 16-bit operations: (value mask, sign bit).
fn width(wide: bool) -> (u16, u16) {
    if wide {
        (0xFFFF, 0x8000)
    } else {
        (0x00FF, 0x0080)
    }
}

impl Cpu {
    // ---- Addressing ----

    /// Direct page address with the emulation-mode page wrap: when `E` is
    /// set and `DL = 0`, `offset` (operand plus index) stays in the page.
    fn dp_addr(&self, offset: u16) -> u16 {
        if self.e && self.d & 0xFF == 0 {
            self.d | (offset & 0xFF)
        } else {
            self.d.wrapping_add(offset)
        }
    }

    /// Direct page address without the emulation page wrap (`[dp]`,
    /// `[dp],Y`, `PEI`).
    fn dp_addr_n(&self, offset: u16) -> u16 {
        self.d.wrapping_add(offset)
    }

    /// Fetches a direct page operand and takes the `DL != 0` penalty.
    fn fetch_dp(&mut self, bus: &mut impl Bus) -> u16 {
        let offset = self.fetch(bus);
        if self.d & 0xFF != 0 {
            self.io(bus, self.last_fetch_addr());
        }
        u16::from(offset)
    }

    /// Indexes a data address and takes the penalty cycle: always for
    /// writes, read-modify-write and 16-bit index registers, otherwise
    /// only when the low byte carries.
    fn indexed(&mut self, bus: &mut impl Bus, base: u32, index: u16, write: bool) -> Ea {
        let low = (base & 0xFF) + (u32::from(index) & 0xFF);
        if write || !self.x8() || low > 0xFF {
            self.io(bus, (base & 0xFF_FF00) | (low & 0xFF));
        }
        Ea::data(base + u32::from(index))
    }

    fn data_bank(&self) -> u32 {
        u32::from(self.dbr) << 16
    }

    /// Fetches the operand of `mode` and returns the effective address.
    /// `write` is set for stores and read-modify-write instructions.
    fn ea(&mut self, bus: &mut impl Bus, mode: Mode, write: bool) -> Ea {
        match mode {
            Mode::Dp => {
                let offset = self.fetch_dp(bus);
                Ea::bank0(self.dp_addr(offset))
            }
            Mode::DpX | Mode::DpY => {
                let offset = self.fetch_dp(bus);
                self.io(bus, self.last_fetch_addr());
                let index = if mode == Mode::DpX { self.x } else { self.y };
                Ea::bank0(self.dp_addr(offset.wrapping_add(index)))
            }
            Mode::DpInd => {
                let offset = self.fetch_dp(bus);
                let ptr = self.read_dp_ptr(bus, offset);
                Ea::data(self.data_bank() | u32::from(ptr))
            }
            Mode::DpIndX => {
                let offset = self.fetch_dp(bus);
                self.io(bus, self.last_fetch_addr());
                let ptr = self.read_dp_ptr(bus, offset.wrapping_add(self.x));
                Ea::data(self.data_bank() | u32::from(ptr))
            }
            Mode::DpIndY => {
                let offset = self.fetch_dp(bus);
                let ptr = self.read_dp_ptr(bus, offset);
                self.indexed(bus, self.data_bank() | u32::from(ptr), self.y, write)
            }
            Mode::DpIndLong | Mode::DpIndLongY => {
                let offset = self.fetch_dp(bus);
                let lo = self.read(bus, u32::from(self.dp_addr_n(offset)));
                let hi = self.read(bus, u32::from(self.dp_addr_n(offset.wrapping_add(1))));
                let bank = self.read(bus, u32::from(self.dp_addr_n(offset.wrapping_add(2))));
                let base = u32::from_le_bytes([lo, hi, bank, 0]);
                let index = if mode == Mode::DpIndLongY { self.y } else { 0 };
                Ea::data(base + u32::from(index))
            }
            Mode::Abs => {
                let aa = self.fetch16(bus);
                Ea::data(self.data_bank() | u32::from(aa))
            }
            Mode::AbsX | Mode::AbsY => {
                let aa = self.fetch16(bus);
                let index = if mode == Mode::AbsX { self.x } else { self.y };
                self.indexed(bus, self.data_bank() | u32::from(aa), index, write)
            }
            Mode::Long | Mode::LongX => {
                let aa = self.fetch16(bus);
                let bank = self.fetch(bus);
                let base = (u32::from(bank) << 16) | u32::from(aa);
                let index = if mode == Mode::LongX { self.x } else { 0 };
                Ea::data(base + u32::from(index))
            }
            Mode::Sr => {
                let offset = self.fetch(bus);
                self.io(bus, self.last_fetch_addr());
                Ea::bank0(self.s.wrapping_add(u16::from(offset)))
            }
            Mode::SrIndY => {
                let offset = self.fetch(bus);
                self.io(bus, self.last_fetch_addr());
                let at = self.s.wrapping_add(u16::from(offset));
                let lo = self.read(bus, u32::from(at));
                let hi_at = at.wrapping_add(1);
                let hi = self.read(bus, u32::from(hi_at));
                self.io(bus, u32::from(hi_at));
                let ptr = u16::from_le_bytes([lo, hi]);
                Ea::data((self.data_bank() | u32::from(ptr)) + u32::from(self.y))
            }
        }
    }

    /// Reads a 16-bit pointer from the direct page (with the emulation
    /// page wrap between its two bytes).
    fn read_dp_ptr(&mut self, bus: &mut impl Bus, offset: u16) -> u16 {
        let lo = self.read(bus, u32::from(self.dp_addr(offset)));
        let hi = self.read(bus, u32::from(self.dp_addr(offset.wrapping_add(1))));
        u16::from_le_bytes([lo, hi])
    }

    fn read_ea(&mut self, bus: &mut impl Bus, ea: Ea, wide: bool) -> u16 {
        let lo = self.read(bus, ea.addr);
        let hi = if wide { self.read(bus, ea.next()) } else { 0 };
        u16::from_le_bytes([lo, hi])
    }

    fn write_ea(&mut self, bus: &mut impl Bus, ea: Ea, value: u16, wide: bool) {
        let [lo, hi] = value.to_le_bytes();
        self.write(bus, ea.addr, lo);
        if wide {
            self.write(bus, ea.next(), hi);
        }
    }

    /// Reads an `M`-width operand: immediate when `mode` is `None`.
    fn operand_m(&mut self, bus: &mut impl Bus, mode: Option<Mode>) -> u16 {
        self.operand(bus, mode, !self.m8())
    }

    /// Reads an `X`-width operand: immediate when `mode` is `None`.
    fn operand_x(&mut self, bus: &mut impl Bus, mode: Option<Mode>) -> u16 {
        self.operand(bus, mode, !self.x8())
    }

    fn operand(&mut self, bus: &mut impl Bus, mode: Option<Mode>, wide: bool) -> u16 {
        match mode {
            None => {
                let lo = self.fetch(bus);
                let hi = if wide { self.fetch(bus) } else { 0 };
                u16::from_le_bytes([lo, hi])
            }
            Some(mode) => {
                let ea = self.ea(bus, mode, false);
                self.read_ea(bus, ea, wide)
            }
        }
    }

    fn store(&mut self, bus: &mut impl Bus, mode: Mode, value: u16, wide: bool) {
        let ea = self.ea(bus, mode, true);
        self.write_ea(bus, ea, value, wide);
    }

    // ---- Flags and registers ----

    fn set_nz(&mut self, value: u16, wide: bool) {
        let (mask, sign) = width(wide);
        self.set_flag(ZERO, value & mask == 0);
        self.set_flag(NEGATIVE, value & sign != 0);
    }

    /// Writes the accumulator at `M` width (8-bit keeps `B`) and sets N/Z.
    fn set_a(&mut self, value: u16) {
        if self.m8() {
            self.a = (self.a & 0xFF00) | (value & 0xFF);
            self.set_nz(value, false);
        } else {
            self.a = value;
            self.set_nz(value, true);
        }
    }

    /// Returns an index value truncated to `X` width and sets N/Z.
    fn index_value(&mut self, value: u16) -> u16 {
        let wide = !self.x8();
        let value = if wide { value } else { value & 0xFF };
        self.set_nz(value, wide);
        value
    }

    fn compare(&mut self, reg: u16, value: u16, wide: bool) {
        let (mask, _) = width(wide);
        let (reg, value) = (reg & mask, value & mask);
        self.set_flag(CARRY, reg >= value);
        self.set_nz(reg.wrapping_sub(value), wide);
    }

    /// `ADC` (and `SBC` with `sub`) at `M` width, binary or decimal.
    /// Decimal mode adjusts one nibble at a time like the hardware; `V`
    /// is computed before the final (top nibble) adjustment.
    fn add_with_carry(&mut self, value: u16, sub: bool) {
        let wide = !self.m8();
        let (mask, sign) = width(wide);
        let a = i32::from(self.a & mask);
        let data = i32::from(if sub { !value } else { value } & mask);
        let mut carry = i32::from(self.p & CARRY);
        let mut result;
        if self.flag(DECIMAL) {
            let nibbles = if wide { 4 } else { 2 };
            result = 0;
            for i in 0..nibbles {
                let shift = 4 * i;
                let nib = 0xF << shift;
                result =
                    (a & nib) + (data & nib) + (carry << shift) + (result & ((1 << shift) - 1));
                if i == nibbles - 1 {
                    break;
                }
                if sub {
                    if result < (0x10 << shift) {
                        result -= 6 << shift;
                    }
                } else if result >= (0xA << shift) {
                    result += 6 << shift;
                }
                carry = i32::from(result >= (0x10 << shift));
            }
        } else {
            result = a + data + carry;
        }
        let overflow = !(a ^ data) & (a ^ result) & i32::from(sign) != 0;
        if self.flag(DECIMAL) {
            let shift = if wide { 12 } else { 4 };
            if sub {
                if result < (0x10 << shift) {
                    result -= 6 << shift;
                }
            } else if result >= (0xA << shift) {
                result += 6 << shift;
            }
        }
        self.set_flag(OVERFLOW, overflow);
        self.set_flag(CARRY, result > i32::from(mask));
        self.set_a((result & i32::from(mask)) as u16);
    }

    fn alu(&mut self, op: Alu, value: u16) {
        match op {
            Alu::Ora => self.set_a(self.a | value),
            Alu::And => self.set_a(self.a & value),
            Alu::Eor => self.set_a(self.a ^ value),
            Alu::Adc => self.add_with_carry(value, false),
            Alu::Sbc => self.add_with_carry(value, true),
            Alu::Lda => self.set_a(value),
            Alu::Cmp => self.compare(self.a, value, !self.m8()),
            Alu::Sta => {}
        }
    }

    fn rmw_op(&mut self, op: Rmw, value: u16, wide: bool) -> u16 {
        let (mask, sign) = width(wide);
        let carry = u16::from(self.flag(CARRY));
        let result = match op {
            Rmw::Asl => {
                self.set_flag(CARRY, value & sign != 0);
                value << 1
            }
            Rmw::Rol => {
                self.set_flag(CARRY, value & sign != 0);
                (value << 1) | carry
            }
            Rmw::Lsr => {
                self.set_flag(CARRY, value & 1 != 0);
                (value & mask) >> 1
            }
            Rmw::Ror => {
                self.set_flag(CARRY, value & 1 != 0);
                ((value & mask) >> 1) | if carry != 0 { sign } else { 0 }
            }
            Rmw::Inc => value.wrapping_add(1),
            Rmw::Dec => value.wrapping_sub(1),
            Rmw::Tsb | Rmw::Trb => {
                self.set_flag(ZERO, value & self.a & mask == 0);
                return if op == Rmw::Tsb {
                    value | self.a
                } else {
                    value & !self.a
                } & mask;
            }
        } & mask;
        self.set_nz(result, wide);
        result
    }

    /// Read-modify-write on memory: read, an internal cycle (the dummy
    /// write of the old value in emulation mode, which does not assert
    /// `VDA`), then write (high byte first when 16-bit).
    fn rmw(&mut self, bus: &mut impl Bus, mode: Mode, op: Rmw) {
        let wide = !self.m8();
        let ea = self.ea(bus, mode, true);
        let value = self.read_ea(bus, ea, wide);
        self.io(bus, if wide { ea.next() } else { ea.addr });
        let result = self.rmw_op(op, value, wide);
        let [lo, hi] = result.to_le_bytes();
        if wide {
            self.write(bus, ea.next(), hi);
        }
        self.write(bus, ea.addr, lo);
    }

    /// Read-modify-write on the accumulator.
    fn rmw_a(&mut self, bus: &mut impl Bus, op: Rmw) {
        self.io(bus, self.pc_addr());
        let wide = !self.m8();
        let result = self.rmw_op(op, self.a, wide);
        if wide {
            self.a = result;
        } else {
            self.a = (self.a & 0xFF00) | result;
        }
    }

    fn implied(&mut self, bus: &mut impl Bus) {
        self.io(bus, self.pc_addr());
    }

    fn branch(&mut self, bus: &mut impl Bus, taken: bool) {
        let offset = self.fetch(bus) as i8;
        if taken {
            self.io(bus, self.last_fetch_addr());
            let target = self.pc.wrapping_add_signed(i16::from(offset));
            if self.e && (target ^ self.pc) & 0xFF00 != 0 {
                self.io(bus, self.last_fetch_addr());
            }
            self.pc = target;
        }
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

    /// Pushes a register at the given width (`PHA`, `PHX`, `PHY`).
    fn push_reg(&mut self, bus: &mut impl Bus, value: u16, wide: bool) {
        self.implied(bus);
        if wide {
            self.push16(bus, value);
        } else {
            self.push(bus, value as u8);
        }
    }

    /// Pulls a register at the given width (`PLA`, `PLX`, `PLY`) and sets
    /// N/Z.
    fn pull_reg(&mut self, bus: &mut impl Bus, wide: bool) -> u16 {
        self.implied(bus);
        self.implied(bus);
        let value = if wide {
            self.pull16(bus)
        } else {
            u16::from(self.pull(bus))
        };
        self.set_nz(value, wide);
        value
    }

    /// `BRK` and `COP`: a signature byte, then the interrupt sequence.
    fn software_interrupt(&mut self, bus: &mut impl Bus, native: u16, emulation: u16) {
        self.fetch(bus);
        let vector = if self.e { emulation } else { native };
        self.enter_interrupt(bus, vector, self.p);
    }

    /// One byte of `MVN` (`step = 1`) or `MVP` (`step = -1`).
    fn block_move(&mut self, bus: &mut impl Bus, step: i16) {
        let dest = self.fetch(bus);
        let src = self.fetch(bus);
        self.dbr = dest;
        let value = self.read(bus, (u32::from(src) << 16) | u32::from(self.x));
        let to = (u32::from(dest) << 16) | u32::from(self.y);
        self.write(bus, to, value);
        self.io(bus, to);
        self.io(bus, to);
        let mask = if self.x8() { 0xFF } else { 0xFFFF };
        self.x = self.x.wrapping_add_signed(step) & mask;
        self.y = self.y.wrapping_add_signed(step) & mask;
        self.a = self.a.wrapping_sub(1);
        if self.a != 0xFFFF {
            self.pc = self.pc.wrapping_sub(3);
        }
    }

    // ---- Decoder ----

    /// Executes the instruction whose opcode was just fetched.
    pub(crate) fn execute(&mut self, bus: &mut impl Bus, opcode: u8) {
        let wide_m = !self.m8();
        let wide_x = !self.x8();
        match opcode {
            // ---- Read-modify-write ----
            0x06 => self.rmw(bus, Mode::Dp, Rmw::Asl),
            0x0E => self.rmw(bus, Mode::Abs, Rmw::Asl),
            0x16 => self.rmw(bus, Mode::DpX, Rmw::Asl),
            0x1E => self.rmw(bus, Mode::AbsX, Rmw::Asl),
            0x0A => self.rmw_a(bus, Rmw::Asl),
            0x26 => self.rmw(bus, Mode::Dp, Rmw::Rol),
            0x2E => self.rmw(bus, Mode::Abs, Rmw::Rol),
            0x36 => self.rmw(bus, Mode::DpX, Rmw::Rol),
            0x3E => self.rmw(bus, Mode::AbsX, Rmw::Rol),
            0x2A => self.rmw_a(bus, Rmw::Rol),
            0x46 => self.rmw(bus, Mode::Dp, Rmw::Lsr),
            0x4E => self.rmw(bus, Mode::Abs, Rmw::Lsr),
            0x56 => self.rmw(bus, Mode::DpX, Rmw::Lsr),
            0x5E => self.rmw(bus, Mode::AbsX, Rmw::Lsr),
            0x4A => self.rmw_a(bus, Rmw::Lsr),
            0x66 => self.rmw(bus, Mode::Dp, Rmw::Ror),
            0x6E => self.rmw(bus, Mode::Abs, Rmw::Ror),
            0x76 => self.rmw(bus, Mode::DpX, Rmw::Ror),
            0x7E => self.rmw(bus, Mode::AbsX, Rmw::Ror),
            0x6A => self.rmw_a(bus, Rmw::Ror),
            0xE6 => self.rmw(bus, Mode::Dp, Rmw::Inc),
            0xEE => self.rmw(bus, Mode::Abs, Rmw::Inc),
            0xF6 => self.rmw(bus, Mode::DpX, Rmw::Inc),
            0xFE => self.rmw(bus, Mode::AbsX, Rmw::Inc),
            0x1A => self.rmw_a(bus, Rmw::Inc),
            0xC6 => self.rmw(bus, Mode::Dp, Rmw::Dec),
            0xCE => self.rmw(bus, Mode::Abs, Rmw::Dec),
            0xD6 => self.rmw(bus, Mode::DpX, Rmw::Dec),
            0xDE => self.rmw(bus, Mode::AbsX, Rmw::Dec),
            0x3A => self.rmw_a(bus, Rmw::Dec),
            0x04 => self.rmw(bus, Mode::Dp, Rmw::Tsb),
            0x0C => self.rmw(bus, Mode::Abs, Rmw::Tsb),
            0x14 => self.rmw(bus, Mode::Dp, Rmw::Trb),
            0x1C => self.rmw(bus, Mode::Abs, Rmw::Trb),

            // ---- BIT ----
            0x89 => {
                let value = self.operand_m(bus, None);
                let (mask, _) = width(wide_m);
                self.set_flag(ZERO, value & self.a & mask == 0);
            }
            0x24 | 0x2C | 0x34 | 0x3C => {
                let mode = match opcode {
                    0x24 => Mode::Dp,
                    0x2C => Mode::Abs,
                    0x34 => Mode::DpX,
                    _ => Mode::AbsX,
                };
                let value = self.operand_m(bus, Some(mode));
                let (mask, sign) = width(wide_m);
                self.set_flag(ZERO, value & self.a & mask == 0);
                self.set_flag(NEGATIVE, value & sign != 0);
                self.set_flag(OVERFLOW, value & (sign >> 1) != 0);
            }

            // ---- Index loads, stores and compares ----
            0xA2 | 0xA6 | 0xAE | 0xB6 | 0xBE => {
                let mode = match opcode {
                    0xA2 => None,
                    0xA6 => Some(Mode::Dp),
                    0xAE => Some(Mode::Abs),
                    0xB6 => Some(Mode::DpY),
                    _ => Some(Mode::AbsY),
                };
                let value = self.operand_x(bus, mode);
                self.x = self.index_value(value);
            }
            0xA0 | 0xA4 | 0xAC | 0xB4 | 0xBC => {
                let mode = match opcode {
                    0xA0 => None,
                    0xA4 => Some(Mode::Dp),
                    0xAC => Some(Mode::Abs),
                    0xB4 => Some(Mode::DpX),
                    _ => Some(Mode::AbsX),
                };
                let value = self.operand_x(bus, mode);
                self.y = self.index_value(value);
            }
            0x86 => self.store(bus, Mode::Dp, self.x, wide_x),
            0x8E => self.store(bus, Mode::Abs, self.x, wide_x),
            0x96 => self.store(bus, Mode::DpY, self.x, wide_x),
            0x84 => self.store(bus, Mode::Dp, self.y, wide_x),
            0x8C => self.store(bus, Mode::Abs, self.y, wide_x),
            0x94 => self.store(bus, Mode::DpX, self.y, wide_x),
            0x64 => self.store(bus, Mode::Dp, 0, wide_m),
            0x74 => self.store(bus, Mode::DpX, 0, wide_m),
            0x9C => self.store(bus, Mode::Abs, 0, wide_m),
            0x9E => self.store(bus, Mode::AbsX, 0, wide_m),
            0xE0 | 0xE4 | 0xEC | 0xC0 | 0xC4 | 0xCC => {
                let mode = match opcode & 0x0F {
                    0x00 => None,
                    0x04 => Some(Mode::Dp),
                    _ => Some(Mode::Abs),
                };
                let value = self.operand_x(bus, mode);
                let reg = if opcode >= 0xE0 { self.x } else { self.y };
                self.compare(reg, value, wide_x);
            }

            // ---- Register increments and transfers ----
            0xE8 | 0xCA | 0xC8 | 0x88 => {
                self.implied(bus);
                let value = match opcode {
                    0xE8 => self.x.wrapping_add(1),
                    0xCA => self.x.wrapping_sub(1),
                    0xC8 => self.y.wrapping_add(1),
                    _ => self.y.wrapping_sub(1),
                };
                let value = self.index_value(value);
                if opcode == 0xE8 || opcode == 0xCA {
                    self.x = value;
                } else {
                    self.y = value;
                }
            }
            0xAA => {
                self.implied(bus);
                self.x = self.index_value(self.a);
            }
            0xA8 => {
                self.implied(bus);
                self.y = self.index_value(self.a);
            }
            0xBA => {
                self.implied(bus);
                self.x = self.index_value(self.s);
            }
            0x9B => {
                self.implied(bus);
                self.y = self.index_value(self.x);
            }
            0xBB => {
                self.implied(bus);
                self.x = self.index_value(self.y);
            }
            0x8A => {
                self.implied(bus);
                self.set_a(self.x);
            }
            0x98 => {
                self.implied(bus);
                self.set_a(self.y);
            }
            0x9A => {
                self.implied(bus);
                self.s = self.x;
                self.fix_stack();
            }
            0x1B => {
                self.implied(bus);
                self.s = self.a;
                self.fix_stack();
            }
            0x3B => {
                self.implied(bus);
                self.a = self.s;
                self.set_nz(self.a, true);
            }
            0x5B => {
                self.implied(bus);
                self.d = self.a;
                self.set_nz(self.d, true);
            }
            0x7B => {
                self.implied(bus);
                self.a = self.d;
                self.set_nz(self.a, true);
            }
            0xEB => {
                self.implied(bus);
                self.implied(bus);
                self.a = self.a.swap_bytes();
                self.set_nz(self.a, false);
            }

            // ---- Flags and modes ----
            0x18 | 0x38 | 0x58 | 0x78 | 0xB8 | 0xD8 | 0xF8 => {
                self.implied(bus);
                let (mask, on) = match opcode {
                    0x18 => (CARRY, false),
                    0x38 => (CARRY, true),
                    0x58 => (IRQ_DISABLE, false),
                    0x78 => (IRQ_DISABLE, true),
                    0xB8 => (OVERFLOW, false),
                    0xD8 => (DECIMAL, false),
                    _ => (DECIMAL, true),
                };
                self.set_flag(mask, on);
            }
            0xC2 | 0xE2 => {
                let mask = self.fetch(bus);
                self.io(bus, self.last_fetch_addr());
                let p = if opcode == 0xC2 {
                    self.p & !mask
                } else {
                    self.p | mask
                };
                self.set_p(p);
            }
            0xFB => {
                self.implied(bus);
                let carry = self.flag(CARRY);
                self.set_flag(CARRY, self.e);
                self.set_emulation(carry);
            }
            0xEA => self.implied(bus),
            0x42 => {
                // WDM: reserved, a two-byte no-op. The suite records its
                // second cycle as internal (no VPA), skipping the byte.
                self.implied(bus);
                self.pc = self.pc.wrapping_add(1);
            }
            0xCB => {
                self.implied(bus);
                self.implied(bus);
                self.state = RunState::Waiting;
            }
            0xDB => {
                self.implied(bus);
                self.implied(bus);
                self.state = RunState::Stopped;
            }

            // ---- Stack ----
            0x48 => self.push_reg(bus, self.a, wide_m),
            0xDA => self.push_reg(bus, self.x, wide_x),
            0x5A => self.push_reg(bus, self.y, wide_x),
            0x08 => self.push_reg(bus, u16::from(self.p), false),
            0x8B => self.push_reg(bus, u16::from(self.dbr), false),
            0x4B => self.push_reg(bus, u16::from(self.pbr), false),
            0x68 => {
                let value = self.pull_reg(bus, wide_m);
                self.a = if wide_m {
                    value
                } else {
                    (self.a & 0xFF00) | value
                };
            }
            0xFA => self.x = self.pull_reg(bus, wide_x),
            0x7A => self.y = self.pull_reg(bus, wide_x),
            0x28 => {
                self.implied(bus);
                self.implied(bus);
                let value = self.pull(bus);
                self.set_p(value);
            }
            0x0B => {
                self.implied(bus);
                let [lo, hi] = self.d.to_le_bytes();
                self.push_n(bus, hi);
                self.push_n(bus, lo);
                self.fix_stack();
            }
            0x2B => {
                self.implied(bus);
                self.implied(bus);
                let lo = self.pull_n(bus);
                let hi = self.pull_n(bus);
                self.fix_stack();
                self.d = u16::from_le_bytes([lo, hi]);
                self.set_nz(self.d, true);
            }
            0xAB => {
                self.implied(bus);
                self.implied(bus);
                self.dbr = self.pull_n(bus);
                self.fix_stack();
                self.set_nz(u16::from(self.dbr), false);
            }
            0xF4 => {
                let value = self.fetch16(bus);
                self.push16_n(bus, value);
            }
            0xD4 => {
                let offset = self.fetch_dp(bus);
                let lo = self.read(bus, u32::from(self.dp_addr_n(offset)));
                let hi = self.read(bus, u32::from(self.dp_addr_n(offset.wrapping_add(1))));
                self.push16_n(bus, u16::from_le_bytes([lo, hi]));
            }
            0x62 => {
                let offset = self.fetch16(bus);
                self.io(bus, self.last_fetch_addr());
                self.push16_n(bus, self.pc.wrapping_add(offset));
            }

            // ---- Branches ----
            0x10 => self.branch(bus, !self.flag(NEGATIVE)),
            0x30 => self.branch(bus, self.flag(NEGATIVE)),
            0x50 => self.branch(bus, !self.flag(OVERFLOW)),
            0x70 => self.branch(bus, self.flag(OVERFLOW)),
            0x90 => self.branch(bus, !self.flag(CARRY)),
            0xB0 => self.branch(bus, self.flag(CARRY)),
            0xD0 => self.branch(bus, !self.flag(ZERO)),
            0xF0 => self.branch(bus, self.flag(ZERO)),
            0x80 => self.branch(bus, true),
            0x82 => {
                let offset = self.fetch16(bus);
                self.io(bus, self.last_fetch_addr());
                self.pc = self.pc.wrapping_add(offset);
            }

            // ---- Jumps, calls and returns ----
            0x4C => self.pc = self.fetch16(bus),
            0x5C => {
                let target = self.fetch16(bus);
                self.pbr = self.fetch(bus);
                self.pc = target;
            }
            0x6C | 0xDC => {
                let ptr = self.fetch16(bus);
                let lo = self.read(bus, u32::from(ptr));
                let hi = self.read(bus, u32::from(ptr.wrapping_add(1)));
                if opcode == 0xDC {
                    self.pbr = self.read(bus, u32::from(ptr.wrapping_add(2)));
                }
                self.pc = u16::from_le_bytes([lo, hi]);
            }
            0x7C => {
                let base = self.fetch16(bus);
                self.io(bus, self.last_fetch_addr());
                self.pc = self.read_program_ptr(bus, base.wrapping_add(self.x));
            }
            0x20 => {
                let target = self.fetch16(bus);
                self.io(bus, self.last_fetch_addr());
                self.push16(bus, self.pc.wrapping_sub(1));
                self.pc = target;
            }
            0xFC => {
                let lo = self.fetch(bus);
                let [pcl, pch] = self.pc.to_le_bytes();
                self.push_n(bus, pch);
                self.push_n(bus, pcl);
                let hi = self.fetch(bus);
                self.io(bus, self.last_fetch_addr());
                self.fix_stack();
                let base = u16::from_le_bytes([lo, hi]);
                self.pc = self.read_program_ptr(bus, base.wrapping_add(self.x));
            }
            0x22 => {
                let target = self.fetch16(bus);
                self.push_n(bus, self.pbr);
                self.io(bus, u32::from(self.s.wrapping_add(1)));
                let bank = self.fetch(bus);
                let [pcl, pch] = self.pc.wrapping_sub(1).to_le_bytes();
                self.push_n(bus, pch);
                self.push_n(bus, pcl);
                self.fix_stack();
                self.pbr = bank;
                self.pc = target;
            }
            0x60 => {
                self.implied(bus);
                self.implied(bus);
                let ret = self.pull16(bus);
                self.io(bus, u32::from(self.s));
                self.pc = ret.wrapping_add(1);
            }
            0x6B => {
                self.implied(bus);
                self.implied(bus);
                let lo = self.pull_n(bus);
                let hi = self.pull_n(bus);
                self.pbr = self.pull_n(bus);
                self.fix_stack();
                self.pc = u16::from_le_bytes([lo, hi]).wrapping_add(1);
            }
            0x40 => {
                self.implied(bus);
                self.implied(bus);
                let p = self.pull(bus);
                self.set_p(p);
                self.pc = self.pull16(bus);
                if !self.e {
                    self.pbr = self.pull(bus);
                }
            }

            // ---- Interrupts and block moves ----
            0x00 => self.software_interrupt(bus, vectors::NATIVE_BRK, vectors::EMULATION_IRQ_BRK),
            0x02 => self.software_interrupt(bus, vectors::NATIVE_COP, vectors::EMULATION_COP),
            0x54 => self.block_move(bus, 1),
            0x44 => self.block_move(bus, -1),

            // Everything else is a group-1 opcode (`ORA` .. `SBC`).
            _ => self.group1(bus, opcode),
        }
    }

    /// `ORA AND EOR ADC STA LDA CMP SBC`: the operation is in bits 5-7,
    /// the addressing mode in bits 0-4 (`$x9` is immediate).
    fn group1(&mut self, bus: &mut impl Bus, opcode: u8) {
        let op = match opcode >> 5 {
            0 => Alu::Ora,
            1 => Alu::And,
            2 => Alu::Eor,
            3 => Alu::Adc,
            4 => Alu::Sta,
            5 => Alu::Lda,
            6 => Alu::Cmp,
            _ => Alu::Sbc,
        };
        let mode = group1_mode(opcode);
        match (op, mode) {
            (Alu::Sta, Some(mode)) => self.store(bus, mode, self.a, !self.m8()),
            _ => {
                let value = self.operand_m(bus, mode);
                self.alu(op, value);
            }
        }
    }

    /// `PEA`/`PEI`/`PER`: 16-bit push with the native stack rule.
    fn push16_n(&mut self, bus: &mut impl Bus, value: u16) {
        let [lo, hi] = value.to_le_bytes();
        self.push_n(bus, hi);
        self.push_n(bus, lo);
        self.fix_stack();
    }

    /// Reads a jump target from the program bank (`JMP (a,X)`,
    /// `JSR (a,X)`); the pointer wraps inside the bank.
    fn read_program_ptr(&mut self, bus: &mut impl Bus, ptr: u16) -> u16 {
        let bank = u32::from(self.pbr) << 16;
        let lo = self.read(bus, bank | u32::from(ptr));
        let hi = self.read(bus, bank | u32::from(ptr.wrapping_add(1)));
        u16::from_le_bytes([lo, hi])
    }
}
