use crate::*;
use std::vec;
use std::vec::Vec;

const RED: u16 = 0x001F;
const GREEN: u16 = 0x03E0;
const BLUE: u16 = 0x7C00;
const WHITE: u16 = 0x7FFF;
const BACKDROP: u16 = 0x1084;

struct Mem {
    vram: Vec<u8>,
    oam: Vec<u8>,
    pal: Vec<u8>,
}

impl Mem {
    /// Empty memories, all OBJs disabled, backdrop `BACKDROP`.
    fn new() -> Self {
        let mut m = Mem {
            vram: vec![0; VRAM_SIZE],
            oam: vec![0; OAM_SIZE],
            pal: vec![0; PALETTE_SIZE],
        };
        for n in 0..128 {
            m.obj(n, 0x200, 0, 0);
        }
        m.bg_pal(0, BACKDROP);
        m
    }

    fn w16(buf: &mut [u8], addr: usize, v: u16) {
        buf[addr] = v as u8;
        buf[addr + 1] = (v >> 8) as u8;
    }

    fn bg_pal(&mut self, i: usize, c: u16) {
        Self::w16(&mut self.pal, i * 2, c);
    }

    fn obj_pal(&mut self, i: usize, c: u16) {
        Self::w16(&mut self.pal, 0x200 + i * 2, c);
    }

    fn vram16(&mut self, addr: usize, v: u16) {
        Self::w16(&mut self.vram, addr, v);
    }

    fn obj(&mut self, n: usize, a0: u16, a1: u16, a2: u16) {
        Self::w16(&mut self.oam, n * 8, a0);
        Self::w16(&mut self.oam, n * 8 + 2, a1);
        Self::w16(&mut self.oam, n * 8 + 4, a2);
    }

    /// Affine OBJ parameter group `g`.
    fn obj_matrix(&mut self, g: usize, pa: i16, pb: i16, pc: i16, pd: i16) {
        for (k, v) in [pa, pb, pc, pd].into_iter().enumerate() {
            Self::w16(&mut self.oam, g * 32 + 6 + k * 8, v as u16);
        }
    }

    /// 4bpp tile 1 in char block 0, every pixel index 1, and a screen
    /// (2 KiB block `sb`) full of tile 1 with palette bank `bank`.
    fn solid_bg(&mut self, sb: usize, bank: u16, color: u16) {
        self.vram[32..64].fill(0x11);
        for e in 0..1024 {
            self.vram16(sb * 0x800 + e * 2, 1 | (bank << 12));
        }
        self.bg_pal(usize::from(bank) * 16 + 1, color);
    }
}

fn render(ppu: &mut Ppu, m: &Mem, line: u16) -> [u16; 240] {
    let mut out = [0xFFFF; 240];
    ppu.render_line(line, &m.vram, &m.oam, &m.pal, &mut out);
    out
}

fn ppu_with(dispcnt: u16) -> Ppu {
    let mut p = Ppu::new();
    p.write_io(reg::DISPCNT, dispcnt);
    p
}

// ---- registers ----

#[test]
fn dispstat_write_keeps_status_bits_and_vcount_is_read_only() {
    let mut p = Ppu::new();
    p.tick(HBLANK_START);
    p.write_io(reg::DISPSTAT, 0xFFFF);
    assert_eq!(p.read_io(reg::DISPSTAT), 0xFF38 | dispstat::HBLANK);
    p.write_io(reg::VCOUNT, 55);
    assert_eq!(p.read_io(reg::VCOUNT), 0);
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.read_io(reg::VCOUNT), 1);
}

#[test]
fn register_masks_and_write_only_reads() {
    let mut p = Ppu::new();
    p.write_io(reg::DISPCNT, 0xFFFF);
    assert_eq!(p.read_io(reg::DISPCNT), 0xFFF7);
    p.write_io(reg::BG0CNT, 0xFFFF);
    p.write_io(reg::BG2CNT, 0xFFFF);
    assert_eq!(p.read_io(reg::BG0CNT), 0xDFFF);
    assert_eq!(p.read_io(reg::BG2CNT), 0xFFFF);
    p.write_io(reg::WININ, 0xFFFF);
    assert_eq!(p.read_io(reg::WININ), 0x3F3F);
    p.write_io(reg::BLDALPHA, 0xFFFF);
    assert_eq!(p.read_io8(reg::BLDALPHA + 1), 0x1F);
    p.write_io(reg::BG0HOFS, 0x1234);
    assert!(!Ppu::is_readable(reg::BG0HOFS));
    assert!(Ppu::is_readable(reg::BLDCNT + 1));
    assert_eq!(p.read_io(reg::BG0HOFS), 0);
    assert_eq!(p.r(idx::BGOFS), 0x034);
    // Unknown offsets are ignored.
    p.write_io(0x56, 1);
    p.write_io(0x1000, 1);
    assert_eq!(p.read_io(0x56), 0);
}

#[test]
fn byte_writes_merge_with_latched_halfword() {
    let mut p = Ppu::new();
    p.write_io8(reg::BG1HOFS, 0x34);
    p.write_io8(reg::BG1HOFS + 1, 0x01);
    assert_eq!(p.r(idx::BGOFS + 2), 0x134);
    p.write_io8(reg::BLDCNT + 1, 0x3F);
    p.write_io8(reg::BLDCNT, 0x41);
    assert_eq!(p.read_io(reg::BLDCNT), 0x3F41);
    // A byte write to BG2X_H reloads the internal reference point.
    p.write_io8(reg::BG2X_L, 0x00);
    p.write_io8(reg::BG2X_L + 1, 0x02);
    assert_eq!(p.affine_ref(2), (0x200, 0));
}

// ---- timing ----

#[test]
fn hblank_starts_at_cycle_1006() {
    let mut p = Ppu::new();
    p.write_io(reg::DISPSTAT, dispstat::HBLANK_IRQ);
    assert_eq!(p.tick(HBLANK_START - 1), Events::default());
    let e = p.tick(1);
    assert!(e.hblank && e.hblank_irq && e.hblank_dma);
    assert_eq!(e.render_line, Some(0));
    assert_ne!(p.read_io(reg::DISPSTAT) & dispstat::HBLANK, 0);
    let e = p.tick(CYCLES_PER_LINE - HBLANK_START);
    assert!(!e.hblank);
    assert_eq!(p.line(), 1);
    assert_eq!(p.dot(), 0);
    assert_eq!(p.read_io(reg::DISPSTAT) & dispstat::HBLANK, 0);
    // Without the enable, no IRQ request.
    p.write_io(reg::DISPSTAT, 0);
    let e = p.tick(HBLANK_START);
    assert!(e.hblank && !e.hblank_irq);
}

#[test]
fn vblank_vcount_and_frame_wrap() {
    let mut p = Ppu::new();
    p.write_io(
        reg::DISPSTAT,
        dispstat::VBLANK_IRQ | dispstat::VCOUNT_IRQ | (100 << 8),
    );
    let e = p.tick(99 * CYCLES_PER_LINE);
    assert!(!e.vcount_irq && !e.vblank);
    let e = p.tick(CYCLES_PER_LINE);
    assert!(e.vcount_irq);
    assert_ne!(p.read_io(reg::DISPSTAT) & dispstat::VCOUNT, 0);
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.read_io(reg::DISPSTAT) & dispstat::VCOUNT, 0);
    let e = p.tick(59 * CYCLES_PER_LINE);
    assert_eq!(p.line(), 160);
    assert!(e.vblank && e.vblank_irq);
    assert_ne!(p.read_io(reg::DISPSTAT) & dispstat::VBLANK, 0);
    // HBlank in VBlank: flag and IRQ, but no DMA and no rendering.
    let e = p.tick(HBLANK_START);
    assert!(e.hblank && !e.hblank_dma && e.render_line.is_none());
    p.tick(CYCLES_PER_LINE - HBLANK_START + 65 * CYCLES_PER_LINE);
    assert_eq!(p.line(), 226);
    assert_ne!(p.read_io(reg::DISPSTAT) & dispstat::VBLANK, 0);
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.line(), 227);
    assert_eq!(p.read_io(reg::DISPSTAT) & dispstat::VBLANK, 0);
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.line(), 0);
}

#[test]
fn full_frame_is_one_vblank() {
    let mut p = Ppu::new();
    let e = p.tick(CYCLES_PER_FRAME);
    assert!(e.vblank);
    assert_eq!((p.line(), p.dot()), (0, 0));
}

#[test]
fn run_renders_every_visible_line() {
    let m = Mem::new();
    let mut p = ppu_with(0);
    let mut frame = vec![0u16; 240 * 160];
    let mut ev = Events::default();
    // Odd tick sizes so boundaries fall inside ticks.
    let mut left = CYCLES_PER_FRAME;
    while left > 0 {
        let n = left.min(4999);
        ev |= p.run(n, &m.vram, &m.oam, &m.pal, &mut frame);
        left -= n;
    }
    assert!(ev.vblank);
    assert!(frame.iter().all(|&c| c == BACKDROP));
    // A frame buffer that is too short is not a panic.
    p.run(CYCLES_PER_FRAME, &m.vram, &m.oam, &m.pal, &mut [0u16; 10]);
}

#[test]
fn affine_reference_latching() {
    let mut p = Ppu::new();
    p.write_io(reg::BG2X_L, 0x1000);
    p.write_io(reg::BG2PB, 0x10);
    p.write_io(reg::BG2PD, 0x100);
    assert_eq!(p.affine_ref(2), (0x1000, 0));
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.affine_ref(2), (0x1010, 0x100));
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.affine_ref(2), (0x1020, 0x200));
    // A mid-frame write reloads that coordinate at once.
    p.write_io(reg::BG2Y_L, 0x500);
    assert_eq!(p.affine_ref(2), (0x1020, 0x500));
    p.tick(CYCLES_PER_LINE);
    assert_eq!(p.affine_ref(2), (0x1030, 0x600));
    // VBlank reloads from the registers; no stepping in VBlank.
    p.tick(157 * CYCLES_PER_LINE);
    assert_eq!(p.line(), 160);
    assert_eq!(p.affine_ref(2), (0x1000, 0x500));
    p.tick(10 * CYCLES_PER_LINE);
    assert_eq!(p.affine_ref(2), (0x1000, 0x500));
    // 28-bit sign extension (BG3).
    p.write_io(reg::BG3X_H, 0x0800);
    assert_eq!(p.affine_ref(3).0, -0x0800_0000);
    p.write_io(reg::BG3Y_H, 0xF7FF);
    assert_eq!(p.affine_ref(3).1, 0x07FF_0000);
}

// ---- basic output ----

#[test]
fn forced_blank_is_white_and_backdrop_otherwise() {
    let m = Mem::new();
    let mut p = Ppu::new();
    assert!(render(&mut p, &m, 0).iter().all(|&c| c == WHITE));
    p.write_io(reg::DISPCNT, 0);
    assert!(render(&mut p, &m, 0).iter().all(|&c| c == BACKDROP));
}

// ---- text BGs ----

#[test]
fn text_bg_4bpp_scroll_and_flip() {
    let mut m = Mem::new();
    m.vram[32] = 0x21; // tile 1 row 0: px0 = 1, px1 = 2
    m.vram16(0x800, 1 | (2 << 12));
    m.vram16(0x802, 1 | (2 << 12) | 0x400); // hflip
    m.bg_pal(33, RED);
    m.bg_pal(34, GREEN);
    let mut p = ppu_with(0x100);
    p.write_io(reg::BG0CNT, 1 << 8);
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[..3], &[RED, GREEN, BACKDROP]);
    assert_eq!(&out[14..16], &[GREEN, RED]);
    p.write_io(reg::BG0HOFS, 1);
    assert_eq!(render(&mut p, &m, 0)[0], GREEN);
    // Scrolled horizontally by 512 - 1: wraps (256 wide map).
    p.write_io(reg::BG0HOFS, 0x1FF);
    assert_eq!(render(&mut p, &m, 0)[1], RED);
    // Row 1 of the tile is empty.
    p.write_io(reg::BG0HOFS, 0);
    assert_eq!(render(&mut p, &m, 1)[0], BACKDROP);
    p.write_io(reg::BG0VOFS, 0x1FF);
    assert_eq!(render(&mut p, &m, 1)[0], RED);
}

#[test]
fn text_bg_8bpp_vflip() {
    let mut m = Mem::new();
    m.vram[0x4000 + 64 + 7 * 8 + 1] = 5; // char block 1, tile 1, row 7, px 1
    m.vram16(0x1000, 1 | 0x800);
    m.bg_pal(5, BLUE);
    let mut p = ppu_with(0x200);
    p.write_io(reg::BG1CNT, (1 << 2) | 0x80 | (2 << 8));
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[..3], &[BACKDROP, BLUE, BACKDROP]);
}

#[test]
fn text_bg_large_screen_blocks() {
    let mut m = Mem::new();
    m.vram[32] = 0x01;
    m.bg_pal(1, RED);
    let mut p = ppu_with(0x100);
    p.write_io(reg::BG0HOFS, 256);
    p.write_io(reg::BG0VOFS, 256);
    for (size, block) in [(1u16, 1usize), (2, 1), (3, 3)] {
        m.vram
            .iter_mut()
            .skip(0x800)
            .take(0x2000)
            .for_each(|b| *b = 0);
        let bg_x = if size & 1 != 0 { 256 } else { 0 };
        let bg_y = if size & 2 != 0 { 256 } else { 0 };
        // Show the map's (bg_x, bg_y) corner at screen (0, 0).
        p.write_io(reg::BG0HOFS, bg_x);
        p.write_io(reg::BG0VOFS, bg_y);
        m.vram16(0x800 + block * 0x800, 1);
        p.write_io(reg::BG0CNT, (1 << 8) | (size << 14));
        assert_eq!(render(&mut p, &m, 0)[0], RED, "size {size}");
    }
}

// ---- affine and bitmap BGs ----

fn affine_setup(wrap: bool) -> (Ppu, Mem) {
    let mut m = Mem::new();
    m.vram[0x800] = 1; // map (0, 0) = tile 1 (128x128 map: 16 bytes per row)
    m.vram[64..128].fill(3);
    m.bg_pal(3, GREEN);
    let mut p = ppu_with(1 | 0x400);
    p.write_io(reg::BG2CNT, (1 << 8) | if wrap { 0x2000 } else { 0 });
    (p, m)
}

#[test]
fn affine_bg_with_and_without_wrap() {
    let (mut p, m) = affine_setup(false);
    let out = render(&mut p, &m, 0);
    assert!(out[..8].iter().all(|&c| c == GREEN));
    assert_eq!(out[8], BACKDROP);
    assert_eq!(out[128], BACKDROP);
    let (mut p, m) = affine_setup(true);
    let out = render(&mut p, &m, 0);
    assert!(out[128..136].iter().all(|&c| c == GREEN));
    assert_eq!(out[136], BACKDROP);
}

#[test]
fn affine_bg_scaling_and_reference_point() {
    let (mut p, m) = affine_setup(false);
    // Half size: texture x = 2 * screen x.
    p.write_io(reg::BG2PA, 0x200);
    let out = render(&mut p, &m, 0);
    assert_eq!(out[3], GREEN);
    assert_eq!(out[4], BACKDROP);
    // Reference point at x = -4.0: the tile starts at screen x 4.
    p.write_io(reg::BG2PA, 0x100);
    p.write_io(reg::BG2X_L, (-0x400i32) as u16);
    p.write_io(reg::BG2X_H, 0x0FFF);
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[3..5], &[BACKDROP, GREEN]);
    assert_eq!(&out[11..13], &[GREEN, BACKDROP]);
}

#[test]
fn bitmap_modes_3_4_5() {
    let mut m = Mem::new();
    m.vram16((240 + 5) * 2, 0x1234);
    m.vram[0xA000 + 240 + 3] = 7;
    m.vram[240 + 3] = 8;
    m.bg_pal(7, RED);
    m.bg_pal(8, BLUE);
    let mut p = ppu_with(3 | 0x400);
    let p_line = |p: &mut Ppu| {
        // Bitmap BGs read the line from the internal reference point.
        p.write_io(reg::BG2Y_L, 1 << 8);
        render(p, &m, 1)
    };
    assert_eq!(p_line(&mut p)[5], 0x1234);
    p.write_io(reg::DISPCNT, 4 | 0x400);
    let out = p_line(&mut p);
    assert_eq!((out[3], out[4]), (BLUE, BACKDROP));
    p.write_io(reg::DISPCNT, 4 | 0x400 | 0x10);
    assert_eq!(p_line(&mut p)[3], RED);
    p.write_io(reg::DISPCNT, 5 | 0x400);
    let out = p_line(&mut p);
    assert_eq!(out[159], 0);
    assert_eq!(out[160], BACKDROP);
}

#[test]
fn bitmap_line_follows_affine_stepping() {
    let mut m = Mem::new();
    for y in 0..160 {
        m.vram16(y * 480, y as u16);
    }
    let mut p = ppu_with(3 | 0x400);
    let mut frame = vec![0u16; 240 * 160];
    p.run(CYCLES_PER_FRAME, &m.vram, &m.oam, &m.pal, &mut frame);
    for y in 0..160 {
        assert_eq!(frame[y * 240], y as u16);
    }
}

// ---- sprites ----

const OBJ_TILE: usize = 0x10000;

#[test]
fn sprite_regular_4bpp_and_flip() {
    let mut m = Mem::new();
    m.vram[OBJ_TILE + 2 * 32] = 0x01;
    m.obj_pal(17, BLUE);
    m.obj(0, 10, 20, 2 | (1 << 12));
    let mut p = ppu_with(0x1000);
    assert_eq!(render(&mut p, &m, 9)[20], BACKDROP);
    let out = render(&mut p, &m, 10);
    assert_eq!(&out[19..22], &[BACKDROP, BLUE, BACKDROP]);
    m.obj(0, 10, 20 | 0x1000 | 0x2000, 2 | (1 << 12));
    assert_eq!(render(&mut p, &m, 17)[27], BLUE);
    // OBJ layer disabled.
    p.write_io(reg::DISPCNT, 0);
    assert_eq!(render(&mut p, &m, 10)[20], BACKDROP);
}

#[test]
fn sprite_1d_and_2d_mapping() {
    let mut m = Mem::new();
    m.vram[OBJ_TILE + 2 * 32] = 0x01; // tile 2
    m.vram[OBJ_TILE + 32 * 32] = 0x02; // tile 32
    m.obj_pal(1, RED);
    m.obj_pal(2, GREEN);
    m.obj(0, 0, 0x4000, 0); // 16x16 at (0, 0), tile 0
    let mut p = ppu_with(0x1000);
    assert_eq!(render(&mut p, &m, 8)[0], GREEN);
    p.write_io(reg::DISPCNT, 0x1000 | 0x40);
    assert_eq!(render(&mut p, &m, 8)[0], RED);
}

#[test]
fn sprite_8bpp() {
    let mut m = Mem::new();
    m.vram[OBJ_TILE + 4 * 32 + 64 + 1] = 9; // second 8bpp tile of tile 4
    m.obj_pal(9, RED);
    m.obj(0, 0x2000 | 0x4000, 0, 4); // 16x8, 8bpp
    let mut p = ppu_with(0x1000 | 0x40);
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[8..11], &[BACKDROP, RED, BACKDROP]);
}

#[test]
fn sprite_offscreen_wrap() {
    let mut m = Mem::new();
    for b in 0..32 {
        m.vram[OBJ_TILE + 32 + b] = 0x11;
    }
    m.obj_pal(1, RED);
    m.obj(0, 252, 0x1FC, 1);
    let mut p = ppu_with(0x1000);
    let out = render(&mut p, &m, 3);
    assert!(out[..4].iter().all(|&c| c == RED));
    assert_eq!(out[4], BACKDROP);
    assert_eq!(render(&mut p, &m, 4)[0], BACKDROP);
}

fn solid_obj_tile(m: &mut Mem) {
    for b in 0..32 {
        m.vram[OBJ_TILE + 32 + b] = 0x11;
    }
    m.obj_pal(1, RED);
}

#[test]
fn affine_sprite_double_size() {
    let mut m = Mem::new();
    solid_obj_tile(&mut m);
    m.obj_matrix(0, 0x100, 0, 0, 0x100);
    m.obj(0, 0x100 | 0x200, 0, 1);
    let mut p = ppu_with(0x1000);
    assert_eq!(render(&mut p, &m, 3)[6], BACKDROP);
    let out = render(&mut p, &m, 4);
    assert_eq!(&out[3..5], &[BACKDROP, RED]);
    assert_eq!(&out[11..13], &[RED, BACKDROP]);
    assert_eq!(render(&mut p, &m, 12)[6], BACKDROP);
}

#[test]
fn affine_sprite_scaled() {
    let mut m = Mem::new();
    solid_obj_tile(&mut m);
    m.obj_matrix(1, 0x200, 0, 0, 0x100);
    m.obj(0, 0x100, 1 << 9, 1);
    let mut p = ppu_with(0x1000);
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[1..7], &[BACKDROP, RED, RED, RED, RED, BACKDROP]);
}

#[test]
fn sprite_priority_between_sprites() {
    let mut m = Mem::new();
    solid_obj_tile(&mut m);
    for b in 0..32 {
        m.vram[OBJ_TILE + 64 + b] = 0x22;
    }
    m.obj_pal(2, GREEN);
    m.obj(0, 0, 0, 1 | (2 << 10));
    m.obj(1, 0, 4, 2 | (1 << 10));
    m.obj(2, 0, 100, 1);
    m.obj(3, 0, 104, 2);
    let mut p = ppu_with(0x1000);
    let out = render(&mut p, &m, 0);
    // Lower priority value wins; ties go to the lower OAM index.
    assert_eq!(&out[3..5], &[RED, GREEN]);
    assert_eq!(&out[103..105], &[RED, RED]);
}

#[test]
fn bitmap_modes_hide_low_obj_tiles() {
    let mut m = Mem::new();
    for b in 0..32 {
        m.vram[OBJ_TILE + 32 + b] = 0x11;
        m.vram[OBJ_TILE + 512 * 32 + b] = 0x11;
    }
    m.obj_pal(1, RED);
    m.obj(0, 0, 0, 1);
    m.obj(1, 0, 8, 512);
    let mut p = ppu_with(3 | 0x1000);
    let out = render(&mut p, &m, 0);
    assert_eq!((out[0], out[8]), (BACKDROP, RED));
}

#[test]
fn sprite_cycle_limit() {
    let mut m = Mem::new();
    solid_obj_tile(&mut m);
    // 19 transparent 64x64 OBJs cost 19 * 64 = 1216 > 1210 cycles.
    for n in 0..19 {
        m.obj(n, 0, 0xC000 | 200, 100);
    }
    m.obj(19, 0, 0, 1);
    let mut p = ppu_with(0x1000);
    assert_eq!(render(&mut p, &m, 0)[0], RED);
    p.sprite_cycle_limit = true;
    assert_eq!(render(&mut p, &m, 0)[0], BACKDROP);
    m.obj(18, 0x200, 0, 0);
    assert_eq!(render(&mut p, &m, 0)[0], RED);
}

// ---- priorities ----

#[test]
fn bg_and_obj_priorities() {
    let mut m = Mem::new();
    m.solid_bg(1, 1, GREEN);
    m.solid_bg(2, 2, BLUE);
    solid_obj_tile(&mut m);
    let mut p = ppu_with(0x300 | 0x1000);
    p.write_io(reg::BG0CNT, (1 << 8) | 1);
    p.write_io(reg::BG1CNT, (2 << 8) | 1);
    m.obj(0, 0, 0, 1 | (1 << 10));
    m.obj(1, 0, 8, 1 | (2 << 10));
    let out = render(&mut p, &m, 0);
    // Same priority: OBJ over BG, BG0 over BG1.
    assert_eq!((out[0], out[8], out[16]), (RED, GREEN, GREEN));
    p.write_io(reg::BG1CNT, 2 << 8);
    let out = render(&mut p, &m, 0);
    assert_eq!((out[0], out[16]), (BLUE, BLUE));
}

// ---- windows ----

fn two_bgs() -> (Ppu, Mem) {
    let mut m = Mem::new();
    m.solid_bg(1, 1, RED);
    m.solid_bg(2, 2, GREEN);
    let mut p = ppu_with(0x300);
    p.write_io(reg::BG0CNT, 1 << 8);
    p.write_io(reg::BG1CNT, (2 << 8) | 1);
    (p, m)
}

#[test]
fn window_0_inside_and_outside() {
    let (mut p, m) = two_bgs();
    p.write_io(reg::DISPCNT, 0x300 | 0x2000);
    p.write_io(reg::WIN0H, (10 << 8) | 20);
    p.write_io(reg::WIN0V, (5 << 8) | 160);
    p.write_io(reg::WININ, 0x01);
    p.write_io(reg::WINOUT, 0x02);
    let out = render(&mut p, &m, 5);
    assert_eq!(&out[9..11], &[GREEN, RED]);
    assert_eq!(&out[19..21], &[RED, GREEN]);
    assert_eq!(render(&mut p, &m, 4)[10], GREEN);
    // X1 > X2: the window runs to the right edge.
    p.write_io(reg::WIN0H, (200 << 8) | 10);
    let out = render(&mut p, &m, 5);
    assert_eq!(
        (out[5], out[199], out[200], out[239]),
        (GREEN, GREEN, RED, RED)
    );
    // Y1 > Y2 wraps vertically.
    p.write_io(reg::WIN0V, (150 << 8) | 10);
    assert_eq!(render(&mut p, &m, 5)[200], RED);
    assert_eq!(render(&mut p, &m, 100)[200], GREEN);
}

#[test]
fn window_1_has_lower_priority_than_window_0() {
    let (mut p, m) = two_bgs();
    p.write_io(reg::DISPCNT, 0x300 | 0x6000);
    p.write_io(reg::WIN0H, 10);
    p.write_io(reg::WIN1H, 20);
    p.write_io(reg::WIN0V, 160);
    p.write_io(reg::WIN1V, 160);
    p.write_io(reg::WININ, 0x0201);
    p.write_io(reg::WINOUT, 0);
    let out = render(&mut p, &m, 0);
    assert_eq!((out[0], out[10], out[20]), (RED, GREEN, BACKDROP));
}

#[test]
fn obj_window() {
    let (mut p, mut m) = two_bgs();
    for b in 0..32 {
        m.vram[OBJ_TILE + 32 + b] = 0x11;
    }
    m.obj(0, 2 << 10, 0, 1); // OBJ window mode
    p.write_io(reg::DISPCNT, 0x300 | 0x1000 | 0x8000);
    p.write_io(reg::WINOUT, (0x01 << 8) | 0x02);
    let out = render(&mut p, &m, 0);
    assert_eq!((out[7], out[8]), (RED, GREEN));
    // OBJ window sprites are invisible without DISPCNT bit 15.
    p.write_io(reg::DISPCNT, 0x300 | 0x1000);
    assert_eq!(render(&mut p, &m, 0)[0], RED);
}

// ---- color special effects ----

fn red_over_blue() -> (Ppu, Mem) {
    let mut m = Mem::new();
    m.solid_bg(1, 1, RED);
    m.solid_bg(2, 2, BLUE);
    let mut p = ppu_with(0x300);
    p.write_io(reg::BG0CNT, 1 << 8);
    p.write_io(reg::BG1CNT, (2 << 8) | 1);
    (p, m)
}

#[test]
fn alpha_blend() {
    let (mut p, m) = red_over_blue();
    p.write_io(reg::BLDCNT, 0x01 | 0x40 | 0x200);
    p.write_io(reg::BLDALPHA, 8 | (8 << 8));
    assert_eq!(render(&mut p, &m, 0)[0], 15 | (15 << 10));
    // Coefficients clamp at 16, channels at 31.
    p.write_io(reg::BLDALPHA, 31 | (31 << 8));
    assert_eq!(render(&mut p, &m, 0)[0], RED | BLUE);
    // Second layer not a 2nd target: no blending.
    p.write_io(reg::BLDCNT, 0x01 | 0x40 | 0x100);
    assert_eq!(render(&mut p, &m, 0)[0], RED);
    // Backdrop as 2nd target.
    p.write_io(reg::DISPCNT, 0x100);
    p.write_io(reg::BLDCNT, 0x01 | 0x40 | 0x2000);
    p.write_io(reg::BLDALPHA, 16 | (16 << 8));
    assert_eq!(render(&mut p, &m, 0)[0], RED | BACKDROP);
}

#[test]
fn brighten_darken_and_window_effect_bit() {
    let (mut p, m) = red_over_blue();
    p.write_io(reg::BLDCNT, 0x01 | 0x80);
    p.write_io(reg::BLDY, 8);
    assert_eq!(render(&mut p, &m, 0)[0], 0x1F | (15 << 5) | (15 << 10));
    p.write_io(reg::BLDCNT, 0x01 | 0xC0);
    assert_eq!(render(&mut p, &m, 0)[0], 16);
    p.write_io(reg::BLDY, 31);
    assert_eq!(render(&mut p, &m, 0)[0], 0);
    // BG0 not a 1st target.
    p.write_io(reg::BLDCNT, 0x02 | 0xC0);
    assert_eq!(render(&mut p, &m, 0)[0], RED);
    // Window without the effects bit.
    p.write_io(reg::BLDCNT, 0x01 | 0xC0);
    p.write_io(reg::DISPCNT, 0x300 | 0x2000);
    p.write_io(reg::WIN0H, 10);
    p.write_io(reg::WIN0V, 160);
    p.write_io(reg::WININ, 0x03);
    p.write_io(reg::WINOUT, 0x23);
    let out = render(&mut p, &m, 0);
    assert_eq!((out[0], out[10]), (RED, 0));
}

#[test]
fn semi_transparent_obj_forces_alpha() {
    let mut m = Mem::new();
    m.solid_bg(1, 1, RED);
    for b in 0..32 {
        m.vram[OBJ_TILE + 32 + b] = 0x11;
    }
    m.obj_pal(1, WHITE);
    m.obj(0, 1 << 10, 0, 1); // semi-transparent
    let mut p = ppu_with(0x100 | 0x1000);
    p.write_io(reg::BG0CNT, 1 << 8);
    p.write_io(reg::BLDALPHA, 4 | (12 << 8));
    assert_eq!(render(&mut p, &m, 0)[0], WHITE);
    p.write_io(reg::BLDCNT, 0x100);
    assert_eq!(render(&mut p, &m, 0)[0], 0x1F | (7 << 5) | (7 << 10));
    // Works even where the window disables effects.
    p.write_io(reg::DISPCNT, 0x100 | 0x1000 | 0x2000);
    p.write_io(reg::WIN0V, 160);
    p.write_io(reg::WINOUT, 0x1F);
    assert_eq!(render(&mut p, &m, 0)[0], 0x1F | (7 << 5) | (7 << 10));
}

// ---- mosaic, green swap ----

#[test]
fn bg_mosaic() {
    let mut m = Mem::new();
    m.vram[32] = 0x21;
    m.vram[34] = 0x43;
    m.vram[32 + 4] = 0x55; // row 1
    m.vram16(0x800, 1);
    m.bg_pal(1, RED);
    m.bg_pal(3, GREEN);
    m.bg_pal(5, BLUE);
    let mut p = ppu_with(0x100);
    p.write_io(reg::BG0CNT, (1 << 8) | 0x40);
    p.write_io(reg::MOSAIC, 0x11); // 2x2
    let out = render(&mut p, &m, 1);
    assert_eq!(&out[..6], &[RED, RED, BACKDROP, BACKDROP, GREEN, GREEN]);
    p.write_io(reg::MOSAIC, 0);
    assert_eq!(render(&mut p, &m, 1)[0], BLUE);
}

#[test]
fn sprite_mosaic() {
    let mut m = Mem::new();
    m.vram[OBJ_TILE + 32] = 0x01;
    m.vram[OBJ_TILE + 32 + 4] = 0x10;
    m.obj_pal(1, RED);
    m.obj(0, 1 << 12, 0, 1);
    let mut p = ppu_with(0x1000);
    p.write_io(reg::MOSAIC, 0x1100);
    let out = render(&mut p, &m, 1);
    assert_eq!(&out[..2], &[RED, RED]);
}

#[test]
fn green_swap() {
    let mut m = Mem::new();
    m.vram16(0, GREEN);
    m.vram16(2, RED);
    let mut p = ppu_with(3 | 0x400);
    p.write_io(reg::GREENSWAP, 1);
    let out = render(&mut p, &m, 0);
    assert_eq!(&out[..2], &[0, RED | GREEN]);
}

// ---- robustness ----

#[test]
fn never_panics_on_garbage() {
    let mut seed = 0x1234_5678u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let mut m = Mem::new();
    for b in m
        .vram
        .iter_mut()
        .chain(m.oam.iter_mut())
        .chain(m.pal.iter_mut())
    {
        *b = rnd() as u8;
    }
    let mut out = [0u16; 240];
    for round in 0..64 {
        let mut p = Ppu::new();
        p.sprite_cycle_limit = round & 1 != 0;
        for off in (0..0x60).step_by(2) {
            p.write_io(off, rnd() as u16);
        }
        p.write_io(reg::DISPCNT, (rnd() as u16 & !0x80) | (round as u16 & 7));
        for line in [0, 1, 80, 159, 160, 227, 0xFFFF] {
            p.render_line(line, &m.vram, &m.oam, &m.pal, &mut out);
            p.render_line(line, &[], &[], &[], &mut out);
            p.render_line(line, &m.vram[..100], &m.oam[..7], &m.pal[..3], &mut out);
        }
        p.tick(rnd() % CYCLES_PER_FRAME);
        p.tick(u32::MAX / 4096);
    }
}

// ---- Save states ----

#[test]
fn snapshot_round_trip() {
    use retro_state::{Snapshot, StateError, StateReader, StateWriter};

    let mut ppu = Ppu::new();
    ppu.write_io(reg::DISPCNT, 0x0402);
    ppu.write_io(reg::DISPSTAT, 0x2038);
    ppu.write_io(reg::BG2PB, 0x0010);
    ppu.write_io(reg::BG2X_L, 0x1234);
    ppu.write_io(reg::BG0HOFS, 77);
    ppu.tick(CYCLES_PER_LINE * 3 + 500);
    let mut w = StateWriter::new();
    ppu.save(&mut w);
    let state = w.finish();

    let mut copy = Ppu::new();
    let mut r = StateReader::new(&state);
    copy.load(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!((copy.line(), copy.dot()), (3, 500));
    assert_eq!(copy.affine_ref(2), ppu.affine_ref(2));
    // Write-only registers came back too: the copy keeps running and
    // saves the same bytes.
    for _ in 0..300 {
        assert_eq!(copy.tick(777), ppu.tick(777));
    }
    let (mut a, mut b) = (StateWriter::new(), StateWriter::new());
    ppu.save(&mut a);
    copy.save(&mut b);
    assert_eq!(a.finish(), b.finish());

    // A dot past the end of the line is rejected.
    let mut bad = state.clone();
    let n = bad.len();
    bad[n - 4..].copy_from_slice(&CYCLES_PER_LINE.to_le_bytes());
    let mut r = StateReader::new(&bad);
    assert_eq!(
        Ppu::new().load(&mut r),
        Err(StateError::Invalid("PPU line or dot out of range"))
    );
}
