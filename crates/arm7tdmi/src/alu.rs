//! Barrel shifter and adder helpers shared by the ARM and Thumb states.

use crate::Cpu;

/// Shift types (instruction bits 5-6).
pub(crate) const LSL: u32 = 0;
pub(crate) const LSR: u32 = 1;
pub(crate) const ASR: u32 = 2;
pub(crate) const ROR: u32 = 3;

/// Shift by an immediate amount (0-31), with the special encodings of
/// amount 0: `LSL #0` passes the value and carry through, `LSR #0` and
/// `ASR #0` mean a shift by 32 and `ROR #0` is `RRX`.
pub(crate) fn shift_imm(kind: u32, v: u32, amount: u32, carry: bool) -> (u32, bool) {
    match (kind & 3, amount & 31) {
        (LSL, 0) => (v, carry),
        (LSL, n) => (v << n, (v >> (32 - n)) & 1 != 0),
        (LSR, 0) => (0, v >> 31 != 0),
        (LSR, n) => (v >> n, (v >> (n - 1)) & 1 != 0),
        (ASR, 0) => (((v as i32) >> 31) as u32, v >> 31 != 0),
        (ASR, n) => (((v as i32) >> n) as u32, (v >> (n - 1)) & 1 != 0),
        (_, 0) => ((v >> 1) | (u32::from(carry) << 31), v & 1 != 0),
        (_, n) => (v.rotate_right(n), (v >> (n - 1)) & 1 != 0),
    }
}

/// Shift by a register amount (bottom byte, 0-255): amount 0 passes the
/// value and carry through; amounts of 32 and more shift everything out.
pub(crate) fn shift_reg(kind: u32, v: u32, amount: u32, carry: bool) -> (u32, bool) {
    let amount = amount & 0xFF;
    if amount == 0 {
        return (v, carry);
    }
    match kind & 3 {
        LSL => match amount {
            1..=31 => (v << amount, (v >> (32 - amount)) & 1 != 0),
            32 => (0, v & 1 != 0),
            _ => (0, false),
        },
        LSR => match amount {
            1..=31 => (v >> amount, (v >> (amount - 1)) & 1 != 0),
            32 => (0, v >> 31 != 0),
            _ => (0, false),
        },
        ASR => match amount {
            1..=31 => (((v as i32) >> amount) as u32, (v >> (amount - 1)) & 1 != 0),
            _ => (((v as i32) >> 31) as u32, v >> 31 != 0),
        },
        _ => match amount & 31 {
            0 => (v, v >> 31 != 0),
            n => (v.rotate_right(n), (v >> (n - 1)) & 1 != 0),
        },
    }
}

impl Cpu {
    /// `a + b + c`, setting `N Z C V` when `s`.
    pub(crate) fn add_flags(&mut self, a: u32, b: u32, c: bool, s: bool) -> u32 {
        let wide = u64::from(a) + u64::from(b) + u64::from(c);
        let r = wide as u32;
        if s {
            self.set_nz(r);
            self.set_c(wide > 0xFFFF_FFFF);
            self.set_v((!(a ^ b) & (a ^ r)) >> 31 != 0);
        }
        r
    }

    /// `a - b - !c` (`c` is the ARM carry, "not borrow"), setting
    /// `N Z C V` when `s`.
    pub(crate) fn sub_flags(&mut self, a: u32, b: u32, c: bool, s: bool) -> u32 {
        self.add_flags(a, !b, c, s)
    }
}
