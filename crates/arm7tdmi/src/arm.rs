//! ARM state (32-bit instructions).
//!
//! The decoder tests bit patterns in the order of the ARMv4 instruction
//! set encoding table, most specific first.

use crate::alu::{shift_imm, shift_reg};
use crate::{Bus, Cpu, Exception, mul_carry, psr};

impl Cpu {
    /// Executes `op` (its condition already passed). The next opcode has
    /// been fetched; `r[15]` is the address of `op` + 8.
    pub(crate) fn execute_arm(&mut self, bus: &mut impl Bus, op: u32) {
        if op & 0x0FFF_FFF0 == 0x012F_FF10 {
            self.arm_bx(bus, op);
        } else if op & 0x0E00_0000 == 0 {
            if op & 0x0FC0_00F0 == 0x0000_0090 {
                self.arm_mul(bus, op);
            } else if op & 0x0F80_00F0 == 0x0080_0090 {
                self.arm_mull(bus, op);
            } else if op & 0x0FB0_00F0 == 0x0100_0090 {
                self.arm_swp(bus, op);
            } else if op & 0x90 == 0x90 {
                self.arm_halfword(bus, op);
            } else if op & 0x0F90_00F0 == 0x0100_0000 {
                if op & (1 << 21) != 0 {
                    self.arm_msr(op & 0xF, op, false);
                } else {
                    self.arm_mrs(op);
                }
            } else {
                self.arm_data_processing(bus, op);
            }
        } else if op & 0x0E00_0000 == 0x0200_0000 {
            if op & 0x0FB0_0000 == 0x0320_0000 {
                self.arm_msr(0, op, true);
            } else {
                self.arm_data_processing(bus, op);
            }
        } else if op & 0x0E00_0010 == 0x0600_0010 {
            self.exception(bus, Exception::Undefined);
        } else if op & 0x0C00_0000 == 0x0400_0000 {
            self.arm_single_transfer(bus, op);
        } else if op & 0x0E00_0000 == 0x0800_0000 {
            self.arm_block_transfer(bus, op);
        } else if op & 0x0E00_0000 == 0x0A00_0000 {
            self.arm_branch(bus, op);
        } else if op & 0x0F00_0000 == 0x0F00_0000 {
            self.exception(bus, Exception::SoftwareInterrupt);
        } else {
            // Coprocessor instructions: no coprocessor on the GBA.
            self.exception(bus, Exception::Undefined);
        }
    }

    fn arm_bx(&mut self, bus: &mut impl Bus, op: u32) {
        let target = self.r[(op & 15) as usize];
        if target & 1 != 0 {
            self.cpsr |= psr::T;
            self.branch(bus, target & !1);
        } else {
            // A misaligned ARM target is kept in R15 (fetches align).
            self.branch(bus, target);
        }
    }

    fn arm_branch(&mut self, bus: &mut impl Bus, op: u32) {
        let offset = ((op << 8) as i32 >> 6) as u32;
        if op & (1 << 24) != 0 {
            self.r[14] = self.r[15].wrapping_sub(4);
        }
        self.branch(bus, self.r[15].wrapping_add(offset));
    }

    fn arm_data_processing(&mut self, bus: &mut impl Bus, op: u32) {
        let opcode = (op >> 21) & 15;
        let s = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 15) as usize;
        let rd = ((op >> 12) & 15) as usize;
        let mut a = self.r[rn];
        let carry_in = self.carry();
        let (b, shifter_carry) = if op & (1 << 25) != 0 {
            let rot = ((op >> 8) & 15) * 2;
            let v = (op & 0xFF).rotate_right(rot);
            (v, if rot == 0 { carry_in } else { v >> 31 != 0 })
        } else {
            let rm = (op & 15) as usize;
            let kind = (op >> 5) & 3;
            if op & (1 << 4) != 0 {
                // Register specified shift: one internal cycle, then the
                // operands are read with PC at + 12.
                let amount = self.r[((op >> 8) & 15) as usize] & 0xFF;
                self.idle(bus, 1);
                let mut m = self.r[rm];
                if rm == 15 {
                    m = m.wrapping_add(4);
                }
                if rn == 15 {
                    a = a.wrapping_add(4);
                }
                shift_reg(kind, m, amount, carry_in)
            } else {
                shift_imm(kind, self.r[rm], (op >> 7) & 31, carry_in)
            }
        };

        let logical = |cpu: &mut Cpu, r: u32| {
            if s {
                cpu.set_nz(r);
                cpu.set_c(shifter_carry);
            }
            r
        };
        let (result, write) = match opcode {
            0x0 => (logical(self, a & b), true),
            0x1 => (logical(self, a ^ b), true),
            0x2 => (self.sub_flags(a, b, true, s), true),
            0x3 => (self.sub_flags(b, a, true, s), true),
            0x4 => (self.add_flags(a, b, false, s), true),
            0x5 => (self.add_flags(a, b, carry_in, s), true),
            0x6 => (self.sub_flags(a, b, carry_in, s), true),
            0x7 => (self.sub_flags(b, a, carry_in, s), true),
            0x8 => (logical(self, a & b), false),
            0x9 => (logical(self, a ^ b), false),
            0xA => (self.sub_flags(a, b, true, s), false),
            0xB => (self.add_flags(a, b, false, s), false),
            0xC => (logical(self, a | b), true),
            0xD => (logical(self, b), true),
            0xE => (logical(self, a & !b), true),
            _ => (logical(self, !b), true),
        };

        if rd == 15 {
            if s {
                // Exception return: CPSR = SPSR (may enter Thumb).
                self.restore_cpsr();
            }
            // `TST`-like opcodes (only flags, the `P` forms of ARMv3)
            // continue without a refill.
            if write {
                self.branch(bus, result);
            }
        } else if write {
            self.r[rd] = result;
        }
    }

    fn arm_mrs(&mut self, op: u32) {
        let rd = ((op >> 12) & 15) as usize;
        let v = if op & (1 << 22) != 0 {
            self.current_spsr()
        } else {
            self.cpsr
        };
        // MRS to R15 writes it without a refill (unpredictable).
        self.r[rd] = v;
    }

    fn arm_msr(&mut self, rm: u32, op: u32, immediate: bool) {
        let value = if immediate {
            (op & 0xFF).rotate_right(((op >> 8) & 15) * 2)
        } else {
            self.r[rm as usize]
        };
        let mut mask = 0;
        if op & (1 << 16) != 0 {
            mask |= 0x0000_00FF;
        }
        if op & (1 << 17) != 0 {
            mask |= 0x0000_FF00;
        }
        if op & (1 << 18) != 0 {
            mask |= 0x00FF_0000;
        }
        if op & (1 << 19) != 0 {
            mask |= 0xFF00_0000;
        }
        if op & (1 << 22) != 0 {
            let spsr = self.current_spsr();
            self.set_current_spsr((spsr & !mask) | (value & mask));
        } else {
            if self.mode() == Some(crate::Mode::User) {
                mask &= 0xFF00_0000;
            }
            // Bit 4 of the mode always reads as 1 on the ARM7TDMI.
            let value = if mask & 0xFF != 0 {
                value | 0x10
            } else {
                value
            };
            let v = (self.cpsr & !mask) | (value & mask);
            self.set_cpsr(v);
        }
    }

    fn arm_mul(&mut self, bus: &mut impl Bus, op: u32) {
        let rd = ((op >> 16) & 15) as usize;
        let rm = self.reg_late(op & 15);
        let rs = self.reg_late(op >> 8);
        let m = Cpu::multiply_cycles(rs, true);
        let accum = if op & (1 << 21) != 0 {
            self.reg_late(op >> 12)
        } else {
            0
        };
        let r = rm.wrapping_mul(rs).wrapping_add(accum);
        self.idle(bus, m + u32::from(op & (1 << 21) != 0));
        if op & (1 << 20) != 0 {
            self.set_nz(r);
            self.set_c(if m == 4 {
                mul_carry::simple(rs)
            } else {
                mul_carry::lo(rm, rs, accum)
            });
        }
        self.write_reg_no_flush(rd, r);
    }

    fn arm_mull(&mut self, bus: &mut impl Bus, op: u32) {
        let hi = ((op >> 16) & 15) as usize;
        let lo = ((op >> 12) & 15) as usize;
        let rm = self.reg_late(op & 15);
        let rs = self.reg_late(op >> 8);
        let signed = op & (1 << 22) != 0;
        let accumulate = op & (1 << 21) != 0;
        let m = Cpu::multiply_cycles(rs, signed);
        let (acc_hi, acc_lo) = if accumulate {
            (self.reg_late(hi as u32), self.reg_late(lo as u32))
        } else {
            (0, 0)
        };
        let product = if signed {
            (i64::from(rm as i32) * i64::from(rs as i32)) as u64
        } else {
            u64::from(rm) * u64::from(rs)
        };
        let r = product.wrapping_add((u64::from(acc_hi) << 32) | u64::from(acc_lo));
        self.idle(bus, m + 1 + u32::from(accumulate));
        if op & (1 << 20) != 0 {
            self.cpsr &= !(psr::N | psr::Z);
            if r >> 63 != 0 {
                self.cpsr |= psr::N;
            }
            if r == 0 {
                self.cpsr |= psr::Z;
            }
            self.set_c(if m == 4 {
                mul_carry::hi(rm, rs, acc_hi, signed)
            } else {
                mul_carry::lo(rm, rs, acc_lo)
            });
        }
        self.write_reg_no_flush(lo, r as u32);
        self.write_reg_no_flush(hi, (r >> 32) as u32);
    }

    fn arm_swp(&mut self, bus: &mut impl Bus, op: u32) {
        let rn = self.reg_late(op >> 16);
        let rd = ((op >> 12) & 15) as usize;
        let rm = self.reg_late(op & 15);
        if op & (1 << 22) != 0 {
            let v = self.read8(bus, rn);
            self.write8(bus, rn, rm as u8);
            self.idle(bus, 1);
            self.load_reg(bus, rd, u32::from(v));
        } else {
            let v = self.read_word_rotated(bus, rn);
            self.write32(bus, rn, rm);
            self.idle(bus, 1);
            self.load_reg(bus, rd, v);
        }
    }

    /// `LDRH`, `STRH`, `LDRSB`, `LDRSH`.
    fn arm_halfword(&mut self, bus: &mut impl Bus, op: u32) {
        let pre = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let writeback = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 15) as usize;
        let rd = ((op >> 12) & 15) as usize;
        let offset = if op & (1 << 22) != 0 {
            ((op >> 4) & 0xF0) | (op & 15)
        } else {
            self.r[(op & 15) as usize]
        };
        let base = self.r[rn];
        let addr = match (pre, up) {
            (false, _) => base,
            (true, true) => base.wrapping_add(offset),
            (true, false) => base.wrapping_sub(offset),
        };
        let moved = self.writeback_value(rn, up, offset);
        let kind = (op >> 5) & 3;
        if kind == 0 {
            // Not a halfword transfer (`SH = 00` is SWP/multiply space):
            // no effect.
            return;
        }
        if load {
            let v = match kind {
                1 => self.read_half_rotated(bus, addr),
                2 => self.read_byte_signed(bus, addr),
                _ => self.read_half_signed(bus, addr),
            };
            if writeback || !pre {
                self.write_reg_no_flush(rn, moved);
            }
            self.idle(bus, 1);
            self.load_reg(bus, rd, v);
        } else if kind == 1 {
            let mut v = self.r[rd];
            if rd == 15 {
                v = v.wrapping_add(4);
            }
            self.write16(bus, addr, v as u16);
            if writeback || !pre {
                self.write_reg_no_flush(rn, moved);
            }
        } else {
            // `LDRD`/`STRD` encodings (ARMv5TE): unpredictable on ARMv4T;
            // the ARM7TDMI performs no memory access.
            self.idle(bus, 1);
            if writeback || !pre {
                self.write_reg_no_flush(rn, moved);
            }
            if kind == 2 {
                self.idle(bus, 1);
            }
        }
    }

    /// `LDR`, `STR`, `LDRB`, `STRB` (and the `T` variants, which are the
    /// same without memory protection).
    fn arm_single_transfer(&mut self, bus: &mut impl Bus, op: u32) {
        let pre = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let byte = op & (1 << 22) != 0;
        let writeback = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 15) as usize;
        let rd = ((op >> 12) & 15) as usize;
        let offset = if op & (1 << 25) != 0 {
            let kind = (op >> 5) & 3;
            shift_imm(
                kind,
                self.r[(op & 15) as usize],
                (op >> 7) & 31,
                self.carry(),
            )
            .0
        } else {
            op & 0xFFF
        };
        let base = self.r[rn];
        let addr = match (pre, up) {
            (false, _) => base,
            (true, true) => base.wrapping_add(offset),
            (true, false) => base.wrapping_sub(offset),
        };
        let moved = self.writeback_value(rn, up, offset);
        if load {
            let v = if byte {
                u32::from(self.read8(bus, addr))
            } else {
                self.read_word_rotated(bus, addr)
            };
            if writeback || !pre {
                self.write_reg_no_flush(rn, moved);
            }
            self.idle(bus, 1);
            self.load_reg(bus, rd, v);
        } else {
            let mut v = self.r[rd];
            if rd == 15 {
                v = v.wrapping_add(4);
            }
            if byte {
                self.write8(bus, addr, v as u8);
            } else {
                self.write32(bus, addr, v);
            }
            if writeback || !pre {
                self.write_reg_no_flush(rn, moved);
            }
        }
    }

    /// `LDM`, `STM`.
    fn arm_block_transfer(&mut self, bus: &mut impl Bus, op: u32) {
        let pre = op & (1 << 24) != 0;
        let up = op & (1 << 23) != 0;
        let user = op & (1 << 22) != 0;
        let writeback = op & (1 << 21) != 0;
        let load = op & (1 << 20) != 0;
        let rn = ((op >> 16) & 15) as usize;
        self.block_transfer(bus, rn, op as u16, pre, up, user, writeback, load);
    }

    /// Shared by `LDM`/`STM` and the Thumb `PUSH`/`POP`/`LDMIA`/`STMIA`.
    ///
    /// - An empty list transfers `R15` and moves the base by 0x40.
    /// - The base is written back after the first transfer, so `STM`
    ///   stores the old base when it is the first register and the new one
    ///   otherwise; a loaded base wins over the write-back.
    /// - With `user` (`^`) and no `R15` load, the user bank registers are
    ///   transferred (and written back); with `R15` loaded, `SPSR` is
    ///   copied to `CPSR`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn block_transfer(
        &mut self,
        bus: &mut impl Bus,
        rn: usize,
        list: u16,
        pre: bool,
        up: bool,
        user: bool,
        writeback: bool,
        load: bool,
    ) {
        let empty = list == 0;
        let (list, bytes) = if empty {
            (0x8000u16, 0x40u32)
        } else {
            (list, list.count_ones() * 4)
        };
        let base = self.r[rn];
        let (mut addr, new_base) = if up {
            (
                if pre { base.wrapping_add(4) } else { base },
                base.wrapping_add(bytes),
            )
        } else {
            let start = base.wrapping_sub(bytes);
            (if pre { start } else { start.wrapping_add(4) }, start)
        };
        let transfer_pc = list & 0x8000 != 0;
        let old_mode = self.cpsr;
        let switch = user && !(load && transfer_pc);
        if switch {
            self.switch_mode(crate::Mode::User as u32);
        }
        let mut first = true;
        for i in 0..16 {
            if list & (1 << i) == 0 {
                continue;
            }
            if load {
                let v = self.read32(bus, addr);
                if writeback && first {
                    self.write_reg_no_flush(rn, new_base);
                }
                self.r[i] = v;
            } else {
                // R15 is stored as + 12 (Thumb: + 6), unless the base
                // write-back already replaced it.
                let mut v = self.r[i];
                if i == 15 && !self.pc_written {
                    v = v.wrapping_add(if self.thumb() { 2 } else { 4 });
                }
                self.write32(bus, addr, v);
                if writeback && first {
                    self.write_reg_no_flush(rn, new_base);
                }
            }
            first = false;
            addr = addr.wrapping_add(4);
        }
        if switch {
            self.switch_mode(old_mode);
        }
        if load {
            self.idle(bus, 1);
            if transfer_pc {
                if user {
                    self.restore_cpsr();
                }
                // Thumb `POP {PC}` clears bit 0; the empty-list form
                // keeps it.
                let pc = if self.thumb() && !empty {
                    self.r[15] & !1
                } else {
                    self.r[15]
                };
                self.branch(bus, pc);
            }
        }
    }

    /// Register `n` read after the first cycle: `R15` reads as + 12.
    fn reg_late(&self, n: u32) -> u32 {
        let n = (n & 15) as usize;
        if n == 15 {
            self.r[15].wrapping_add(4)
        } else {
            self.r[n]
        }
    }

    /// Base write-back value of a single transfer. The base is read
    /// again after the first cycle, so a PC base reads as + 12.
    fn writeback_value(&self, rn: usize, up: bool, offset: u32) -> u32 {
        let base = if rn == 15 {
            self.r[15].wrapping_add(4)
        } else {
            self.r[rn]
        };
        if up {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        }
    }

    /// Writes a result register; a write to `R15` (write-back to a PC
    /// base, a multiply into `R15`, unpredictable on hardware) refills
    /// the pipeline from the new value at the end of the instruction.
    pub(crate) fn write_reg_no_flush(&mut self, rd: usize, v: u32) {
        self.r[rd] = v;
        if rd == 15 {
            self.pc_written = true;
        }
    }

    /// Result of a load: a load into `R15` branches (ARM: `bit 0` ignored).
    pub(crate) fn load_reg(&mut self, bus: &mut impl Bus, rd: usize, v: u32) {
        if rd == 15 {
            self.branch(bus, v);
        } else {
            self.r[rd] = v;
        }
    }
}
