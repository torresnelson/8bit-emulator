//! Carry flag of the flag-setting multiplies.
//!
//! The ARM7TDMI leaves `C` "meaningless" after `MULS`/`MLAS`/`UMULLS`/...;
//! in practice it is a bit of the internal Booth multiplier's carry-save
//! adder. This is a Rust port of the algorithm by zaydlang and
//! calc84maniac (as used by NanoBoyAdvance), altered from its original
//! C++ form. Original notice:
//!
//! Copyright (C) 2024 zaydlang, calc84maniac
//!
//! This software is provided 'as-is', without any express or implied
//! warranty. In no event will the authors be held liable for any damages
//! arising from the use of this software.
//!
//! Permission is granted to anyone to use this software for any purpose,
//! including commercial applications, and to alter it and redistribute it
//! freely, subject to the following restrictions:
//!
//!   1. The origin of this software must not be misrepresented; you must
//!      not claim that you wrote the original software. If you use this
//!      software in a product, an acknowledgment in the product
//!      documentation would be appreciated but is not required.
//!   2. Altered source versions must be plainly marked as such, and must
//!      not be misrepresented as being the original software.
//!   3. This notice may not be removed or altered from any source
//!      distribution.

/// Sign-extends the low `32 - shift` bits of `v << shift`.
fn sext_shl(v: u32, shift: u32) -> u32 {
    ((v << shift) as i32 >> shift) as u32
}

/// Carry when the multiplier used all four cycles: the last Booth
/// addend is negative only when the top two bits are `10`.
pub(crate) fn simple(multiplier: u32) -> bool {
    multiplier >> 30 == 2
}

/// Carry when the multiplication terminated early (any multiply).
pub(crate) fn lo(multiplicand: u32, multiplier: u32, mut accum: u32) -> bool {
    let multiplicand = multiplicand | 1;
    let mut booth = sext_shl(multiplier, 31);
    let mut carry = multiplicand.wrapping_mul(booth);
    let mut sum = carry.wrapping_add(accum);
    let mut shift: i32 = 29;
    loop {
        // Four Booth iterations per 8 multiplier bits.
        for _ in 0..4 {
            let next = if shift >= 0 {
                sext_shl(multiplier, shift as u32)
            } else {
                multiplier
            };
            let factor = next.wrapping_sub(booth);
            booth = next;
            let addend = multiplicand.wrapping_mul(factor);
            accum ^= carry ^ addend;
            sum = sum.wrapping_add(addend);
            carry = sum.wrapping_sub(accum);
            shift -= 2;
        }
        if booth == multiplier {
            break;
        }
    }
    carry >> 31 != 0
}

/// Carry of a long multiply that used all four cycles.
pub(crate) fn hi(multiplicand: u32, multiplier: u32, accum_hi: u32, signed: bool) -> bool {
    let (multiplicand, multiplier) = if signed {
        (
            ((multiplicand as i32) >> 6) as u32,
            ((multiplier as i32) >> 26) as u32,
        )
    } else {
        (multiplicand >> 6, multiplier >> 26)
    };
    let multiplicand = multiplicand | 1;
    let carry = !accum_hi & 0x2000_0000;
    let mut accum = accum_hi.wrapping_sub(0x0800_0000);

    let booth0 = sext_shl(multiplier, 27);
    let booth1 = sext_shl(multiplier, 29);
    let booth2 = sext_shl(multiplier, 31);
    let factor0 = multiplier.wrapping_sub(booth0);
    let factor1 = booth0.wrapping_sub(booth1);
    let factor2 = booth1.wrapping_sub(booth2);

    let mut addend = multiplicand.wrapping_mul(factor2);
    accum = accum.wrapping_sub(addend & 0x1000_0000);
    addend = multiplicand.wrapping_mul(factor1);
    accum = accum.wrapping_sub(addend & 0x4000_0000);
    let mut sum = accum.wrapping_add(addend & 0x2000_0000);
    accum = accum.wrapping_sub(carry);
    addend = multiplicand.wrapping_mul(factor0);
    sum = sum.wrapping_add(addend & 0x4000_0000);
    (sum ^ accum) >> 31 != 0
}
