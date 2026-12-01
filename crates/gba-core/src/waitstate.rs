//! Memory access timing per region and WAITCNT (`0x04000204`).
//!
//! Reference: GBATEK "GBA Memory Map" (bus widths and wait states) and
//! "GBA System Control" (WAITCNT). Costs are total CPU cycles for one
//! access, 1 plus the wait states. The Game Pak prefetch buffer
//! (WAITCNT bit 14) is not modelled: every ROM access pays its full
//! cost.

/// Access width of one bus transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// 8-bit access.
    Byte,
    /// 16-bit access.
    Half,
    /// 32-bit access.
    Word,
}

/// Non-sequential wait states selected by 2-bit WAITCNT fields.
const N_WAITS: [u32; 4] = [4, 3, 2, 8];

/// Cycles one access of `width` at `addr` takes with `waitcnt`.
/// `sequential` is the CPU's S-cycle flag (the address follows the
/// previous access). Game Pak accesses at a 128 KiB boundary are always
/// non-sequential.
pub fn access_cycles(waitcnt: u16, addr: u32, width: Width, sequential: bool) -> u32 {
    let word = width == Width::Word;
    match addr >> 24 {
        // EWRAM: 16-bit bus, 2 wait states.
        0x02 => {
            if word {
                6
            } else {
                3
            }
        }
        // Palette and VRAM: 16-bit bus, no wait states.
        0x05 | 0x06 => {
            if word {
                2
            } else {
                1
            }
        }
        0x08..=0x0D => {
            // 0x08/0x09 -> 0, 0x0A/0x0B -> 1, 0x0C/0x0D -> 2.
            let ws = (addr >> 25) - 4;
            let (n_shift, s_bit, s_slow) = match ws {
                0 => (2, 4, 2),
                1 => (5, 7, 4),
                _ => (8, 10, 8),
            };
            let n = 1 + N_WAITS[usize::from((waitcnt >> n_shift) & 3)];
            let s = 1 + if waitcnt & (1 << s_bit) != 0 {
                1
            } else {
                s_slow
            };
            let seq = sequential && addr & 0x1_FFFF != 0;
            let first = if seq { s } else { n };
            if word { first + s } else { first }
        }
        // Game Pak SRAM: 8-bit bus, same wait for N and S.
        0x0E | 0x0F => 1 + N_WAITS[usize::from(waitcnt & 3)],
        // BIOS, IWRAM, I/O, OAM (32-bit, no waits) and unmapped space.
        _ => 1,
    }
}
