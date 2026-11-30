//! PPU: LCD timing, STAT / LY / LYC, VRAM, OAM, palettes and a scanline
//! renderer.
//!
//! Timing per line (456 dots, 154 lines per frame): mode 2 (OAM scan)
//! for dots 0-79, mode 3 (drawing) from dot 80 for `172 + SCX % 8 + 6 *
//! sprites` dots, then mode 0 (HBlank); lines 144-153 are mode 1
//! (VBlank). The whole line is rendered when mode 3 starts, from the
//! registers at that moment; mid-line register changes are not seen.
//!
//! The STAT interrupt is the rising edge of the OR of the enabled
//! sources (LY = LYC, mode 0, mode 1, mode 2), so a source that turns on
//! while another holds the line high is "blocked". Line 144 also counts
//! as a mode 2 source for one dot (the VBlank-start OAM quirk).
//!
//! Colors are `0x00RRGGBB` (the same convention as `nes-core`'s
//! palette, ready for `minifb`). DMG shades come from
//! [`Ppu::set_dmg_shades`] (default [`DMG_GREEN`]); CGB colors convert
//! RGB555 by bit replication, without LCD color correction.
//!
//! Not modeled: VRAM / OAM / palette access blocking during modes 2-3,
//! the blank first frame after turning the LCD on, the LY = 153 -> 0
//! early switch, the DMG STAT write interrupt bug, and exact mode 3
//! length (window and fine sprite penalties).
//!
//! Reference: Pan Docs, "Rendering", "LCD Control", "LCD Status
//! Registers", "Palettes", "VRAM Tile Data", "VRAM Tile Maps", "OAM".

use alloc::vec;
use alloc::vec::Vec;

use crate::interrupt;

pub const SCREEN_WIDTH: usize = 160;
pub const SCREEN_HEIGHT: usize = 144;
pub const DOTS_PER_LINE: u32 = 456;
pub const LINES_PER_FRAME: u8 = 154;
pub const DOTS_PER_FRAME: u32 = DOTS_PER_LINE * LINES_PER_FRAME as u32;
/// Dots of mode 2.
pub const OAM_SCAN_DOTS: u32 = 80;
/// Shortest mode 3.
pub const MODE3_MIN_DOTS: u32 = 172;
/// VRAM size: one 8 KiB bank on DMG, two on CGB.
pub const VRAM_SIZE: usize = 0x4000;
pub const OAM_SIZE: usize = 0xA0;

/// Classic green DMG shades, lightest first.
pub const DMG_GREEN: [u32; 4] = [0xE0F8D0, 0x88C070, 0x346856, 0x081820];
/// Neutral grey shades, lightest first.
pub const DMG_GREY: [u32; 4] = [0xFFFFFF, 0xAAAAAA, 0x555555, 0x000000];

/// LCDC (`$FF40`) bits.
pub mod lcdc {
    pub const ENABLE: u8 = 0x80;
    pub const WINDOW_MAP: u8 = 0x40;
    pub const WINDOW_ENABLE: u8 = 0x20;
    /// 1: tiles at `$8000` (unsigned); 0: `$9000` (signed).
    pub const TILE_DATA: u8 = 0x10;
    pub const BG_MAP: u8 = 0x08;
    pub const OBJ_SIZE: u8 = 0x04;
    pub const OBJ_ENABLE: u8 = 0x02;
    /// DMG: BG and window enable. CGB: BG / window master priority.
    pub const BG_ENABLE: u8 = 0x01;
}

/// STAT (`$FF41`) bits.
pub mod stat {
    pub const LYC_INT: u8 = 0x40;
    pub const MODE2_INT: u8 = 0x20;
    pub const MODE1_INT: u8 = 0x10;
    pub const MODE0_INT: u8 = 0x08;
    pub const LYC_EQUAL: u8 = 0x04;
}

/// PPU mode as reported in STAT bits 0-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    HBlank = 0,
    VBlank = 1,
    OamScan = 2,
    Drawing = 3,
}

/// A sprite pixel that won the sprite-vs-sprite priority.
#[derive(Debug, Clone, Copy)]
struct ObjPixel {
    color: u32,
    behind_bg: bool,
}

#[derive(Debug, Clone)]
pub struct Ppu {
    vram: Vec<u8>,
    vram_bank: u8,
    oam: [u8; OAM_SIZE],
    lcdc: u8,
    /// Writable STAT bits 3-6.
    stat: u8,
    scy: u8,
    scx: u8,
    ly: u8,
    lyc: u8,
    bgp: u8,
    obp0: u8,
    obp1: u8,
    wy: u8,
    wx: u8,
    bg_palette: [u8; 64],
    obj_palette: [u8; 64],
    bcps: u8,
    ocps: u8,
    /// OPRI bit 0: 1 = DMG-style sprite priority by X.
    opri: u8,
    cgb: bool,
    mode: Mode,
    /// Dot within the current line.
    dot: u32,
    mode3_dots: u32,
    stat_line: bool,
    window_line: u8,
    /// LY matched WY at some point this frame.
    wy_triggered: bool,
    /// Dots counted while the LCD is off, for blank frame pacing.
    off_dots: u32,
    frame: Vec<u32>,
    frame_ready: bool,
    frame_count: u64,
    dmg_shades: [u32; 4],
    /// Interrupt bits requested since the last [`Ppu::take_interrupts`].
    interrupts: u8,
    /// Mode 0 started since the last [`Ppu::take_hblank`].
    hblank: bool,
}

impl Ppu {
    /// A PPU in the post-boot state (LCD on, LCDC = `$91`, BGP = `$FC`).
    /// `cgb` selects CGB mode (VRAM bank 1, color palettes, CGB
    /// priorities).
    pub fn new(cgb: bool) -> Self {
        Ppu {
            vram: vec![0; VRAM_SIZE],
            vram_bank: 0,
            oam: [0; OAM_SIZE],
            lcdc: 0x91,
            stat: 0,
            scy: 0,
            scx: 0,
            ly: 0,
            lyc: 0,
            bgp: 0xFC,
            obp0: 0xFF,
            obp1: 0xFF,
            wy: 0,
            wx: 0,
            bg_palette: [0xFF; 64],
            obj_palette: [0xFF; 64],
            bcps: 0,
            ocps: 0,
            opri: 0,
            cgb,
            mode: Mode::OamScan,
            dot: 0,
            mode3_dots: MODE3_MIN_DOTS,
            stat_line: false,
            window_line: 0,
            wy_triggered: false,
            off_dots: 0,
            frame: vec![DMG_GREEN[0]; SCREEN_WIDTH * SCREEN_HEIGHT],
            frame_ready: false,
            frame_count: 0,
            dmg_shades: DMG_GREEN,
            interrupts: 0,
            hblank: false,
        }
    }

    pub fn is_cgb(&self) -> bool {
        self.cgb
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn ly(&self) -> u8 {
        self.ly
    }

    /// Dot within the current line (0-455).
    pub fn dot(&self) -> u32 {
        self.dot
    }

    pub fn lcd_on(&self) -> bool {
        self.lcdc & lcdc::ENABLE != 0
    }

    /// 160x144 colors, `0x00RRGGBB`, row-major.
    pub fn frame_buffer(&self) -> &[u32] {
        &self.frame
    }

    /// Frames completed (VBlank starts, or 70224 dots with the LCD off).
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Returns and clears the frame-ready flag, set when a frame
    /// completes.
    pub fn take_frame_ready(&mut self) -> bool {
        core::mem::take(&mut self.frame_ready)
    }

    /// Sets the four DMG shades, lightest first. Affects lines drawn
    /// from now on.
    pub fn set_dmg_shades(&mut self, shades: [u32; 4]) {
        self.dmg_shades = shades;
    }

    /// Returns and clears requested interrupt bits ([`interrupt`]).
    pub fn take_interrupts(&mut self) -> u8 {
        core::mem::take(&mut self.interrupts)
    }

    /// Returns and clears the "mode 0 started" flag (drives HBlank DMA).
    pub fn take_hblank(&mut self) -> bool {
        core::mem::take(&mut self.hblank)
    }

    pub fn oam(&self) -> &[u8; OAM_SIZE] {
        &self.oam
    }

    /// Both VRAM banks (bank 1 at offset `$2000`; unused on DMG).
    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    /// CGB background palette RAM (8 palettes x 4 colors x 2 bytes).
    pub fn bg_palette_ram(&self) -> &[u8; 64] {
        &self.bg_palette
    }

    /// CGB object palette RAM.
    pub fn obj_palette_ram(&self) -> &[u8; 64] {
        &self.obj_palette
    }

    // ---- CPU access ----

    fn vram_index(&self, addr: u16) -> usize {
        usize::from(self.vram_bank) * 0x2000 + usize::from(addr & 0x1FFF)
    }

    /// Reads `$8000-$9FFF` in the bank selected by VBK.
    pub fn read_vram(&self, addr: u16) -> u8 {
        self.vram[self.vram_index(addr)]
    }

    /// Writes `$8000-$9FFF` in the bank selected by VBK.
    pub fn write_vram(&mut self, addr: u16, value: u8) {
        let i = self.vram_index(addr);
        self.vram[i] = value;
    }

    /// Reads `$FE00-$FE9F` (low address byte, modulo the OAM size).
    pub fn read_oam(&self, addr: u16) -> u8 {
        self.oam[usize::from(addr & 0xFF) % OAM_SIZE]
    }

    pub fn write_oam(&mut self, addr: u16, value: u8) {
        self.oam[usize::from(addr & 0xFF) % OAM_SIZE] = value;
    }

    /// Reads a PPU register (`$FF40-$FF4B`, `$FF4F`, `$FF68-$FF6C`).
    pub fn read_register(&self, addr: u16) -> u8 {
        match addr {
            0xFF40 => self.lcdc,
            0xFF41 => {
                let mode = if self.lcd_on() { self.mode as u8 } else { 0 };
                let lyc = if self.ly == self.lyc {
                    stat::LYC_EQUAL
                } else {
                    0
                };
                0x80 | self.stat | lyc | mode
            }
            0xFF42 => self.scy,
            0xFF43 => self.scx,
            0xFF44 => self.ly,
            0xFF45 => self.lyc,
            0xFF47 => self.bgp,
            0xFF48 => self.obp0,
            0xFF49 => self.obp1,
            0xFF4A => self.wy,
            0xFF4B => self.wx,
            0xFF4F if self.cgb => 0xFE | self.vram_bank,
            0xFF68 if self.cgb => 0x40 | self.bcps,
            0xFF69 if self.cgb => self.bg_palette[usize::from(self.bcps & 0x3F)],
            0xFF6A if self.cgb => 0x40 | self.ocps,
            0xFF6B if self.cgb => self.obj_palette[usize::from(self.ocps & 0x3F)],
            0xFF6C if self.cgb => 0xFE | self.opri,
            _ => 0xFF,
        }
    }

    /// Writes a PPU register. `$FF46` (OAM DMA) belongs to the bus.
    pub fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF40 => self.write_lcdc(value),
            0xFF41 => self.stat = value & 0x78,
            0xFF42 => self.scy = value,
            0xFF43 => self.scx = value,
            0xFF44 => {}
            0xFF45 => self.lyc = value,
            0xFF47 => self.bgp = value,
            0xFF48 => self.obp0 = value,
            0xFF49 => self.obp1 = value,
            0xFF4A => self.wy = value,
            0xFF4B => self.wx = value,
            0xFF4F if self.cgb => self.vram_bank = value & 0x01,
            0xFF68 if self.cgb => self.bcps = value & 0xBF,
            0xFF69 if self.cgb => {
                self.bg_palette[usize::from(self.bcps & 0x3F)] = value;
                self.bcps = auto_increment(self.bcps);
            }
            0xFF6A if self.cgb => self.ocps = value & 0xBF,
            0xFF6B if self.cgb => {
                self.obj_palette[usize::from(self.ocps & 0x3F)] = value;
                self.ocps = auto_increment(self.ocps);
            }
            0xFF6C if self.cgb => self.opri = value & 0x01,
            _ => {}
        }
        self.update_stat_line();
    }

    fn write_lcdc(&mut self, value: u8) {
        let was_on = self.lcd_on();
        self.lcdc = value;
        if was_on && !self.lcd_on() {
            // LY resets and the screen goes blank (lightest color).
            self.ly = 0;
            self.dot = 0;
            self.mode = Mode::HBlank;
            self.off_dots = 0;
            let blank = self.blank_color();
            self.frame.fill(blank);
        } else if !was_on && self.lcd_on() {
            self.ly = 0;
            self.dot = 0;
            self.mode = Mode::OamScan;
            self.window_line = 0;
            self.wy_triggered = false;
        }
    }

    fn blank_color(&self) -> u32 {
        if self.cgb {
            0xFFFFFF
        } else {
            self.dmg_shades[0]
        }
    }

    // ---- Timing ----

    /// Advances `dots` PPU dots (4.194304 MHz, not doubled in CGB double
    /// speed).
    pub fn tick(&mut self, dots: u32) {
        for _ in 0..dots {
            self.step_dot();
        }
    }

    fn step_dot(&mut self) {
        if !self.lcd_on() {
            self.off_dots += 1;
            if self.off_dots >= DOTS_PER_FRAME {
                self.off_dots = 0;
                self.frame_ready = true;
                self.frame_count += 1;
            }
            return;
        }
        self.dot += 1;
        if self.dot == DOTS_PER_LINE {
            self.dot = 0;
            self.next_line();
        } else if self.ly < SCREEN_HEIGHT as u8 {
            if self.dot == OAM_SCAN_DOTS {
                self.mode = Mode::Drawing;
                self.render_line();
            } else if self.mode == Mode::Drawing && self.dot == OAM_SCAN_DOTS + self.mode3_dots {
                self.mode = Mode::HBlank;
                self.hblank = true;
            }
        }
        self.update_stat_line();
    }

    fn next_line(&mut self) {
        self.ly += 1;
        if self.ly == SCREEN_HEIGHT as u8 {
            self.mode = Mode::VBlank;
            self.interrupts |= interrupt::VBLANK;
            self.frame_ready = true;
            self.frame_count += 1;
        } else if self.ly == LINES_PER_FRAME {
            self.ly = 0;
            self.mode = Mode::OamScan;
            self.window_line = 0;
            self.wy_triggered = false;
        } else if self.ly < SCREEN_HEIGHT as u8 {
            self.mode = Mode::OamScan;
        }
    }

    fn update_stat_line(&mut self) {
        let line = self.lcd_on()
            && ((self.stat & stat::LYC_INT != 0 && self.ly == self.lyc)
                || match self.mode {
                    Mode::HBlank => self.stat & stat::MODE0_INT != 0,
                    Mode::VBlank => {
                        self.stat & stat::MODE1_INT != 0
                            || (self.stat & stat::MODE2_INT != 0
                                && self.ly == SCREEN_HEIGHT as u8
                                && self.dot == 0)
                    }
                    Mode::OamScan => self.stat & stat::MODE2_INT != 0,
                    Mode::Drawing => false,
                });
        if line && !self.stat_line {
            self.interrupts |= interrupt::STAT;
        }
        self.stat_line = line;
    }

    // ---- Rendering ----

    fn dmg_color(&self, palette: u8, index: u8) -> u32 {
        self.dmg_shades[usize::from((palette >> (index * 2)) & 0x03)]
    }

    /// Tile row bytes (low, high) for `tile_addr` (offset into a VRAM
    /// bank) in `bank`.
    fn tile_row(&self, bank: usize, tile_addr: usize, row: usize) -> (u8, u8) {
        let i = bank * 0x2000 + ((tile_addr + row * 2) & 0x1FFF);
        (self.vram[i], self.vram[(i + 1) & (VRAM_SIZE - 1)])
    }

    /// Up to 10 OAM indices on line `ly`, in OAM order.
    fn scan_oam(&self, height: i16) -> ([u8; 10], usize) {
        let mut found = [0u8; 10];
        let mut count = 0;
        let ly = i16::from(self.ly);
        for i in 0..40 {
            let y = i16::from(self.oam[i * 4]) - 16;
            if ly >= y && ly < y + height {
                found[count] = i as u8;
                count += 1;
                if count == 10 {
                    break;
                }
            }
        }
        (found, count)
    }

    fn render_line(&mut self) {
        let ly = usize::from(self.ly);
        let mut bg_index = [0u8; SCREEN_WIDTH];
        let mut bg_priority = [false; SCREEN_WIDTH];
        let mut row = [0u32; SCREEN_WIDTH];

        if self.ly == self.wy {
            self.wy_triggered = true;
        }
        let bg_on = self.cgb || self.lcdc & lcdc::BG_ENABLE != 0;
        let window_on =
            bg_on && self.lcdc & lcdc::WINDOW_ENABLE != 0 && self.wy_triggered && self.wx <= 166;
        let mut window_drawn = false;
        let bg_map = if self.lcdc & lcdc::BG_MAP != 0 {
            0x1C00
        } else {
            0x1800
        };
        let win_map = if self.lcdc & lcdc::WINDOW_MAP != 0 {
            0x1C00
        } else {
            0x1800
        };

        for x in 0..SCREEN_WIDTH {
            if !bg_on {
                row[x] = self.dmg_shades[0];
                continue;
            }
            let (map, px, py) = if window_on && x + 7 >= usize::from(self.wx) {
                window_drawn = true;
                (
                    win_map,
                    x + 7 - usize::from(self.wx),
                    usize::from(self.window_line),
                )
            } else {
                (
                    bg_map,
                    (x + usize::from(self.scx)) & 0xFF,
                    (ly + usize::from(self.scy)) & 0xFF,
                )
            };
            let map_addr = map + (py / 8) * 32 + px / 8;
            let tile = self.vram[map_addr];
            let attr = if self.cgb {
                self.vram[0x2000 + map_addr]
            } else {
                0
            };
            let tile_addr = if self.lcdc & lcdc::TILE_DATA != 0 {
                usize::from(tile) * 16
            } else {
                (0x1000 + i32::from(tile as i8) * 16) as usize
            };
            let mut line = py % 8;
            if attr & 0x40 != 0 {
                line = 7 - line;
            }
            let (lo, hi) = self.tile_row(usize::from(attr >> 3 & 1), tile_addr, line);
            let mut bit = px % 8;
            if attr & 0x20 != 0 {
                bit = 7 - bit;
            }
            let shift = 7 - bit;
            let index = ((hi >> shift) & 1) << 1 | ((lo >> shift) & 1);
            bg_index[x] = index;
            bg_priority[x] = attr & 0x80 != 0;
            row[x] = if self.cgb {
                cgb_color(&self.bg_palette, attr & 0x07, index)
            } else {
                self.dmg_color(self.bgp, index)
            };
        }
        if window_drawn {
            self.window_line = self.window_line.wrapping_add(1);
        }

        let height: i16 = if self.lcdc & lcdc::OBJ_SIZE != 0 {
            16
        } else {
            8
        };
        let (mut sprites, count) = self.scan_oam(height);
        self.mode3_dots = MODE3_MIN_DOTS + u32::from(self.scx & 7) + 6 * count as u32;

        if self.lcdc & lcdc::OBJ_ENABLE != 0 && count > 0 {
            let by_x = !self.cgb || self.opri & 1 != 0;
            if by_x {
                // Stable insertion sort by X; ties keep OAM order.
                for i in 1..count {
                    let mut j = i;
                    while j > 0
                        && self.oam[usize::from(sprites[j - 1]) * 4 + 1]
                            > self.oam[usize::from(sprites[j]) * 4 + 1]
                    {
                        sprites.swap(j - 1, j);
                        j -= 1;
                    }
                }
            }
            let mut obj: [Option<ObjPixel>; SCREEN_WIDTH] = [None; SCREEN_WIDTH];
            // Lowest priority first, so higher priority opaque pixels
            // overwrite: the first opaque sprite in priority order wins.
            for &index in sprites[..count].iter().rev() {
                self.draw_sprite(usize::from(index), height, &mut obj);
            }
            let master = !self.cgb || self.lcdc & lcdc::BG_ENABLE != 0;
            for x in 0..SCREEN_WIDTH {
                if let Some(p) = obj[x] {
                    let bg_wins =
                        master && bg_index[x] != 0 && (p.behind_bg || (self.cgb && bg_priority[x]));
                    if !bg_wins {
                        row[x] = p.color;
                    }
                }
            }
        }

        self.frame[ly * SCREEN_WIDTH..(ly + 1) * SCREEN_WIDTH].copy_from_slice(&row);
    }

    fn draw_sprite(&self, index: usize, height: i16, obj: &mut [Option<ObjPixel>; SCREEN_WIDTH]) {
        let y = i16::from(self.oam[index * 4]) - 16;
        let x0 = i16::from(self.oam[index * 4 + 1]) - 8;
        let mut tile = self.oam[index * 4 + 2];
        let attr = self.oam[index * 4 + 3];
        if height == 16 {
            tile &= 0xFE;
        }
        let mut line = (i16::from(self.ly) - y) as usize;
        if attr & 0x40 != 0 {
            line = height as usize - 1 - line;
        }
        let bank = if self.cgb {
            usize::from(attr >> 3 & 1)
        } else {
            0
        };
        let (lo, hi) = self.tile_row(bank, usize::from(tile) * 16, line);
        for col in 0..8i16 {
            let x = x0 + col;
            if !(0..SCREEN_WIDTH as i16).contains(&x) {
                continue;
            }
            let bit = if attr & 0x20 != 0 { col } else { 7 - col };
            let color_index = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
            if color_index == 0 {
                continue;
            }
            let color = if self.cgb {
                cgb_color(&self.obj_palette, attr & 0x07, color_index)
            } else {
                let palette = if attr & 0x10 != 0 {
                    self.obp1
                } else {
                    self.obp0
                };
                self.dmg_color(palette, color_index)
            };
            obj[x as usize] = Some(ObjPixel {
                color,
                behind_bg: attr & 0x80 != 0,
            });
        }
    }
}

/// Next BCPS / OCPS value after a data write: bits 0-5 count up when
/// bit 7 (auto-increment) is set, wrapping within the 64 bytes.
fn auto_increment(spec: u8) -> u8 {
    if spec & 0x80 != 0 {
        0x80 | (spec.wrapping_add(1) & 0x3F)
    } else {
        spec
    }
}

/// Color `index` of CGB palette `palette` in palette RAM `ram`, as
/// `0x00RRGGBB`.
fn cgb_color(ram: &[u8; 64], palette: u8, index: u8) -> u32 {
    let i = usize::from(palette) * 8 + usize::from(index) * 2;
    rgb555_to_rgb888(u16::from(ram[i]) | u16::from(ram[i + 1]) << 8)
}

/// Expands a little-endian RGB555 color (red in bits 0-4) to
/// `0x00RRGGBB` by bit replication, so 31 maps to 255.
pub fn rgb555_to_rgb888(color: u16) -> u32 {
    let expand = |c: u16| -> u32 {
        let c = u32::from(c & 0x1F);
        (c << 3) | (c >> 2)
    };
    expand(color) << 16 | expand(color >> 5) << 8 | expand(color >> 10)
}
