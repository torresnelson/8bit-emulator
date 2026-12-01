//! The GSU instruction set (fullsnes "GSU-n CPU MOV/ALU/JMP and Prefix
//! Opcodes").
//!
//! Every opcode except the prefixes (`ALT1-3`, `TO`, `FROM`, `WITH`)
//! and the branches clears the prefix state afterwards (`B`, `ALT1`,
//! `ALT2`, source and destination back to R0), `NOP` included. The
//! branches keep it, so a prefix before a branch applies to the opcode
//! after it. `ALT1`/`ALT2` select variants: an opcode without the
//! variant ignores them.
//!
//! R15 always holds the address of the byte after the opcode (the one
//! in the pipeline), so branches and `LINK` are relative to it and a
//! write to R15 makes the GSU execute the pipelined byte (the delay
//! slot) before the target.

use crate::{GsuBus, NOP, cfgr};

impl crate::Gsu {
    /// Source register (`FROM`/`WITH`, default R0).
    #[inline]
    fn sr(&self) -> u16 {
        self.r[usize::from(self.sreg & 15)]
    }

    /// Writes register `n`, noting R14 (ROM buffer reload) and R15
    /// (jump) writes.
    #[inline]
    pub(crate) fn set_reg(&mut self, n: u8, v: u16) {
        let n = n & 15;
        self.r[usize::from(n)] = v;
        if n == 14 {
            self.r14_modified = true;
        } else if n == 15 {
            self.r15_modified = true;
        }
    }

    /// Writes the destination register (`TO`/`WITH`, default R0).
    #[inline]
    fn set_dr(&mut self, v: u16) {
        self.set_reg(self.dreg, v);
    }

    /// Sets S and Z from a 16-bit result.
    #[inline]
    fn set_sz(&mut self, v: u16) {
        self.s = v & 0x8000 != 0;
        self.z = v == 0;
    }

    /// Back to no prefix: `B`, `ALT1`, `ALT2` clear, R0 as source and
    /// destination.
    #[inline]
    fn clear_prefix(&mut self) {
        self.b = false;
        self.alt1 = false;
        self.alt2 = false;
        self.sreg = 0;
        self.dreg = 0;
    }

    /// Reads the operand byte: the pipelined byte is consumed and the
    /// next one fetched.
    #[inline]
    fn operand<M: GsuBus>(&mut self, mem: &mut M) -> u8 {
        let v = self.pipeline;
        self.r[15] = self.r[15].wrapping_add(1);
        self.pipeline = self.fetch(mem, self.r[15]);
        self.r15_modified = false;
        v
    }

    /// Executes opcode `op` with the current prefix state.
    pub(crate) fn execute<M: GsuBus>(&mut self, mem: &mut M, op: u8) {
        let n = op & 15;
        match op {
            0x00 => self.stop(),
            0x01 => self.clear_prefix(),
            0x02 => self.cache_op(),
            0x03 => {
                // LSR
                let v = self.sr();
                self.cy = v & 1 != 0;
                let r = v >> 1;
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x04 => {
                // ROL
                let v = self.sr();
                let r = (v << 1) | u16::from(self.cy);
                self.cy = v & 0x8000 != 0;
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x05 => self.branch(mem, true),
            0x06 => self.branch(mem, self.s == self.ov),
            0x07 => self.branch(mem, self.s != self.ov),
            0x08 => self.branch(mem, !self.z),
            0x09 => self.branch(mem, self.z),
            0x0A => self.branch(mem, !self.s),
            0x0B => self.branch(mem, self.s),
            0x0C => self.branch(mem, !self.cy),
            0x0D => self.branch(mem, self.cy),
            0x0E => self.branch(mem, !self.ov),
            0x0F => self.branch(mem, self.ov),
            0x10..=0x1F => {
                if self.b {
                    // MOVE Rn, Rs
                    let v = self.sr();
                    self.set_reg(n, v);
                    self.clear_prefix();
                } else {
                    // TO Rn
                    self.dreg = n;
                }
            }
            0x20..=0x2F => {
                // WITH Rn
                self.sreg = n;
                self.dreg = n;
                self.b = true;
            }
            0x30..=0x3B => {
                // STW (Rn) / STB (Rn)
                let addr = self.r[usize::from(n)];
                self.ramaddr = addr;
                let v = self.sr();
                self.write_ram(mem, addr, v as u8);
                if !self.alt1 {
                    self.write_ram(mem, addr ^ 1, (v >> 8) as u8);
                }
                self.clear_prefix();
            }
            0x3C => {
                // LOOP
                let c = self.r[12].wrapping_sub(1);
                self.r[12] = c;
                self.set_sz(c);
                if c != 0 {
                    self.set_reg(15, self.r[13]);
                }
                self.clear_prefix();
            }
            0x3D => {
                self.b = false;
                self.alt1 = true;
            }
            0x3E => {
                self.b = false;
                self.alt2 = true;
            }
            0x3F => {
                self.b = false;
                self.alt1 = true;
                self.alt2 = true;
            }
            0x40..=0x4B => {
                // LDW (Rn) / LDB (Rn)
                let addr = self.r[usize::from(n)];
                self.ramaddr = addr;
                let lo = self.read_ram(mem, addr);
                let v = if self.alt1 {
                    u16::from(lo)
                } else {
                    let hi = self.read_ram(mem, addr ^ 1);
                    u16::from_le_bytes([lo, hi])
                };
                self.set_dr(v);
                self.clear_prefix();
            }
            0x4C => {
                if self.alt1 {
                    // RPIX
                    let (x, y) = (self.r[1] as u8, self.r[2] as u8);
                    let v = u16::from(self.rpix(mem, x, y));
                    self.set_dr(v);
                    self.set_sz(v);
                } else {
                    // PLOT
                    let (x, y) = (self.r[1] as u8, self.r[2] as u8);
                    self.plot(mem, x, y);
                    self.r[1] = self.r[1].wrapping_add(1);
                }
                self.clear_prefix();
            }
            0x4D => {
                // SWAP
                let r = self.sr().rotate_left(8);
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x4E => {
                if self.alt1 {
                    // CMODE
                    self.por = (self.sr() as u8) & 0x1F;
                } else {
                    // COLOR
                    self.colr = self.color(self.sr() as u8);
                }
                self.clear_prefix();
            }
            0x4F => {
                // NOT
                let r = !self.sr();
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x50..=0x5F => {
                // ADD / ADC (Rn or #n with ALT2)
                let a = self.sr();
                let b = if self.alt2 {
                    u16::from(n)
                } else {
                    self.r[usize::from(n)]
                };
                let carry = u32::from(self.alt1 && self.cy);
                let wide = u32::from(a) + u32::from(b) + carry;
                let r = wide as u16;
                self.ov = !(a ^ b) & (b ^ r) & 0x8000 != 0;
                self.cy = wide > 0xFFFF;
                self.set_sz(r);
                self.set_dr(r);
                self.clear_prefix();
            }
            0x60..=0x6F => {
                // SUB Rn / SBC Rn (ALT1) / SUB #n (ALT2) / CMP Rn (ALT3)
                let a = self.sr();
                let b = if self.alt2 && !self.alt1 {
                    u16::from(n)
                } else {
                    self.r[usize::from(n)]
                };
                let borrow = i32::from(self.alt1 && !self.alt2 && !self.cy);
                let wide = i32::from(a) - i32::from(b) - borrow;
                let r = wide as u16;
                self.ov = (a ^ b) & (a ^ r) & 0x8000 != 0;
                self.cy = wide >= 0;
                self.set_sz(r);
                if !(self.alt1 && self.alt2) {
                    self.set_dr(r);
                }
                self.clear_prefix();
            }
            0x70 => {
                // MERGE
                let r = (self.r[7] & 0xFF00) | (self.r[8] >> 8);
                self.set_dr(r);
                self.ov = r & 0xC0C0 != 0;
                self.s = r & 0x8080 != 0;
                self.cy = r & 0xE0E0 != 0;
                self.z = r & 0xF0F0 != 0;
                self.clear_prefix();
            }
            0x71..=0x7F => {
                // AND / BIC (ALT1), register or #n (ALT2)
                let b = if self.alt2 {
                    u16::from(n)
                } else {
                    self.r[usize::from(n)]
                };
                let r = self.sr() & if self.alt1 { !b } else { b };
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x80..=0x8F => {
                // MULT / UMULT (ALT1), register or #n (ALT2)
                let b = if self.alt2 {
                    u16::from(n)
                } else {
                    self.r[usize::from(n)]
                };
                let a = self.sr();
                let r = if self.alt1 {
                    u16::from(a as u8) * u16::from(b as u8)
                } else {
                    (i16::from(a as u8 as i8) * i16::from(b as u8 as i8)) as u16
                };
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
                if self.cfgr & cfgr::MS0 == 0 {
                    self.tick(mem, self.cycle_cost());
                }
            }
            0x90 => {
                // SBK
                let (addr, v) = (self.ramaddr, self.sr());
                self.write_ram(mem, addr, v as u8);
                self.write_ram(mem, addr ^ 1, (v >> 8) as u8);
                self.clear_prefix();
            }
            0x91..=0x94 => {
                // LINK #n
                self.r[11] = self.r[15].wrapping_add(u16::from(n));
                self.clear_prefix();
            }
            0x95 => {
                // SEX
                let r = self.sr() as u8 as i8 as i16 as u16;
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x96 => {
                // ASR / DIV2 (ALT1: -1 / 2 = 0)
                let v = self.sr();
                self.cy = v & 1 != 0;
                let mut r = ((v as i16) >> 1) as u16;
                if self.alt1 && v == 0xFFFF {
                    r = 0;
                }
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x97 => {
                // ROR
                let v = self.sr();
                let r = (u16::from(self.cy) << 15) | (v >> 1);
                self.cy = v & 1 != 0;
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0x98..=0x9D => {
                if self.alt1 {
                    // LJMP Rn: PBR = Rn, R15 = Rs, cache reset
                    self.pbr = (self.r[usize::from(n)] as u8) & 0x7F;
                    let target = self.sr();
                    self.set_reg(15, target);
                    self.cbr = target & 0xFFF0;
                    self.cache_valid = 0;
                } else {
                    // JMP Rn
                    self.set_reg(15, self.r[usize::from(n)]);
                }
                self.clear_prefix();
            }
            0x9E => {
                // LOB
                let r = self.sr() & 0xFF;
                self.set_dr(r);
                self.s = r & 0x80 != 0;
                self.z = r == 0;
                self.clear_prefix();
            }
            0x9F => {
                // FMULT / LMULT (ALT1: low word to R4)
                let product = i32::from(self.sr() as i16) * i32::from(self.r[6] as i16);
                let product = product as u32;
                if self.alt1 {
                    self.r[4] = product as u16;
                }
                let r = (product >> 16) as u16;
                self.set_dr(r);
                self.s = product & 0x8000_0000 != 0;
                self.cy = product & 0x8000 != 0;
                self.z = r == 0;
                self.clear_prefix();
                let extra = if self.cfgr & cfgr::MS0 != 0 { 3 } else { 7 };
                self.tick(mem, extra * self.cycle_cost());
            }
            0xA0..=0xAF => {
                if self.alt1 {
                    // LMS Rn, (2 * kk)
                    let addr = u16::from(self.operand(mem)) << 1;
                    self.ramaddr = addr;
                    let lo = self.read_ram(mem, addr);
                    let hi = self.read_ram(mem, addr ^ 1);
                    self.set_reg(n, u16::from_le_bytes([lo, hi]));
                } else if self.alt2 {
                    // SMS (2 * kk), Rn
                    let addr = u16::from(self.operand(mem)) << 1;
                    self.ramaddr = addr;
                    let v = self.r[usize::from(n)];
                    self.write_ram(mem, addr, v as u8);
                    self.write_ram(mem, addr ^ 1, (v >> 8) as u8);
                } else {
                    // IBT Rn, #pp (sign extended)
                    let v = self.operand(mem) as i8 as i16 as u16;
                    self.set_reg(n, v);
                }
                self.clear_prefix();
            }
            0xB0..=0xBF => {
                if self.b {
                    // MOVES Rd, Rn
                    let v = self.r[usize::from(n)];
                    self.set_dr(v);
                    self.ov = v & 0x80 != 0;
                    self.set_sz(v);
                    self.clear_prefix();
                } else {
                    // FROM Rn
                    self.sreg = n;
                }
            }
            0xC0 => {
                // HIB
                let r = self.sr() >> 8;
                self.set_dr(r);
                self.s = r & 0x80 != 0;
                self.z = r == 0;
                self.clear_prefix();
            }
            0xC1..=0xCF => {
                // OR / XOR (ALT1), register or #n (ALT2)
                let b = if self.alt2 {
                    u16::from(n)
                } else {
                    self.r[usize::from(n)]
                };
                let a = self.sr();
                let r = if self.alt1 { a ^ b } else { a | b };
                self.set_dr(r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0xD0..=0xDE => {
                // INC Rn
                let r = self.r[usize::from(n)].wrapping_add(1);
                self.set_reg(n, r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0xDF => {
                if !self.alt2 {
                    // GETC
                    let v = self.read_rom_buffer(mem);
                    self.colr = self.color(v);
                } else if !self.alt1 {
                    // RAMB
                    self.sync_ram_buffer(mem);
                    self.rambr = (self.sr() as u8) & 1;
                } else {
                    // ROMB
                    self.sync_rom_buffer(mem);
                    self.rombr = (self.sr() as u8) & 0x7F;
                }
                self.clear_prefix();
            }
            0xE0..=0xEE => {
                // DEC Rn
                let r = self.r[usize::from(n)].wrapping_sub(1);
                self.set_reg(n, r);
                self.set_sz(r);
                self.clear_prefix();
            }
            0xEF => {
                // GETB / GETBH (ALT1) / GETBL (ALT2) / GETBS (ALT3)
                let v = self.read_rom_buffer(mem);
                let r = match (self.alt2, self.alt1) {
                    (false, false) => u16::from(v),
                    (false, true) => (u16::from(v) << 8) | (self.sr() & 0xFF),
                    (true, false) => (self.sr() & 0xFF00) | u16::from(v),
                    (true, true) => v as i8 as i16 as u16,
                };
                self.set_dr(r);
                self.clear_prefix();
            }
            0xF0..=0xFF => {
                if self.alt1 {
                    // LM Rn, (hilo)
                    let lo = self.operand(mem);
                    let hi = self.operand(mem);
                    let addr = u16::from_le_bytes([lo, hi]);
                    self.ramaddr = addr;
                    let a = self.read_ram(mem, addr);
                    let b = self.read_ram(mem, addr ^ 1);
                    self.set_reg(n, u16::from_le_bytes([a, b]));
                } else if self.alt2 {
                    // SM (hilo), Rn
                    let lo = self.operand(mem);
                    let hi = self.operand(mem);
                    let addr = u16::from_le_bytes([lo, hi]);
                    self.ramaddr = addr;
                    let v = self.r[usize::from(n)];
                    self.write_ram(mem, addr, v as u8);
                    self.write_ram(mem, addr ^ 1, (v >> 8) as u8);
                } else {
                    // IWT Rn, #hilo
                    let lo = self.operand(mem);
                    let hi = self.operand(mem);
                    self.set_reg(n, u16::from_le_bytes([lo, hi]));
                }
                self.clear_prefix();
            }
        }
    }

    /// `STOP`: clears `GO`, raises the IRQ unless `CFGR` masks it. The
    /// byte after `STOP` was already fetched, so R15 ends at `STOP + 2`.
    /// The code cache is kept.
    fn stop(&mut self) {
        if self.cfgr & cfgr::IRQ_MASK == 0 {
            self.irq = true;
        }
        self.go = false;
        self.pipeline = NOP;
        self.clear_prefix();
    }

    /// `CACHE`: sets `CBR` to the line of the next opcode and empties the
    /// cache when that moves it.
    fn cache_op(&mut self) {
        let base = self.r[15] & 0xFFF0;
        if self.cbr != base {
            self.cbr = base;
            self.cache_valid = 0;
        }
        self.clear_prefix();
    }

    /// `Bxx`: relative to the address after the displacement; the byte
    /// there runs before the target (delay slot). Prefixes are kept.
    fn branch<M: GsuBus>(&mut self, mem: &mut M, taken: bool) {
        let d = self.operand(mem) as i8;
        if taken {
            let target = self.r[15].wrapping_add(d as i16 as u16);
            self.set_reg(15, target);
        }
    }

    /// `COLOR`/`GETC` input through the `POR` high-nibble and
    /// freeze-high options.
    pub(crate) fn color(&self, source: u8) -> u8 {
        if self.por & crate::por::HIGH_NIBBLE != 0 {
            (self.colr & 0xF0) | (source >> 4)
        } else if self.por & crate::por::FREEZE_HIGH != 0 {
            (self.colr & 0xF0) | (source & 0x0F)
        } else {
            source
        }
    }
}
