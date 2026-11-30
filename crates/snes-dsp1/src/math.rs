//! DSP-1 fixed-point primitives: sine/cosine, normalization, inverse
//! and the data ROM words they read.
//!
//! Numbers are Q15 coefficients (`-1.0..1.0` as `i16`), sometimes with a
//! separate exponent so that the value is `coefficient * 2^exponent`.
//! All arithmetic mirrors the reverse-engineered DSP-1 routines (the
//! "dsp1emu" HLE by Andreas Naive, Ivar and others, used by snes9x and
//! bsnes): products are 32-bit, then truncated to 16 bits wherever the
//! chip stores a 16-bit register. Truncation is a plain `as i16` wrap.

use core::f64::consts::PI;

/// The subset of the DSP-1 data ROM (1024 x 16-bit) the command
/// routines read, rebuilt from formulas instead of shipping a dump:
///
/// - `$022-$030`: `2^0 .. 2^14`, `$031`: `$7FFF` (about 1.0);
/// - `$032-$040`: `2^14 .. 2^0` (shift right tables). Word `$03C` is
///   `$0001` instead of `$0010` in the dumped chips, and the HLE
///   routines read it, so it is kept;
/// - `$065-$0E4`: reciprocal seeds, `round(2^29 / c)` for
///   `c = $4000 + 128 k` (saturated to `$7FFF`);
/// - `$0E5-$115`: square roots, `floor(sqrt(c / 2^15) * 32767)` for
///   `c = 512 (16 + j)` (the dumped table rounds one entry up, which the
///   `+ 1/1024` bias reproduces);
/// - `$324-$328`: the polynomial constants of the `Parameter` zenith
///   clip correction (`$327` is pi in Q13, also the slope of
///   [`MUL_TABLE`]).
///
/// Every other word reads as zero. Only the memory dump command
/// (`$1F`) exposes the whole array, so those zeros are the one visible
/// difference from a real chip.
pub const DATA_ROM: [u16; 1024] = build_data_rom();

const fn build_data_rom() -> [u16; 1024] {
    let mut rom = [0u16; 1024];
    let mut i = 0;
    while i < 15 {
        rom[0x22 + i] = 1 << i;
        rom[0x32 + i] = 0x4000 >> i;
        i += 1;
    }
    rom[0x31] = 0x7FFF;
    rom[0x3C] = 0x0001;
    let mut k = 0;
    while k < 128 {
        let c = 0x4000 + ((k as u32) << 7);
        let r = ((1u32 << 29) + c / 2) / c;
        rom[0x65 + k] = if r > 0x7FFF { 0x7FFF } else { r as u16 };
        k += 1;
    }
    let mut j = 0;
    while j < 49 {
        let c = ((16 + j as u64) << 9) * 32767 * 32767 * 32;
        rom[0xE5 + j] = ((c.isqrt() + 1) >> 10) as u16;
        j += 1;
    }
    rom[0x324] = 0x0A26;
    rom[0x325] = 0x277A;
    rom[0x326] = 0x00CE;
    rom[0x327] = 0x6488;
    rom[0x328] = 0x14AC;
    rom
}

/// Data ROM word as the chip's unsigned 16-bit operand; indexes outside
/// the ROM read as zero (they only occur for exponents far beyond the
/// Q15 range, where the shift result is zero anyway).
fn rom(index: i32) -> i32 {
    usize::try_from(index)
        .ok()
        .and_then(|i| DATA_ROM.get(i))
        .map_or(0, |&w| i32::from(w))
}

/// `sin(2 pi k / 256)` in Q15, truncated toward zero, `$7FFF` at the
/// peak; the second half is the negated first half.
pub const SIN_TABLE: [i16; 256] = build_sin_table();

/// Interpolation slopes: `floor(k * 25736 / 8192)`, that is `k * pi` in
/// Q15 radians per 1/65536 turn, used to step between [`SIN_TABLE`]
/// entries.
pub const MUL_TABLE: [i16; 256] = build_mul_table();

const fn sine_q15(k: usize) -> i16 {
    // Quarter wave only (k <= 64), so the Taylor series converges fast.
    let x = PI * (k as f64) / 128.0;
    let mut term = x;
    let mut sum = x;
    let mut n = 1;
    while n < 16 {
        let d = (2 * n * (2 * n + 1)) as f64;
        term = -term * x * x / d;
        sum += term;
        n += 1;
    }
    let v = (sum * 32768.0) as i32;
    if v > 32767 { 32767 } else { v as i16 }
}

const fn build_sin_table() -> [i16; 256] {
    let mut t = [0i16; 256];
    let mut k = 0;
    while k < 128 {
        let s = if k <= 64 {
            sine_q15(k)
        } else {
            sine_q15(128 - k)
        };
        t[k] = s;
        t[k + 128] = -s;
        k += 1;
    }
    t
}

const fn build_mul_table() -> [i16; 256] {
    let mut t = [0i16; 256];
    let mut k = 0;
    while k < 256 {
        t[k] = ((k as i32 * 0x6488) >> 13) as i16;
        k += 1;
    }
    t
}

/// `(a * b) >> 15` truncated to 16 bits: the Q15 product.
#[inline]
pub fn mul(a: i32, b: i32) -> i16 {
    (a.wrapping_mul(b) >> 15) as i16
}

/// `(a * b) >> 15` kept at 32 bits (the chip's accumulator before a
/// store).
#[inline]
pub fn mul32(a: i32, b: i32) -> i32 {
    a.wrapping_mul(b) >> 15
}

/// Sine of a 16-bit angle (`$10000` = one turn) in Q15.
pub fn sin(angle: i16) -> i16 {
    if angle < 0 {
        if angle == i16::MIN {
            return 0;
        }
        return sin(-angle).wrapping_neg();
    }
    let hi = (angle >> 8) as usize;
    let lo = (angle & 0xFF) as usize;
    let s =
        i32::from(SIN_TABLE[hi]) + mul32(i32::from(MUL_TABLE[lo]), i32::from(SIN_TABLE[0x40 + hi]));
    s.min(32767) as i16
}

/// Cosine of a 16-bit angle in Q15.
pub fn cos(angle: i16) -> i16 {
    let mut angle = angle;
    if angle < 0 {
        if angle == i16::MIN {
            return i16::MIN;
        }
        angle = -angle;
    }
    let hi = (angle >> 8) as usize;
    let lo = (angle & 0xFF) as usize;
    let s =
        i32::from(SIN_TABLE[0x40 + hi]) - mul32(i32::from(MUL_TABLE[lo]), i32::from(SIN_TABLE[hi]));
    if s < -32768 { -32767 } else { s as i16 }
}

/// Reciprocal of `coefficient * 2^exponent`, as `(coefficient,
/// exponent)`: a table seed refined by two Newton steps. Zero gives
/// `($7FFF, $2F)`, the chip's "infinity".
pub fn inverse(coefficient: i16, exponent: i16) -> (i16, i16) {
    if coefficient == 0 {
        return (0x7FFF, 0x002F);
    }
    let mut c = coefficient;
    let mut e = exponent;
    let negative = c < 0;
    if negative {
        c = c.max(-32767).wrapping_neg();
    }
    while c < 0x4000 {
        c <<= 1;
        e = e.wrapping_sub(1);
    }
    let ic = if c == 0x4000 {
        if negative {
            e = e.wrapping_sub(1);
            -0x4000
        } else {
            0x7FFF
        }
    } else {
        let c = i32::from(c);
        let mut i = rom(((c - 0x4000) >> 7) + 0x65) as i16;
        for _ in 0..2 {
            let x = i32::from(i);
            i = ((x + mul32(-x, mul32(c, x))) << 1) as i16;
        }
        if negative { i.wrapping_neg() } else { i }
    };
    (ic, 1i16.wrapping_sub(e))
}

/// Count of redundant sign bits below bit 15 (0..=15) of `m`.
fn sign_bits(m: i16) -> i16 {
    let mut i: i16 = 0x4000;
    let mut e = 0;
    if m < 0 {
        while m & i != 0 && i != 0 {
            i >>= 1;
            e += 1;
        }
    } else {
        while m & i == 0 && i != 0 {
            i >>= 1;
            e += 1;
        }
    }
    e
}

/// Normalizes `m` so bit 14 differs from the sign; returns the new
/// coefficient and `exponent` minus the shift.
pub fn normalize(m: i16, exponent: i16) -> (i16, i16) {
    let e = sign_bits(m);
    let c = if e > 0 {
        (i32::from(m).wrapping_mul(rom(0x21 + i32::from(e))) << 1) as i16
    } else {
        m
    };
    (c, exponent.wrapping_sub(e))
}

/// Normalizes a 32-bit product (Q30) to a Q15 coefficient; returns the
/// coefficient and the shift count as exponent.
pub fn normalize_double(product: i32) -> (i16, i16) {
    let n = (product & 0x7FFF) as i16;
    let m = (product >> 15) as i16;
    let mut e = sign_bits(m);
    if e == 0 {
        return (m, 0);
    }
    let mut c = (i32::from(m).wrapping_mul(rom(0x21 + i32::from(e))) << 1) as i16;
    if e < 15 {
        c = c.wrapping_add(((i32::from(n) * rom(0x40 - i32::from(e))) >> 15) as i16);
    } else {
        // `m` is all sign bits: continue into the low half.
        let mut i: i16 = 0x4000;
        if m < 0 {
            while n & i != 0 && i != 0 {
                i >>= 1;
                e += 1;
            }
        } else {
            while n & i == 0 && i != 0 {
                i >>= 1;
                e += 1;
            }
        }
        if e > 15 {
            c = ((i32::from(n) * rom(0x12 + i32::from(e))) << 1) as i16;
        } else {
            c = c.wrapping_add(n);
        }
    }
    (c, e)
}

/// Denormalizes `c * 2^e` back to Q15: saturates to `+-$7FFF` for
/// positive exponents, shifts right for negative ones.
pub fn truncate(c: i16, e: i16) -> i16 {
    if e > 0 {
        if c > 0 {
            return 32767;
        }
        if c < 0 {
            return -32767;
        }
        c
    } else if e < 0 {
        shift_r(c, e)
    } else {
        c
    }
}

/// `c * ROM[$31 + e] >> 15`: a right shift by `-e` for `e <= 0`, by
/// `e` for the positive exponents `Project` uses.
pub fn shift_r(c: i16, e: i16) -> i16 {
    ((i32::from(c) * rom(0x31 + i32::from(e))) >> 15) as i16
}
