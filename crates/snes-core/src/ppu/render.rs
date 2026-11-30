//! Scanline renderer: background layers (modes 0-7, offset-per-tile,
//! mosaic), sprites, windows, main/sub screen priority and color math.
//!
//! Each line is drawn in three passes: every enabled layer into its own
//! line buffer of [`Px`] (color, priority, flags), then for every pixel
//! the front-most opaque layer of the main and the sub screen is picked
//! by the mode's priority table, then color math and brightness give the
//! output color. Hi-res lines (modes 5 and 6, pseudo hi-res) come out
//! 512 pixels wide, sub screen on even and main screen on odd pixels;
//! in modes 5 and 6 the BGs are fetched at 512 pixels (even ones go to
//! the sub screen) and, with interlace, at `2 * V + field` lines. OBJ
//! interlace (`SETINI` bit 1) draws every other sprite row per field.
//!
//! Known simplifications: the 34-tile limit drops tiles of the lowest-numbered sprites in range
//! (the hardware fetch order is the reverse list order, but the exact
//! dropped tiles are not verified against hardware); mid-line register
//! changes are not visible (one render per line at HBlank).

use super::{Ppu, SCREEN_WIDTH, bgr555_to_rgb};

/// Pixel is opaque.
const OPAQUE: u8 = 1;
/// Sprite palette 0-3: never takes part in color math.
const NO_MATH: u8 = 2;

/// One layer pixel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Px {
    pub color: u16,
    pub prio: u8,
    pub flags: u8,
}

const BG_LINE: usize = 512;

/// Per-line scratch buffers.
#[derive(Debug, Clone)]
pub(crate) struct LineBuffers {
    pub bg: [[Px; BG_LINE]; 4],
    pub obj: [Px; SCREEN_WIDTH],
    /// Per pixel, bit `n` set when layer `n` (BG1-4, OBJ, color) is
    /// inside its combined window.
    pub window: [u8; SCREEN_WIDTH],
    /// The finished line: 256 pixels, or 512 when hi-res.
    pub out: [u32; BG_LINE],
}

impl LineBuffers {
    pub fn new() -> Self {
        LineBuffers {
            bg: [[Px::default(); BG_LINE]; 4],
            obj: [Px::default(); SCREEN_WIDTH],
            window: [0; SCREEN_WIDTH],
            out: [0; BG_LINE],
        }
    }
}

/// OBJ sizes (width, height) for `OBSEL` bits 5-7, small and large.
const OBJ_SIZES: [[(u8, u8); 2]; 8] = [
    [(8, 8), (16, 16)],
    [(8, 8), (32, 32)],
    [(8, 8), (64, 64)],
    [(16, 16), (32, 32)],
    [(16, 16), (64, 64)],
    [(32, 32), (64, 64)],
    [(16, 32), (32, 64)],
    [(16, 32), (32, 32)],
];

/// Layer index of the sprites in priority tables and window bits.
const OBJ: u8 = 4;
/// Window bit of the color window.
const COLOR: u8 = 5;

/// Front-to-back (layer, priority) order per mode (fullsnes "SNES PPU
/// BG Priority").
fn priority_order(mode: u8, bg3_high: bool) -> &'static [(u8, u8)] {
    match mode {
        0 => &[
            (4, 3),
            (0, 1),
            (1, 1),
            (4, 2),
            (0, 0),
            (1, 0),
            (4, 1),
            (2, 1),
            (3, 1),
            (4, 0),
            (2, 0),
            (3, 0),
        ],
        1 if bg3_high => &[
            (2, 1),
            (4, 3),
            (0, 1),
            (1, 1),
            (4, 2),
            (0, 0),
            (1, 0),
            (4, 1),
            (4, 0),
            (2, 0),
        ],
        1 => &[
            (4, 3),
            (0, 1),
            (1, 1),
            (4, 2),
            (0, 0),
            (1, 0),
            (4, 1),
            (2, 1),
            (4, 0),
            (2, 0),
        ],
        2..=5 => &[
            (4, 3),
            (0, 1),
            (4, 2),
            (1, 1),
            (4, 1),
            (0, 0),
            (4, 0),
            (1, 0),
        ],
        6 => &[(4, 3), (0, 1), (4, 2), (4, 1), (0, 0), (4, 0)],
        _ => &[(4, 3), (4, 2), (1, 1), (4, 1), (0, 0), (4, 0), (1, 0)],
    }
}

/// Bits per pixel of BG `l` in `mode` (0 = layer absent; mode 7 is
/// handled separately).
fn bg_depth(mode: u8, l: usize) -> u8 {
    const DEPTH: [[u8; 4]; 7] = [
        [2, 2, 2, 2],
        [4, 4, 2, 0],
        [4, 4, 0, 0],
        [8, 4, 0, 0],
        [8, 2, 0, 0],
        [4, 2, 0, 0],
        [4, 0, 0, 0],
    ];
    DEPTH.get(usize::from(mode)).map_or(0, |d| d[l])
}

/// Direct color: 8-bit `BBGGGRRR` index plus the 3 palette bits.
fn direct_color(c: u8, pal: u8) -> u16 {
    let c = u16::from(c);
    let p = u16::from(pal);
    let r = ((c & 7) << 2) | ((p & 1) << 1);
    let g = (((c >> 3) & 7) << 2) | (p & 2);
    let b = (((c >> 6) & 3) << 3) | (p & 4);
    r | (g << 5) | (b << 10)
}

/// Adds or subtracts two BGR555 colors per channel, optionally halving.
pub(crate) fn blend(a: u16, b: u16, subtract: bool, half: bool) -> u16 {
    let mut out = 0;
    for shift in [0, 5, 10] {
        let x = i32::from((a >> shift) & 0x1F);
        let y = i32::from((b >> shift) & 0x1F);
        let v = if subtract {
            let d = (x - y).max(0);
            if half { d >> 1 } else { d }
        } else if half {
            (x + y) >> 1
        } else {
            (x + y).min(31)
        };
        out |= (v as u16) << shift;
    }
    out
}

impl Ppu {
    /// BG modes 5 and 6: BGs are fetched at 512 pixels per line.
    fn bg_hires(&self) -> bool {
        matches!(self.bgmode & 7, 5 | 6)
    }

    /// Renders display line `v` into `lines.out`; returns true when the
    /// line is hi-res (512 pixels).
    pub(super) fn render_scanline(&mut self, v: u16) -> bool {
        if self.force_blank() {
            self.lines.out[..SCREEN_WIDTH].fill(0);
            return false;
        }
        let mode = self.bgmode & 7;
        let hires = self.bg_hires();
        let width = if hires { 512 } else { 256 };
        let used = self.tm | self.ts;
        for l in 0..4 {
            self.lines.bg[l] = [Px::default(); BG_LINE];
            if used & (1 << l) == 0 {
                continue;
            }
            if mode == 7 {
                if l == 0 {
                    self.render_mode7(v, false);
                } else if l == 1 && self.setini & 0x40 != 0 {
                    self.render_mode7(v, true);
                }
                continue;
            }
            let bpp = bg_depth(mode, l);
            if bpp != 0 {
                self.render_bg(l, bpp, v, width, hires);
            }
        }
        self.lines.obj = [Px::default(); SCREEN_WIDTH];
        if used & 0x10 != 0 {
            self.render_obj(v);
        }
        self.compute_windows();
        let out_hires = hires || self.setini & 0x08 != 0;
        self.compose(hires, out_hires);
        out_hires
    }

    /// Tilemap entry of BG `l` at tile coordinates `(tx, ty)` (in tiles
    /// of the layer's tile size).
    fn map_entry(&self, l: usize, tx: u16, ty: u16) -> u16 {
        let sc = self.bg_sc[l];
        let base = u16::from(sc & 0xFC) << 8;
        let mut addr = base + (ty & 31) * 32 + (tx & 31);
        if sc & 1 != 0 && tx & 32 != 0 {
            addr += 0x400;
        }
        if sc & 2 != 0 && ty & 32 != 0 {
            addr += if sc & 1 != 0 { 0x800 } else { 0x400 };
        }
        self.vram[usize::from(addr & 0x7FFF)]
    }

    /// Color index of pixel `(fx, fy)` (0-7) of tile `tile`.
    fn tile_pixel(&self, char_base: u16, tile: u16, bpp: u8, fx: u16, fy: u16) -> u8 {
        let words = u16::from(bpp) * 4;
        let addr = char_base
            .wrapping_add(tile.wrapping_mul(words))
            .wrapping_add(fy);
        let mut c = 0u8;
        for p in 0..u16::from(bpp / 2) {
            let w = self.vram[usize::from(addr.wrapping_add(p * 8) & 0x7FFF)];
            c |= (((w >> (7 - fx)) & 1) as u8) << (2 * p);
            c |= (((w >> (15 - fx)) & 1) as u8) << (2 * p + 1);
        }
        c
    }

    fn render_bg(&mut self, l: usize, bpp: u8, v: u16, width: usize, hires: bool) {
        let mode = self.bgmode & 7;
        let sc = self.bg_sc[l];
        let char_base = u16::from((self.bg_nba[l >> 1] >> (4 * (l & 1))) & 0x0F) << 12;
        let big = self.bgmode & (0x10 << l) != 0;
        let tw: u16 = if big || hires { 16 } else { 8 };
        let th: u16 = if big { 16 } else { 8 };
        let map_w = 32 * tw * if sc & 1 != 0 { 2 } else { 1 };
        let map_h = 32 * th * if sc & 2 != 0 { 2 } else { 1 };
        let mosaic = if self.mosaic & (1 << l) != 0 {
            u16::from(self.mosaic >> 4) + 1
        } else {
            1
        };
        let mosaic_v = (v.max(1) - 1) % mosaic;
        // Interlaced modes 5/6 fetch line `2V + field` (the field bit is
        // dropped under mosaic, bsnes `fetchNameTable`).
        let y = if hires && self.interlace() {
            (v << 1 | u16::from(self.field && mosaic == 1)) - (mosaic_v << 1)
        } else {
            v - mosaic_v
        };
        let opt = matches!(mode, 2 | 4 | 6) && l < 2;
        let scale = if hires { 2 } else { 1 };
        for x in 0..width {
            let x = x as u16;
            let mx = if mosaic > 1 {
                x - x % (mosaic * scale)
            } else {
                x
            };
            let mut hofs = self.bg_hofs[l];
            let mut vofs = self.bg_vofs[l];
            if opt {
                (hofs, vofs) = self.offset_per_tile(l, mx / scale, hofs, vofs);
            }
            let px = (mx + hofs * scale) & (map_w - 1);
            let py = (y + vofs) & (map_h - 1);
            let entry = self.map_entry(l, px / tw, py / th);
            let mut fx = px % tw;
            let mut fy = py % th;
            if entry & 0x4000 != 0 {
                fx = tw - 1 - fx;
            }
            if entry & 0x8000 != 0 {
                fy = th - 1 - fy;
            }
            let tile = (entry & 0x3FF) + (fx >> 3) + (fy >> 3) * 16;
            let c = self.tile_pixel(char_base, tile, bpp, fx & 7, fy & 7);
            if c == 0 {
                continue;
            }
            let pal = ((entry >> 10) & 7) as u8;
            let color = match bpp {
                2 if mode == 0 => self.cgram[usize::from(l as u8 * 32 + pal * 4 + c)],
                2 => self.cgram[usize::from(pal * 4 + c)],
                4 => self.cgram[usize::from(pal * 16 + c)],
                _ if self.cgwsel & 1 != 0 => direct_color(c, pal),
                _ => self.cgram[usize::from(c)],
            };
            self.lines.bg[l][usize::from(x)] = Px {
                color,
                prio: ((entry >> 13) & 1) as u8,
                flags: OPAQUE,
            };
        }
    }

    /// Offset-per-tile (modes 2, 4, 6): BG3's tilemap row at `BG3VOFS`
    /// (and the next row for V offsets outside mode 4) replaces the
    /// scroll of each 8-pixel column but the first. Returns (hofs, vofs).
    fn offset_per_tile(&self, l: usize, x: u16, hofs: u16, vofs: u16) -> (u16, u16) {
        let col = (x + (hofs & 7)) >> 3;
        if col == 0 {
            return (hofs, vofs);
        }
        let ox = (((col - 1) << 3) + (self.bg_hofs[2] & !7)) >> 3;
        let oy = self.bg_vofs[2] >> 3;
        let bit = 0x2000 << l;
        let hval = self.map_entry(2, ox, oy);
        let (mut h, mut v) = (hofs, vofs);
        if self.bgmode & 7 == 4 {
            if hval & bit != 0 {
                if hval & 0x8000 != 0 {
                    v = hval & 0x3FF;
                } else {
                    h = (hval & 0x3F8) | (hofs & 7);
                }
            }
        } else {
            let vval = self.map_entry(2, ox, oy + 1);
            if hval & bit != 0 {
                h = (hval & 0x3F8) | (hofs & 7);
            }
            if vval & bit != 0 {
                v = vval & 0x3FF;
            }
        }
        (h, v)
    }

    /// Mode 7 BG1 (or BG2 with `EXTBG`: 7-bit color, bit 7 priority).
    fn render_mode7(&mut self, v: u16, extbg: bool) {
        let [a, b, c, d] = self.m7.map(i32::from);
        let [cx, cy] = self.m7_center.map(i32::from);
        let [hofs, vofs] = self.m7_ofs.map(i32::from);
        let clip = |n: i32| {
            if n & 0x2000 != 0 {
                n | !0x3FF
            } else {
                n & 0x3FF
            }
        };
        let mosaic = if self.mosaic & 1 != 0 {
            u16::from(self.mosaic >> 4) + 1
        } else {
            1
        };
        let v = v - (v.max(1) - 1) % mosaic;
        let mut y = i32::from(v & 0xFF);
        if self.m7sel & 2 != 0 {
            y = 255 - y;
        }
        let hoff = clip(hofs - cx);
        let voff = clip(vofs - cy);
        let origin_x = ((a * hoff) & !63) + ((b * voff) & !63) + ((b * y) & !63) + (cx << 8);
        let origin_y = ((c * hoff) & !63) + ((d * voff) & !63) + ((d * y) & !63) + (cy << 8);
        let layer = usize::from(extbg);
        for x in 0..256i32 {
            let mx = x - x % i32::from(mosaic);
            let sx = if self.m7sel & 1 != 0 { 255 - mx } else { mx };
            let tx = (origin_x + a * sx) >> 8;
            let ty = (origin_y + c * sx) >> 8;
            let outside = (tx | ty) & !0x3FF != 0;
            let tile = match self.m7sel >> 6 {
                2 if outside => continue,
                3 if outside => 0,
                _ => {
                    let m = ((ty >> 3) & 127) * 128 + ((tx >> 3) & 127);
                    self.vram[m as usize] & 0xFF
                }
            };
            let addr = usize::from(tile) * 64 + ((ty & 7) * 8 + (tx & 7)) as usize;
            let pix = (self.vram[addr & 0x7FFF] >> 8) as u8;
            let px = if extbg {
                if pix & 0x7F == 0 {
                    continue;
                }
                Px {
                    color: self.cgram[usize::from(pix & 0x7F)],
                    prio: pix >> 7,
                    flags: OPAQUE,
                }
            } else {
                if pix == 0 {
                    continue;
                }
                let color = if self.cgwsel & 1 != 0 {
                    direct_color(pix, 0)
                } else {
                    self.cgram[usize::from(pix)]
                };
                Px {
                    color,
                    prio: 0,
                    flags: OPAQUE,
                }
            };
            self.lines.bg[layer][x as usize] = px;
        }
    }

    /// Sprites on line `v`: range evaluation (32 sprites), tile fetch
    /// (34 8-pixel slivers), lower OAM index (after rotation) in front.
    fn render_obj(&mut self, v: u16) {
        let sizes = OBJ_SIZES[usize::from(self.obsel >> 5)];
        let base = u16::from(self.obsel & 7) << 13;
        let gap = (u16::from((self.obsel >> 3) & 3) + 1) << 12;
        let first = if self.oam_base & 0x8000 != 0 {
            usize::from((self.oam_base >> 1) & 0x7F)
        } else {
            0
        };
        // OBJ interlace: sprites are half as tall on screen, each field
        // shows every other row.
        let interlace = self.setini & 0x02 != 0;
        let mut list = [0usize; 32];
        let mut n = 0;
        for k in 0..128 {
            let i = (first + k) & 127;
            let (x, y, _, _, (w, h)) = self.sprite(i, &sizes);
            let dy = (v as u8).wrapping_sub(y);
            if dy >= h >> u8::from(interlace) || x <= -i16::from(w) || x >= 256 {
                continue;
            }
            if n == 32 {
                self.range_over = true;
                break;
            }
            list[n] = i;
            n += 1;
        }
        let mut tiles = 0;
        'sprites: for &i in list[..n].iter().rev() {
            let (x, y, tile, attr, (w, h)) = self.sprite(i, &sizes);
            let mut dy = (v as u8).wrapping_sub(y);
            if interlace {
                dy = dy << 1 | u8::from(self.field);
            }
            let row = if attr & 0x80 != 0 { h - 1 - dy } else { dy };
            let pal = (attr >> 1) & 7;
            let prio = (attr >> 4) & 3;
            let flags = if pal < 4 { OPAQUE | NO_MATH } else { OPAQUE };
            let hflip = attr & 0x40 != 0;
            let table = if attr & 1 != 0 {
                base.wrapping_add(gap)
            } else {
                base
            };
            let cols = w / 8;
            for col in 0..cols {
                let tx = x + i16::from(col) * 8;
                if tx <= -8 || tx >= 256 {
                    continue;
                }
                if tiles == 34 {
                    self.time_over = true;
                    break 'sprites;
                }
                tiles += 1;
                let c = if hflip { cols - 1 - col } else { col };
                let t = ((((tile >> 4) + (row >> 3)) & 0xF) << 4) | (((tile & 0xF) + c) & 0xF);
                for p in 0..8u16 {
                    let sx = tx + p as i16;
                    if !(0..256).contains(&sx) {
                        continue;
                    }
                    let fx = if hflip { 7 - p } else { p };
                    let ci = self.tile_pixel(table, u16::from(t), 4, fx, u16::from(row & 7));
                    if ci != 0 {
                        self.lines.obj[sx as usize] = Px {
                            color: self.cgram[usize::from(128 + pal * 16 + ci)],
                            prio,
                            flags,
                        };
                    }
                }
            }
        }
    }

    /// Sprite `i`: (x, y, tile, attributes, (width, height)).
    fn sprite(&self, i: usize, sizes: &[(u8, u8); 2]) -> (i16, u8, u8, u8, (u8, u8)) {
        let o = &self.oam[i * 4..i * 4 + 4];
        let hi = self.oam[0x200 + i / 4] >> ((i % 4) * 2);
        let mut x = i16::from(o[0]) | (i16::from(hi & 1) << 8);
        if x >= 256 {
            x -= 512;
        }
        (x, o[1], o[2], o[3], sizes[usize::from((hi >> 1) & 1)])
    }

    /// Whether `x` is inside the combined window for selector nibble
    /// `sel` and logic `logic`.
    fn window(&self, sel: u8, logic: u8, x: u8) -> bool {
        let w1 = (self.wh[0] <= x && x <= self.wh[1]) ^ (sel & 1 != 0);
        let w2 = (self.wh[2] <= x && x <= self.wh[3]) ^ (sel & 4 != 0);
        match (sel & 2 != 0, sel & 8 != 0) {
            (false, false) => false,
            (true, false) => w1,
            (false, true) => w2,
            (true, true) => match logic & 3 {
                0 => w1 || w2,
                1 => w1 && w2,
                2 => w1 ^ w2,
                _ => w1 == w2,
            },
        }
    }

    fn compute_windows(&mut self) {
        for x in 0..SCREEN_WIDTH {
            let mut bits = 0;
            for l in 0..6u8 {
                let sel = self.wsel[usize::from(l / 2)] >> (4 * (l & 1));
                let logic = if l < 4 {
                    self.wbglog >> (2 * l)
                } else {
                    self.wobjlog >> (2 * (l - 4))
                };
                if self.window(sel & 0xF, logic, x as u8) {
                    bits |= 1 << l;
                }
            }
            self.lines.window[x] = bits;
        }
    }

    /// Front-most visible layer pixel at screen pixel `lx` (BG buffer
    /// index `x`) for a screen with layer enable `enable` and window mask
    /// enable `wmask`.
    fn pick(&self, x: usize, lx: usize, enable: u8, wmask: u8) -> Option<(u8, Px)> {
        let win = self.lines.window[lx] & wmask;
        let order = priority_order(self.bgmode & 7, self.bgmode & 0x08 != 0);
        for &(l, p) in order {
            if enable & (1 << l) == 0 || win & (1 << l) != 0 {
                continue;
            }
            let px = if l == OBJ {
                self.lines.obj[lx]
            } else {
                self.lines.bg[usize::from(l)][x]
            };
            if px.flags & OPAQUE != 0 && px.prio == p {
                return Some((l, px));
            }
        }
        None
    }

    /// Picks, blends and stores every pixel of the line in `lines.out`.
    /// `bg_hires`: BG buffers hold 512 pixels (even ones for the sub
    /// screen); `out_hires`: emit 512 pixels, sub screen then main.
    fn compose(&mut self, bg_hires: bool, out_hires: bool) {
        let backdrop = Px {
            color: self.cgram[0],
            prio: 0,
            flags: 0,
        };
        for lx in 0..SCREEN_WIDTH {
            let (main_x, sub_x) = if bg_hires {
                (2 * lx + 1, 2 * lx)
            } else {
                (lx, lx)
            };
            let (ml, mp) = self
                .pick(main_x, lx, self.tm, self.tmw)
                .unwrap_or((COLOR, backdrop));
            let in_cw = self.lines.window[lx] & (1 << COLOR) != 0;
            let black = match (self.cgwsel >> 6) & 3 {
                0 => false,
                1 => !in_cw,
                2 => in_cw,
                _ => true,
            };
            let region = match (self.cgwsel >> 4) & 3 {
                0 => true,
                1 => in_cw,
                2 => !in_cw,
                _ => false,
            };
            let math = region && self.cgadsub & (1 << ml) != 0 && mp.flags & NO_MATH == 0;
            let use_sub = self.cgwsel & 2 != 0;
            let subtract = self.cgadsub & 0x80 != 0;
            // Sub screen pixel, `None` for its backdrop; only looked up
            // when something uses it.
            let sub = if out_hires || (math && use_sub) {
                self.pick(sub_x, lx, self.ts, self.tsw)
            } else {
                None
            };
            let mut c = if black { 0 } else { mp.color };
            let mut half = false;
            if math {
                let (addend, sub_backdrop) = if use_sub {
                    match sub {
                        Some((_, sp)) => (sp.color, false),
                        None => (self.fixed_color, true),
                    }
                } else {
                    (self.fixed_color, false)
                };
                half = self.cgadsub & 0x40 != 0 && !black && !sub_backdrop;
                c = blend(c, addend, subtract, half);
            }
            if out_hires {
                // The sub screen half: its own pixel (backdrop color 0)
                // with the same math, the main pixel as the addend
                // (bsnes `Screen::below`).
                let sc = if black {
                    0
                } else {
                    sub.map_or(self.cgram[0], |(_, sp)| sp.color)
                };
                let sc = if math {
                    let addend = if use_sub { mp.color } else { self.fixed_color };
                    blend(sc, addend, subtract, half)
                } else {
                    sc
                };
                self.lines.out[2 * lx] = self.apply_brightness(bgr555_to_rgb(sc));
                self.lines.out[2 * lx + 1] = self.apply_brightness(bgr555_to_rgb(c));
            } else {
                self.lines.out[lx] = self.apply_brightness(bgr555_to_rgb(c));
            }
        }
    }
}

#[cfg(test)]
mod tests;
