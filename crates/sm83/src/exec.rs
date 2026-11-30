//! Instruction decoding and execution.
//!
//! Opcodes are decoded with the usual octal split `xx yyy zzz`. 8-bit
//! register operands use the index order `B C D E H L (HL) A`, 16-bit
//! pairs `BC DE HL SP` (or `AF` for `PUSH`/`POP`), conditions
//! `NZ Z NC C`.

use crate::flags::{CARRY, HALF_CARRY, SUBTRACT, ZERO};
use crate::{Bus, Cpu, Error, interrupts};

/// Index of the `(HL)` operand in the 8-bit register order.
const HL_INDIRECT: u8 = 6;

impl Cpu {
    /// Executes `opcode` (already fetched, `PC` past it). `ei_applied` is
    /// true when a delayed `EI` set `IME` right before this instruction.
    pub(crate) fn execute(
        &mut self,
        bus: &mut impl Bus,
        opcode: u8,
        ei_applied: bool,
    ) -> Result<(), Error> {
        let y = (opcode >> 3) & 7;
        let z = opcode & 7;
        let p = y >> 1;
        match opcode {
            0x00 => {}
            0x01 | 0x11 | 0x21 | 0x31 => {
                let v = self.fetch16(bus);
                self.set_rp(p, v);
            }
            0x02 => self.write_cycle(bus, self.bc(), self.a),
            0x12 => self.write_cycle(bus, self.de(), self.a),
            0x22 | 0x32 => {
                let hl = self.hl_post(opcode == 0x22);
                self.write_cycle(bus, hl, self.a);
            }
            0x0A => self.a = self.read_cycle(bus, self.bc()),
            0x1A => self.a = self.read_cycle(bus, self.de()),
            0x2A | 0x3A => {
                let hl = self.hl_post(opcode == 0x2A);
                self.a = self.read_cycle(bus, hl);
            }
            0x03 | 0x13 | 0x23 | 0x33 => {
                let v = self.rp(p).wrapping_add(1);
                self.set_rp(p, v);
                self.idle(bus);
            }
            0x0B | 0x1B | 0x2B | 0x3B => {
                let v = self.rp(p).wrapping_sub(1);
                self.set_rp(p, v);
                self.idle(bus);
            }
            0x09 | 0x19 | 0x29 | 0x39 => {
                let hl = self.hl();
                let v = self.rp(p);
                let (sum, carry) = hl.overflowing_add(v);
                self.set_flag(SUBTRACT, false);
                self.set_flag(HALF_CARRY, (hl & 0x0FFF) + (v & 0x0FFF) > 0x0FFF);
                self.set_flag(CARRY, carry);
                self.set_hl(sum);
                self.idle(bus);
            }
            0x04 | 0x0C | 0x14 | 0x1C | 0x24 | 0x2C | 0x34 | 0x3C => {
                let v = self.get_r(bus, y);
                let r = v.wrapping_add(1);
                self.set_flag(ZERO, r == 0);
                self.set_flag(SUBTRACT, false);
                self.set_flag(HALF_CARRY, v & 0x0F == 0x0F);
                self.set_r(bus, y, r);
            }
            0x05 | 0x0D | 0x15 | 0x1D | 0x25 | 0x2D | 0x35 | 0x3D => {
                let v = self.get_r(bus, y);
                let r = v.wrapping_sub(1);
                self.set_flag(ZERO, r == 0);
                self.set_flag(SUBTRACT, true);
                self.set_flag(HALF_CARRY, v & 0x0F == 0);
                self.set_r(bus, y, r);
            }
            0x06 | 0x0E | 0x16 | 0x1E | 0x26 | 0x2E | 0x36 | 0x3E => {
                let v = self.fetch8(bus);
                self.set_r(bus, y, v);
            }
            // RLCA, RRCA, RLA, RRA: like the CB rotates, but Z is cleared.
            0x07 | 0x0F | 0x17 | 0x1F => {
                self.a = self.rotate_shift(y, self.a);
                self.set_flag(ZERO, false);
            }
            0x08 => {
                let addr = self.fetch16(bus);
                let [hi, lo] = self.sp.to_be_bytes();
                self.write_cycle(bus, addr, lo);
                self.write_cycle(bus, addr.wrapping_add(1), hi);
            }
            0x10 => self.stop(bus),
            0x18 => self.jr(bus, true),
            0x20 | 0x28 | 0x30 | 0x38 => {
                let taken = self.condition(y - 4);
                self.jr(bus, taken);
            }
            0x27 => self.daa(),
            0x2F => {
                self.a = !self.a;
                self.set_flag(SUBTRACT, true);
                self.set_flag(HALF_CARRY, true);
            }
            0x37 => {
                self.set_flag(SUBTRACT, false);
                self.set_flag(HALF_CARRY, false);
                self.set_flag(CARRY, true);
            }
            0x3F => {
                let c = self.flag(CARRY);
                self.set_flag(SUBTRACT, false);
                self.set_flag(HALF_CARRY, false);
                self.set_flag(CARRY, !c);
            }
            0x76 => self.halt(bus, ei_applied),
            0x40..=0x7F => {
                let v = self.get_r(bus, z);
                self.set_r(bus, y, v);
            }
            0x80..=0xBF => {
                let v = self.get_r(bus, z);
                self.alu(y, v);
            }
            0xC6 | 0xCE | 0xD6 | 0xDE | 0xE6 | 0xEE | 0xF6 | 0xFE => {
                let v = self.fetch8(bus);
                self.alu(y, v);
            }
            0xC0 | 0xC8 | 0xD0 | 0xD8 => {
                self.idle(bus);
                if self.condition(y) {
                    self.pc = self.pop16(bus);
                    self.idle(bus);
                }
            }
            0xC9 => {
                self.pc = self.pop16(bus);
                self.idle(bus);
            }
            0xD9 => {
                self.pc = self.pop16(bus);
                self.idle(bus);
                self.ime = true;
            }
            0xC1 | 0xD1 | 0xE1 | 0xF1 => {
                let v = self.pop16(bus);
                self.set_rp2(p, v);
            }
            0xC5 | 0xD5 | 0xE5 | 0xF5 => {
                self.idle(bus);
                let v = self.rp2(p);
                self.push16(bus, v);
            }
            0xC2 | 0xCA | 0xD2 | 0xDA => {
                let target = self.fetch16(bus);
                if self.condition(y) {
                    self.pc = target;
                    self.idle(bus);
                }
            }
            0xC3 => {
                self.pc = self.fetch16(bus);
                self.idle(bus);
            }
            0xE9 => self.pc = self.hl(),
            0xC4 | 0xCC | 0xD4 | 0xDC => {
                let target = self.fetch16(bus);
                if self.condition(y) {
                    self.call(bus, target);
                }
            }
            0xCD => {
                let target = self.fetch16(bus);
                self.call(bus, target);
            }
            0xC7 | 0xCF | 0xD7 | 0xDF | 0xE7 | 0xEF | 0xF7 | 0xFF => {
                self.call(bus, u16::from(y) * 8);
            }
            0xCB => {
                let op = self.fetch8(bus);
                self.execute_cb(bus, op);
            }
            0xE0 => {
                let n = self.fetch8(bus);
                self.write_cycle(bus, 0xFF00 | u16::from(n), self.a);
            }
            0xF0 => {
                let n = self.fetch8(bus);
                self.a = self.read_cycle(bus, 0xFF00 | u16::from(n));
            }
            0xE2 => self.write_cycle(bus, 0xFF00 | u16::from(self.c), self.a),
            0xF2 => self.a = self.read_cycle(bus, 0xFF00 | u16::from(self.c)),
            0xEA => {
                let addr = self.fetch16(bus);
                self.write_cycle(bus, addr, self.a);
            }
            0xFA => {
                let addr = self.fetch16(bus);
                self.a = self.read_cycle(bus, addr);
            }
            0xE8 => {
                let v = self.sp_plus_offset(bus);
                self.idle(bus);
                self.idle(bus);
                self.sp = v;
            }
            0xF8 => {
                let v = self.sp_plus_offset(bus);
                self.idle(bus);
                self.set_hl(v);
            }
            0xF9 => {
                self.sp = self.hl();
                self.idle(bus);
            }
            0xF3 => {
                self.ime = false;
                self.ei_pending = false;
            }
            0xFB => self.ei_pending = true,
            0xD3 | 0xDB | 0xDD | 0xE3 | 0xE4 | 0xEB | 0xEC | 0xED | 0xF4 | 0xFC | 0xFD => {
                return Err(Error::IllegalOpcode {
                    opcode,
                    addr: self.pc.wrapping_sub(1),
                });
            }
        }
        Ok(())
    }

    /// `CB`-prefixed opcodes: rotates and shifts, `BIT`, `RES`, `SET`.
    fn execute_cb(&mut self, bus: &mut impl Bus, op: u8) {
        let y = (op >> 3) & 7;
        let z = op & 7;
        let v = self.get_r(bus, z);
        match op >> 6 {
            0 => {
                let r = self.rotate_shift(y, v);
                self.set_r(bus, z, r);
            }
            1 => {
                self.set_flag(ZERO, v & (1 << y) == 0);
                self.set_flag(SUBTRACT, false);
                self.set_flag(HALF_CARRY, true);
            }
            2 => self.set_r(bus, z, v & !(1 << y)),
            _ => self.set_r(bus, z, v | (1 << y)),
        }
    }

    /// `RLC RRC RL RR SLA SRA SWAP SRL` (by `y`): Z from the result, N and
    /// H cleared, C from the bit shifted out (cleared by `SWAP`).
    fn rotate_shift(&mut self, y: u8, v: u8) -> u8 {
        let carry_in = u8::from(self.flag(CARRY));
        let (r, carry) = match y {
            0 => (v.rotate_left(1), v & 0x80 != 0),
            1 => (v.rotate_right(1), v & 0x01 != 0),
            2 => ((v << 1) | carry_in, v & 0x80 != 0),
            3 => ((v >> 1) | (carry_in << 7), v & 0x01 != 0),
            4 => (v << 1, v & 0x80 != 0),
            5 => ((v >> 1) | (v & 0x80), v & 0x01 != 0),
            6 => (v.rotate_left(4), false),
            _ => (v >> 1, v & 0x01 != 0),
        };
        self.f = 0;
        self.set_flag(ZERO, r == 0);
        self.set_flag(CARRY, carry);
        r
    }

    /// `ADD ADC SUB SBC AND XOR OR CP` (by `y`) of `A` and `v`.
    fn alu(&mut self, y: u8, v: u8) {
        let a = self.a;
        let carry_in = u8::from(self.flag(CARRY));
        match y {
            0 | 1 => {
                let c = if y == 1 { carry_in } else { 0 };
                let sum = u16::from(a) + u16::from(v) + u16::from(c);
                let r = sum as u8;
                self.f = 0;
                self.set_flag(ZERO, r == 0);
                self.set_flag(HALF_CARRY, (a & 0x0F) + (v & 0x0F) + c > 0x0F);
                self.set_flag(CARRY, sum > 0xFF);
                self.a = r;
            }
            2 | 3 | 7 => {
                let c = if y == 3 { carry_in } else { 0 };
                let r = a.wrapping_sub(v).wrapping_sub(c);
                self.f = SUBTRACT;
                self.set_flag(ZERO, r == 0);
                self.set_flag(HALF_CARRY, (a & 0x0F) < (v & 0x0F) + c);
                self.set_flag(CARRY, u16::from(a) < u16::from(v) + u16::from(c));
                if y != 7 {
                    self.a = r;
                }
            }
            4 => {
                self.a = a & v;
                self.f = HALF_CARRY;
                self.set_flag(ZERO, self.a == 0);
            }
            5 => {
                self.a = a ^ v;
                self.f = 0;
                self.set_flag(ZERO, self.a == 0);
            }
            _ => {
                self.a = a | v;
                self.f = 0;
                self.set_flag(ZERO, self.a == 0);
            }
        }
    }

    /// Decimal adjust after an `ADD`/`ADC` (N clear) or `SUB`/`SBC`
    /// (N set), using H and C from that operation. Unlike the Z80, the
    /// SM83 has no parity flag and always clears H.
    fn daa(&mut self) {
        let mut a = self.a;
        let mut carry = self.flag(CARRY);
        if self.flag(SUBTRACT) {
            if carry {
                a = a.wrapping_sub(0x60);
            }
            if self.flag(HALF_CARRY) {
                a = a.wrapping_sub(0x06);
            }
        } else {
            if carry || a > 0x99 {
                a = a.wrapping_add(0x60);
                carry = true;
            }
            if self.flag(HALF_CARRY) || a & 0x0F > 0x09 {
                a = a.wrapping_add(0x06);
            }
        }
        self.a = a;
        self.set_flag(ZERO, a == 0);
        self.set_flag(HALF_CARRY, false);
        self.set_flag(CARRY, carry);
    }

    /// `HALT`. See the crate docs for the HALT bug and `EI; HALT`.
    fn halt(&mut self, bus: &mut impl Bus, ei_applied: bool) {
        if bus.pending_interrupts() & interrupts::ALL == 0 {
            self.halted = true;
            self.halt_cycles = 0;
        } else if !self.ime {
            self.halt_bug = true;
        } else if ei_applied {
            // The interrupt is taken next, and returns to this HALT.
            self.pc = self.pc.wrapping_sub(1);
        }
        // Otherwise IME is set and an interrupt is pending: the next step
        // dispatches it, so HALT ends at once.
    }

    /// `STOP`: two bytes; the second is skipped without a bus access.
    fn stop(&mut self, bus: &mut impl Bus) {
        self.pc = self.pc.wrapping_add(1);
        if !bus.stop() {
            self.stopped = true;
        }
    }

    /// `JR e` when `taken`: one more internal cycle to add the offset.
    fn jr(&mut self, bus: &mut impl Bus, taken: bool) {
        let offset = self.fetch8(bus) as i8;
        if taken {
            self.pc = self.pc.wrapping_add_signed(i16::from(offset));
            self.idle(bus);
        }
    }

    /// `CALL`/`RST` tail: internal cycle, push `PC`, jump.
    fn call(&mut self, bus: &mut impl Bus, target: u16) {
        self.idle(bus);
        self.push16(bus, self.pc);
        self.pc = target;
    }

    /// `SP + e` for `ADD SP,e` and `LD HL,SP+e`: Z and N cleared, H and C
    /// from the unsigned add of the low byte of `SP` and `e`.
    fn sp_plus_offset(&mut self, bus: &mut impl Bus) -> u16 {
        let e = self.fetch8(bus);
        let sp = self.sp;
        self.f = 0;
        self.set_flag(HALF_CARRY, (sp & 0x0F) + u16::from(e & 0x0F) > 0x0F);
        self.set_flag(CARRY, (sp & 0xFF) + u16::from(e) > 0xFF);
        sp.wrapping_add_signed(i16::from(e as i8))
    }

    /// Condition `NZ Z NC C` by index.
    fn condition(&self, cc: u8) -> bool {
        match cc {
            0 => !self.flag(ZERO),
            1 => self.flag(ZERO),
            2 => !self.flag(CARRY),
            _ => self.flag(CARRY),
        }
    }

    /// Returns `HL` and then increments (`HL+`) or decrements (`HL-`) it.
    fn hl_post(&mut self, increment: bool) -> u16 {
        let hl = self.hl();
        let next = if increment {
            hl.wrapping_add(1)
        } else {
            hl.wrapping_sub(1)
        };
        self.set_hl(next);
        hl
    }

    fn get_r(&mut self, bus: &mut impl Bus, r: u8) -> u8 {
        match r {
            0 => self.b,
            1 => self.c,
            2 => self.d,
            3 => self.e,
            4 => self.h,
            5 => self.l,
            HL_INDIRECT => self.read_cycle(bus, self.hl()),
            _ => self.a,
        }
    }

    fn set_r(&mut self, bus: &mut impl Bus, r: u8, v: u8) {
        match r {
            0 => self.b = v,
            1 => self.c = v,
            2 => self.d = v,
            3 => self.e = v,
            4 => self.h = v,
            5 => self.l = v,
            HL_INDIRECT => self.write_cycle(bus, self.hl(), v),
            _ => self.a = v,
        }
    }

    /// 16-bit pair `BC DE HL SP` by index.
    fn rp(&self, p: u8) -> u16 {
        match p {
            0 => self.bc(),
            1 => self.de(),
            2 => self.hl(),
            _ => self.sp,
        }
    }

    fn set_rp(&mut self, p: u8, v: u16) {
        match p {
            0 => self.set_bc(v),
            1 => self.set_de(v),
            2 => self.set_hl(v),
            _ => self.sp = v,
        }
    }

    /// 16-bit pair `BC DE HL AF` by index (`PUSH`/`POP`).
    fn rp2(&self, p: u8) -> u16 {
        if p == 3 { self.af() } else { self.rp(p) }
    }

    fn set_rp2(&mut self, p: u8, v: u16) {
        if p == 3 {
            self.set_af(v);
        } else {
            self.set_rp(p, v);
        }
    }

    fn fetch8(&mut self, bus: &mut impl Bus) -> u8 {
        let v = self.read_cycle(bus, self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    fn fetch16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.fetch8(bus);
        let hi = self.fetch8(bus);
        u16::from_le_bytes([lo, hi])
    }

    /// Pushes high byte then low byte (two write cycles).
    fn push16(&mut self, bus: &mut impl Bus, v: u16) {
        let [hi, lo] = v.to_be_bytes();
        self.sp = self.sp.wrapping_sub(1);
        self.write_cycle(bus, self.sp, hi);
        self.sp = self.sp.wrapping_sub(1);
        self.write_cycle(bus, self.sp, lo);
    }

    /// Pops low byte then high byte (two read cycles).
    fn pop16(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.read_cycle(bus, self.sp);
        self.sp = self.sp.wrapping_add(1);
        let hi = self.read_cycle(bus, self.sp);
        self.sp = self.sp.wrapping_add(1);
        u16::from_le_bytes([lo, hi])
    }
}
