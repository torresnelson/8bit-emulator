//! DMA channel registers (`0x040000B0-0x040000DF`, GBATEK "GBA DMA
//! Transfers"). The transfers themselves run in
//! [`crate::Bus::run_pending_dma`] because they go through the memory
//! map.
//!
//! Per channel, 12 bytes: SAD (32-bit), DAD (32-bit), CNT_L (word
//! count), CNT_H (control). Control bits: 5-6 destination control
//! (increment, decrement, fixed, increment/reload), 7-8 source control
//! (increment, decrement, fixed, prohibited), 9 repeat, 10 32-bit,
//! 11 Game Pak DRQ (DMA3 only, not emulated), 12-13 start timing
//! (immediate, VBlank, HBlank, special), 14 IRQ at end, 15 enable.
//! SAD, DAD and CNT_L are write-only and read as 0.

/// CNT_H bit 9: repeat on the next trigger.
pub const REPEAT: u16 = 1 << 9;
/// CNT_H bit 10: 32-bit units.
pub const WORD: u16 = 1 << 10;
/// CNT_H bit 14: interrupt at end.
pub const IRQ: u16 = 1 << 14;
/// CNT_H bit 15: enable.
pub const ENABLE: u16 = 1 << 15;

/// Start timing field values (CNT_H bits 12-13).
pub const TIMING_IMMEDIATE: u16 = 0;
pub const TIMING_VBLANK: u16 = 1;
pub const TIMING_HBLANK: u16 = 2;
pub const TIMING_SPECIAL: u16 = 3;

/// Sound FIFO A and B data registers, the destinations of FIFO DMA.
pub const FIFO_A: u32 = 0x0400_00A0;
pub const FIFO_B: u32 = 0x0400_00A4;

/// Hardware events that start DMA channels with a matching timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DmaTrigger {
    /// Start of VBlank (line 160).
    VBlank,
    /// Start of HBlank on a visible line.
    HBlank,
    /// Sound FIFO A asks for data (DMA1/2 in special mode aimed at
    /// [`FIFO_A`]).
    FifoA,
    /// Sound FIFO B asks for data.
    FifoB,
    /// Video capture (DMA3 special mode), lines 2-161. Stub: the caller
    /// decides the lines; the transfer runs like a normal repeat DMA.
    VideoCapture,
}

/// One DMA channel's registers and latched internal state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DmaChannel {
    /// Source address register as written.
    pub sad: u32,
    /// Destination address register as written.
    pub dad: u32,
    /// Word count register as written.
    pub count: u16,
    /// CNT_H.
    pub control: u16,
    /// Internal source address, latched at enable.
    pub src: u32,
    /// Internal destination address, latched at enable (and on repeat
    /// with increment/reload).
    pub dst: u32,
    /// Units left in the current transfer, latched from `count`.
    pub remaining: u32,
}

impl DmaChannel {
    /// Start timing field (bits 12-13).
    pub fn timing(&self) -> u16 {
        (self.control >> 12) & 3
    }

    /// Whether the channel is enabled.
    pub fn enabled(&self) -> bool {
        self.control & ENABLE != 0
    }
}

/// Source address mask of channel `n` (DMA0 cannot read the Game Pak).
pub(crate) fn src_mask(n: usize) -> u32 {
    if n == 0 { 0x07FF_FFFF } else { 0x0FFF_FFFF }
}

/// Destination address mask of channel `n` (only DMA3 can write the
/// Game Pak).
pub(crate) fn dst_mask(n: usize) -> u32 {
    if n == 3 { 0x0FFF_FFFF } else { 0x07FF_FFFF }
}

/// Unit count for word count register `count` on channel `n`: 14 bits
/// on DMA0-2 and 16 bits on DMA3, 0 meaning the maximum.
pub(crate) fn unit_count(n: usize, count: u16) -> u32 {
    let (mask, max) = if n == 3 {
        (0xFFFF, 0x1_0000)
    } else {
        (0x3FFF, 0x4000)
    };
    match u32::from(count) & mask {
        0 => max,
        c => c,
    }
}

/// The four channels plus the set of channels waiting to run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dma {
    pub channels: [DmaChannel; 4],
    /// Bit n set: channel n was triggered and runs at the next
    /// [`crate::Bus::run_pending_dma`].
    pub pending: u8,
}

impl Dma {
    pub(crate) fn read16(&self, offset: u32) -> u16 {
        let rel = offset.wrapping_sub(0xB0);
        let n = (rel / 12) as usize;
        match (self.channels.get(n), rel % 12) {
            (Some(ch), 10) => ch.control,
            _ => 0,
        }
    }

    pub(crate) fn write16(&mut self, offset: u32, value: u16, mask: u16) {
        let rel = offset.wrapping_sub(0xB0);
        let n = (rel / 12) as usize;
        let Some(ch) = self.channels.get_mut(n) else {
            return;
        };
        let merge16 = |old: u16| (old & !mask) | (value & mask);
        let merge_lo = |old: u32| (old & 0xFFFF_0000) | u32::from(merge16(old as u16));
        let merge_hi = |old: u32| (old & 0xFFFF) | (u32::from(merge16((old >> 16) as u16)) << 16);
        match rel % 12 {
            0 => ch.sad = merge_lo(ch.sad),
            2 => ch.sad = merge_hi(ch.sad),
            4 => ch.dad = merge_lo(ch.dad),
            6 => ch.dad = merge_hi(ch.dad),
            8 => ch.count = merge16(ch.count),
            10 => {
                let was_enabled = ch.enabled();
                let writable = if n == 3 { 0xFFE0 } else { 0xF7E0 };
                ch.control = merge16(ch.control) & writable;
                if !was_enabled && ch.enabled() {
                    ch.src = ch.sad & src_mask(n);
                    ch.dst = ch.dad & dst_mask(n);
                    ch.remaining = unit_count(n, ch.count);
                    if ch.timing() == TIMING_IMMEDIATE {
                        self.pending |= 1 << n;
                    }
                } else if !ch.enabled() {
                    self.pending &= !(1 << n);
                }
            }
            _ => {}
        }
    }

    /// Marks every enabled channel whose timing matches `trigger` as
    /// pending.
    pub(crate) fn trigger(&mut self, trigger: DmaTrigger) {
        for (n, ch) in self.channels.iter().enumerate() {
            if !ch.enabled() {
                continue;
            }
            let special = ch.timing() == TIMING_SPECIAL;
            let hit = match trigger {
                DmaTrigger::VBlank => ch.timing() == TIMING_VBLANK,
                DmaTrigger::HBlank => ch.timing() == TIMING_HBLANK,
                DmaTrigger::FifoA => special && (n == 1 || n == 2) && ch.dad == FIFO_A,
                DmaTrigger::FifoB => special && (n == 1 || n == 2) && ch.dad == FIFO_B,
                DmaTrigger::VideoCapture => special && n == 3,
            };
            if hit {
                self.pending |= 1 << n;
            }
        }
    }
}
