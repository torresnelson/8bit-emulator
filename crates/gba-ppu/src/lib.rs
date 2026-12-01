//! Game Boy Advance PPU: the display registers `0x0400_0000-0x0400_0055`,
//! LCD timing (HBlank, VBlank, VCount match) and a scanline renderer.
//!
//! This crate is `no_std`, performs no I/O, depends only on
//! `retro-state` (save states: [`Ppu`] implements
//! [`retro_state::Snapshot`]) and never panics on any register value or
//! memory contents.
//!
//! References: GBATEK ("LCD I/O ..." chapters, "LCD OBJ ...", "LCD
//! Color Palettes"), the TONC tutorials, and mGBA / NanoBoyAdvance for
//! details GBATEK leaves open (window edge cases, OBJ window and
//! semi-transparent OBJ blending).
//!
//! # Memory
//!
//! The PPU does not own video memory. The caller (`gba-core`) owns
//! VRAM (96 KiB, [`VRAM_SIZE`]), OAM (1 KiB, [`OAM_SIZE`]) and palette
//! RAM (1 KiB, [`PALETTE_SIZE`]) and passes them as byte slices in
//! little-endian order, exactly as the CPU sees them. Shorter slices
//! are fine: bytes past the end read as 0.
//!
//! # Registers
//!
//! [`Ppu::write_io`] / [`Ppu::read_io`] take the offset from
//! `0x0400_0000` (`0x00..0x56`) and a 16-bit value; [`Ppu::write_io8`]
//! and [`Ppu::read_io8`] handle byte accesses (merged with the latched
//! halfword, so byte writes to write-only registers work). Write-only
//! registers (scroll, affine, window bounds, `MOSAIC`, `BLDY`) and
//! unused offsets read as 0; [`Ppu::is_readable`] tells the bus when to
//! substitute open bus instead.
//!
//! The BG2/BG3 affine reference points (`BGxX`, `BGxY`) have internal
//! copies: a write to either half reloads the internal copy at once,
//! every visible line adds `PB`/`PD` to it at the end of the line, and
//! the start of VBlank (line 160) reloads it from the registers.
//!
//! # Timing
//!
//! A line lasts [`CYCLES_PER_LINE`] (1232) CPU cycles: HDraw, then
//! HBlank from cycle [`HBLANK_START`] (1006, when the DISPSTAT HBlank
//! flag sets). A frame has [`LINES_PER_FRAME`] (228) lines, the first
//! [`VISIBLE_LINES`] (160) visible. The VBlank flag is set on lines
//! 160-226; VCount match is checked when a line starts.
//!
//! [`Ppu::tick`] advances the dot counter and returns the [`Events`]
//! that fired: IRQ requests (already filtered by the DISPSTAT enables;
//! the core sets the IF bits), the HBlank and VBlank DMA triggers, and
//! [`Events::render_line`] at the start of each visible line's HBlank.
//! The caller then calls [`Ppu::render_line`] for that line before the
//! next `tick` (the affine reference points step at the end of the
//! line). To render every line, keep each `tick` at most
//! [`Ppu::cycles_to_next_event`] long, or use [`Ppu::run`], which does
//! that and renders into a 240x160 frame buffer itself.
//!
//! # Output
//!
//! [`Ppu::render_line`] writes 240 BGR555 pixels (bit 15 clear): red in
//! bits 0-4, green 5-9, blue 10-14, the palette RAM format.
//!
//! # Rendering
//!
//! Modes 0-2 (text BGs 4bpp/8bpp in all four sizes, affine BGs with or
//! without wraparound), bitmap modes 3-5 (frame select in 4 and 5),
//! sprites (regular and affine, double size, 1D/2D mapping, 4bpp/8bpp,
//! semi-transparent and OBJ window modes), windows 0/1/OBJ/outside,
//! BG/OBJ priority, color special effects (alpha blend, brighten,
//! darken; semi-transparent OBJs force alpha blending), BG and OBJ
//! mosaic, forced blank (white) and green swap. The per-line OBJ
//! rendering cycle budget is optional ([`Ppu::sprite_cycle_limit`]).
//!
//! Not modelled: the few-line delay after enabling a BG in DISPCNT, the
//! mid-line (per-dot) register changes, and DMA3 video capture.

#![no_std]

#[cfg(test)]
extern crate std;

mod render;
mod state;
#[cfg(test)]
mod tests;

/// Visible pixels per line.
pub const SCREEN_WIDTH: usize = 240;
/// Visible lines per frame.
pub const SCREEN_HEIGHT: usize = 160;
/// CPU cycles (16.78 MHz) per line.
pub const CYCLES_PER_LINE: u32 = 1232;
/// Cycle within a line at which HBlank starts (DISPSTAT flag, IRQ, DMA).
pub const HBLANK_START: u32 = 1006;
/// Lines per frame, including VBlank.
pub const LINES_PER_FRAME: u16 = 228;
/// Visible lines (0-159); VBlank starts at line 160.
pub const VISIBLE_LINES: u16 = 160;
/// CPU cycles per frame.
pub const CYCLES_PER_FRAME: u32 = CYCLES_PER_LINE * LINES_PER_FRAME as u32;
/// VRAM size in bytes.
pub const VRAM_SIZE: usize = 0x18000;
/// OAM size in bytes.
pub const OAM_SIZE: usize = 0x400;
/// Palette RAM size in bytes (BG palette, then OBJ palette).
pub const PALETTE_SIZE: usize = 0x400;
/// End (exclusive) of the display register block, as an offset from
/// `0x0400_0000`.
pub const IO_END: u32 = 0x56;

/// Register offsets from `0x0400_0000`.
pub mod reg {
    pub const DISPCNT: u32 = 0x00;
    pub const GREENSWAP: u32 = 0x02;
    pub const DISPSTAT: u32 = 0x04;
    pub const VCOUNT: u32 = 0x06;
    pub const BG0CNT: u32 = 0x08;
    pub const BG1CNT: u32 = 0x0A;
    pub const BG2CNT: u32 = 0x0C;
    pub const BG3CNT: u32 = 0x0E;
    pub const BG0HOFS: u32 = 0x10;
    pub const BG0VOFS: u32 = 0x12;
    pub const BG1HOFS: u32 = 0x14;
    pub const BG1VOFS: u32 = 0x16;
    pub const BG2HOFS: u32 = 0x18;
    pub const BG2VOFS: u32 = 0x1A;
    pub const BG3HOFS: u32 = 0x1C;
    pub const BG3VOFS: u32 = 0x1E;
    pub const BG2PA: u32 = 0x20;
    pub const BG2PB: u32 = 0x22;
    pub const BG2PC: u32 = 0x24;
    pub const BG2PD: u32 = 0x26;
    pub const BG2X_L: u32 = 0x28;
    pub const BG2X_H: u32 = 0x2A;
    pub const BG2Y_L: u32 = 0x2C;
    pub const BG2Y_H: u32 = 0x2E;
    pub const BG3PA: u32 = 0x30;
    pub const BG3PB: u32 = 0x32;
    pub const BG3PC: u32 = 0x34;
    pub const BG3PD: u32 = 0x36;
    pub const BG3X_L: u32 = 0x38;
    pub const BG3X_H: u32 = 0x3A;
    pub const BG3Y_L: u32 = 0x3C;
    pub const BG3Y_H: u32 = 0x3E;
    pub const WIN0H: u32 = 0x40;
    pub const WIN1H: u32 = 0x42;
    pub const WIN0V: u32 = 0x44;
    pub const WIN1V: u32 = 0x46;
    pub const WININ: u32 = 0x48;
    pub const WINOUT: u32 = 0x4A;
    pub const MOSAIC: u32 = 0x4C;
    pub const BLDCNT: u32 = 0x50;
    pub const BLDALPHA: u32 = 0x52;
    pub const BLDY: u32 = 0x54;
}

/// `DISPSTAT` bits.
pub mod dispstat {
    pub const VBLANK: u16 = 1 << 0;
    pub const HBLANK: u16 = 1 << 1;
    pub const VCOUNT: u16 = 1 << 2;
    pub const VBLANK_IRQ: u16 = 1 << 3;
    pub const HBLANK_IRQ: u16 = 1 << 4;
    pub const VCOUNT_IRQ: u16 = 1 << 5;
}

/// What happened during a [`Ppu::tick`]. Several ticks' events can be
/// merged with `|`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Events {
    /// VBlank started (line 160): VBlank DMA trigger, frame complete.
    pub vblank: bool,
    /// HBlank started on any line (DISPSTAT HBlank flag rose).
    pub hblank: bool,
    /// HBlank started on a visible line: HBlank DMA trigger (HBlank
    /// DMA does not run during VBlank).
    pub hblank_dma: bool,
    /// VBlank interrupt request (VBlank started with DISPSTAT bit 3).
    pub vblank_irq: bool,
    /// HBlank interrupt request (HBlank started with DISPSTAT bit 4).
    pub hblank_irq: bool,
    /// VCount match interrupt request (DISPSTAT bit 5).
    pub vcount_irq: bool,
    /// Visible line whose HBlank just started: render it now with
    /// [`Ppu::render_line`]. When one tick crossed several, the last.
    pub render_line: Option<u16>,
}

impl core::ops::BitOr for Events {
    type Output = Events;

    fn bitor(self, o: Events) -> Events {
        Events {
            vblank: self.vblank | o.vblank,
            hblank: self.hblank | o.hblank,
            hblank_dma: self.hblank_dma | o.hblank_dma,
            vblank_irq: self.vblank_irq | o.vblank_irq,
            hblank_irq: self.hblank_irq | o.hblank_irq,
            vcount_irq: self.vcount_irq | o.vcount_irq,
            render_line: o.render_line.or(self.render_line),
        }
    }
}

impl core::ops::BitOrAssign for Events {
    fn bitor_assign(&mut self, o: Events) {
        *self = *self | o;
    }
}

/// Number of halfword registers in `0x00..0x56`.
const REG_COUNT: usize = (IO_END / 2) as usize;

/// Halfword register indices (offset / 2).
pub(crate) mod idx {
    pub const DISPCNT: usize = 0x00;
    pub const GREENSWAP: usize = 0x01;
    pub const DISPSTAT: usize = 0x02;
    pub const BGCNT: usize = 0x04;
    pub const BGOFS: usize = 0x08;
    /// BG2PA; BG3 parameters follow 8 halfwords later.
    pub const AFFINE: usize = 0x10;
    pub const WINH: usize = 0x20;
    pub const WINV: usize = 0x22;
    pub const WININ: usize = 0x24;
    pub const WINOUT: usize = 0x25;
    pub const MOSAIC: usize = 0x26;
    pub const BLDCNT: usize = 0x28;
    pub const BLDALPHA: usize = 0x29;
    pub const BLDY: usize = 0x2A;
}

/// The PPU: latched display registers, the internal affine reference
/// points and the dot/line counters.
#[derive(Clone, Debug)]
pub struct Ppu {
    regs: [u16; REG_COUNT],
    /// Internal BG2/BG3 reference points (X, Y), 20.8 fixed point.
    affine_ref: [(i32, i32); 2],
    line: u16,
    dot: u32,
    /// Emulate the per-line OBJ rendering time limit (1210 cycles, or
    /// 954 with DISPCNT bit 5): OBJs past the budget are dropped.
    /// Off by default.
    pub sprite_cycle_limit: bool,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    /// The state after the BIOS boot: forced blank, identity affine
    /// matrices (`PA = PD = 0x100`), line 0, dot 0.
    pub fn new() -> Self {
        let mut regs = [0; REG_COUNT];
        regs[idx::DISPCNT] = 0x0080;
        for bg in 0..2 {
            regs[idx::AFFINE + bg * 8] = 0x100;
            regs[idx::AFFINE + bg * 8 + 3] = 0x100;
        }
        Ppu {
            regs,
            affine_ref: [(0, 0); 2],
            line: 0,
            dot: 0,
            sprite_cycle_limit: false,
        }
    }

    /// Current line (`VCOUNT`, 0-227).
    pub fn line(&self) -> u16 {
        self.line
    }

    /// Cycle within the current line (0-1231).
    pub fn dot(&self) -> u32 {
        self.dot
    }

    /// Internal reference point of BG2 (`bg = 2`) or BG3 (`bg = 3`) as
    /// signed 20.8 fixed point; other values give `(0, 0)`.
    pub fn affine_ref(&self, bg: usize) -> (i32, i32) {
        match bg {
            2 | 3 => self.affine_ref[bg - 2],
            _ => (0, 0),
        }
    }

    pub(crate) fn r(&self, i: usize) -> u16 {
        self.regs[i]
    }

    /// True for offsets whose register can be read (`DISPCNT`, green
    /// swap, `DISPSTAT`, `VCOUNT`, `BGxCNT`, `WININ`, `WINOUT`,
    /// `BLDCNT`, `BLDALPHA`). The others read as open bus on hardware.
    pub fn is_readable(offset: u32) -> bool {
        matches!(
            offset & !1,
            0x00..=0x0E | reg::WININ | reg::WINOUT | reg::BLDCNT | reg::BLDALPHA
        )
    }

    /// Reads the halfword register at `offset` (from `0x0400_0000`;
    /// bit 0 ignored). Write-only and unknown registers read as 0.
    pub fn read_io(&self, offset: u32) -> u16 {
        let offset = offset & !1;
        if !Self::is_readable(offset) {
            return 0;
        }
        if offset == reg::VCOUNT {
            return self.line;
        }
        self.regs[(offset / 2) as usize]
    }

    /// Reads one byte of a register.
    pub fn read_io8(&self, offset: u32) -> u8 {
        let v = self.read_io(offset);
        if offset & 1 != 0 {
            (v >> 8) as u8
        } else {
            v as u8
        }
    }

    /// Writes one byte of a register, merged with the latched halfword.
    pub fn write_io8(&mut self, offset: u32, value: u8) {
        let i = (offset / 2) as usize;
        let Some(&old) = self.regs.get(i) else {
            return;
        };
        let merged = if offset & 1 != 0 {
            (old & 0x00FF) | (u16::from(value) << 8)
        } else {
            (old & 0xFF00) | u16::from(value)
        };
        self.write_io(offset & !1, merged);
    }

    /// Writes the halfword register at `offset` (from `0x0400_0000`;
    /// bit 0 ignored). Read-only bits and unknown offsets are ignored.
    pub fn write_io(&mut self, offset: u32, value: u16) {
        let offset = offset & !1;
        if offset >= IO_END {
            return;
        }
        let i = (offset / 2) as usize;
        let value = match offset {
            // Bit 3 (CGB mode) can only be set by the BIOS.
            reg::DISPCNT => value & 0xFFF7,
            reg::GREENSWAP => value & 1,
            reg::DISPSTAT => (self.regs[i] & 0x0007) | (value & 0xFF38),
            reg::VCOUNT => return,
            // Bit 13 (affine wraparound) exists only for BG2 and BG3.
            reg::BG0CNT | reg::BG1CNT => value & 0xDFFF,
            reg::BG0HOFS..=reg::BG3VOFS => value & 0x01FF,
            reg::WININ | reg::WINOUT => value & 0x3F3F,
            reg::BLDCNT => value & 0x3FFF,
            reg::BLDALPHA => value & 0x1F1F,
            reg::BLDY => value & 0x1F,
            _ => value,
        };
        self.regs[i] = value;
        // A write to BGxX or BGxY reloads that internal coordinate.
        if let reg::BG2X_L..=reg::BG3Y_H = offset {
            let n = usize::from(offset >= reg::BG3PA);
            if offset & 0xF >= 8 {
                let v = self.latched_affine(i & !1);
                if offset & 0xF >= 0xC {
                    self.affine_ref[n].1 = v;
                } else {
                    self.affine_ref[n].0 = v;
                }
            }
        }
    }

    /// The 28-bit signed (20.8 fixed point) value of the BGxX/BGxY
    /// register pair starting at halfword index `i`.
    fn latched_affine(&self, i: usize) -> i32 {
        let raw = u32::from(self.regs[i]) | (u32::from(self.regs[i + 1]) << 16);
        ((raw << 4) as i32) >> 4
    }

    /// Copies the BGxX/BGxY registers of affine BG `n` (0 = BG2,
    /// 1 = BG3) into the internal reference point.
    fn reload_affine(&mut self, n: usize) {
        let base = idx::AFFINE + n * 8 + 4;
        self.affine_ref[n] = (self.latched_affine(base), self.latched_affine(base + 2));
    }

    /// Cycles until the next HBlank start or line end.
    pub fn cycles_to_next_event(&self) -> u32 {
        if self.dot < HBLANK_START {
            HBLANK_START - self.dot
        } else {
            CYCLES_PER_LINE - self.dot
        }
    }

    /// Advances the PPU by `cycles` CPU cycles and returns the events
    /// that fired (merged when several boundaries were crossed).
    pub fn tick(&mut self, mut cycles: u32) -> Events {
        let mut ev = Events::default();
        while cycles > 0 {
            let step = cycles.min(self.cycles_to_next_event());
            self.dot += step;
            cycles -= step;
            if self.dot == HBLANK_START {
                self.enter_hblank(&mut ev);
            } else if self.dot >= CYCLES_PER_LINE {
                self.dot = 0;
                self.next_line(&mut ev);
            }
        }
        ev
    }

    /// Like [`Ppu::tick`], but renders every visible line whose HBlank
    /// starts into `frame` (240x160 BGR555, row-major; rows that do not
    /// fit are skipped).
    pub fn run(
        &mut self,
        mut cycles: u32,
        vram: &[u8],
        oam: &[u8],
        palette: &[u8],
        frame: &mut [u16],
    ) -> Events {
        let mut ev = Events::default();
        while cycles > 0 {
            let step = cycles.min(self.cycles_to_next_event());
            cycles -= step;
            let e = self.tick(step);
            if let Some(line) = e.render_line {
                let start = usize::from(line) * SCREEN_WIDTH;
                let row = frame.get_mut(start..start + SCREEN_WIDTH);
                if let Some(out) = row.and_then(|r| <&mut [u16; SCREEN_WIDTH]>::try_from(r).ok()) {
                    self.render_line(line, vram, oam, palette, out);
                }
            }
            ev |= e;
        }
        ev
    }

    fn enter_hblank(&mut self, ev: &mut Events) {
        let stat = &mut self.regs[idx::DISPSTAT];
        *stat |= dispstat::HBLANK;
        ev.hblank = true;
        ev.hblank_irq |= *stat & dispstat::HBLANK_IRQ != 0;
        if self.line < VISIBLE_LINES {
            ev.hblank_dma = true;
            ev.render_line = Some(self.line);
        }
    }

    fn next_line(&mut self, ev: &mut Events) {
        if self.line < VISIBLE_LINES {
            for n in 0..2 {
                let pb = self.regs[idx::AFFINE + n * 8 + 1] as i16;
                let pd = self.regs[idx::AFFINE + n * 8 + 3] as i16;
                let (x, y) = self.affine_ref[n];
                self.affine_ref[n] = (x.wrapping_add(i32::from(pb)), y.wrapping_add(i32::from(pd)));
            }
        }
        self.line += 1;
        if self.line >= LINES_PER_FRAME {
            self.line = 0;
        }
        let stat_enables = self.regs[idx::DISPSTAT];
        let mut stat = stat_enables & !dispstat::HBLANK;
        if self.line == VISIBLE_LINES {
            stat |= dispstat::VBLANK;
            ev.vblank = true;
            ev.vblank_irq |= stat & dispstat::VBLANK_IRQ != 0;
            self.reload_affine(0);
            self.reload_affine(1);
        } else if self.line == LINES_PER_FRAME - 1 {
            stat &= !dispstat::VBLANK;
        }
        if self.line == stat >> 8 {
            stat |= dispstat::VCOUNT;
            ev.vcount_irq |= stat & dispstat::VCOUNT_IRQ != 0;
        } else {
            stat &= !dispstat::VCOUNT;
        }
        self.regs[idx::DISPSTAT] = stat;
    }
}
