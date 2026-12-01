//! S-PPU1/S-PPU2: VRAM, CGRAM, OAM, the B-bus registers `$2100-$213F`
//! and a scanline renderer.
//!
//! References: fullsnes ("SNES PPU ..." chapters), SNESdev wiki ("PPU
//! registers"), anomie's register and timing docs, and bsnes for the
//! write latch details.
//!
//! The bus owns the H/V counters and calls [`Ppu::render_line`] once per
//! visible line (`V = 1..=224`, or `1..=239` with overscan), at the start
//! of that line's HBlank, before HDMA updates the registers for the next
//! line. Line `V` lands in frame buffer row `V - 1`.
//!
//! Output: a frame buffer of `0x00RRGGBB` words (the same convention as
//! `nes_core::NES_PALETTE` and `minifb`) whose size follows the picture,
//! see [`Ppu::width`] and [`Ppu::height`]:
//!
//! - 256 wide, or 512 once any line of the frame is hi-res (BG modes 5
//!   and 6, or pseudo hi-res `SETINI` bit 3). A hi-res line shows the
//!   sub screen on even and the main screen on odd pixels; the other
//!   lines of such a frame (including those drawn before the switch)
//!   are doubled horizontally.
//! - 224 or 239 (overscan) lines, doubled to 448 or 478 when interlace
//!   (`SETINI` bit 0) was on at the start of the frame: the frame
//!   buffer then weaves both fields, the current field's rows are drawn
//!   and the other field's rows keep the previous frame.
//!
//! The common 256x224 case costs nothing extra. Frontends must re-read
//! the size after every frame.

mod render;
mod state;

use alloc::vec;
use alloc::vec::Vec;

/// Frame buffer width without hi-res.
pub const SCREEN_WIDTH: usize = 256;
/// Widest frame buffer (hi-res).
pub const MAX_WIDTH: usize = 512;
/// Tallest frame buffer (interlace with overscan).
pub const MAX_HEIGHT: usize = 2 * SCREEN_HEIGHT_OVERSCAN;
/// Visible lines without overscan.
pub const SCREEN_HEIGHT: usize = 224;
/// Visible lines with overscan (`SETINI` bit 2).
pub const SCREEN_HEIGHT_OVERSCAN: usize = 239;
/// VRAM size in 16-bit words (64K bytes).
pub const VRAM_WORDS: usize = 0x8000;
/// OAM size: 512-byte low table plus 32-byte high table.
pub const OAM_SIZE: usize = 544;

/// `INIDISP` bits.
pub mod inidisp {
    pub const FORCE_BLANK: u8 = 0x80;
    pub const BRIGHTNESS: u8 = 0x0F;
}

/// Converts a BGR555 color to `0x00RRGGBB` at full brightness.
pub fn bgr555_to_rgb(c: u16) -> u32 {
    let expand = |v: u16| -> u32 {
        let v = u32::from(v & 0x1F);
        (v << 3) | (v >> 2)
    };
    (expand(c) << 16) | (expand(c >> 5) << 8) | expand(c >> 10)
}

/// The picture processing units and their memories.
#[derive(Debug, Clone)]
pub struct Ppu {
    /// 32K words of video RAM.
    pub vram: Vec<u16>,
    /// 256 BGR555 colors.
    pub cgram: [u16; 256],
    /// Object attribute memory.
    pub oam: [u8; OAM_SIZE],

    pub(crate) inidisp: u8,
    pub(crate) obsel: u8,
    /// `OAMADD`: 9-bit word address, bit 15 = priority rotation.
    pub(crate) oam_base: u16,
    /// Internal OAM byte address (10 bits).
    pub(crate) oam_addr: u16,
    oam_latch: u8,
    pub(crate) bgmode: u8,
    pub(crate) mosaic: u8,
    pub(crate) bg_sc: [u8; 4],
    pub(crate) bg_nba: [u8; 2],
    pub(crate) bg_hofs: [u16; 4],
    pub(crate) bg_vofs: [u16; 4],
    bgofs_latch1: u8,
    bgofs_latch2: u8,
    pub(crate) vmain: u8,
    pub(crate) vmadd: u16,
    vram_latch: u16,
    pub(crate) m7sel: u8,
    /// Mode 7 matrix A, B, C, D (signed 8.8).
    pub(crate) m7: [i16; 4],
    /// Mode 7 center X, Y (13-bit signed).
    pub(crate) m7_center: [i16; 2],
    /// Mode 7 scroll H, V (13-bit signed).
    pub(crate) m7_ofs: [i16; 2],
    m7_latch: u8,
    /// CGRAM byte address (9 bits).
    cg_addr: u16,
    cg_latch: u8,
    pub(crate) wsel: [u8; 3],
    /// `WH0-WH3`: window 1 left/right, window 2 left/right.
    pub(crate) wh: [u8; 4],
    pub(crate) wbglog: u8,
    pub(crate) wobjlog: u8,
    pub(crate) tm: u8,
    pub(crate) ts: u8,
    pub(crate) tmw: u8,
    pub(crate) tsw: u8,
    pub(crate) cgwsel: u8,
    pub(crate) cgadsub: u8,
    /// `COLDATA` fixed color, BGR555.
    pub(crate) fixed_color: u16,
    pub(crate) setini: u8,

    h_latch: u16,
    v_latch: u16,
    ophct_hi: bool,
    opvct_hi: bool,
    counters_latched: bool,
    ppu1_mdr: u8,
    ppu2_mdr: u8,
    pub(crate) range_over: bool,
    pub(crate) time_over: bool,
    /// Interlace field (`STAT78` bit 7).
    pub field: bool,
    /// PAL console (`STAT78` bit 4).
    pub pal: bool,

    /// Frame buffer storage, [`MAX_WIDTH`] x [`MAX_HEIGHT`]; rows are
    /// packed with a stride of `width`.
    frame: Vec<u32>,
    /// Width of the current frame: 256, or 512 after a hi-res line.
    width: usize,
    /// Interlace (`SETINI` bit 0) latched at the start of the frame.
    frame_interlace: bool,
    /// First interlaced frame: draw each line into both field rows.
    both_fields: bool,
    /// A hi-res line was drawn in the current frame.
    frame_hires: bool,
    frame_ready: bool,
    frame_count: u64,
    pub(crate) lines: render::LineBuffers,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    pub fn new() -> Self {
        Ppu {
            vram: vec![0; VRAM_WORDS],
            cgram: [0; 256],
            oam: [0; OAM_SIZE],
            inidisp: inidisp::FORCE_BLANK,
            obsel: 0,
            oam_base: 0,
            oam_addr: 0,
            oam_latch: 0,
            bgmode: 0,
            mosaic: 0,
            bg_sc: [0; 4],
            bg_nba: [0; 2],
            bg_hofs: [0; 4],
            bg_vofs: [0; 4],
            bgofs_latch1: 0,
            bgofs_latch2: 0,
            vmain: 0,
            vmadd: 0,
            vram_latch: 0,
            m7sel: 0,
            m7: [0; 4],
            m7_center: [0; 2],
            m7_ofs: [0; 2],
            m7_latch: 0,
            cg_addr: 0,
            cg_latch: 0,
            wsel: [0; 3],
            wh: [0; 4],
            wbglog: 0,
            wobjlog: 0,
            tm: 0,
            ts: 0,
            tmw: 0,
            tsw: 0,
            cgwsel: 0,
            cgadsub: 0,
            fixed_color: 0,
            setini: 0,
            h_latch: 0,
            v_latch: 0,
            ophct_hi: false,
            opvct_hi: false,
            counters_latched: false,
            ppu1_mdr: 0,
            ppu2_mdr: 0,
            range_over: false,
            time_over: false,
            field: false,
            pal: false,
            frame: vec![0; MAX_WIDTH * MAX_HEIGHT],
            width: SCREEN_WIDTH,
            frame_interlace: false,
            both_fields: false,
            frame_hires: false,
            frame_ready: false,
            frame_count: 0,
            lines: render::LineBuffers::new(),
        }
    }

    /// The frame buffer: [`Ppu::width`] x [`Ppu::height`] `0x00RRGGBB`
    /// pixels, row-major. The size can change from one frame to the next.
    pub fn frame_buffer(&self) -> &[u32] {
        &self.frame[..self.width() * self.height()]
    }

    /// Frame width: 256, or 512 when a line of this frame is hi-res.
    pub fn width(&self) -> usize {
        self.width
    }

    /// Frame height: [`Ppu::frame_height`], doubled when the frame is
    /// interlaced (448 or 478).
    pub fn height(&self) -> usize {
        self.frame_height() << u8::from(self.frame_interlace)
    }

    /// Display lines per field: 224, or 239 with overscan.
    pub fn frame_height(&self) -> usize {
        if self.overscan() {
            SCREEN_HEIGHT_OVERSCAN
        } else {
            SCREEN_HEIGHT
        }
    }

    /// True once a frame finished (VBlank start); cleared by
    /// [`Ppu::take_frame_ready`].
    pub fn frame_ready(&self) -> bool {
        self.frame_ready
    }

    pub fn take_frame_ready(&mut self) -> bool {
        core::mem::take(&mut self.frame_ready)
    }

    /// Frames completed since power on.
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// `SETINI` bit 2: 239 visible lines instead of 224.
    pub fn overscan(&self) -> bool {
        self.setini & 0x04 != 0
    }

    /// `SETINI` bit 0.
    pub fn interlace(&self) -> bool {
        self.setini & 0x01 != 0
    }

    pub fn force_blank(&self) -> bool {
        self.inidisp & inidisp::FORCE_BLANK != 0
    }

    /// Current BG mode (`BGMODE` bits 0-2).
    pub fn bg_mode(&self) -> u8 {
        self.bgmode & 7
    }

    /// Current VRAM word address register (`VMADD`).
    pub fn vram_address(&self) -> u16 {
        self.vmadd
    }

    /// Called by the bus at VBlank start: reloads the OAM address and
    /// flags the frame as ready.
    pub fn vblank_start(&mut self) {
        if !self.force_blank() {
            self.oam_addr = (self.oam_base & 0x1FF) << 1;
        }
        self.frame_ready = true;
        self.frame_count += 1;
    }

    /// Called by the bus at `V = 0`: clears the sprite overflow flags,
    /// toggles the interlace field and latches the frame layout.
    pub fn frame_start(&mut self) {
        self.range_over = false;
        self.time_over = false;
        self.field = !self.field;
        let interlace = self.interlace();
        // An interlaced frame continuing an interlaced one keeps the
        // other field's rows (and so the width, unless no line of the
        // last frame was hi-res); anything else starts afresh at 256.
        if interlace && self.frame_interlace {
            if !self.frame_hires && self.width == MAX_WIDTH {
                self.narrow();
            }
        } else {
            self.width = SCREEN_WIDTH;
        }
        self.both_fields = interlace && !self.frame_interlace;
        self.frame_interlace = interlace;
        self.frame_hires = false;
    }

    /// Frame buffer rows in use by the current layout.
    fn stored_rows(&self) -> usize {
        SCREEN_HEIGHT_OVERSCAN << u8::from(self.frame_interlace)
    }

    /// Switches the frame buffer from 256 to 512 wide, doubling every
    /// pixel already drawn.
    fn widen(&mut self) {
        // Back to front: each destination index is at or past its
        // source, and past every source still to be read.
        for i in (0..self.stored_rows() * SCREEN_WIDTH).rev() {
            let p = self.frame[i];
            self.frame[2 * i] = p;
            self.frame[2 * i + 1] = p;
        }
        self.width = MAX_WIDTH;
    }

    /// Switches the frame buffer from 512 to 256 wide, keeping the odd
    /// (main screen) pixels.
    fn narrow(&mut self) {
        for i in 0..self.stored_rows() * SCREEN_WIDTH {
            self.frame[i] = self.frame[2 * i + 1];
        }
        self.width = SCREEN_WIDTH;
    }

    /// Copies the rendered line (`row` = 0-based display line) into the
    /// frame buffer: its field's row, or both rows on the first
    /// interlaced frame.
    fn store_line(&mut self, row: usize, hires: bool) {
        if hires {
            self.frame_hires = true;
            if self.width == SCREEN_WIDTH {
                self.widen();
            }
        }
        let (first, count) = if self.frame_interlace {
            if self.both_fields {
                (2 * row, 2)
            } else {
                (2 * row + usize::from(self.field), 1)
            }
        } else {
            (row, 1)
        };
        let w = self.width;
        for r in first..first + count {
            let dst = &mut self.frame[r * w..(r + 1) * w];
            let src = &self.lines.out;
            if w == SCREEN_WIDTH || hires {
                dst.copy_from_slice(&src[..w]);
            } else {
                for (pair, &p) in dst
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(&src[..SCREEN_WIDTH])
                {
                    *pair = [p; 2];
                }
            }
        }
    }

    /// Latches the H/V counters (`$2137` read or `WRIO` bit 7 falling).
    pub fn latch_counters(&mut self, h: u16, v: u16) {
        self.h_latch = h & 0x1FF;
        self.v_latch = v & 0x1FF;
        self.counters_latched = true;
    }

    /// VRAM word address after the `VMAIN` remapping.
    fn vram_remapped(&self) -> usize {
        let a = self.vmadd;
        let r = match (self.vmain >> 2) & 3 {
            0 => a,
            1 => (a & 0xFF00) | ((a & 0x001F) << 3) | ((a >> 5) & 7),
            2 => (a & 0xFE00) | ((a & 0x003F) << 3) | ((a >> 6) & 7),
            _ => (a & 0xFC00) | ((a & 0x007F) << 3) | ((a >> 7) & 7),
        };
        usize::from(r & 0x7FFF)
    }

    fn vram_increment(&mut self) {
        let step = [1, 32, 128, 128][usize::from(self.vmain & 3)];
        self.vmadd = self.vmadd.wrapping_add(step);
    }

    fn mpy(&self) -> i32 {
        i32::from(self.m7[0]) * i32::from((self.m7[1] >> 8) as i8)
    }

    fn write_m7(&mut self, value: u8) -> i16 {
        let v = (u16::from(value) << 8) | u16::from(self.m7_latch);
        self.m7_latch = value;
        v as i16
    }

    /// Sign-extends a 13-bit value.
    fn sext13(v: i16) -> i16 {
        (v << 3) >> 3
    }

    /// Writes B-bus register `$21xx` (`reg` = low byte, `$00-$33`).
    pub fn write(&mut self, reg: u8, value: u8) {
        match reg {
            0x00 => self.inidisp = value,
            0x01 => self.obsel = value,
            0x02 => {
                self.oam_base = (self.oam_base & 0x8100) | u16::from(value);
                self.oam_addr = (self.oam_base & 0x1FF) << 1;
            }
            0x03 => {
                self.oam_base = (self.oam_base & 0x00FF)
                    | (u16::from(value & 1) << 8)
                    | (u16::from(value & 0x80) << 8);
                self.oam_addr = (self.oam_base & 0x1FF) << 1;
            }
            0x04 => self.write_oam(value),
            0x05 => self.bgmode = value,
            0x06 => self.mosaic = value,
            0x07..=0x0A => self.bg_sc[usize::from(reg - 0x07)] = value,
            0x0B | 0x0C => self.bg_nba[usize::from(reg - 0x0B)] = value,
            0x0D..=0x14 => {
                let bg = usize::from((reg - 0x0D) / 2);
                if bg == 0 {
                    let m7 = Self::sext13(self.write_m7(value));
                    self.m7_ofs[usize::from((reg - 0x0D) & 1)] = m7;
                }
                if (reg - 0x0D) & 1 == 0 {
                    self.bg_hofs[bg] = ((u16::from(value) << 8)
                        | u16::from(self.bgofs_latch1 & !7)
                        | u16::from(self.bgofs_latch2 & 7))
                        & 0x3FF;
                    self.bgofs_latch1 = value;
                    self.bgofs_latch2 = value;
                } else {
                    self.bg_vofs[bg] =
                        ((u16::from(value) << 8) | u16::from(self.bgofs_latch1)) & 0x3FF;
                    self.bgofs_latch1 = value;
                }
            }
            0x15 => self.vmain = value,
            0x16 => {
                self.vmadd = (self.vmadd & 0xFF00) | u16::from(value);
                self.vram_latch = self.vram[self.vram_remapped()];
            }
            0x17 => {
                self.vmadd = (self.vmadd & 0x00FF) | (u16::from(value) << 8);
                self.vram_latch = self.vram[self.vram_remapped()];
            }
            0x18 => {
                let a = self.vram_remapped();
                self.vram[a] = (self.vram[a] & 0xFF00) | u16::from(value);
                if self.vmain & 0x80 == 0 {
                    self.vram_increment();
                }
            }
            0x19 => {
                let a = self.vram_remapped();
                self.vram[a] = (self.vram[a] & 0x00FF) | (u16::from(value) << 8);
                if self.vmain & 0x80 != 0 {
                    self.vram_increment();
                }
            }
            0x1A => self.m7sel = value,
            0x1B..=0x1E => {
                let v = self.write_m7(value);
                self.m7[usize::from(reg - 0x1B)] = v;
            }
            0x1F | 0x20 => {
                let v = Self::sext13(self.write_m7(value));
                self.m7_center[usize::from(reg - 0x1F)] = v;
            }
            0x21 => self.cg_addr = u16::from(value) << 1,
            0x22 => {
                if self.cg_addr & 1 == 0 {
                    self.cg_latch = value;
                } else {
                    self.cgram[usize::from(self.cg_addr >> 1)] =
                        (u16::from(value & 0x7F) << 8) | u16::from(self.cg_latch);
                }
                self.cg_addr = (self.cg_addr + 1) & 0x1FF;
            }
            0x23..=0x25 => self.wsel[usize::from(reg - 0x23)] = value,
            0x26..=0x29 => self.wh[usize::from(reg - 0x26)] = value,
            0x2A => self.wbglog = value,
            0x2B => self.wobjlog = value,
            0x2C => self.tm = value,
            0x2D => self.ts = value,
            0x2E => self.tmw = value,
            0x2F => self.tsw = value,
            0x30 => self.cgwsel = value,
            0x31 => self.cgadsub = value,
            0x32 => {
                let i = u16::from(value & 0x1F);
                if value & 0x20 != 0 {
                    self.fixed_color = (self.fixed_color & !0x001F) | i;
                }
                if value & 0x40 != 0 {
                    self.fixed_color = (self.fixed_color & !0x03E0) | (i << 5);
                }
                if value & 0x80 != 0 {
                    self.fixed_color = (self.fixed_color & !0x7C00) | (i << 10);
                }
            }
            0x33 => self.setini = value,
            _ => {}
        }
    }

    fn write_oam(&mut self, value: u8) {
        let a = self.oam_addr;
        if a & 1 == 0 {
            self.oam_latch = value;
        }
        if a & 0x200 != 0 {
            self.oam[0x200 + usize::from(a & 0x1F)] = value;
        } else if a & 1 != 0 {
            self.oam[usize::from(a - 1)] = self.oam_latch;
            self.oam[usize::from(a)] = value;
        }
        self.oam_addr = (a + 1) & 0x3FF;
    }

    /// Reads B-bus register `$21xx` (`reg` = low byte). Write-only
    /// registers return the PPU1 open bus value; `$2137` is handled by
    /// the bus (it needs the counters).
    pub fn read(&mut self, reg: u8) -> u8 {
        match reg {
            0x34..=0x36 => {
                let v = (self.mpy() >> (8 * u32::from(reg - 0x34))) as u8;
                self.ppu1_mdr = v;
                v
            }
            0x38 => {
                let a = self.oam_addr;
                let v = if a & 0x200 != 0 {
                    self.oam[0x200 + usize::from(a & 0x1F)]
                } else {
                    self.oam[usize::from(a)]
                };
                self.oam_addr = (a + 1) & 0x3FF;
                self.ppu1_mdr = v;
                v
            }
            0x39 | 0x3A => {
                let high = reg == 0x3A;
                let v = if high {
                    (self.vram_latch >> 8) as u8
                } else {
                    self.vram_latch as u8
                };
                if high == (self.vmain & 0x80 != 0) {
                    self.vram_latch = self.vram[self.vram_remapped()];
                    self.vram_increment();
                }
                self.ppu1_mdr = v;
                v
            }
            0x3B => {
                let c = self.cgram[usize::from(self.cg_addr >> 1)];
                let v = if self.cg_addr & 1 == 0 {
                    c as u8
                } else {
                    ((c >> 8) as u8 & 0x7F) | (self.ppu2_mdr & 0x80)
                };
                self.cg_addr = (self.cg_addr + 1) & 0x1FF;
                self.ppu2_mdr = v;
                v
            }
            0x3C | 0x3D => {
                let (counter, hi) = if reg == 0x3C {
                    (self.h_latch, &mut self.ophct_hi)
                } else {
                    (self.v_latch, &mut self.opvct_hi)
                };
                let v = if *hi {
                    ((counter >> 8) as u8 & 1) | (self.ppu2_mdr & 0xFE)
                } else {
                    counter as u8
                };
                *hi = !*hi;
                self.ppu2_mdr = v;
                v
            }
            0x3E => {
                let v = (u8::from(self.time_over) << 7)
                    | (u8::from(self.range_over) << 6)
                    | (self.ppu1_mdr & 0x10)
                    | 0x01;
                self.ppu1_mdr = v;
                v
            }
            0x3F => {
                let v = (u8::from(self.field) << 7)
                    | (u8::from(self.counters_latched) << 6)
                    | (self.ppu2_mdr & 0x20)
                    | (u8::from(self.pal) << 4)
                    | 0x03;
                self.counters_latched = false;
                self.ophct_hi = false;
                self.opvct_hi = false;
                self.ppu2_mdr = v;
                v
            }
            _ => self.ppu1_mdr,
        }
    }

    /// Reads the multiply result (`$2134-$2136`) or the PPU1 open bus
    /// without side effects (debuggers).
    pub fn peek(&self, reg: u8) -> u8 {
        match reg {
            0x34..=0x36 => (self.mpy() >> (8 * u32::from(reg - 0x34))) as u8,
            _ => self.ppu1_mdr,
        }
    }

    /// Writes one rendered line (`v` = 1-based display line) into the
    /// frame buffer.
    pub fn render_line(&mut self, v: u16) {
        let row = usize::from(v).wrapping_sub(1);
        if row >= SCREEN_HEIGHT_OVERSCAN {
            return;
        }
        let hires = self.render_scanline(v);
        self.store_line(row, hires);
    }

    /// Scales a `0x00RRGGBB` color by the `INIDISP` brightness (0-15).
    pub fn apply_brightness(&self, rgb: u32) -> u32 {
        let bright = u32::from(self.inidisp & inidisp::BRIGHTNESS);
        let scale = |ch: u32| (ch & 0xFF) * bright / 15;
        (scale(rgb >> 16) << 16) | (scale(rgb >> 8) << 8) | scale(rgb)
    }
}

#[cfg(test)]
mod tests;
