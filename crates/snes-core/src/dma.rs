//! General purpose DMA and HDMA (`$420B`, `$420C`, `$4300-$437F`).
//!
//! References: fullsnes "SNES DMA Transfers", anomie's DMA doc, bsnes
//! (`sfc/cpu/dma.cpp`) for the HDMA line counter logic.
//!
//! Timing (approximate): a general DMA costs 8 master cycles of setup, 8
//! per active channel and 8 per byte, and the bus clock advances while it
//! runs (so HDMA and rendering still happen mid-transfer). An HDMA line
//! costs 18 cycles of overhead when any channel is active, plus 8 per
//! table byte and 8 per transferred byte, collected for the CPU through
//! [`SnesBus::take_stall_cycles`]. The DMA clock alignment cycles are
//! not modeled.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use crate::apu_port::ApuPort;
use crate::bus::SnesBus;

/// B-bus offsets per transfer mode (`DMAPx` bits 0-2).
pub const TRANSFER_PATTERNS: [&[u8]; 8] = [
    &[0],
    &[0, 1],
    &[0, 0],
    &[0, 0, 1, 1],
    &[0, 1, 2, 3],
    &[0, 1, 0, 1],
    &[0, 0],
    &[0, 0, 1, 1],
];

/// `DMAPx` bits.
pub mod dmap {
    /// 1 = B-bus to A-bus.
    pub const B_TO_A: u8 = 0x80;
    /// HDMA: the table holds pointers (indirect mode).
    pub const INDIRECT: u8 = 0x40;
    /// A-bus address decrements (unless fixed).
    pub const DECREMENT: u8 = 0x10;
    /// A-bus address stays fixed.
    pub const FIXED: u8 = 0x08;
    pub const MODE: u8 = 0x07;
}

/// One of the 8 DMA channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaChannel {
    /// `DMAPx`.
    pub dmap: u8,
    /// `BBADx`: B-bus register (`$21xx`).
    pub bbad: u8,
    /// `A1TxL/H`: A-bus address (DMA) or HDMA table start.
    pub a1t: u16,
    /// `A1Bx`: A-bus bank.
    pub a1b: u8,
    /// `DASxL/H`: byte count (DMA, 0 = 65536) or HDMA indirect address.
    pub das: u16,
    /// `DASBx`: HDMA indirect bank.
    pub dasb: u8,
    /// `A2AxL/H`: HDMA table address.
    pub a2a: u16,
    /// `NTRLx`: HDMA line counter (bit 7 = repeat).
    pub ntrl: u8,
    /// `$43xB`/`$43xF`: unused read/write byte.
    pub unused: u8,
    pub hdma_do_transfer: bool,
    pub hdma_terminated: bool,
}

impl Default for DmaChannel {
    fn default() -> Self {
        Self::new()
    }
}

impl DmaChannel {
    /// Power-on state (all registers `$FF`).
    pub const fn new() -> Self {
        DmaChannel {
            dmap: 0xFF,
            bbad: 0xFF,
            a1t: 0xFFFF,
            a1b: 0xFF,
            das: 0xFFFF,
            dasb: 0xFF,
            a2a: 0xFFFF,
            ntrl: 0xFF,
            unused: 0xFF,
            hdma_do_transfer: false,
            hdma_terminated: false,
        }
    }

    fn pattern(&self) -> &'static [u8] {
        TRANSFER_PATTERNS[usize::from(self.dmap & dmap::MODE)]
    }

    fn indirect(&self) -> bool {
        self.dmap & dmap::INDIRECT != 0
    }
}

/// A-bus addresses DMA cannot reach: the B-bus, the DMA registers and
/// `MDMAEN`/`HDMAEN` in the system banks.
fn a_bus_blocked(addr: u32) -> bool {
    let bank = (addr >> 16) as u8;
    let off = addr as u16;
    bank & 0x40 == 0
        && (matches!(off, 0x2100..=0x21FF | 0x4300..=0x437F) || off == 0x420B || off == 0x420C)
}

impl<A: ApuPort> SnesBus<A> {
    pub(crate) fn read_dma_reg(&mut self, off: u16) -> Option<u8> {
        let c = &self.dma[usize::from((off >> 4) & 7)];
        Some(match off & 0xF {
            0x0 => c.dmap,
            0x1 => c.bbad,
            0x2 => c.a1t as u8,
            0x3 => (c.a1t >> 8) as u8,
            0x4 => c.a1b,
            0x5 => c.das as u8,
            0x6 => (c.das >> 8) as u8,
            0x7 => c.dasb,
            0x8 => c.a2a as u8,
            0x9 => (c.a2a >> 8) as u8,
            0xA => c.ntrl,
            0xB | 0xF => c.unused,
            _ => return None,
        })
    }

    pub(crate) fn write_dma_reg(&mut self, off: u16, value: u8) {
        let c = &mut self.dma[usize::from((off >> 4) & 7)];
        let lo = |w: u16| (w & 0xFF00) | u16::from(value);
        let hi = |w: u16| (w & 0x00FF) | (u16::from(value) << 8);
        match off & 0xF {
            0x0 => c.dmap = value,
            0x1 => c.bbad = value,
            0x2 => c.a1t = lo(c.a1t),
            0x3 => c.a1t = hi(c.a1t),
            0x4 => c.a1b = value,
            0x5 => c.das = lo(c.das),
            0x6 => c.das = hi(c.das),
            0x7 => c.dasb = value,
            0x8 => c.a2a = lo(c.a2a),
            0x9 => c.a2a = hi(c.a2a),
            0xA => c.ntrl = value,
            0xB | 0xF => c.unused = value,
            _ => {}
        }
    }

    /// Moves one byte between A-bus `a_addr` and B-bus `$21rr`.
    fn dma_byte(&mut self, a_addr: u32, b_reg: u8, b_to_a: bool) {
        if b_to_a {
            let v = self.read_b(b_reg).unwrap_or(self.mdr);
            self.mdr = v;
            if !a_bus_blocked(a_addr) {
                self.write(a_addr, v);
            }
        } else {
            let v = if a_bus_blocked(a_addr) {
                self.mdr
            } else {
                self.read(a_addr)
            };
            self.mdr = v;
            self.write_b(b_reg, v);
        }
    }

    /// Channels armed by a `MDMAEN` write and not yet run.
    pub fn dma_pending(&self) -> bool {
        self.mdmaen != 0
    }

    /// Runs the general purpose DMA armed by `MDMAEN` (channel 0 first),
    /// advancing the clock as it goes. Returns the master cycles it took;
    /// the CPU is halted for that long and must not step the bus again
    /// for them. Returns 0 when nothing is armed.
    pub fn run_pending_dma(&mut self) -> u32 {
        if self.mdmaen == 0 {
            return 0;
        }
        let mut cycles = 8;
        self.step(8);
        for ch in 0..8 {
            if self.mdmaen & (1 << ch) == 0 {
                continue;
            }
            cycles += 8;
            self.step(8);
            let mut k = 0usize;
            loop {
                let c = self.dma[ch];
                let pattern = c.pattern();
                let b_reg = c.bbad.wrapping_add(pattern[k % pattern.len()]);
                let a_addr = (u32::from(c.a1b) << 16) | u32::from(c.a1t);
                self.dma_byte(a_addr, b_reg, c.dmap & dmap::B_TO_A != 0);
                let c = &mut self.dma[ch];
                if c.dmap & dmap::FIXED == 0 {
                    c.a1t = if c.dmap & dmap::DECREMENT != 0 {
                        c.a1t.wrapping_sub(1)
                    } else {
                        c.a1t.wrapping_add(1)
                    };
                }
                c.das = c.das.wrapping_sub(1);
                k += 1;
                cycles += 8;
                self.step(8);
                if self.dma[ch].das == 0 {
                    break;
                }
            }
            self.mdmaen &= !(1 << ch);
        }
        cycles
    }

    fn table_read(&mut self, ch: usize) -> u8 {
        let c = self.dma[ch];
        let v = self.read((u32::from(c.a1b) << 16) | u32::from(c.a2a));
        self.dma[ch].a2a = c.a2a.wrapping_add(1);
        self.stall += 8;
        v
    }

    /// Loads the next line counter (and indirect address) of channel
    /// `ch` from its table.
    fn hdma_reload(&mut self, ch: usize) {
        let ntrl = self.table_read(ch);
        self.dma[ch].ntrl = ntrl;
        if self.dma[ch].indirect() {
            let lo = self.table_read(ch);
            let hi = self.table_read(ch);
            self.dma[ch].das = u16::from_le_bytes([lo, hi]);
        }
        self.dma[ch].hdma_terminated = ntrl == 0;
        self.dma[ch].hdma_do_transfer = ntrl != 0;
    }

    /// Frame start: copies each `HDMAEN` channel's table address and
    /// loads its first entry.
    pub(crate) fn hdma_init(&mut self) {
        for c in &mut self.dma {
            c.hdma_do_transfer = false;
            c.hdma_terminated = false;
        }
        if self.hdmaen == 0 {
            return;
        }
        self.stall += 18;
        for ch in 0..8 {
            if self.hdmaen & (1 << ch) == 0 {
                continue;
            }
            self.mdmaen &= !(1 << ch);
            self.dma[ch].a2a = self.dma[ch].a1t;
            self.hdma_reload(ch);
        }
    }

    /// One HBlank of HDMA: transfers for channels whose transfer flag is
    /// set, then counts the line down and reloads on zero.
    pub(crate) fn hdma_run_line(&mut self) {
        let active = |s: &Self, ch: usize| s.hdmaen & (1 << ch) != 0 && !s.dma[ch].hdma_terminated;
        if (0..8).any(|ch| active(self, ch)) {
            self.stall += 18;
        }
        for ch in 0..8 {
            if !active(self, ch) || !self.dma[ch].hdma_do_transfer {
                continue;
            }
            let c = self.dma[ch];
            for &b in c.pattern() {
                let c = self.dma[ch];
                let a_addr = if c.indirect() {
                    self.dma[ch].das = c.das.wrapping_add(1);
                    (u32::from(c.dasb) << 16) | u32::from(c.das)
                } else {
                    self.dma[ch].a2a = c.a2a.wrapping_add(1);
                    (u32::from(c.a1b) << 16) | u32::from(c.a2a)
                };
                self.dma_byte(a_addr, c.bbad.wrapping_add(b), c.dmap & dmap::B_TO_A != 0);
                self.stall += 8;
            }
        }
        for ch in 0..8 {
            if !active(self, ch) {
                continue;
            }
            let c = &mut self.dma[ch];
            c.ntrl = c.ntrl.wrapping_sub(1);
            c.hdma_do_transfer = c.ntrl & 0x80 != 0;
            if c.ntrl & 0x7F == 0 {
                self.hdma_reload(ch);
            }
        }
    }
}

impl Snapshot for DmaChannel {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.dmap);
        w.write_u8(self.bbad);
        w.write_u16(self.a1t);
        w.write_u8(self.a1b);
        w.write_u16(self.das);
        w.write_u8(self.dasb);
        w.write_u16(self.a2a);
        w.write_u8(self.ntrl);
        w.write_u8(self.unused);
        w.write_bool(self.hdma_do_transfer);
        w.write_bool(self.hdma_terminated);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.dmap = r.read_u8()?;
        self.bbad = r.read_u8()?;
        self.a1t = r.read_u16()?;
        self.a1b = r.read_u8()?;
        self.das = r.read_u16()?;
        self.dasb = r.read_u8()?;
        self.a2a = r.read_u16()?;
        self.ntrl = r.read_u8()?;
        self.unused = r.read_u8()?;
        self.hdma_do_transfer = r.read_bool()?;
        self.hdma_terminated = r.read_bool()?;
        Ok(())
    }
}
