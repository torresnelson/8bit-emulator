use alloc::vec::Vec;

use super::blend;
use crate::ppu::{Ppu, SCREEN_WIDTH};

fn set_cgram(ppu: &mut Ppu, index: u8, color: u16) {
    ppu.write(0x21, index);
    ppu.write(0x22, color as u8);
    ppu.write(0x22, (color >> 8) as u8);
}

fn write16(ppu: &mut Ppu, reg: u8, value: u16) {
    ppu.write(reg, value as u8);
    ppu.write(reg, (value >> 8) as u8);
}

fn lit(ppu: &Ppu, n: usize) -> Vec<bool> {
    ppu.frame_buffer()[..n].iter().map(|&p| p != 0).collect()
}

/// 5-bit channel value as the frame buffer shows it at full brightness.
fn c5(v: u32) -> u32 {
    (v << 3) | (v >> 2)
}

/// Mode 1, BG1 map at word 0, BG1 tiles at word $1000, map entry 0 =
/// tile 1 palette 2; tile 1 row 0 = colors 1, 2, 3, 0, 0, ...; BG1
/// VOFS = -1 so display line 1 shows tile row 0; palette 2 colors 1-3
/// red, green, blue. Full brightness, BG1 on the main screen.
fn mode1_ppu() -> Ppu {
    let mut ppu = Ppu::new();
    ppu.write(0x00, 0x0F);
    ppu.write(0x05, 0x01);
    ppu.write(0x07, 0x00);
    ppu.write(0x0B, 0x01);
    write16(&mut ppu, 0x0E, 0x03FF);
    ppu.vram[0] = 0x0801;
    ppu.vram[0x1010] = (0b0110_0000 << 8) | 0b1010_0000;
    set_cgram(&mut ppu, 33, 0x001F);
    set_cgram(&mut ppu, 34, 0x03E0);
    set_cgram(&mut ppu, 35, 0x7C00);
    ppu.write(0x2C, 0x01);
    ppu
}

#[test]
fn blend_add_sub_half_clamp() {
    assert_eq!(blend(0x0010, 0x0008, false, false), 0x0018);
    assert_eq!(blend(0x0010, 0x0008, false, true), 0x000C);
    assert_eq!(blend(0x0010, 0x0008, true, false), 0x0008);
    assert_eq!(blend(0x0008, 0x0010, true, false), 0x0000);
    assert_eq!(blend(0x7FFF, 0x7FFF, false, false), 0x7FFF);
    assert_eq!(blend(0x7FFF, 0x7FFF, false, true), 0x7FFF);
}

#[test]
fn mode1_tile_renders_expected_pixels() {
    let mut ppu = mode1_ppu();
    ppu.render_line(1);
    let row = &ppu.frame_buffer()[..SCREEN_WIDTH];
    assert_eq!(&row[..4], &[0xFF0000, 0x00FF00, 0x0000FF, 0]);
    assert!(row[4..].iter().all(|&p| p == 0));
    // Line 2 shows tile row 1, which is empty.
    ppu.render_line(2);
    let row2 = &ppu.frame_buffer()[SCREEN_WIDTH..2 * SCREEN_WIDTH];
    assert!(row2.iter().all(|&p| p == 0));
    // Scrolling by one pixel moves the tile left; the tilemap wraps.
    write16(&mut ppu, 0x0D, 1);
    ppu.render_line(1);
    assert_eq!(&ppu.frame_buffer()[..3], &[0x00FF00, 0x0000FF, 0]);
    write16(&mut ppu, 0x0D, 0x3FF);
    ppu.render_line(1);
    assert_eq!(&ppu.frame_buffer()[..2], &[0, 0xFF0000]);
}

#[test]
fn horizontal_flip_and_16x16_tiles() {
    let mut ppu = mode1_ppu();
    ppu.vram[0] = 0x4801; // hflip
    ppu.render_line(1);
    assert_eq!(&ppu.frame_buffer()[5..8], &[0x0000FF, 0x00FF00, 0xFF0000]);
    // 16x16: entry tile 1 covers tiles 1, 2 (right), 17, 18 (below).
    ppu.vram[0] = 0x0801;
    ppu.write(0x05, 0x11);
    ppu.vram[0x1020] = 0x0080; // tile 2 row 0 pixel 0 = color 1
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[8], 0xFF0000);
}

#[test]
fn mode1_bg3_priority_bit() {
    let mut ppu = mode1_ppu();
    ppu.vram[0x1010] = 0x00FF; // BG1 row 0 all red, priority 0
    // BG3 (2bpp): map at $0800, tiles at $2000; entry priority 1, tile
    // 1, palette 0; row 0 pixel 0 = color 1 (white).
    ppu.write(0x09, 0x08);
    ppu.write(0x0C, 0x02);
    write16(&mut ppu, 0x12, 0x03FF);
    ppu.vram[0x800] = 0x2001;
    ppu.vram[0x2008] = 0x0080;
    set_cgram(&mut ppu, 1, 0x7FFF);
    ppu.write(0x2C, 0x05);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0xFF0000, "BG1 in front");
    ppu.write(0x05, 0x09);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0xFFFFFF, "BG3 high on top");
}

#[test]
fn layer_disabled_shows_backdrop() {
    let mut ppu = mode1_ppu();
    set_cgram(&mut ppu, 0, 0x7FFF);
    ppu.write(0x2C, 0x00);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0xFFFFFF);
}

#[test]
fn brightness_scales_output() {
    let mut ppu = mode1_ppu();
    ppu.write(0x00, 0x07);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0x770000);
    ppu.write(0x00, 0x8F);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0, "force blank");
}

#[test]
fn color_math_add_half_and_subtract() {
    let mut ppu = mode1_ppu();
    set_cgram(&mut ppu, 33, 16); // red 16
    ppu.write(0x32, 0x20 | 8); // fixed red 8
    ppu.write(0x31, 0x01); // add, BG1
    ppu.render_line(1);
    let red = |p: u32| p >> 16;
    assert_eq!(red(ppu.frame_buffer()[0]), c5(24));
    ppu.write(0x31, 0x41); // add + half
    ppu.render_line(1);
    assert_eq!(red(ppu.frame_buffer()[0]), c5(12));
    ppu.write(0x31, 0x81); // subtract
    ppu.render_line(1);
    assert_eq!(red(ppu.frame_buffer()[0]), c5(8));
    // Add clamps at 31.
    ppu.write(0x32, 0x20 | 31);
    ppu.write(0x31, 0x01);
    ppu.render_line(1);
    assert_eq!(red(ppu.frame_buffer()[0]), 0xFF);
    // Backdrop math is bit 5; pixel 4 shows the (black) backdrop.
    ppu.write(0x31, 0x20);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[4], 0xFF0000);
    assert_eq!(red(ppu.frame_buffer()[0]), c5(16), "BG1 not selected");
}

#[test]
fn color_math_with_sub_screen() {
    let mut ppu = mode1_ppu();
    // Sub screen: BG2 with tile 1 palette 3 (same tile data as BG1).
    ppu.write(0x08, 0x04); // BG2 map at $0400
    ppu.write(0x0B, 0x11); // BG2 tiles at $1000 too
    write16(&mut ppu, 0x10, 0x03FF);
    ppu.vram[0x400] = 0x0C01;
    set_cgram(&mut ppu, 49, 0x7C00); // palette 3 color 1 = blue
    ppu.write(0x2D, 0x02);
    ppu.write(0x30, 0x02); // add the sub screen
    ppu.write(0x31, 0x41); // add + half on BG1
    ppu.render_line(1);
    // Pixel 0: red (31) + blue (31), halved => 15 each.
    assert_eq!(ppu.frame_buffer()[0], (c5(15) << 16) | c5(15));
    // Pixel 3: main is the backdrop (not selected), unchanged.
    assert_eq!(ppu.frame_buffer()[3], 0);
    // Sub pixel transparent => fixed color, no halving.
    ppu.vram[0x400] = 0;
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0xFF0000);
}

#[test]
fn window_masks_main_screen() {
    let mut ppu = mode1_ppu();
    ppu.vram[0x1010] = 0x00FF; // row 0 all color 1 (red)
    ppu.write(0x26, 2);
    ppu.write(0x27, 4);
    ppu.write(0x23, 0x02); // BG1: window 1 enabled
    ppu.write(0x2E, 0x01); // apply on main
    ppu.render_line(1);
    assert_eq!(
        lit(&ppu, 8),
        [true, true, false, false, false, true, true, true]
    );
    // Inverted: only 2..=4 visible.
    ppu.write(0x23, 0x03);
    ppu.render_line(1);
    assert_eq!(
        lit(&ppu, 8),
        [false, false, true, true, true, false, false, false]
    );
    // Window 2 at 4..=6, AND logic: only pixel 4 masked.
    ppu.write(0x28, 4);
    ppu.write(0x29, 6);
    ppu.write(0x23, 0x0A);
    ppu.write(0x2A, 0x01);
    ppu.render_line(1);
    assert_eq!(
        lit(&ppu, 8),
        [true, true, true, true, false, true, true, true]
    );
    // XOR: 2, 3, 5, 6 masked.
    ppu.write(0x2A, 0x02);
    ppu.render_line(1);
    assert_eq!(
        lit(&ppu, 8),
        [true, true, false, false, true, false, false, true]
    );
    // TMW off: the window has no effect.
    ppu.write(0x2E, 0x00);
    ppu.render_line(1);
    assert!(lit(&ppu, 8).iter().all(|&b| b));
}

#[test]
fn color_window_clips_to_black() {
    let mut ppu = mode1_ppu();
    ppu.vram[0x1010] = 0x00FF;
    ppu.write(0x26, 0);
    ppu.write(0x27, 1);
    ppu.write(0x25, 0x20); // color window: window 1 enabled
    ppu.write(0x30, 0x80); // force black inside the color window
    ppu.render_line(1);
    assert_eq!(&ppu.frame_buffer()[..3], &[0, 0, 0xFF0000]);
}

#[test]
fn mosaic_repeats_pixels() {
    let mut ppu = mode1_ppu();
    ppu.write(0x06, 0x11); // size 2, BG1
    ppu.render_line(1);
    assert_eq!(
        &ppu.frame_buffer()[..4],
        &[0xFF0000, 0xFF0000, 0x0000FF, 0x0000FF]
    );
}

fn place_sprite(ppu: &mut Ppu, i: usize, x: u8, y: u8, tile: u8, attr: u8) {
    ppu.oam[i * 4..i * 4 + 4].copy_from_slice(&[x, y, tile, attr]);
}

fn hide_sprites(ppu: &mut Ppu) {
    for i in 0..128 {
        ppu.oam[i * 4 + 1] = 0xF0;
    }
}

#[test]
fn sprite_renders_over_background_by_priority() {
    let mut ppu = mode1_ppu();
    hide_sprites(&mut ppu);
    ppu.vram[0x1010] = 0x00FF; // BG1 row 0 all red (priority 0)
    // OBJ tiles at word 0; tile 2 row 0 pixel 0 = color 1.
    ppu.vram[0x20] = 0x0080;
    set_cgram(&mut ppu, 129, 0x7FFF);
    place_sprite(&mut ppu, 0, 3, 1, 2, 0x00); // palette 0, priority 0
    ppu.write(0x2C, 0x11);
    ppu.render_line(1);
    // Mode 1: BG1 priority 0 tiles are in front of OBJ priority 0.
    assert_eq!(ppu.frame_buffer()[3], 0xFF0000);
    place_sprite(&mut ppu, 0, 3, 1, 2, 0x10); // priority 1: still behind
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0xFF0000);
    place_sprite(&mut ppu, 0, 3, 1, 2, 0x20); // priority 2: in front
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0xFFFFFF);
    // Horizontal flip moves the pixel to the sprite's right edge.
    place_sprite(&mut ppu, 0, 3, 1, 2, 0x60);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[10], 0xFFFFFF);
    assert_eq!(ppu.frame_buffer()[3], 0xFF0000);
    // Lower OAM index wins between sprites, whatever their priority.
    set_cgram(&mut ppu, 145, 0x03E0);
    place_sprite(&mut ppu, 0, 3, 1, 2, 0x20);
    place_sprite(&mut ppu, 1, 3, 1, 2, 0x32); // palette 1, priority 3
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0xFFFFFF);
    // Sprites with X bit 8 set start left of the screen.
    hide_sprites(&mut ppu);
    place_sprite(&mut ppu, 0, 0xFE, 1, 2, 0x60); // x = -2, hflip
    ppu.oam[0x200] = 0x01;
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[5], 0xFFFFFF);
}

#[test]
fn sprite_range_and_time_over() {
    let mut ppu = mode1_ppu();
    hide_sprites(&mut ppu);
    ppu.write(0x2C, 0x10);
    for i in 0..33 {
        place_sprite(&mut ppu, i, (i * 4) as u8, 1, 0, 0);
    }
    ppu.render_line(1);
    assert!(ppu.range_over);
    assert!(!ppu.time_over);
    // 16x16 sprites (OBSEL size 0, large): 2 slivers each, 18 of them =
    // 36 slivers > 34.
    let mut ppu = mode1_ppu();
    hide_sprites(&mut ppu);
    ppu.write(0x2C, 0x10);
    for i in 0..18 {
        place_sprite(&mut ppu, i, (i * 8) as u8, 1, 0, 0);
        ppu.oam[0x200 + i / 4] |= 2 << ((i % 4) * 2);
    }
    ppu.render_line(1);
    assert!(!ppu.range_over);
    assert!(ppu.time_over);
}

#[test]
fn mode7_identity_matrix() {
    let mut ppu = Ppu::new();
    ppu.write(0x00, 0x0F);
    ppu.write(0x05, 0x07);
    write16(&mut ppu, 0x1B, 0x0100);
    write16(&mut ppu, 0x1E, 0x0100);
    // Map entry (0, 0) = tile 1; tile 1 pixel (3, 1) = color 5.
    ppu.vram[0] = 0x0001;
    ppu.vram[64 + 8 + 3] = 0x0500;
    set_cgram(&mut ppu, 5, 0x001F);
    ppu.write(0x2C, 0x01);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0xFF0000);
    assert_eq!(ppu.frame_buffer()[2], 0);
    // Screen H flip mirrors x.
    ppu.write(0x1A, 0x01);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[252], 0xFF0000);
    // Scrolled by -1024: wraps back to the same tile...
    ppu.write(0x1A, 0x00);
    write16(&mut ppu, 0x0D, 0x1C00);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0xFF0000);
    // ...unless M7SEL says outside is transparent.
    ppu.write(0x1A, 0x80);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[3], 0);
}

/// Mode 5, BG1 on main and sub screen, tiles at word $1000; map entry
/// 0 = tile 1 (16 hi-res pixels: tiles 1 and 2); color 1 red, 2 green.
fn mode5_ppu() -> Ppu {
    let mut ppu = Ppu::new();
    ppu.write(0x00, 0x0F);
    ppu.write(0x05, 0x05);
    ppu.write(0x0B, 0x01);
    write16(&mut ppu, 0x0E, 0x03FF);
    ppu.vram[0] = 0x0001;
    set_cgram(&mut ppu, 1, 0x001F);
    set_cgram(&mut ppu, 2, 0x03E0);
    ppu.write(0x2C, 0x01);
    ppu.write(0x2D, 0x01);
    ppu
}

#[test]
fn hires_mode5_outputs_512_pixels_sub_even_main_odd() {
    let mut ppu = mode5_ppu();
    // Tile 1 row 0: hi-res pixel 0 color 1, pixel 1 color 2.
    ppu.vram[0x1010] = 0x4080;
    ppu.render_line(1);
    assert_eq!(ppu.width(), 512);
    assert_eq!(&ppu.frame_buffer()[..4], &[0xFF0000, 0x00FF00, 0, 0]);
    // BG1 only on the main screen: even pixels show the backdrop.
    ppu.write(0x2D, 0x00);
    ppu.render_line(1);
    assert_eq!(&ppu.frame_buffer()[..2], &[0, 0x00FF00]);
}

#[test]
fn pseudo_hires_shows_sub_then_main_screen() {
    let mut ppu = mode1_ppu();
    ppu.write(0x33, 0x08);
    // BG1 on the main screen only; the sub screen shows backdrop 0.
    set_cgram(&mut ppu, 0, 0x7C00);
    ppu.render_line(1);
    assert_eq!(ppu.width(), 512);
    assert_eq!(
        &ppu.frame_buffer()[..4],
        &[0x0000FF, 0xFF0000, 0x0000FF, 0x00FF00]
    );
}

#[test]
fn hires_line_widens_earlier_lines_of_the_frame() {
    let mut ppu = mode1_ppu();
    ppu.render_line(1);
    assert_eq!(ppu.width(), 256);
    assert_eq!(&ppu.frame_buffer()[..3], &[0xFF0000, 0x00FF00, 0x0000FF]);
    ppu.write(0x33, 0x08);
    ppu.render_line(2);
    ppu.write(0x33, 0x00);
    ppu.render_line(3);
    assert_eq!(ppu.width(), 512);
    let fb = ppu.frame_buffer();
    assert_eq!(fb.len(), 512 * 224);
    assert_eq!(&fb[..4], &[0xFF0000, 0xFF0000, 0x00FF00, 0x00FF00]);
    // Line 3 (row 2) was drawn at 256 and doubled.
    assert_eq!(fb[2 * 512 + 4], fb[2 * 512 + 5]);
    // A new frame without hi-res lines is 256 wide again.
    ppu.frame_start();
    assert_eq!(ppu.width(), 256);
}

#[test]
fn interlace_weaves_fields_into_448_lines() {
    let mut ppu = mode1_ppu();
    ppu.write(0x33, 0x01);
    ppu.frame_start();
    assert_eq!((ppu.width(), ppu.height()), (256, 448));
    // First interlaced frame: the line fills both field rows.
    ppu.render_line(1);
    let fb = ppu.frame_buffer();
    assert_eq!(fb[0], 0xFF0000);
    assert_eq!(fb[256], 0xFF0000);
    // Next frame: only this field's row changes.
    set_cgram(&mut ppu, 33, 0x7C00);
    ppu.frame_start();
    ppu.render_line(1);
    let row = usize::from(ppu.field);
    let fb = ppu.frame_buffer();
    assert_eq!(fb[row * 256], 0x0000FF);
    assert_eq!(fb[(1 - row) * 256], 0xFF0000);
    // Interlace off: back to 224 lines.
    ppu.write(0x33, 0x00);
    ppu.frame_start();
    assert_eq!(ppu.height(), 224);
}

#[test]
fn interlaced_mode5_fetches_line_2v_plus_field() {
    let mut ppu = mode5_ppu();
    ppu.write(0x33, 0x01);
    // Map row 0: tile 1. Row 0 of tile 1 is color 1 at pixel 0 (red),
    // row 1 is color 2 at pixel 0 (green). VOFS = -1 (line 1 => y 0
    // without interlace).
    ppu.vram[0x1010] = 0x0080;
    ppu.vram[0x1011] = 0x8000;
    for field in [false, true] {
        ppu.frame_start();
        if ppu.field != field {
            ppu.frame_start();
        }
        ppu.render_line(1);
        // Line 1 fetches BG line 2 + field - 1 (VOFS) = 1 + field: tile
        // row 1 for field 0, row 2 (empty) for field 1.
        let row = usize::from(field);
        let px = ppu.frame_buffer()[row * 512];
        assert_eq!(px, if field { 0 } else { 0x00FF00 }, "field {field}");
    }
}

#[test]
fn obj_interlace_draws_every_other_row_per_field() {
    let mut ppu = Ppu::new();
    ppu.write(0x00, 0x0F);
    ppu.write(0x2C, 0x10);
    // Every sprite: 8x8 at (0, 0), tile 0, priority 3. Tile row 2 pixel
    // 0 is color 1 (red), row 3 pixel 0 color 2 (green).
    for i in 0..128 {
        ppu.oam[i * 4 + 3] = 0x30;
    }
    ppu.vram[2] = 0x0080;
    ppu.vram[3] = 0x8000;
    set_cgram(&mut ppu, 129, 0x001F);
    set_cgram(&mut ppu, 130, 0x03E0);
    ppu.write(0x33, 0x02);
    for (field, color) in [(false, 0xFF0000), (true, 0x00FF00)] {
        ppu.field = field;
        // Line 1 is sprite line 1, which shows row 2 + field.
        ppu.render_line(1);
        assert_eq!(ppu.frame_buffer()[0], color, "field {field}");
    }
    // Half height: sprite line 4 is past the 4 lines on screen.
    ppu.vram[0..8].fill(0xFFFF);
    set_cgram(&mut ppu, 131, 0x7FFF);
    ppu.render_line(4);
    assert_eq!(ppu.frame_buffer()[3 * 256], 0);
    ppu.write(0x33, 0x00);
    ppu.render_line(4);
    assert_ne!(ppu.frame_buffer()[3 * 256], 0);
}
