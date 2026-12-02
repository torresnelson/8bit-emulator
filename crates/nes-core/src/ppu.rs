//! Ricoh 2C02 PPU (NTSC): registers, VRAM, OAM and a dot-based renderer.
//!
//! References: NESdev wiki "PPU registers", "PPU scrolling" (the loopy
//! `v`/`t`/`x`/`w` model), "PPU rendering", "PPU sprite evaluation",
//! "PPU frame timing" and "PPU palettes".
//!
//! Timing: 341 dots per scanline, 262 scanlines per frame. Scanlines
//! 0-239 are visible, 240 is idle, vblank starts at scanline 241 dot 1 and
//! ends on the pre-render scanline 261 dot 1. With rendering enabled, odd
//! frames skip the last dot of the pre-render scanline.
//!
//! The background is drawn through the usual 16-bit pattern and attribute
//! shift registers fed by fetches every 8 dots, so mid-frame scroll and
//! `PPUCTRL` changes take effect at the right dot. Sprites are simplified:
//! evaluation for the next scanline happens at once on dot 257 (instead of
//! over dots 65-256) and their patterns are fetched there too.
//!
//! Every address the PPU drives (rendering fetches, `PPUADDR` and
//! `PPUDATA` accesses) is reported to the cartridge through
//! [`Cartridge::notify_ppu_a12`] with a running dot counter, so mappers
//! that watch A12 (MMC3) need no PPU changes. Sprite pattern bytes are
//! read at dot 257, but their addresses are reported at the dots the
//! hardware fetches them (dots 257-320: garbage nametable fetches on the
//! first 4 dots of each 8-dot slot, pattern fetches on the last 4), so
//! the MMC3 counter clocks at dot 261 with sprites at `$1000`. Outside
//! rendering, `v` drives the address bus, so the new `v` after a
//! `PPUDATA` access is reported too.
//!
//! Output is a 256x240 buffer of palette indices (`$00-$3F`); convert with
//! [`NES_PALETTE`].

use alloc::vec;
use alloc::vec::Vec;
use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::cartridge::{Cartridge, Mirroring};

/// Visible width in pixels.
pub const SCREEN_WIDTH: usize = 256;
/// Visible height in pixels.
pub const SCREEN_HEIGHT: usize = 240;
/// Dots per scanline.
pub const DOTS_PER_SCANLINE: u16 = 341;
/// Scanlines per frame, including vblank and the pre-render line.
pub const SCANLINES_PER_FRAME: u16 = 262;
/// First vblank scanline; the vblank flag is set on its dot 1.
pub const VBLANK_SCANLINE: u16 = 241;
/// Pre-render scanline (sometimes numbered -1).
pub const PRE_RENDER_SCANLINE: u16 = 261;

/// `PPUCTRL` ($2000) bits.
pub mod ctrl {
    /// Base nametable select (bits 0-1).
    pub const NAMETABLE: u8 = 0x03;
    /// VRAM address increment per `PPUDATA` access: 0 = 1, 1 = 32.
    pub const INCREMENT_32: u8 = 0x04;
    /// Sprite pattern table for 8x8 sprites: 0 = `$0000`, 1 = `$1000`.
    pub const SPRITE_TABLE: u8 = 0x08;
    /// Background pattern table: 0 = `$0000`, 1 = `$1000`.
    pub const BG_TABLE: u8 = 0x10;
    /// Sprite size: 0 = 8x8, 1 = 8x16.
    pub const SPRITE_8X16: u8 = 0x20;
    /// Generate an NMI at the start of vblank.
    pub const NMI_ENABLE: u8 = 0x80;
}

/// `PPUMASK` ($2001) bits.
pub mod mask {
    pub const GRAYSCALE: u8 = 0x01;
    /// Show the background in the leftmost 8 pixels.
    pub const BG_LEFT: u8 = 0x02;
    /// Show sprites in the leftmost 8 pixels.
    pub const SPRITES_LEFT: u8 = 0x04;
    pub const SHOW_BG: u8 = 0x08;
    pub const SHOW_SPRITES: u8 = 0x10;
}

/// `PPUSTATUS` ($2002) bits.
pub mod status {
    pub const SPRITE_OVERFLOW: u8 = 0x20;
    pub const SPRITE_ZERO_HIT: u8 = 0x40;
    pub const VBLANK: u8 = 0x80;
}

/// A common NTSC 2C02 palette as `0x00RRGGBB`, indexed by the 6-bit
/// palette index stored in the frame buffer.
pub const NES_PALETTE: [u32; 64] = [
    0x666666, 0x002A88, 0x1412A7, 0x3B00A4, 0x5C007E, 0x6E0040, 0x6C0600, 0x561D00, //
    0x333500, 0x0B4800, 0x005200, 0x004F08, 0x00404D, 0x000000, 0x000000, 0x000000, //
    0xADADAD, 0x155FD9, 0x4240FF, 0x7527FE, 0xA01ACC, 0xB71E7B, 0xB53120, 0x994E00, //
    0x6B6D00, 0x388700, 0x0C9300, 0x008F32, 0x007C8D, 0x000000, 0x000000, 0x000000, //
    0xFFFEFF, 0x64B0FF, 0x9290FF, 0xC676FF, 0xF36AFF, 0xFE6ECC, 0xFE8170, 0xEA9E22, //
    0xBCBE00, 0x88D800, 0x5CE430, 0x45E082, 0x48CDDE, 0x4F4F4F, 0x000000, 0x000000, //
    0xFFFEFF, 0xC0DFFF, 0xD3D2FF, 0xE8C8FF, 0xFBC2FF, 0xFEC4EA, 0xFECCC5, 0xF7D8A5, //
    0xE4E594, 0xCFEF96, 0xBDF4AB, 0xB3F3CC, 0xB5EBF2, 0xB8B8B8, 0x000000, 0x000000, //
];

/// A sprite selected for the current scanline, with its pattern row
/// already fetched (and flipped horizontally if needed).
#[derive(Debug, Clone, Copy, Default)]
struct LineSprite {
    x: u8,
    attr: u8,
    lo: u8,
    hi: u8,
    is_sprite_zero: bool,
}

/// 2C02 state.
#[derive(Debug, Clone)]
pub struct Ppu {
    ctrl: u8,
    mask: u8,
    status: u8,
    oam_addr: u8,
    /// Current VRAM address (15 bits): `yyy NN YYYYY XXXXX`.
    v: u16,
    /// Temporary VRAM address (top-left of the screen while rendering).
    t: u16,
    /// Fine X scroll (3 bits).
    x: u8,
    /// First/second write toggle shared by `PPUSCROLL` and `PPUADDR`.
    w: bool,
    /// `PPUDATA` read buffer.
    read_buffer: u8,
    /// Last value written to or read from a PPU register (I/O bus latch);
    /// write-only registers read back as this.
    io_latch: u8,

    /// Nametable RAM: the console's 2K CIRAM in the first half; the second
    /// half is only used by four-screen cartridges.
    vram: [u8; 4096],
    palette: [u8; 32],
    oam: [u8; 256],

    scanline: u16,
    dot: u16,
    odd_frame: bool,
    /// Frames completed (incremented when vblank starts).
    frame: u64,
    /// Dots since power-on, passed to [`Cartridge::notify_ppu_a12`].
    cycle: u64,
    /// A `PPUSTATUS` read landed on the dot just before vblank starts, so
    /// the vblank flag (and with it the NMI) is not set this frame.
    suppress_vblank: bool,

    // Background pipeline.
    nt_latch: u8,
    at_latch: u8,
    pattern_lo_latch: u8,
    pattern_hi_latch: u8,
    bg_shift_lo: u16,
    bg_shift_hi: u16,
    at_shift_lo: u16,
    at_shift_hi: u16,

    // Sprites for the scanline being drawn.
    sprites: [LineSprite; 8],
    sprite_count: usize,
    /// Pattern addresses of the 8 sprite slots fetched on dots 257-320
    /// (tile `$FF` for unused slots), reported to the mapper there.
    sprite_fetch_addrs: [u16; 8],

    frame_buffer: Vec<u8>,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    /// Power-on state: scanline 0, dot 0, all registers and memories
    /// cleared.
    pub fn new() -> Self {
        Ppu {
            ctrl: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            v: 0,
            t: 0,
            x: 0,
            w: false,
            read_buffer: 0,
            io_latch: 0,
            vram: [0; 4096],
            palette: [0; 32],
            oam: [0; 256],
            scanline: 0,
            dot: 0,
            odd_frame: false,
            frame: 0,
            cycle: 0,
            suppress_vblank: false,
            nt_latch: 0,
            at_latch: 0,
            pattern_lo_latch: 0,
            pattern_hi_latch: 0,
            bg_shift_lo: 0,
            bg_shift_hi: 0,
            at_shift_lo: 0,
            at_shift_hi: 0,
            sprites: [LineSprite::default(); 8],
            sprite_count: 0,
            sprite_fetch_addrs: [0; 8],
            frame_buffer: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT],
        }
    }

    /// Reset button: clears `PPUCTRL`, `PPUMASK`, the write toggle, the
    /// scroll and the read buffer. VRAM, OAM, palette and the vblank flag
    /// are left alone.
    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.w = false;
        self.t = 0;
        self.x = 0;
        self.read_buffer = 0;
        self.odd_frame = false;
    }

    // ---- Inspection ----

    /// Current scanline (0-261).
    pub fn scanline(&self) -> u16 {
        self.scanline
    }

    /// Current dot within the scanline (0-340).
    pub fn dot(&self) -> u16 {
        self.dot
    }

    /// Number of frames completed (incremented at the start of vblank).
    pub fn frame_count(&self) -> u64 {
        self.frame
    }

    /// 256x240 palette indices (`$00-$3F`), row-major. Fully drawn once
    /// vblank starts.
    pub fn frame_buffer(&self) -> &[u8] {
        &self.frame_buffer
    }

    /// The I/O bus latch: what the last register access left on the
    /// PPU's data bus.
    pub fn io_latch(&self) -> u8 {
        self.io_latch
    }

    /// Current VRAM address `v`.
    pub fn vram_addr(&self) -> u16 {
        self.v
    }

    /// Temporary VRAM address `t`.
    pub fn temp_vram_addr(&self) -> u16 {
        self.t
    }

    /// Fine X scroll.
    pub fn fine_x(&self) -> u8 {
        self.x
    }

    /// Write toggle `w` (true after the first `PPUSCROLL`/`PPUADDR` write).
    pub fn write_toggle(&self) -> bool {
        self.w
    }

    pub fn ctrl(&self) -> u8 {
        self.ctrl
    }

    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// `PPUSTATUS` flags (bits 5-7) without the read side effects.
    pub fn status(&self) -> u8 {
        self.status
    }

    pub fn oam_addr(&self) -> u8 {
        self.oam_addr
    }

    /// Object attribute memory (64 sprites x 4 bytes).
    pub fn oam(&self) -> &[u8; 256] {
        &self.oam
    }

    /// Level of the PPU's NMI output: asserted while the vblank flag and
    /// `PPUCTRL` bit 7 are both set. The CPU detects its rising edges, so
    /// enabling NMIs during vblank raises one, and so does vblank start
    /// with NMIs enabled, unless a `PPUSTATUS` read clears the flag
    /// first.
    pub fn nmi_line(&self) -> bool {
        self.status & status::VBLANK != 0 && self.ctrl & ctrl::NMI_ENABLE != 0
    }

    fn rendering_enabled(&self) -> bool {
        self.mask & (mask::SHOW_BG | mask::SHOW_SPRITES) != 0
    }

    // ---- CPU-facing registers ----

    /// Reads register `$2000 + (reg & 7)` with its side effects.
    pub fn read_register(&mut self, reg: u16, cart: &mut Cartridge) -> u8 {
        let value = match reg & 7 {
            // PPUSTATUS: flags in bits 5-7, stale bus in bits 0-4. Reading
            // clears vblank and the write toggle.
            2 => {
                let value = (self.status & 0xE0) | (self.io_latch & 0x1F);
                self.status &= !status::VBLANK;
                // Reading one dot before the flag is set reads it clear
                // and keeps it from being set (NESdev "PPU frame
                // timing"; blargg's `ppu_vbl_nmi` 02 and 06).
                if self.scanline == VBLANK_SCANLINE && self.dot == 1 {
                    self.suppress_vblank = true;
                }
                self.w = false;
                value
            }
            // OAMDATA: does not increment OAMADDR.
            4 => self.oam_data(),
            // PPUDATA: buffered below the palette; palette reads are
            // immediate and refill the buffer from the nametable below.
            7 => {
                let addr = self.v & 0x3FFF;
                let value = if addr >= 0x3F00 {
                    self.read_buffer = self.fetch(addr - 0x1000, cart);
                    (self.vram_read(addr, cart) & 0x3F) | (self.io_latch & 0xC0)
                } else {
                    let buffered = self.read_buffer;
                    self.read_buffer = self.fetch(addr, cart);
                    buffered
                };
                self.increment_v_on_bus(cart);
                value
            }
            // Write-only registers return the I/O latch.
            _ => self.io_latch,
        };
        self.io_latch = value;
        value
    }

    /// Byte at `OAMADDR` as read through `OAMDATA`. Attribute bits 2-4 do
    /// not exist and read back as 0.
    fn oam_data(&self) -> u8 {
        let value = self.oam[usize::from(self.oam_addr)];
        if self.oam_addr & 3 == 2 {
            value & 0xE3
        } else {
            value
        }
    }

    /// What a read of register `$2000 + (reg & 7)` would return, without
    /// side effects (for debuggers and traces). For `PPUDATA` this is the
    /// read buffer, which is what a read below the palette returns.
    pub fn peek_register(&self, reg: u16) -> u8 {
        match reg & 7 {
            2 => (self.status & 0xE0) | (self.io_latch & 0x1F),
            4 => self.oam_data(),
            7 => self.read_buffer,
            _ => self.io_latch,
        }
    }

    /// Writes register `$2000 + (reg & 7)`.
    pub fn write_register(&mut self, reg: u16, value: u8, cart: &mut Cartridge) {
        self.io_latch = value;
        match reg & 7 {
            0 => {
                self.ctrl = value;
                // t: ...GH.. ........ <- d: ......GH
                self.t = (self.t & !0x0C00) | (u16::from(value & ctrl::NAMETABLE) << 10);
            }
            1 => self.mask = value,
            2 => {}
            3 => self.oam_addr = value,
            4 => self.write_oam(value),
            5 => {
                if !self.w {
                    // t: ....... ...ABCDE <- d: ABCDE...; x <- d: .....FGH
                    self.t = (self.t & !0x001F) | u16::from(value >> 3);
                    self.x = value & 0x07;
                } else {
                    // t: FGH..AB CDE..... <- d: ABCDEFGH
                    self.t = (self.t & !0x73E0)
                        | (u16::from(value & 0x07) << 12)
                        | (u16::from(value & 0xF8) << 2);
                }
                self.w = !self.w;
            }
            6 => {
                if !self.w {
                    // t: .CDEFGH ........ <- d: ..CDEFGH; bit 14 cleared.
                    self.t = (self.t & 0x00FF) | (u16::from(value & 0x3F) << 8);
                } else {
                    self.t = (self.t & 0xFF00) | u16::from(value);
                    self.v = self.t;
                    // Outside rendering `v` drives the PPU address bus;
                    // games toggle A12 this way to clock the MMC3 counter.
                    cart.notify_ppu_a12(self.v & 0x3FFF, self.cycle);
                }
                self.w = !self.w;
            }
            _ => {
                self.vram_write(self.v & 0x3FFF, value, cart);
                self.increment_v_on_bus(cart);
            }
        }
    }

    /// Writes one byte at `OAMADDR` and increments it (`OAMDATA` and OAM
    /// DMA).
    pub fn write_oam(&mut self, value: u8) {
        self.oam[usize::from(self.oam_addr)] = value;
        self.oam_addr = self.oam_addr.wrapping_add(1);
    }

    fn increment_v(&mut self) {
        let step = if self.ctrl & ctrl::INCREMENT_32 != 0 {
            32
        } else {
            1
        };
        self.v = self.v.wrapping_add(step) & 0x7FFF;
    }

    // ---- PPU address space ----

    /// Index into `vram` for a nametable address in `$2000-$3EFF`.
    fn nametable_index(addr: u16, mirroring: Mirroring) -> usize {
        let addr = usize::from(addr & 0x0FFF);
        match mirroring {
            // $2000=$2800 (A), $2400=$2C00 (B).
            Mirroring::Vertical => addr & 0x07FF,
            // $2000=$2400 (A), $2800=$2C00 (B).
            Mirroring::Horizontal => ((addr >> 1) & 0x0400) | (addr & 0x03FF),
            Mirroring::FourScreen => addr,
            Mirroring::SingleScreenLower => addr & 0x03FF,
            Mirroring::SingleScreenUpper => 0x0400 | (addr & 0x03FF),
        }
    }

    /// Index into palette RAM; `$3F10/$14/$18/$1C` mirror `$3F00/04/08/0C`.
    fn palette_index(addr: u16) -> usize {
        let index = usize::from(addr & 0x1F);
        if index & 0x13 == 0x10 {
            index & 0x0F
        } else {
            index
        }
    }

    /// Reads the PPU address space (`$0000-$3FFF`) without side effects.
    pub fn vram_read(&self, addr: u16, cart: &Cartridge) -> u8 {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_read(addr),
            0x2000..=0x3EFF => self.vram[Self::nametable_index(addr, cart.mirroring())],
            _ => self.palette[Self::palette_index(addr)],
        }
    }

    /// A read the PPU drives on its bus: tells the mapper the address
    /// (A12 watchers such as MMC3), then reads it.
    fn fetch(&mut self, addr: u16, cart: &mut Cartridge) -> u8 {
        cart.notify_ppu_a12(addr & 0x3FFF, self.cycle);
        self.vram_read(addr, cart)
    }

    /// Writes the PPU address space (`$0000-$3FFF`) and tells the mapper
    /// the address.
    pub fn vram_write(&mut self, addr: u16, value: u8, cart: &mut Cartridge) {
        let addr = addr & 0x3FFF;
        cart.notify_ppu_a12(addr, self.cycle);
        match addr {
            0x0000..=0x1FFF => cart.chr_write(addr, value),
            0x2000..=0x3EFF => {
                self.vram[Self::nametable_index(addr, cart.mirroring())] = value;
            }
            _ => self.palette[Self::palette_index(addr)] = value & 0x3F,
        }
    }

    // ---- Timing and rendering ----

    /// Advances one PPU dot.
    pub fn tick(&mut self, cart: &mut Cartridge) {
        let visible = self.scanline < 240;
        let pre_render = self.scanline == PRE_RENDER_SCANLINE;
        let dot = self.dot;

        if pre_render && dot == 1 {
            self.status &= !(status::VBLANK | status::SPRITE_ZERO_HIT | status::SPRITE_OVERFLOW);
        }
        if self.scanline == VBLANK_SCANLINE && dot == 1 {
            if !core::mem::take(&mut self.suppress_vblank) {
                self.status |= status::VBLANK;
            }
            self.frame += 1;
        }

        // The background shifters move before the pixel is composed, so
        // pixel `dot - 1` reads bit `15 - x` after `dot - 1` shifts.
        if self.rendering_enabled() && (visible || pre_render) {
            self.background_fetch(dot, pre_render, cart);
        }
        if visible && (1..=256).contains(&dot) {
            self.render_pixel();
        }

        if self.rendering_enabled() && (visible || pre_render) {
            if dot == 257 {
                self.oam_addr = 0;
                if visible {
                    self.evaluate_sprites(cart);
                } else {
                    self.sprite_count = 0;
                }
                self.fill_empty_sprite_slots();
            }
            if (257..=320).contains(&dot) {
                self.sprite_fetch_bus(dot, cart);
            }
        } else if dot == 257 {
            self.sprite_count = 0;
        }

        self.advance();
    }

    fn advance(&mut self) {
        self.cycle += 1;
        self.dot += 1;
        // Odd frames with rendering on jump from (261, 339) to (0, 0).
        if self.scanline == PRE_RENDER_SCANLINE
            && self.dot == DOTS_PER_SCANLINE - 1
            && self.odd_frame
            && self.rendering_enabled()
        {
            self.dot = DOTS_PER_SCANLINE;
        }
        if self.dot >= DOTS_PER_SCANLINE {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline >= SCANLINES_PER_FRAME {
                self.scanline = 0;
                self.odd_frame = !self.odd_frame;
            }
        }
    }

    /// Background tile fetches, shifter updates and `v` increments for one
    /// dot of a visible or pre-render scanline (rendering enabled).
    fn background_fetch(&mut self, dot: u16, pre_render: bool, cart: &mut Cartridge) {
        if (2..=257).contains(&dot) || (321..=337).contains(&dot) {
            self.shift_background();
            match (dot - 1) % 8 {
                0 => {
                    self.load_background_shifters();
                    self.nt_latch = self.fetch(0x2000 | (self.v & 0x0FFF), cart);
                }
                2 => {
                    let v = self.v;
                    let addr = 0x23C0 | (v & 0x0C00) | ((v >> 4) & 0x38) | ((v >> 2) & 0x07);
                    let shift = ((v >> 4) & 0x04) | (v & 0x02);
                    self.at_latch = (self.fetch(addr, cart) >> shift) & 0x03;
                }
                4 => self.pattern_lo_latch = self.fetch(self.bg_pattern_addr(), cart),
                6 => self.pattern_hi_latch = self.fetch(self.bg_pattern_addr() + 8, cart),
                7 => self.increment_coarse_x(),
                _ => {}
            }
        }
        if dot == 256 {
            self.increment_y();
        }
        if dot == 257 {
            self.load_background_shifters();
            // v: ....A.. ...BCDEF <- t: ....A.. ...BCDEF
            self.v = (self.v & !0x041F) | (self.t & 0x041F);
        }
        if pre_render && (280..=304).contains(&dot) {
            // v: GHIA.BC DEF..... <- t: GHIA.BC DEF.....
            self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
        }
    }

    fn bg_pattern_addr(&self) -> u16 {
        let table = if self.ctrl & ctrl::BG_TABLE != 0 {
            0x1000
        } else {
            0
        };
        let fine_y = (self.v >> 12) & 0x07;
        table + u16::from(self.nt_latch) * 16 + fine_y
    }

    fn shift_background(&mut self) {
        self.bg_shift_lo <<= 1;
        self.bg_shift_hi <<= 1;
        self.at_shift_lo <<= 1;
        self.at_shift_hi <<= 1;
    }

    fn load_background_shifters(&mut self) {
        let fill = |bit: bool| if bit { 0xFF } else { 0x00 };
        self.bg_shift_lo = (self.bg_shift_lo & 0xFF00) | u16::from(self.pattern_lo_latch);
        self.bg_shift_hi = (self.bg_shift_hi & 0xFF00) | u16::from(self.pattern_hi_latch);
        self.at_shift_lo = (self.at_shift_lo & 0xFF00) | fill(self.at_latch & 1 != 0);
        self.at_shift_hi = (self.at_shift_hi & 0xFF00) | fill(self.at_latch & 2 != 0);
    }

    fn increment_coarse_x(&mut self) {
        if self.v & 0x001F == 31 {
            self.v &= !0x001F;
            self.v ^= 0x0400;
        } else {
            self.v += 1;
        }
    }

    fn increment_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v += 0x1000;
            return;
        }
        self.v &= !0x7000;
        let mut coarse_y = (self.v & 0x03E0) >> 5;
        if coarse_y == 29 {
            coarse_y = 0;
            self.v ^= 0x0800;
        } else if coarse_y == 31 {
            // Coarse Y in the attribute area wraps without switching
            // nametables.
            coarse_y = 0;
        } else {
            coarse_y += 1;
        }
        self.v = (self.v & !0x03E0) | (coarse_y << 5);
    }

    fn sprite_height(&self) -> u16 {
        if self.ctrl & ctrl::SPRITE_8X16 != 0 {
            16
        } else {
            8
        }
    }

    /// Selects the first 8 sprites in range of the next scanline and
    /// fetches their pattern rows. Sets the overflow flag when more than 8
    /// are in range (the hardware's buggy diagonal scan is not modeled).
    fn evaluate_sprites(&mut self, cart: &mut Cartridge) {
        let height = self.sprite_height();
        self.sprite_count = 0;
        for n in 0..64 {
            let entry = &self.oam[n * 4..n * 4 + 4];
            // OAM Y is the sprite top minus one, so the row on the next
            // scanline (self.scanline + 1) is self.scanline - y.
            let row = self.scanline.wrapping_sub(u16::from(entry[0]));
            if row >= height {
                continue;
            }
            if self.sprite_count == 8 {
                self.status |= status::SPRITE_OVERFLOW;
                break;
            }
            let (tile, attr, x) = (entry[1], entry[2], entry[3]);
            let row = if attr & 0x80 != 0 {
                height - 1 - row
            } else {
                row
            };
            let addr = if height == 16 {
                let table = u16::from(tile & 1) * 0x1000;
                let tile = u16::from(tile & 0xFE) + row / 8;
                table + tile * 16 + (row & 7)
            } else {
                let table = if self.ctrl & ctrl::SPRITE_TABLE != 0 {
                    0x1000
                } else {
                    0
                };
                table + u16::from(tile) * 16 + row
            };
            // The mapper sees these addresses later, on the slot's dots.
            self.sprite_fetch_addrs[self.sprite_count] = addr;
            let (mut lo, mut hi) = (self.vram_read(addr, cart), self.vram_read(addr + 8, cart));
            if attr & 0x40 != 0 {
                lo = lo.reverse_bits();
                hi = hi.reverse_bits();
            }
            self.sprites[self.sprite_count] = LineSprite {
                x,
                attr,
                lo,
                hi,
                is_sprite_zero: n == 0,
            };
            self.sprite_count += 1;
        }
    }

    /// The hardware fetches tile `$FF` for each unused sprite slot (also
    /// on the pre-render line), so A12 follows the sprite pattern table
    /// every rendered scanline. Only the mapper sees these fetches.
    fn fill_empty_sprite_slots(&mut self) {
        let addr = if self.sprite_height() == 16 {
            // Tile $FF: odd => table $1000, tile pair $FE/$FF.
            0x1FE0
        } else if self.ctrl & ctrl::SPRITE_TABLE != 0 {
            0x1FF0
        } else {
            0x0FF0
        };
        for slot in self.sprite_count..8 {
            self.sprite_fetch_addrs[slot] = addr;
        }
    }

    /// Reports the address bus of dots 257-320 to the mapper: per 8-dot
    /// slot, two garbage nametable fetches then the pattern low and high
    /// bytes.
    fn sprite_fetch_bus(&mut self, dot: u16, cart: &mut Cartridge) {
        let offset = dot - 257;
        let addr = self.sprite_fetch_addrs[usize::from(offset / 8)];
        match offset % 8 {
            0 | 2 => cart.notify_ppu_a12(0x2000 | (self.v & 0x0FFF), self.cycle),
            4 => cart.notify_ppu_a12(addr, self.cycle),
            6 => cart.notify_ppu_a12(addr + 8, self.cycle),
            _ => {}
        }
    }

    /// Outside rendering `v` drives the PPU address bus, so a `PPUDATA`
    /// increment can raise A12 (MMC3 counter clock).
    fn increment_v_on_bus(&mut self, cart: &mut Cartridge) {
        self.increment_v();
        if !self.rendering_enabled() {
            cart.notify_ppu_a12(self.v & 0x3FFF, self.cycle);
        }
    }

    /// Composes the pixel at `dot - 1` of the current visible scanline.
    fn render_pixel(&mut self) {
        let x = usize::from(self.dot - 1);
        let left = x < 8;

        let mut bg = 0u8;
        let mut bg_palette = 0u8;
        if self.mask & mask::SHOW_BG != 0 && !(left && self.mask & mask::BG_LEFT == 0) {
            let bit = 15 - u16::from(self.x);
            bg = (((self.bg_shift_hi >> bit) & 1) << 1) as u8
                | ((self.bg_shift_lo >> bit) & 1) as u8;
            bg_palette = (((self.at_shift_hi >> bit) & 1) << 1) as u8
                | ((self.at_shift_lo >> bit) & 1) as u8;
        }

        let mut sprite = 0u8;
        let mut sprite_attr = 0u8;
        let mut sprite_zero = false;
        if self.mask & mask::SHOW_SPRITES != 0 && !(left && self.mask & mask::SPRITES_LEFT == 0) {
            for s in &self.sprites[..self.sprite_count] {
                let offset = x.wrapping_sub(usize::from(s.x));
                if offset >= 8 {
                    continue;
                }
                let bit = 7 - offset;
                let pixel = (((s.hi >> bit) & 1) << 1) | ((s.lo >> bit) & 1);
                if pixel != 0 {
                    sprite = pixel;
                    sprite_attr = s.attr;
                    sprite_zero = s.is_sprite_zero;
                    break;
                }
            }
        }

        if sprite_zero && bg != 0 && sprite != 0 && x != 255 {
            self.status |= status::SPRITE_ZERO_HIT;
        }

        let palette_addr = match (bg, sprite) {
            (0, 0) => 0,
            (0, _) => 0x10 | ((sprite_attr & 3) << 2) | sprite,
            (_, 0) => (bg_palette << 2) | bg,
            _ if sprite_attr & 0x20 == 0 => 0x10 | ((sprite_attr & 3) << 2) | sprite,
            _ => (bg_palette << 2) | bg,
        };
        let mut color = self.palette[Self::palette_index(u16::from(palette_addr))];
        if self.mask & mask::GRAYSCALE != 0 {
            color &= 0x30;
        }
        self.frame_buffer[usize::from(self.scanline) * SCREEN_WIDTH + x] = color & 0x3F;
    }
}

/// Saves every register, memory, latch and the frame buffer, so a frontend
/// can show the saved picture before running a frame. Loaded positions
/// and indices are range checked.
impl Snapshot for Ppu {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.ctrl);
        w.write_u8(self.mask);
        w.write_u8(self.status);
        w.write_u8(self.oam_addr);
        w.write_u16(self.v);
        w.write_u16(self.t);
        w.write_u8(self.x);
        w.write_bool(self.w);
        w.write_u8(self.read_buffer);
        w.write_u8(self.io_latch);
        w.write_array(&self.vram);
        w.write_array(&self.palette);
        w.write_array(&self.oam);
        w.write_u16(self.scanline);
        w.write_u16(self.dot);
        w.write_bool(self.odd_frame);
        w.write_u64(self.frame);
        w.write_u64(self.cycle);
        // Save state version 1 had the PPU's NMI request latch here,
        // which was always clear between steps.
        w.write_bool(self.suppress_vblank);
        w.write_u8(self.nt_latch);
        w.write_u8(self.at_latch);
        w.write_u8(self.pattern_lo_latch);
        w.write_u8(self.pattern_hi_latch);
        w.write_u16(self.bg_shift_lo);
        w.write_u16(self.bg_shift_hi);
        w.write_u16(self.at_shift_lo);
        w.write_u16(self.at_shift_hi);
        for sprite in &self.sprites {
            w.write_u8(sprite.x);
            w.write_u8(sprite.attr);
            w.write_u8(sprite.lo);
            w.write_u8(sprite.hi);
            w.write_bool(sprite.is_sprite_zero);
        }
        // At most 8, checked on load.
        w.write_u8(self.sprite_count as u8);
        for &addr in &self.sprite_fetch_addrs {
            w.write_u16(addr);
        }
        w.write_array(&self.frame_buffer);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.ctrl = r.read_u8()?;
        self.mask = r.read_u8()?;
        self.status = r.read_u8()?;
        self.oam_addr = r.read_u8()?;
        self.v = r.read_u16()? & 0x7FFF;
        self.t = r.read_u16()? & 0x7FFF;
        self.x = r.read_u8()?;
        ensure(self.x < 8, "PPU fine X")?;
        self.w = r.read_bool()?;
        self.read_buffer = r.read_u8()?;
        self.io_latch = r.read_u8()?;
        r.read_array_into(&mut self.vram)?;
        r.read_array_into(&mut self.palette)?;
        for entry in &mut self.palette {
            *entry &= 0x3F;
        }
        r.read_array_into(&mut self.oam)?;
        self.scanline = r.read_u16()?;
        ensure(self.scanline < SCANLINES_PER_FRAME, "PPU scanline")?;
        self.dot = r.read_u16()?;
        ensure(self.dot < DOTS_PER_SCANLINE, "PPU dot")?;
        self.odd_frame = r.read_bool()?;
        self.frame = r.read_u64()?;
        self.cycle = r.read_u64()?;
        self.suppress_vblank = r.read_bool()?;
        self.nt_latch = r.read_u8()?;
        self.at_latch = r.read_u8()?;
        self.pattern_lo_latch = r.read_u8()?;
        self.pattern_hi_latch = r.read_u8()?;
        self.bg_shift_lo = r.read_u16()?;
        self.bg_shift_hi = r.read_u16()?;
        self.at_shift_lo = r.read_u16()?;
        self.at_shift_hi = r.read_u16()?;
        for sprite in &mut self.sprites {
            sprite.x = r.read_u8()?;
            sprite.attr = r.read_u8()?;
            sprite.lo = r.read_u8()?;
            sprite.hi = r.read_u8()?;
            sprite.is_sprite_zero = r.read_bool()?;
        }
        self.sprite_count = usize::from(r.read_u8()?);
        ensure(self.sprite_count <= self.sprites.len(), "PPU sprite count")?;
        for addr in &mut self.sprite_fetch_addrs {
            *addr = r.read_u16()?;
        }
        r.read_array_into(&mut self.frame_buffer)?;
        for pixel in &mut self.frame_buffer {
            *pixel &= 0x3F;
        }
        Ok(())
    }
}
