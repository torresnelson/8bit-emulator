//! High-level emulation (HLE) of the GBA BIOS, for running cartridges
//! without a BIOS image.
//!
//! Without an image the BIOS region holds a small stub ([`stub_image`]):
//! exception vectors and the real BIOS's IRQ dispatcher at `0x128`
//! (which calls the game's handler through `0x03007FFC`), so BIOS read
//! protection returns the same latch values as on hardware during and
//! after an interrupt. Software interrupts are intercepted by the system
//! when the CPU is about to execute the SWI vector (`0x08`): the call
//! returns to the caller at once and [`call`] does the work on the bus.
//!
//! References: GBATEK "BIOS Functions" (arguments, results, which
//! registers change), mGBA's `hle-bios` and `bios.c` (ArcTan, ArcTan2
//! and the decompressors' corner cases).

use alloc::vec;
use alloc::vec::Vec;

use arm7tdmi::Cpu;

use crate::bus::{BIOS_SIZE, Bus};

/// Latch value after a SWI returns (the opcode at `0x188 + 8`).
pub const LATCH_AFTER_SWI: u32 = 0xE3A0_2004;

/// IRQ dispatcher entry in the stub (same address as the real BIOS).
const IRQ_HANDLER: usize = 0x128;

/// Builds the 16 KiB stub BIOS image.
pub fn stub_image() -> Vec<u8> {
    let mut bios = vec![0u8; BIOS_SIZE];
    let mut put = |addr: usize, word: u32| {
        bios[addr..addr + 4].copy_from_slice(&word.to_le_bytes());
    };
    // movs pc, lr: never executed (SWI is intercepted), safe if it is.
    let movs_pc_lr = 0xE1B0_F00E;
    let subs_pc_lr_4 = 0xE25E_F004;
    put(0x00, 0xEAFF_FFFE); // b . (reset: never reached, the HLE resets)
    put(0x04, movs_pc_lr); // undefined instruction
    put(0x08, movs_pc_lr); // SWI
    put(0x0C, subs_pc_lr_4); // prefetch abort
    put(0x10, subs_pc_lr_4); // data abort
    put(0x14, subs_pc_lr_4);
    // b 0x128
    put(0x18, 0xEA00_0000 | ((IRQ_HANDLER as u32 - 0x20) >> 2));
    put(0x1C, subs_pc_lr_4); // FIQ
    let irq = [
        0xE92D_500F, // stmfd sp!, {r0-r3, r12, lr}
        0xE3A0_0301, // mov r0, #0x04000000
        0xE28F_E000, // add lr, pc, #0
        0xE510_F004, // ldr pc, [r0, #-4]
        0xE8BD_500F, // ldmfd sp!, {r0-r3, r12, lr}
        subs_pc_lr_4,
        0,
        // The word fetched while returning: the latch after an IRQ.
        0xE55E_C002,
    ];
    for (i, &w) in irq.iter().enumerate() {
        put(IRQ_HANDLER + 4 * i, w);
    }
    bios
}

/// What the system must do after a BIOS call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Nothing more; the caller continues.
    Done,
    /// Halt the CPU until an interrupt (`Halt`, `Stop`, `CustomHalt`).
    Halt,
    /// `IntrWait`: wait until one of `mask` is set in the BIOS
    /// interrupt flags at `0x03007FF8`.
    IntrWait { mask: u16 },
    /// `SoftReset`: restart at the cartridge (or EWRAM when `ewram`).
    SoftReset { ewram: bool },
}

/// BIOS interrupt flags the game's handler sets (`0x03007FF8`).
pub const BIOS_IF: u32 = 0x0300_7FF8;

/// Sine of `i * 2 pi / 256`, as 1.14 fixed point, for the first quarter.
const SINE_QUARTER: [i32; 65] = [
    0, 402, 804, 1205, 1606, 2006, 2404, 2801, 3196, 3590, 3981, 4370, 4756, 5139, 5520, 5897,
    6270, 6639, 7005, 7366, 7723, 8076, 8423, 8765, 9102, 9434, 9760, 10080, 10394, 10702, 11003,
    11297, 11585, 11866, 12140, 12406, 12665, 12916, 13160, 13395, 13623, 13842, 14053, 14256,
    14449, 14635, 14811, 14978, 15137, 15286, 15426, 15557, 15679, 15791, 15893, 15986, 16069,
    16143, 16207, 16261, 16305, 16340, 16364, 16379, 16384,
];

/// Sine of the angle `a` (256 steps per turn) as 1.14 fixed point.
fn sin256(a: u32) -> i32 {
    let a = (a & 0xFF) as usize;
    match a {
        0..=64 => SINE_QUARTER[a],
        65..=128 => SINE_QUARTER[128 - a],
        129..=192 => -SINE_QUARTER[a - 128],
        _ => -SINE_QUARTER[256 - a],
    }
}

fn cos256(a: u32) -> i32 {
    sin256(a.wrapping_add(64))
}

/// Runs BIOS function `number` with the caller's registers in `cpu`
/// (already back in the caller's mode). Returns the follow-up action
/// and an estimate of the cycles the real BIOS would take.
pub fn call(cpu: &mut Cpu, bus: &mut Bus, number: u8) -> (Action, u32) {
    let r = |cpu: &Cpu, n: usize| cpu.reg(n);
    let mut action = Action::Done;
    let cycles = match number {
        0x00 | 0x26 => {
            action = Action::SoftReset {
                ewram: bus.read8(0x0300_7FFA) != 0,
            };
            200
        }
        0x01 => register_ram_reset(bus, r(cpu, 0)),
        0x02 | 0x03 => {
            action = Action::Halt;
            20
        }
        0x04 | 0x05 => {
            let (discard, mask) = if number == 5 {
                cpu.set_reg(0, 1);
                cpu.set_reg(1, 1);
                (true, 1)
            } else {
                (r(cpu, 0) != 0, r(cpu, 1) as u16)
            };
            bus.write16(0x0400_0208, 1);
            if discard {
                let flags = bus.read16(BIOS_IF);
                bus.write16(BIOS_IF, flags & !mask);
            }
            action = Action::IntrWait {
                mask: mask & crate::irq::ALL,
            };
            30
        }
        0x06 => div(cpu, r(cpu, 0) as i32, r(cpu, 1) as i32),
        0x07 => div(cpu, r(cpu, 1) as i32, r(cpu, 0) as i32),
        0x08 => {
            cpu.set_reg(0, u32::from(isqrt(r(cpu, 0))));
            60
        }
        0x09 => {
            let (v, a, b) = arctan(r(cpu, 0) as i16 as i32);
            cpu.set_reg(0, v as u32);
            cpu.set_reg(1, a as u32);
            cpu.set_reg(3, b as u32);
            60
        }
        0x0A => {
            let v = arctan2(r(cpu, 0) as i16 as i32, r(cpu, 1) as i16 as i32);
            cpu.set_reg(0, u32::from(v));
            80
        }
        0x0B => cpu_set(bus, r(cpu, 0), r(cpu, 1), r(cpu, 2)),
        0x0C => cpu_fast_set(bus, r(cpu, 0), r(cpu, 1), r(cpu, 2)),
        0x0D => {
            cpu.set_reg(0, 0xBAAE_187F);
            20
        }
        0x0E => bg_affine_set(bus, r(cpu, 0), r(cpu, 1), r(cpu, 2)),
        0x0F => obj_affine_set(bus, r(cpu, 0), r(cpu, 1), r(cpu, 2), r(cpu, 3)),
        0x10 => bit_unpack(bus, r(cpu, 0), r(cpu, 1), r(cpu, 2)),
        0x11 => lz77(bus, r(cpu, 0), r(cpu, 1), false),
        0x12 => lz77(bus, r(cpu, 0), r(cpu, 1), true),
        0x13 => huffman(bus, r(cpu, 0), r(cpu, 1)),
        0x14 => run_length(bus, r(cpu, 0), r(cpu, 1), false),
        0x15 => run_length(bus, r(cpu, 0), r(cpu, 1), true),
        0x16 => diff_unfilter(bus, r(cpu, 0), r(cpu, 1), false, false),
        0x17 => diff_unfilter(bus, r(cpu, 0), r(cpu, 1), false, true),
        0x18 => diff_unfilter(bus, r(cpu, 0), r(cpu, 1), true, true),
        0x19 => {
            let bias = if r(cpu, 0) != 0 { 0x200 } else { 0 };
            let old = bus.read16(0x0400_0088);
            bus.write16(0x0400_0088, (old & !0x3FE) | bias);
            20
        }
        0x1F => {
            let freq =
                midi_key_to_freq(bus.read32(r(cpu, 0).wrapping_add(4)), r(cpu, 1), r(cpu, 2));
            cpu.set_reg(0, freq);
            60
        }
        // MultiBoot: report failure.
        0x25 => {
            cpu.set_reg(0, 1);
            20
        }
        0x27 => {
            bus.write8(0x0400_0301, r(cpu, 2) as u8);
            let _ = bus.take_halt();
            action = Action::Halt;
            20
        }
        // Sound driver calls (0x1A-0x1E, 0x20-0x24, 0x28, 0x29) and
        // unknown functions: no-ops. Games with the Nintendo sound
        // driver ship their own copy in ROM and call it directly.
        _ => 20,
    };
    (action, cycles)
}

/// `Div`/`DivArm`: `r0 = num / den`, `r1 = num % den`, `r3 = |r0|`.
/// Division by zero hangs the real BIOS; this returns +-1.
fn div(cpu: &mut Cpu, num: i32, den: i32) -> u32 {
    let (q, rem) = if den == 0 {
        (if num < 0 { -1 } else { 1 }, num)
    } else {
        (num.wrapping_div(den), num.wrapping_rem(den))
    };
    cpu.set_reg(0, q as u32);
    cpu.set_reg(1, rem as u32);
    cpu.set_reg(3, q.unsigned_abs());
    50
}

/// Integer square root (floor).
pub fn isqrt(v: u32) -> u16 {
    let mut rem = v;
    let mut root = 0u32;
    let mut bit = 1u32 << 30;
    while bit > rem {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    root as u16
}

/// `ArcTan` of the 1.14 tangent `i`: the BIOS polynomial. Returns the
/// result (r0) and the intermediate values the BIOS leaves in r1, r3.
pub fn arctan(i: i32) -> (i32, i32, i32) {
    let a = -(i.wrapping_mul(i) >> 14);
    let mut b = (0xA9i32.wrapping_mul(a) >> 14) + 0x390;
    for c in [0x91C, 0xFB6, 0x16AA, 0x2081, 0x3651, 0xA2F9] {
        b = (b.wrapping_mul(a) >> 14) + c;
    }
    (i.wrapping_mul(b) >> 16, a, b)
}

/// `ArcTan2(x, y)`: the angle of `(x, y)`, `0..0xFFFF` for a full turn.
pub fn arctan2(x: i32, y: i32) -> u16 {
    let at = |v: i32| arctan(v).0;
    let r = if y == 0 {
        if x >= 0 { 0 } else { 0x8000 }
    } else if x == 0 {
        if y >= 0 { 0x4000 } else { 0xC000 }
    } else if y >= 0 {
        if x >= 0 && x >= y {
            at((y << 14) / x)
        } else if x < 0 && -x >= y {
            at((y << 14) / x) + 0x8000
        } else {
            0x4000 - at((x << 14) / y)
        }
    } else if x <= 0 && -x > -y {
        at((y << 14) / x) + 0x8000
    } else if x > 0 && x >= -y {
        at((y << 14) / x) + 0x1_0000
    } else {
        0xC000 - at((x << 14) / y)
    };
    r as u16
}

/// `RegisterRamReset`: clears the memories and register groups selected
/// by `flags` (DISPCNT is always set to forced blank).
fn register_ram_reset(bus: &mut Bus, flags: u32) -> u32 {
    let clear = |bus: &mut Bus, start: u32, len: u32| {
        for a in (start..start + len).step_by(4) {
            bus.write32(a, 0);
        }
    };
    bus.write16(0x0400_0000, 0x0080);
    if flags & 0x01 != 0 {
        clear(bus, 0x0200_0000, 0x4_0000);
    }
    if flags & 0x02 != 0 {
        clear(bus, 0x0300_0000, 0x7E00);
    }
    if flags & 0x04 != 0 {
        clear(bus, 0x0500_0000, 0x400);
    }
    if flags & 0x08 != 0 {
        clear(bus, 0x0600_0000, 0x1_8000);
    }
    if flags & 0x10 != 0 {
        clear(bus, 0x0700_0000, 0x400);
    }
    if flags & 0x20 != 0 {
        clear(bus, 0x0400_0120, 0x10);
        bus.write16(0x0400_0134, 0x8000);
        bus.write16(0x0400_0140, 0);
        clear(bus, 0x0400_0150, 0x8);
    }
    if flags & 0x40 != 0 {
        // Master enable off first, so the PSG registers reset.
        bus.write16(0x0400_0084, 0);
        clear(bus, 0x0400_0060, 0x24);
        clear(bus, 0x0400_0090, 0x10);
        bus.write16(0x0400_0088, 0x0200);
    }
    if flags & 0x80 != 0 {
        clear(bus, 0x0400_0004, 0x52);
        bus.write16(0x0400_0020, 0x100);
        bus.write16(0x0400_0026, 0x100);
        bus.write16(0x0400_0030, 0x100);
        bus.write16(0x0400_0036, 0x100);
        clear(bus, 0x0400_00B0, 0x30);
        clear(bus, 0x0400_0100, 0x10);
        bus.write16(0x0400_0200, 0);
        bus.write16(0x0400_0202, 0xFFFF);
        bus.write16(0x0400_0204, 0);
        bus.write16(0x0400_0208, 0);
    }
    2000
}

/// `CpuSet`: copy or fill `ctrl & 0x1FFFFF` halfwords or words (bit 26),
/// fill when bit 24 is set. Sources in the BIOS are refused.
fn cpu_set(bus: &mut Bus, src: u32, dst: u32, ctrl: u32) -> u32 {
    let count = ctrl & 0x1F_FFFF;
    let fill = ctrl & (1 << 24) != 0;
    if src >> 25 == 0 {
        return 20;
    }
    if ctrl & (1 << 26) != 0 {
        let (src, dst) = (src & !3, dst & !3);
        let v = bus.read32(src);
        for i in 0..count {
            let v = if fill {
                v
            } else {
                bus.read32(src.wrapping_add(4 * i))
            };
            bus.write32(dst.wrapping_add(4 * i), v);
        }
    } else {
        let (src, dst) = (src & !1, dst & !1);
        let v = bus.read16(src);
        for i in 0..count {
            let v = if fill {
                v
            } else {
                bus.read16(src.wrapping_add(2 * i))
            };
            bus.write16(dst.wrapping_add(2 * i), v);
        }
    }
    20 + 6 * count
}

/// `CpuFastSet`: copy or fill words in blocks of 8.
fn cpu_fast_set(bus: &mut Bus, src: u32, dst: u32, ctrl: u32) -> u32 {
    let count = (ctrl & 0x1F_FFFF).div_ceil(8) * 8;
    let fill = ctrl & (1 << 24) != 0;
    if src >> 25 == 0 {
        return 20;
    }
    let (src, dst) = (src & !3, dst & !3);
    let v = bus.read32(src);
    for i in 0..count {
        let v = if fill {
            v
        } else {
            bus.read32(src.wrapping_add(4 * i))
        };
        bus.write32(dst.wrapping_add(4 * i), v);
    }
    20 + 3 * count
}

/// `BgAffineSet`: `count` entries of 20 bytes (center in texture 19.8,
/// screen center, 8.8 scales, angle) to 16-byte `PA PB PC PD X Y`.
fn bg_affine_set(bus: &mut Bus, mut src: u32, mut dst: u32, count: u32) -> u32 {
    for _ in 0..count.min(0x1_0000) {
        let ox = i64::from(bus.read32(src) as i32);
        let oy = i64::from(bus.read32(src.wrapping_add(4)) as i32);
        let cx = i64::from(bus.read16(src.wrapping_add(8)) as i16);
        let cy = i64::from(bus.read16(src.wrapping_add(10)) as i16);
        let sx = i64::from(bus.read16(src.wrapping_add(12)) as i16);
        let sy = i64::from(bus.read16(src.wrapping_add(14)) as i16);
        let theta = u32::from(bus.read16(src.wrapping_add(16)) >> 8);
        let (sin, cos) = (i64::from(sin256(theta)), i64::from(cos256(theta)));
        let pa = (sx * cos) >> 14;
        let pb = -((sx * sin) >> 14);
        let pc = (sy * sin) >> 14;
        let pd = (sy * cos) >> 14;
        let x = ox - (pa * cx + pb * cy);
        let y = oy - (pc * cx + pd * cy);
        bus.write16(dst, pa as u16);
        bus.write16(dst.wrapping_add(2), pb as u16);
        bus.write16(dst.wrapping_add(4), pc as u16);
        bus.write16(dst.wrapping_add(6), pd as u16);
        bus.write32(dst.wrapping_add(8), x as u32);
        bus.write32(dst.wrapping_add(12), y as u32);
        src = src.wrapping_add(20);
        dst = dst.wrapping_add(16);
    }
    30 + 60 * count.min(0x1_0000)
}

/// `ObjAffineSet`: `count` entries of 8 bytes (8.8 scales, angle) to
/// `PA PB PC PD`, `stride` bytes apart (2 packed, 8 for OAM).
fn obj_affine_set(bus: &mut Bus, mut src: u32, mut dst: u32, count: u32, stride: u32) -> u32 {
    for _ in 0..count.min(0x1_0000) {
        let sx = i32::from(bus.read16(src) as i16);
        let sy = i32::from(bus.read16(src.wrapping_add(2)) as i16);
        let theta = u32::from(bus.read16(src.wrapping_add(4)) >> 8);
        let (sin, cos) = (sin256(theta), cos256(theta));
        let p = [
            (sx * cos) >> 14,
            -((sx * sin) >> 14),
            (sy * sin) >> 14,
            (sy * cos) >> 14,
        ];
        for v in p {
            bus.write16(dst, v as u16);
            dst = dst.wrapping_add(stride);
        }
        src = src.wrapping_add(8);
    }
    30 + 40 * count.min(0x1_0000)
}

/// `BitUnPack`: widens `src_bits`-bit units to `dst_bits` bits, adding
/// the offset to non-zero units (or to all with the zero-data flag).
fn bit_unpack(bus: &mut Bus, mut src: u32, mut dst: u32, info: u32) -> u32 {
    let len = u32::from(bus.read16(info));
    let sbits = u32::from(bus.read8(info.wrapping_add(2)));
    let dbits = u32::from(bus.read8(info.wrapping_add(3)));
    let offset = bus.read32(info.wrapping_add(4));
    let (bias, zero_too) = (offset & 0x7FFF_FFFF, offset >> 31 != 0);
    if !matches!(sbits, 1 | 2 | 4 | 8) || !matches!(dbits, 1 | 2 | 4 | 8 | 16 | 32) {
        return 20;
    }
    let smask = (1u32 << sbits) - 1;
    let (mut out, mut out_bits) = (0u32, 0u32);
    for _ in 0..len {
        let byte = u32::from(bus.read8(src));
        src = src.wrapping_add(1);
        for shift in (0..8).step_by(sbits as usize) {
            let mut v = (byte >> shift) & smask;
            if v != 0 || zero_too {
                v = v.wrapping_add(bias);
            }
            out |= v.checked_shl(out_bits).unwrap_or(0);
            out_bits += dbits;
            if out_bits >= 32 {
                bus.write32(dst & !3, out);
                dst = dst.wrapping_add(4);
                out = 0;
                out_bits = 0;
            }
        }
    }
    30 + 20 * len
}

/// Decompressed size from a compression header (bits 8-31, so at most
/// 16 MiB even for a garbage header).
fn header_size(header: u32) -> usize {
    (header >> 8) as usize
}

/// Writes decompressed bytes: one byte at a time for the WRAM
/// variants, halfwords for the VRAM ones (VRAM ignores byte writes).
fn write_out(bus: &mut Bus, dst: u32, data: &[u8], vram: bool) {
    if vram {
        for (i, pair) in data.chunks(2).enumerate() {
            let lo = u16::from(pair[0]);
            let hi = u16::from(pair.get(1).copied().unwrap_or(0));
            bus.write16(dst.wrapping_add(2 * i as u32), lo | (hi << 8));
        }
    } else {
        for (i, &b) in data.iter().enumerate() {
            bus.write8(dst.wrapping_add(i as u32), b);
        }
    }
}

/// `LZ77UnCompWram`/`LZ77UnCompVram`.
fn lz77(bus: &mut Bus, mut src: u32, dst: u32, vram: bool) -> u32 {
    let size = header_size(bus.read32(src & !3));
    src = (src & !3).wrapping_add(4);
    let mut out: Vec<u8> = Vec::with_capacity(size.min(0x4_0000));
    'blocks: while out.len() < size {
        let flags = bus.read8(src);
        src = src.wrapping_add(1);
        for bit in (0..8).rev() {
            if out.len() >= size {
                break 'blocks;
            }
            if flags & (1 << bit) == 0 {
                out.push(bus.read8(src));
                src = src.wrapping_add(1);
            } else {
                let b0 = usize::from(bus.read8(src));
                let b1 = usize::from(bus.read8(src.wrapping_add(1)));
                src = src.wrapping_add(2);
                let disp = (((b0 & 0xF) << 8) | b1) + 1;
                let len = (b0 >> 4) + 3;
                for _ in 0..len {
                    if out.len() >= size {
                        break;
                    }
                    // A reference before the start reads zeros.
                    let v = out.len().checked_sub(disp).map_or(0, |i| out[i]);
                    out.push(v);
                }
            }
        }
    }
    write_out(bus, dst, &out, vram);
    50 + 10 * size.min(0x100_0000) as u32
}

/// `RLUnCompWram`/`RLUnCompVram`.
fn run_length(bus: &mut Bus, mut src: u32, dst: u32, vram: bool) -> u32 {
    let size = header_size(bus.read32(src & !3));
    src = (src & !3).wrapping_add(4);
    let mut out: Vec<u8> = Vec::with_capacity(size.min(0x4_0000));
    while out.len() < size {
        let flag = bus.read8(src);
        src = src.wrapping_add(1);
        if flag & 0x80 != 0 {
            let v = bus.read8(src);
            src = src.wrapping_add(1);
            for _ in 0..(usize::from(flag & 0x7F) + 3).min(size - out.len()) {
                out.push(v);
            }
        } else {
            for _ in 0..(usize::from(flag & 0x7F) + 1).min(size - out.len()) {
                out.push(bus.read8(src));
                src = src.wrapping_add(1);
            }
        }
    }
    write_out(bus, dst, &out, vram);
    50 + 8 * size.min(0x100_0000) as u32
}

/// `HuffUnComp`: 4- or 8-bit symbols, tree after the header, bit
/// stream in 32-bit units MSB first, output in words.
fn huffman(bus: &mut Bus, src: u32, mut dst: u32) -> u32 {
    let src = src & !3;
    let header = bus.read32(src);
    let bits = header & 0xF;
    let mut remaining = header_size(header) as i64;
    if !matches!(bits, 2 | 4 | 8) {
        return 50;
    }
    let size = remaining;
    let tree_base = src.wrapping_add(5);
    let tree_size = (u32::from(bus.read8(src.wrapping_add(4))) << 1) + 1;
    let mut stream = tree_base.wrapping_add(tree_size);
    let mut node_addr = tree_base;
    let mut node = bus.read8(node_addr);
    let (mut block, mut seen) = (0u32, 0u32);
    while remaining > 0 {
        let mut word = bus.read32(stream & !3);
        stream = stream.wrapping_add(4);
        for _ in 0..32 {
            if remaining <= 0 {
                break;
            }
            let next = (node_addr & !1)
                .wrapping_add(u32::from(node & 0x3F) * 2)
                .wrapping_add(2);
            let one = word & 0x8000_0000 != 0;
            word <<= 1;
            let (child, terminal) = if one {
                (next.wrapping_add(1), node & 0x40 != 0)
            } else {
                (next, node & 0x80 != 0)
            };
            if !terminal {
                node_addr = child;
                node = bus.read8(node_addr);
                continue;
            }
            let symbol = u32::from(bus.read8(child)) & ((1 << bits) - 1);
            block |= symbol << seen;
            seen += bits;
            node_addr = tree_base;
            node = bus.read8(node_addr);
            if seen == 32 {
                bus.write32(dst & !3, block);
                dst = dst.wrapping_add(4);
                remaining -= 4;
                block = 0;
                seen = 0;
            }
        }
    }
    50 + 20 * size.min(0x100_0000) as u32
}

/// `Diff8bitUnFilterWram`/`Vram` and `Diff16bitUnFilter`: running sums.
fn diff_unfilter(bus: &mut Bus, src: u32, dst: u32, wide: bool, vram: bool) -> u32 {
    let src = src & !3;
    let size = header_size(bus.read32(src)).min(0x100_0000) as u32;
    let mut p = src.wrapping_add(4);
    if wide {
        let mut acc = 0u16;
        for i in 0..size / 2 {
            acc = acc.wrapping_add(bus.read16(p));
            p = p.wrapping_add(2);
            bus.write16(dst.wrapping_add(2 * i), acc);
        }
    } else {
        let mut out = Vec::with_capacity(size.min(0x4_0000) as usize);
        let mut acc = 0u8;
        for _ in 0..size {
            acc = acc.wrapping_add(bus.read8(p));
            p = p.wrapping_add(1);
            out.push(acc);
        }
        write_out(bus, dst, &out, vram);
    }
    30 + 8 * size
}

/// `2^-f` for `0 <= f < 1`, by its Taylor series.
fn exp2_neg_frac(f: f64) -> f64 {
    let x = -f * core::f64::consts::LN_2;
    let (mut term, mut sum) = (1.0, 1.0);
    for n in 1..20 {
        term *= x / f64::from(n);
        sum += term;
    }
    sum
}

/// `MidiKey2Freq`: `freq / 2^((180 - key - fine/256) / 12)`.
pub fn midi_key_to_freq(freq: u32, key: u32, fine: u32) -> u32 {
    // The exponent in 1/256 semitones (non-negative for real keys).
    let steps = 180i64 * 256 - i64::from(key & 0xFF) * 256 - i64::from(fine & 0xFF);
    let octaves = steps.div_euclid(12 * 256);
    let frac = steps.rem_euclid(12 * 256) as f64 / (12.0 * 256.0);
    let mut v = f64::from(freq) * exp2_neg_frac(frac);
    if octaves >= 0 {
        v /= (1u64 << octaves.min(63)) as f64;
    } else {
        v *= (1u64 << (-octaves).min(31)) as f64;
    }
    if v >= f64::from(u32::MAX) {
        u32::MAX
    } else {
        v as u32
    }
}
