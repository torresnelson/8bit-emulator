//! Scanline renderer: BG layers, OBJ line buffer, windows and the
//! final compositor with color special effects.

use crate::{Ppu, SCREEN_WIDTH, idx};

const W: usize = SCREEN_WIDTH;
/// Marks an opaque pixel in the layer line buffers (BGR555 uses 15 bits).
const OPAQUE: u16 = 0x8000;
/// BG tile data and maps live in the first 64 KiB in modes 0-2.
const BG_VRAM_TILED: usize = 0x10000;
/// OBJ tiles start here in VRAM (32 KiB, wrapping).
const OBJ_VRAM: usize = 0x10000;
/// Layer numbers used by `BLDCNT` and the window enable masks.
const LAYER_OBJ: usize = 4;
const LAYER_BACKDROP: usize = 5;
/// Window mask bit enabling color special effects.
const WIN_EFFECTS: u8 = 0x20;

/// OBJ width/height by shape (square, horizontal, vertical) and size.
const OBJ_SIZES: [[(i32, i32); 4]; 3] = [
    [(8, 8), (16, 16), (32, 32), (64, 64)],
    [(16, 8), (32, 8), (32, 16), (64, 32)],
    [(8, 16), (8, 32), (16, 32), (32, 64)],
];

fn rd8(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

fn rd16(s: &[u8], i: usize) -> u16 {
    u16::from(rd8(s, i)) | (u16::from(rd8(s, i.wrapping_add(1))) << 8)
}

fn bg_color(pal: &[u8], index: usize) -> u16 {
    rd16(pal, index * 2) & 0x7FFF
}

fn obj_color(pal: &[u8], index: usize) -> u16 {
    rd16(pal, 0x200 + index * 2) & 0x7FFF
}

/// One line of OBJ output.
struct ObjLine {
    color: [u16; W],
    prio: [u8; W],
    semi: [bool; W],
    window: [bool; W],
}

/// Is `v` inside the window range `start..end` (see `window_mask`)?
fn in_window_h(x: u16, reg: u16) -> bool {
    let start = reg >> 8;
    let mut end = reg & 0xFF;
    // GBATEK: X2 > 240 or X1 > X2 act as X2 = 240.
    if end > W as u16 || start > end {
        end = W as u16;
    }
    x >= start && x < end
}

fn in_window_v(y: u16, reg: u16) -> bool {
    let start = reg >> 8;
    let end = reg & 0xFF;
    if start <= end {
        y >= start && y < end
    } else {
        // The vertical window flag stays set across the frame end.
        y >= start || y < end
    }
}

fn blend(a: u16, b: u16, eva: u16, evb: u16) -> u16 {
    let ch = |s: u16| {
        let v = (((a >> s) & 0x1F) * eva + ((b >> s) & 0x1F) * evb) >> 4;
        v.min(31) << s
    };
    ch(0) | ch(5) | ch(10)
}

fn brighten(a: u16, evy: u16) -> u16 {
    let ch = |s: u16| {
        let c = (a >> s) & 0x1F;
        (c + (((31 - c) * evy) >> 4)) << s
    };
    ch(0) | ch(5) | ch(10)
}

fn darken(a: u16, evy: u16) -> u16 {
    let ch = |s: u16| {
        let c = (a >> s) & 0x1F;
        (c - ((c * evy) >> 4)) << s
    };
    ch(0) | ch(5) | ch(10)
}

impl Ppu {
    fn mosaic(&self) -> (u16, u16, u16, u16) {
        let m = self.r(idx::MOSAIC);
        (
            (m & 0xF) + 1,
            ((m >> 4) & 0xF) + 1,
            ((m >> 8) & 0xF) + 1,
            ((m >> 12) & 0xF) + 1,
        )
    }

    /// Renders visible line `line` (0-159) into `out` as BGR555 pixels.
    /// `vram`, `oam` and `palette` are the caller's memories (see the
    /// crate docs); any length is accepted.
    pub fn render_line(
        &mut self,
        line: u16,
        vram: &[u8],
        oam: &[u8],
        palette: &[u8],
        out: &mut [u16; SCREEN_WIDTH],
    ) {
        let dispcnt = self.r(idx::DISPCNT);
        if dispcnt & 0x80 != 0 {
            out.fill(0x7FFF);
            return;
        }
        let mode = dispcnt & 7;
        let (bg_mh, bg_mv, _, _) = self.mosaic();

        let mut bgs = [[0u16; W]; 4];
        let mut bg_on = [false; 4];
        for (i, buf) in bgs.iter_mut().enumerate() {
            if dispcnt & (0x100 << i) == 0 {
                continue;
            }
            let cnt = self.r(idx::BGCNT + i);
            let mosaic = cnt & 0x40 != 0;
            let y = if mosaic { line - line % bg_mv } else { line };
            match (mode, i) {
                (0, _) | (1, 0 | 1) => self.text_bg(i, y, vram, palette, buf),
                (1, 2) | (2, 2 | 3) => self.affine_bg(i, line, mosaic, vram, palette, buf),
                (3..=5, 2) => self.bitmap_bg(mode, line, mosaic, vram, palette, buf),
                _ => continue,
            }
            bg_on[i] = true;
            if mosaic && bg_mh > 1 {
                let mh = usize::from(bg_mh);
                for x in 0..W {
                    buf[x] = buf[x - x % mh];
                }
            }
        }

        let mut obj = ObjLine {
            color: [0; W],
            prio: [0; W],
            semi: [false; W],
            window: [false; W],
        };
        if dispcnt & 0x1000 != 0 {
            self.sprites(line, vram, oam, palette, &mut obj);
        }

        // Window enable mask per pixel: bits 0-3 BGs, 4 OBJ, 5 effects.
        let mut mask = [0x3Fu8; W];
        if dispcnt & 0xE000 != 0 {
            let winin = self.r(idx::WININ);
            let winout = self.r(idx::WINOUT);
            let w0 = dispcnt & 0x2000 != 0 && in_window_v(line, self.r(idx::WINV));
            let w1 = dispcnt & 0x4000 != 0 && in_window_v(line, self.r(idx::WINV + 1));
            let objwin = dispcnt & 0x8000 != 0;
            for (x, m) in mask.iter_mut().enumerate() {
                let xs = x as u16;
                // WININ/WINOUT are stored masked to 0x3F3F.
                let bits = if w0 && in_window_h(xs, self.r(idx::WINH)) {
                    winin
                } else if w1 && in_window_h(xs, self.r(idx::WINH + 1)) {
                    winin >> 8
                } else if objwin && obj.window[x] {
                    winout >> 8
                } else {
                    winout
                };
                *m = bits as u8;
            }
        }

        // BGs in drawing order (priority, then BG number).
        let mut order = [(0usize, 0u16); 4];
        let mut n = 0;
        for p in 0..4 {
            for (i, on) in bg_on.iter().enumerate() {
                if *on && self.r(idx::BGCNT + i) & 3 == p {
                    order[n] = (i, p);
                    n += 1;
                }
            }
        }
        let order = &order[..n];

        let bldcnt = self.r(idx::BLDCNT);
        let bldalpha = self.r(idx::BLDALPHA);
        let effect = (bldcnt >> 6) & 3;
        let eva = (bldalpha & 0x1F).min(16);
        let evb = ((bldalpha >> 8) & 0x1F).min(16);
        let evy = (self.r(idx::BLDY) & 0x1F).min(16);
        let backdrop = bg_color(palette, 0);

        for x in 0..W {
            let m = mask[x];
            // Top two visible layers: (layer, color).
            let mut layers = [(LAYER_BACKDROP, backdrop); 2];
            let mut found = 0;
            let mut top_semi = false;
            let obj_vis = obj.color[x] & OPAQUE != 0 && m & 0x10 != 0;
            'prio: for p in 0..4u16 {
                if obj_vis && u16::from(obj.prio[x]) == p {
                    if found == 0 {
                        top_semi = obj.semi[x];
                    }
                    layers[found] = (LAYER_OBJ, obj.color[x] & 0x7FFF);
                    found += 1;
                    if found == 2 {
                        break 'prio;
                    }
                }
                for &(i, bp) in order {
                    if bp != p {
                        continue;
                    }
                    let c = bgs[i][x];
                    if c & OPAQUE != 0 && m & (1 << i) != 0 {
                        layers[found] = (i, c & 0x7FFF);
                        found += 1;
                        if found == 2 {
                            break 'prio;
                        }
                    }
                }
            }
            let (top, color) = layers[0];
            let (second, under) = layers[1];
            let t1 = bldcnt & (1 << top) != 0;
            let t2 = bldcnt & (0x100 << second) != 0;
            out[x] = if top_semi && t2 {
                blend(color, under, eva, evb)
            } else if m & WIN_EFFECTS != 0 && t1 {
                match effect {
                    1 if t2 => blend(color, under, eva, evb),
                    2 => brighten(color, evy),
                    3 => darken(color, evy),
                    _ => color,
                }
            } else {
                color
            };
        }

        if self.r(idx::GREENSWAP) & 1 != 0 {
            for pair in out.as_chunks_mut::<2>().0 {
                let (a, b) = (pair[0], pair[1]);
                pair[0] = (a & !0x03E0) | (b & 0x03E0);
                pair[1] = (b & !0x03E0) | (a & 0x03E0);
            }
        }
    }

    /// Text (scrolling) BG `i` for source line `line`.
    fn text_bg(&self, i: usize, line: u16, vram: &[u8], pal: &[u8], buf: &mut [u16; W]) {
        let vram = &vram[..vram.len().min(BG_VRAM_TILED)];
        let cnt = self.r(idx::BGCNT + i);
        let hofs = usize::from(self.r(idx::BGOFS + 2 * i));
        let vofs = usize::from(self.r(idx::BGOFS + 2 * i + 1));
        let char_base = usize::from((cnt >> 2) & 3) * 0x4000;
        let screen_base = usize::from((cnt >> 8) & 0x1F) * 0x800;
        let bpp8 = cnt & 0x80 != 0;
        let size = cnt >> 14;
        let wmask = if size & 1 != 0 { 511 } else { 255 };
        let hmask = if size & 2 != 0 { 511 } else { 255 };
        let y = (usize::from(line) + vofs) & hmask;
        let mut row_block = 0;
        if y >= 256 {
            row_block = if size == 3 { 2 } else { 1 };
        }
        let row_base = screen_base + ((y / 8) % 32) * 64;
        for (x, px) in buf.iter_mut().enumerate() {
            let sx = (x + hofs) & wmask;
            let block = row_block + usize::from(sx >= 256);
            let entry = rd16(vram, row_base + block * 0x800 + ((sx / 8) % 32) * 2);
            let tile = usize::from(entry & 0x3FF);
            let mut tx = sx & 7;
            let mut ty = y & 7;
            if entry & 0x400 != 0 {
                tx = 7 - tx;
            }
            if entry & 0x800 != 0 {
                ty = 7 - ty;
            }
            *px = if bpp8 {
                let c = usize::from(rd8(vram, char_base + tile * 64 + ty * 8 + tx));
                if c == 0 { 0 } else { bg_color(pal, c) | OPAQUE }
            } else {
                let b = rd8(vram, char_base + tile * 32 + ty * 4 + tx / 2);
                let c = usize::from(if tx & 1 != 0 { b >> 4 } else { b & 0xF });
                if c == 0 {
                    0
                } else {
                    bg_color(pal, usize::from(entry >> 12) * 16 + c) | OPAQUE
                }
            };
        }
    }

    /// Walks the affine transform of BG2/BG3 (`i`) along the line and
    /// stores `fetch(texture x, texture y)` per pixel.
    fn affine_walk(
        &self,
        i: usize,
        line: u16,
        mosaic: bool,
        buf: &mut [u16; W],
        fetch: impl Fn(i32, i32) -> u16,
    ) {
        let n = i.saturating_sub(2).min(1);
        let p = |k: usize| i32::from(self.r(idx::AFFINE + n * 8 + k) as i16);
        let (pa, pb, pc, pd) = (p(0), p(1), p(2), p(3));
        let (mut x, mut y) = self.affine_ref(n + 2);
        if mosaic {
            // Use the reference point of the mosaic block's first line.
            let (_, mv, _, _) = self.mosaic();
            let back = i32::from(line % mv);
            x = x.wrapping_sub(back.wrapping_mul(pb));
            y = y.wrapping_sub(back.wrapping_mul(pd));
        }
        for px in buf.iter_mut() {
            *px = fetch(x >> 8, y >> 8);
            x = x.wrapping_add(pa);
            y = y.wrapping_add(pc);
        }
    }

    fn affine_bg(
        &self,
        i: usize,
        line: u16,
        mosaic: bool,
        vram: &[u8],
        pal: &[u8],
        buf: &mut [u16; W],
    ) {
        let vram = &vram[..vram.len().min(BG_VRAM_TILED)];
        let cnt = self.r(idx::BGCNT + i);
        let char_base = usize::from((cnt >> 2) & 3) * 0x4000;
        let screen_base = usize::from((cnt >> 8) & 0x1F) * 0x800;
        let size = 128i32 << (cnt >> 14);
        let wrap = cnt & 0x2000 != 0;
        self.affine_walk(i, line, mosaic, buf, |mut tx, mut ty| {
            if wrap {
                tx &= size - 1;
                ty &= size - 1;
            } else if tx < 0 || ty < 0 || tx >= size || ty >= size {
                return 0;
            }
            let (tx, ty, size) = (tx as usize, ty as usize, size as usize);
            let tile = usize::from(rd8(vram, screen_base + (ty / 8) * (size / 8) + tx / 8));
            let c = usize::from(rd8(vram, char_base + tile * 64 + (ty & 7) * 8 + (tx & 7)));
            if c == 0 { 0 } else { bg_color(pal, c) | OPAQUE }
        });
    }

    fn bitmap_bg(
        &self,
        mode: u16,
        line: u16,
        mosaic: bool,
        vram: &[u8],
        pal: &[u8],
        buf: &mut [u16; W],
    ) {
        let frame = if self.r(idx::DISPCNT) & 0x10 != 0 {
            0xA000
        } else {
            0
        };
        let (w, h) = if mode == 5 { (160, 128) } else { (240, 160) };
        self.affine_walk(2, line, mosaic, buf, |tx, ty| {
            if tx < 0 || ty < 0 || tx >= w || ty >= h {
                return 0;
            }
            let p = (ty * w + tx) as usize;
            match mode {
                3 => (rd16(vram, p * 2) & 0x7FFF) | OPAQUE,
                4 => {
                    let c = usize::from(rd8(vram, frame + p));
                    if c == 0 { 0 } else { bg_color(pal, c) | OPAQUE }
                }
                _ => (rd16(vram, frame + p * 2) & 0x7FFF) | OPAQUE,
            }
        });
    }

    fn sprites(&self, line: u16, vram: &[u8], oam: &[u8], pal: &[u8], obj: &mut ObjLine) {
        let dispcnt = self.r(idx::DISPCNT);
        let one_d = dispcnt & 0x40 != 0;
        let bitmap_mode = dispcnt & 7 >= 3;
        let objwin_on = dispcnt & 0x8000 != 0;
        let (_, _, mos_h, mos_v) = self.mosaic();
        let mut budget: i32 = if dispcnt & 0x20 != 0 { 954 } else { 1210 };
        let line = i32::from(line);

        for n in 0..128 {
            let a0 = rd16(oam, n * 8);
            let a1 = rd16(oam, n * 8 + 2);
            let a2 = rd16(oam, n * 8 + 4);
            let affine = a0 & 0x100 != 0;
            if !affine && a0 & 0x200 != 0 {
                continue;
            }
            let mode = (a0 >> 10) & 3;
            let shape = usize::from(a0 >> 14);
            if mode == 3 || shape == 3 {
                continue;
            }
            let (w, h) = OBJ_SIZES[shape][usize::from(a1 >> 14)];
            let double = affine && a0 & 0x200 != 0;
            let (bw, bh) = if double { (w * 2, h * 2) } else { (w, h) };
            let oy = i32::from(a0 & 0xFF);
            let row = (line - oy) & 0xFF;
            if row >= bh {
                continue;
            }
            if self.sprite_cycle_limit {
                let cost = if affine { 10 + 2 * bw } else { bw };
                if cost > budget {
                    break;
                }
                budget -= cost;
            }
            let mut ox = i32::from(a1 & 0x1FF);
            if ox >= 256 {
                ox -= 512;
            }
            let mosaic = a0 & 0x1000 != 0;
            let mut row = row;
            if mosaic {
                let mrow = (line - line % i32::from(mos_v) - oy) & 0xFF;
                if mrow < bh {
                    row = mrow;
                }
            }
            let bpp8 = a0 & 0x2000 != 0;
            let mut tile = i32::from(a2 & 0x3FF);
            if bitmap_mode && tile < 512 {
                continue;
            }
            if bpp8 && !one_d {
                tile &= !1;
            }
            let prio = ((a2 >> 10) & 3) as u8;
            let palbank = usize::from(a2 >> 12) * 16;
            let tile_step = if bpp8 { 2 } else { 1 };
            let row_stride = if one_d { (w / 8) * tile_step } else { 32 };
            let mat = if affine {
                let g = usize::from((a1 >> 9) & 0x1F) * 32;
                let p = |k: usize| i32::from(rd16(oam, g + 6 + k * 8) as i16);
                (p(0), p(1), p(2), p(3))
            } else {
                (0, 0, 0, 0)
            };

            for ix in 0..bw {
                let sx = ox + ix;
                if !(0..W as i32).contains(&sx) {
                    continue;
                }
                let mut ix = ix;
                if mosaic {
                    ix -= ix % i32::from(mos_h);
                }
                let (tx, ty) = if affine {
                    let (pa, pb, pc, pd) = mat;
                    let dx = ix - bw / 2;
                    let dy = row - bh / 2;
                    (
                        ((pa * dx + pb * dy) >> 8) + w / 2,
                        ((pc * dx + pd * dy) >> 8) + h / 2,
                    )
                } else {
                    let tx = if a1 & 0x1000 != 0 { w - 1 - ix } else { ix };
                    let ty = if a1 & 0x2000 != 0 { h - 1 - row } else { row };
                    (tx, ty)
                };
                if tx < 0 || ty < 0 || tx >= w || ty >= h {
                    continue;
                }
                let t = tile + (ty / 8) * row_stride + (tx / 8) * tile_step;
                let (px, py) = ((tx & 7) as usize, (ty & 7) as usize);
                let base = (t as usize) * 32;
                let c = if bpp8 {
                    usize::from(rd8(vram, OBJ_VRAM + ((base + py * 8 + px) & 0x7FFF)))
                } else {
                    let b = rd8(vram, OBJ_VRAM + ((base + py * 4 + px / 2) & 0x7FFF));
                    usize::from(if px & 1 != 0 { b >> 4 } else { b & 0xF })
                };
                if c == 0 {
                    continue;
                }
                let sx = sx as usize;
                if mode == 2 {
                    obj.window[sx] |= objwin_on;
                    continue;
                }
                if obj.color[sx] & OPAQUE == 0 || prio < obj.prio[sx] {
                    let index = if bpp8 { c } else { palbank + c };
                    obj.color[sx] = obj_color(pal, index) | OPAQUE;
                    obj.prio[sx] = prio;
                    obj.semi[sx] = mode == 1;
                }
            }
        }
    }
}
