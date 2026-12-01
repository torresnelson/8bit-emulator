//! Interrupt source bits of IE (`0x04000200`) and IF (`0x04000202`)
//! (GBATEK "GBA Interrupt Control").

/// LCD V-Blank.
pub const VBLANK: u16 = 1 << 0;
/// LCD H-Blank.
pub const HBLANK: u16 = 1 << 1;
/// LCD V-Counter match.
pub const VCOUNT: u16 = 1 << 2;
/// Timer 0 overflow (timers 1-3 follow, see [`timer`]).
pub const TIMER0: u16 = 1 << 3;
/// Serial communication.
pub const SERIAL: u16 = 1 << 7;
/// DMA 0 end (DMA 1-3 follow, see [`dma`]).
pub const DMA0: u16 = 1 << 8;
/// Keypad (KEYCNT condition).
pub const KEYPAD: u16 = 1 << 12;
/// Game Pak (external IRQ source).
pub const GAMEPAK: u16 = 1 << 13;
/// All valid IE/IF bits.
pub const ALL: u16 = 0x3FFF;

/// Overflow bit of timer `n` (0-3).
pub const fn timer(n: usize) -> u16 {
    TIMER0 << (n & 3)
}

/// Transfer end bit of DMA channel `n` (0-3).
pub const fn dma(n: usize) -> u16 {
    DMA0 << (n & 3)
}
