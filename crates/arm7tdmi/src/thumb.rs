//! Thumb state (16-bit instructions), formats 1-19 of the ARM7TDMI
//! data sheet, decoded on the top bits.

use crate::alu::{shift_imm, shift_reg};
use crate::{Bus, Cpu, Exception, mul_carry, psr};

impl Cpu {
    /// Executes `op`. The next opcode has been fetched; `r[15]` is the
    /// address of `op` + 4.
    pub(crate) fn execute_thumb(&mut self, bus: &mut impl Bus, op: u16) {
        let op = u32::from(op);
        let rd = (op & 7) as usize;
        let rs = ((op >> 3) & 7) as usize;
        match op >> 11 {
            // 1: LSL/LSR/ASR Rd, Rs, #imm5
            0x00..=0x02 => {
                let (v, c) = shift_imm(op >> 11, self.r[rs], (op >> 6) & 31, self.carry());
                self.set_nz(v);
                self.set_c(c);
                self.r[rd] = v;
            }
            // 2: ADD/SUB Rd, Rs, Rn or #imm3
            0x03 => {
                let n = (op >> 6) & 7;
                let b = if op & (1 << 10) != 0 {
                    n
                } else {
                    self.r[n as usize]
                };
                let a = self.r[rs];
                self.r[rd] = if op & (1 << 9) != 0 {
                    self.sub_flags(a, b, true, true)
                } else {
                    self.add_flags(a, b, false, true)
                };
            }
            // 3: MOV/CMP/ADD/SUB Rd, #imm8
            0x04..=0x07 => {
                let rd = ((op >> 8) & 7) as usize;
                let imm = op & 0xFF;
                let a = self.r[rd];
                match (op >> 11) & 3 {
                    0 => {
                        self.set_nz(imm);
                        self.r[rd] = imm;
                    }
                    1 => {
                        self.sub_flags(a, imm, true, true);
                    }
                    2 => self.r[rd] = self.add_flags(a, imm, false, true),
                    _ => self.r[rd] = self.sub_flags(a, imm, true, true),
                }
            }
            0x08 => {
                if op & 0x0400 == 0 {
                    self.thumb_alu(bus, op, rd, rs);
                } else {
                    self.thumb_hi_reg(bus, op);
                }
            }
            // 6: LDR Rd, [PC, #imm8 * 4]
            0x09 => {
                let addr = (self.r[15] & !2).wrapping_add((op & 0xFF) * 4);
                let v = self.read_word_rotated(bus, addr);
                self.idle(bus, 1);
                self.r[((op >> 8) & 7) as usize] = v;
            }
            // 7, 8: loads and stores with a register offset
            0x0A | 0x0B => {
                let addr = self.r[rs].wrapping_add(self.r[((op >> 6) & 7) as usize]);
                let kind = (op >> 10) & 3;
                if op & (1 << 9) == 0 {
                    match kind {
                        0 => self.write32(bus, addr, self.r[rd]),
                        1 => self.write8(bus, addr, self.r[rd] as u8),
                        2 => self.thumb_load(bus, rd, addr, Cpu::read_word_rotated),
                        _ => self.thumb_load(bus, rd, addr, |c, b, a| u32::from(c.read8(b, a))),
                    }
                } else {
                    match kind {
                        0 => self.write16(bus, addr, self.r[rd] as u16),
                        1 => self.thumb_load(bus, rd, addr, Cpu::read_byte_signed),
                        2 => self.thumb_load(bus, rd, addr, Cpu::read_half_rotated),
                        _ => self.thumb_load(bus, rd, addr, Cpu::read_half_signed),
                    }
                }
            }
            // 9: LDR/STR (word, byte) with #imm5
            0x0C..=0x0F => {
                let imm = (op >> 6) & 31;
                let byte = op & (1 << 12) != 0;
                let addr = self.r[rs].wrapping_add(if byte { imm } else { imm * 4 });
                match (op & (1 << 11) != 0, byte) {
                    (false, false) => self.write32(bus, addr, self.r[rd]),
                    (false, true) => self.write8(bus, addr, self.r[rd] as u8),
                    (true, false) => self.thumb_load(bus, rd, addr, Cpu::read_word_rotated),
                    (true, true) => {
                        self.thumb_load(bus, rd, addr, |c, b, a| u32::from(c.read8(b, a)))
                    }
                }
            }
            // 10: LDRH/STRH with #imm5 * 2
            0x10 | 0x11 => {
                let addr = self.r[rs].wrapping_add(((op >> 6) & 31) * 2);
                if op & (1 << 11) != 0 {
                    self.thumb_load(bus, rd, addr, Cpu::read_half_rotated);
                } else {
                    self.write16(bus, addr, self.r[rd] as u16);
                }
            }
            // 11: LDR/STR Rd, [SP, #imm8 * 4]
            0x12 | 0x13 => {
                let rd = ((op >> 8) & 7) as usize;
                let addr = self.r[13].wrapping_add((op & 0xFF) * 4);
                if op & (1 << 11) != 0 {
                    self.thumb_load(bus, rd, addr, Cpu::read_word_rotated);
                } else {
                    self.write32(bus, addr, self.r[rd]);
                }
            }
            // 12: ADD Rd, PC/SP, #imm8 * 4
            0x14 | 0x15 => {
                let base = if op & (1 << 11) != 0 {
                    self.r[13]
                } else {
                    self.r[15] & !2
                };
                self.r[((op >> 8) & 7) as usize] = base.wrapping_add((op & 0xFF) * 4);
            }
            0x16 | 0x17 => self.thumb_misc(bus, op),
            // 15: LDMIA/STMIA Rb!, {list}
            0x18 | 0x19 => {
                let rb = ((op >> 8) & 7) as usize;
                let load = op & (1 << 11) != 0;
                self.block_transfer(bus, rb, op as u8 as u16, false, true, false, true, load);
            }
            // 16, 17: Bcc and SWI
            0x1A | 0x1B => {
                let cond = (op >> 8) & 15;
                if cond == 15 {
                    self.exception(bus, Exception::SoftwareInterrupt);
                } else if cond == 14 || self.condition(cond) {
                    // Condition 1110 is undefined in the manual; the
                    // ARM7TDMI (and NanoBoyAdvance) branch always.
                    let offset = ((op << 24) as i32 >> 23) as u32;
                    self.branch(bus, self.r[15].wrapping_add(offset));
                }
            }
            // 18: B
            0x1C => {
                let offset = ((op << 21) as i32 >> 20) as u32;
                self.branch(bus, self.r[15].wrapping_add(offset));
            }
            // 19: BL, first half: LR = PC + (offset << 12)
            0x1E => {
                let offset = ((op << 21) as i32 >> 9) as u32;
                self.r[14] = self.r[15].wrapping_add(offset);
            }
            // 19: BL, second half
            0x1F => {
                let next = self.r[15].wrapping_sub(2);
                let target = self.r[14].wrapping_add((op & 0x7FF) << 1) & !1;
                self.r[14] = next | 1;
                self.branch(bus, target);
            }
            // 0x1D: BLX suffix (ARMv5) is undefined here.
            _ => self.exception(bus, Exception::Undefined),
        }
    }

    /// A Thumb load into a low register: the access, one internal cycle.
    fn thumb_load<B: Bus>(
        &mut self,
        bus: &mut B,
        rd: usize,
        addr: u32,
        read: fn(&mut Cpu, &mut B, u32) -> u32,
    ) {
        let v = read(self, bus, addr);
        self.idle(bus, 1);
        self.r[rd] = v;
    }

    /// Format 4: ALU operations on low registers.
    fn thumb_alu(&mut self, bus: &mut impl Bus, op: u32, rd: usize, rs: usize) {
        let a = self.r[rd];
        let b = self.r[rs];
        let c = self.carry();
        let logical = |cpu: &mut Cpu, v: u32| {
            cpu.set_nz(v);
            cpu.r[rd] = v;
        };
        let shift = |cpu: &mut Cpu, bus: &mut _, kind| {
            cpu.idle(bus, 1);
            let (v, c) = shift_reg(kind, a, b & 0xFF, c);
            cpu.set_c(c);
            cpu.set_nz(v);
            cpu.r[rd] = v;
        };
        match (op >> 6) & 15 {
            0x0 => logical(self, a & b),
            0x1 => logical(self, a ^ b),
            0x2 => shift(self, bus, crate::alu::LSL),
            0x3 => shift(self, bus, crate::alu::LSR),
            0x4 => shift(self, bus, crate::alu::ASR),
            0x5 => self.r[rd] = self.add_flags(a, b, c, true),
            0x6 => self.r[rd] = self.sub_flags(a, b, c, true),
            0x7 => shift(self, bus, crate::alu::ROR),
            0x8 => self.set_nz(a & b),
            0x9 => self.r[rd] = self.sub_flags(0, b, true, true),
            0xA => {
                self.sub_flags(a, b, true, true);
            }
            0xB => {
                self.add_flags(a, b, false, true);
            }
            0xC => logical(self, a | b),
            0xD => {
                // MUL Rd, Rs: Rd = Rs * Rd; Rd is the multiplier.
                let m = Cpu::multiply_cycles(a, true);
                self.idle(bus, m);
                let v = b.wrapping_mul(a);
                self.set_nz(v);
                self.set_c(if m == 4 {
                    mul_carry::simple(a)
                } else {
                    mul_carry::lo(b, a, 0)
                });
                self.r[rd] = v;
            }
            0xE => logical(self, a & !b),
            _ => logical(self, !b),
        }
    }

    /// Format 5: ADD/CMP/MOV with high registers, BX.
    fn thumb_hi_reg(&mut self, bus: &mut impl Bus, op: u32) {
        let rd = ((op & 7) | ((op >> 4) & 8)) as usize;
        let rs = ((op >> 3) & 15) as usize;
        let v = self.r[rs];
        match (op >> 8) & 3 {
            0 => {
                let r = self.r[rd].wrapping_add(v);
                self.thumb_write_hi(bus, rd, r);
            }
            1 => {
                self.sub_flags(self.r[rd], v, true, true);
            }
            2 => self.thumb_write_hi(bus, rd, v),
            _ => {
                if v & 1 != 0 {
                    self.branch(bus, v & !1);
                } else {
                    self.cpsr &= !psr::T;
                    self.branch(bus, v);
                }
            }
        }
    }

    fn thumb_write_hi(&mut self, bus: &mut impl Bus, rd: usize, v: u32) {
        if rd == 15 {
            self.branch(bus, v & !1);
        } else {
            self.r[rd] = v;
        }
    }

    /// `0xB000-0xBFFF`: ADD SP (format 13), PUSH/POP (format 14).
    fn thumb_misc(&mut self, bus: &mut impl Bus, op: u32) {
        let list = (op & 0xFF) as u16;
        let r_bit = op & (1 << 8) != 0;
        match (op >> 8) & 0xF {
            0x0 => {
                let imm = (op & 0x7F) * 4;
                self.r[13] = if op & 0x80 != 0 {
                    self.r[13].wrapping_sub(imm)
                } else {
                    self.r[13].wrapping_add(imm)
                };
            }
            0x4 | 0x5 => {
                let list = list | if r_bit { 1 << 14 } else { 0 };
                self.block_transfer(bus, 13, list, true, false, false, true, false);
            }
            0xC | 0xD => {
                let list = list | if r_bit { 1 << 15 } else { 0 };
                self.block_transfer(bus, 13, list, false, true, false, true, true);
            }
            _ => self.exception(bus, Exception::Undefined),
        }
    }
}
