//! PPU timing, STAT interrupts and the scanline renderer.

use crate::*;

/// Fills tile `index` (at `$8000 + 16 * index` in the current VRAM bank)
/// with solid color `color` (0-3).
pub(super) fn solid_tile(ppu: &mut Ppu, base: u16, index: u16, color: u8) {
    let lo = if color & 1 != 0 { 0xFF } else { 0x00 };
    let hi = if color & 2 != 0 { 0xFF } else { 0x00 };
    for row in 0..8 {
        ppu.write_vram(base + index * 16 + row * 2, lo);
        ppu.write_vram(base + index * 16 + row * 2 + 1, hi);
    }
}

/// Runs from power-on (line 0, dot 3) until line `ly`
/// has been rendered (dot [`RENDER_DOT`]).
pub(super) fn render_to_line(ppu: &mut Ppu, ly: u32) {
    ppu.tick(ly * DOTS_PER_LINE + RENDER_DOT - LY_DOT);
}

/// Ticks until the PPU is at `dot` of `line` (at most two frames).
fn advance_to(ppu: &mut Ppu, line: u8, dot: u32) {
    for _ in 0..2 * DOTS_PER_FRAME {
        if ppu.line() == line && ppu.dot() == dot {
            return;
        }
        ppu.tick(1);
    }
    panic!("never reached line {line} dot {dot}");
}

pub(super) fn pixel(ppu: &Ppu, x: usize, y: usize) -> u32 {
    ppu.frame_buffer()[y * SCREEN_WIDTH + x]
}

/// A DMG PPU at line 0, dot 3 with LCDC = `$91` and BGP = `$E4`
/// (identity palette).
fn dmg() -> Ppu {
    let mut ppu = Ppu::new(false);
    ppu.write_register(0xFF47, 0xE4);
    ppu.write_register(0xFF48, 0xE4);
    ppu.write_register(0xFF49, 0x1B);
    ppu
}

pub(super) fn sprite(ppu: &mut Ppu, slot: u16, y: u8, x: u8, tile: u8, attr: u8) {
    let base = slot * 4;
    ppu.write_oam(base, y);
    ppu.write_oam(base + 1, x);
    ppu.write_oam(base + 2, tile);
    ppu.write_oam(base + 3, attr);
}

fn stat_mode(ppu: &Ppu) -> u8 {
    ppu.read_register(0xFF41) & 3
}

fn lyc_flag(ppu: &Ppu) -> bool {
    ppu.read_register(0xFF41) & stat::LYC_EQUAL != 0
}

// ---- Timing and STAT ----

#[test]
fn mode_sequence_over_a_line_and_frame() {
    let mut ppu = dmg();
    // Post-boot: dot 3 of line 0, where STAT reads mode 0 for one dot.
    assert_eq!(
        (ppu.line(), ppu.dot(), ppu.mode()),
        (0, LY_DOT, Mode::HBlank)
    );
    ppu.tick(1);
    assert_eq!(ppu.mode(), Mode::OamScan);
    ppu.tick(OAM_SCAN_DOTS - 1);
    assert_eq!(ppu.mode(), Mode::OamScan);
    ppu.tick(1);
    assert_eq!((ppu.dot(), stat_mode(&ppu)), (MODE3_DOT, 3));
    ppu.tick(MODE3_MIN_DOTS - 1);
    assert_eq!(ppu.mode(), Mode::Drawing);
    assert!(!ppu.take_hblank());
    ppu.tick(1);
    assert_eq!(ppu.mode(), Mode::HBlank);
    assert!(ppu.take_hblank());
    // LY changes at dot 3, STAT shows mode 0 until dot 4.
    advance_to(&mut ppu, 1, LY_DOT - 1);
    assert_eq!((ppu.ly(), ppu.mode()), (0, Mode::HBlank));
    ppu.tick(1);
    assert_eq!((ppu.ly(), ppu.mode()), (1, Mode::HBlank));
    ppu.tick(1);
    assert_eq!(ppu.mode(), Mode::OamScan);
    ppu.take_interrupts();
    // Line 144: LY at dot 2, VBlank at dot 5.
    advance_to(&mut ppu, 144, 2);
    assert_eq!((ppu.ly(), ppu.mode()), (144, Mode::HBlank));
    advance_to(&mut ppu, 144, 5);
    assert_eq!(ppu.mode(), Mode::VBlank);
    ppu.tick(8);
    assert_eq!(ppu.take_interrupts() & interrupt::VBLANK, interrupt::VBLANK);
    assert!(ppu.take_frame_ready());
    assert!(!ppu.take_frame_ready());
    advance_to(&mut ppu, 0, MODE2_DOT);
    assert_eq!((ppu.ly(), ppu.mode()), (0, Mode::OamScan));
    assert_eq!(ppu.frame_count(), 1);
}

#[test]
fn line_153_reads_ly_0_early() {
    let mut ppu = dmg();
    ppu.write_register(0xFF45, 153);
    advance_to(&mut ppu, 153, 2);
    assert_eq!(ppu.ly(), 153);
    assert!(!lyc_flag(&ppu));
    advance_to(&mut ppu, 153, 6);
    assert_eq!(ppu.ly(), 0);
    assert!(lyc_flag(&ppu), "LYC = 153 matches while LY reads 0");
    advance_to(&mut ppu, 153, 8);
    assert!(!lyc_flag(&ppu));
    ppu.write_register(0xFF45, 0);
    assert!(!lyc_flag(&ppu), "not compared yet");
    advance_to(&mut ppu, 153, 12);
    assert!(lyc_flag(&ppu), "LYC = 0");
    assert_eq!(ppu.mode(), Mode::VBlank);
}

/// Mode 3 length (STAT mode 3 dots) of line 1.
fn mode3_length(ppu: &mut Ppu) -> u32 {
    advance_to(ppu, 1, MODE3_DOT);
    let mut dots = 0;
    while ppu.mode() == Mode::Drawing {
        ppu.tick(1);
        dots += 1;
    }
    dots
}

#[test]
fn mode3_lengthens_with_scx_and_sprites() {
    let mut ppu = dmg();
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS);

    let mut ppu = dmg();
    ppu.write_register(0xFF40, 0x93);
    ppu.write_register(0xFF43, 3);
    // X = 8 sits at pixel 3 of BG fetch tile 1 (5 - 3 = 2 extra dots);
    // X = 50 at pixel 5 of tile 6 (no extra).
    sprite(&mut ppu, 0, 17, 8, 0, 0);
    sprite(&mut ppu, 1, 17, 50, 0, 0);
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS + 3 + 8 + 6);
}

/// Mode 3 penalty of objects at OAM X positions `xs` on line 1 (SCX =
/// 0, objects on).
fn obj_penalty(xs: &[u8]) -> u32 {
    let mut ppu = dmg();
    ppu.write_register(0xFF40, 0x93);
    for (slot, &x) in xs.iter().enumerate() {
        sprite(&mut ppu, slot as u16, 17, x, 0, 0);
    }
    mode3_length(&mut ppu) - MODE3_MIN_DOTS
}

#[test]
fn obj_penalties_follow_the_bg_fetch_tiles() {
    // Cases from Mooneye `intr_2_mode0_timing_sprites`.
    assert_eq!(obj_penalty(&[0]), 11);
    assert_eq!(obj_penalty(&[3]), 8);
    assert_eq!(obj_penalty(&[4]), 7);
    assert_eq!(obj_penalty(&[7]), 6);
    // Only the first object in a tile waits for the BG fetch.
    assert_eq!(obj_penalty(&[0; 10]), 11 + 9 * 6);
    assert_eq!(obj_penalty(&[0, 8]), 22);
    assert_eq!(
        obj_penalty(&[1, 1, 1, 1, 1, 161, 161, 161, 161, 161]),
        2 * (10 + 4 * 6)
    );
    // X >= 168 is scanned (and counts toward the 10) but never fetched.
    assert_eq!(obj_penalty(&[168; 10]), 0);
    assert_eq!(obj_penalty(&[167]), 6);
}

#[test]
fn dmg_objects_off_cost_nothing_cgb_still_fetches() {
    let mut ppu = dmg();
    sprite(&mut ppu, 0, 17, 8, 0, 0);
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS);
    let mut ppu = Ppu::new(true);
    sprite(&mut ppu, 0, 17, 8, 0, 0);
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS + 11);
}

#[test]
fn window_start_adds_6_dots() {
    let mut ppu = dmg();
    ppu.write_register(0xFF40, 0xB1);
    ppu.write_register(0xFF4B, 7 + 80);
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS + 6);
    // Objects over the window use the window's tile grid: screen X 84
    // (OAM X 92) is pixel 4 of window tile 0.
    let mut ppu = dmg();
    ppu.write_register(0xFF40, 0xB3);
    ppu.write_register(0xFF4B, 7 + 80);
    sprite(&mut ppu, 0, 17, 92, 0, 0);
    assert_eq!(mode3_length(&mut ppu), MODE3_MIN_DOTS + 6 + 7);
}

#[test]
fn lyc_interrupt_and_flag() {
    let mut ppu = dmg();
    ppu.write_register(0xFF45, 2);
    ppu.write_register(0xFF41, stat::LYC_INT);
    assert_eq!(ppu.read_register(0xFF41), 0x80 | stat::LYC_INT);
    ppu.take_interrupts();
    advance_to(&mut ppu, 2, MODE2_DOT - 1);
    assert!(!lyc_flag(&ppu));
    ppu.tick(1);
    assert!(lyc_flag(&ppu));
    ppu.tick(4);
    assert_eq!(ppu.take_interrupts(), interrupt::STAT);
    // The flag drops at dot 3 of the next line, without a new edge.
    advance_to(&mut ppu, 3, LY_DOT);
    assert!(!lyc_flag(&ppu));
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(ppu.take_interrupts(), 0);
}

#[test]
fn mode0_interrupt_each_line() {
    let mut ppu = dmg();
    ppu.write_register(0xFF41, stat::MODE0_INT);
    ppu.take_interrupts();
    let mut count = 0;
    for _ in 0..DOTS_PER_LINE * 3 {
        ppu.tick(1);
        if ppu.take_interrupts() & interrupt::STAT != 0 {
            count += 1;
        }
    }
    assert_eq!(count, 3);
}

#[test]
fn mode2_interrupt_once_per_line() {
    let mut ppu = dmg();
    ppu.write_register(0xFF41, stat::MODE2_INT);
    advance_to(&mut ppu, 5, 0);
    ppu.take_interrupts();
    ppu.tick(LY_DOT + 4);
    assert_eq!(ppu.take_interrupts(), interrupt::STAT);
    ppu.tick(DOTS_PER_LINE - LY_DOT - 8);
    assert_eq!(ppu.take_interrupts(), 0);
}

#[test]
fn stat_blocking_mode0_into_mode1() {
    // Mode 0 of line 143 holds the line high, so VBlank (mode 1) does
    // not cause a second rising edge.
    let mut ppu = dmg();
    ppu.write_register(0xFF41, stat::MODE0_INT | stat::MODE1_INT);
    advance_to(&mut ppu, 143, 300);
    assert_eq!(ppu.mode(), Mode::HBlank);
    ppu.take_interrupts();
    advance_to(&mut ppu, 144, 20);
    assert_eq!(ppu.mode(), Mode::VBlank);
    assert_eq!(ppu.take_interrupts(), interrupt::VBLANK, "no STAT edge");
}

#[test]
fn mode1_interrupt_without_blocking() {
    let mut ppu = dmg();
    ppu.write_register(0xFF41, stat::MODE1_INT);
    advance_to(&mut ppu, 144, 20);
    assert_eq!(ppu.take_interrupts(), interrupt::VBLANK | interrupt::STAT);
}

#[test]
fn lcd_off_resets_ly_and_paces_blank_frames() {
    let mut ppu = dmg();
    ppu.tick(5 * DOTS_PER_LINE + 100);
    ppu.write_register(0xFF40, 0x11);
    assert_eq!(ppu.read_register(0xFF44), 0);
    assert_eq!(stat_mode(&ppu), 0);
    ppu.tick(DOTS_PER_FRAME - 1);
    assert!(!ppu.take_frame_ready());
    ppu.tick(1);
    assert!(ppu.take_frame_ready());
    assert_eq!(ppu.ly(), 0);
    assert!(pixel(&ppu, 0, 0) == DMG_GREEN[0]);
}

/// Mooneye `lcdon_timing`: line 0 after LCD-on starts in mode 0, has no
/// mode 2 and is 449 dots long. Returns LY, STAT bits 0-2 and CPU reads
/// of OAM and VRAM `dots` after the LCD-on write.
fn after_lcd_on(dots: u32) -> (u8, u8, u8, u8) {
    let mut ppu = dmg();
    ppu.write_register(0xFF40, 0x11);
    ppu.write_register(0xFF40, 0x91);
    ppu.tick(dots);
    (
        ppu.ly(),
        ppu.read_register(0xFF41) & 0x07,
        ppu.cpu_read_oam(0xFE00),
        ppu.cpu_read_vram(0x8000),
    )
}

#[test]
fn lcd_on_line_0_timing() {
    assert_eq!(after_lcd_on(76), (0, 0x04, 0, 0));
    assert_eq!(after_lcd_on(80), (0, 0x07, 0xFF, 0xFF));
    assert_eq!(after_lcd_on(248), (0, 0x07, 0xFF, 0xFF));
    assert_eq!(after_lcd_on(252), (0, 0x04, 0, 0));
    assert_eq!(after_lcd_on(448), (0, 0x04, 0, 0));
    // Line 1 starts 449 dots in: LY at 452 with the LY = LYC flag
    // clear, mode 2 at 456, VRAM reads blocked from 532, mode 3 at 536,
    // mode 0 at 708.
    assert_eq!(after_lcd_on(452), (1, 0x00, 0xFF, 0));
    assert_eq!(after_lcd_on(456), (1, 0x02, 0xFF, 0));
    assert_eq!(after_lcd_on(532), (1, 0x02, 0xFF, 0xFF));
    assert_eq!(after_lcd_on(536), (1, 0x03, 0xFF, 0xFF));
    assert_eq!(after_lcd_on(708), (1, 0x00, 0, 0));
    assert_eq!(LCD_ON_LINE_DOTS, 449);
}

#[test]
fn vram_and_oam_blocking_by_mode() {
    let mut ppu = dmg();
    let write_both = |ppu: &mut Ppu, value: u8| {
        ppu.cpu_write_vram(0x8000, value);
        ppu.cpu_write_oam(0xFE00, value);
        (ppu.read_vram(0x8000), ppu.read_oam(0xFE00))
    };
    advance_to(&mut ppu, 1, LY_DOT);
    // OAM reads stop at dot 3, OAM writes at dot 4.
    assert_eq!(ppu.cpu_read_oam(0xFE00), 0xFF);
    assert_eq!(write_both(&mut ppu, 1), (1, 1));
    ppu.tick(1);
    assert_eq!(write_both(&mut ppu, 2), (2, 1));
    // VRAM reads stop at dot 80, where OAM writes briefly work again.
    advance_to(&mut ppu, 1, 80);
    assert_eq!(ppu.cpu_read_vram(0x8000), 0xFF);
    assert_eq!(write_both(&mut ppu, 3), (3, 3));
    advance_to(&mut ppu, 1, MODE3_DOT);
    assert_eq!(write_both(&mut ppu, 4), (3, 3));
    // Mode 0 opens both.
    advance_to(&mut ppu, 1, MODE3_DOT + MODE3_MIN_DOTS);
    assert_eq!(write_both(&mut ppu, 5), (5, 5));
    assert_eq!(
        (ppu.cpu_read_vram(0x8000), ppu.cpu_read_oam(0xFE00)),
        (5, 5)
    );
}

#[test]
fn cgb_palette_data_blocked_in_mode_3() {
    let mut ppu = Ppu::new(true);
    ppu.write_register(0xFF68, 0x80);
    advance_to(&mut ppu, 1, MODE3_DOT + 3);
    ppu.write_register(0xFF69, 0x12);
    assert_eq!(ppu.bg_palette_ram()[0], 0xFF, "write lost");
    assert_eq!(ppu.read_register(0xFF68), 0xC1, "index still advances");
    assert_eq!(ppu.read_register(0xFF69), 0xFF);
    advance_to(&mut ppu, 1, 300);
    ppu.write_register(0xFF69, 0x34);
    assert_eq!(ppu.bg_palette_ram()[1], 0x34);
}

/// Mooneye `stat_lyc_onoff`: the LY = LYC flag and interrupt source
/// freeze while the LCD is off and resume after LCD-on.
#[test]
fn lyc_flag_frozen_while_lcd_off() {
    let mut ppu = dmg();
    ppu.write_register(0xFF41, stat::LYC_INT);
    ppu.write_register(0xFF45, 0x90);
    advance_to(&mut ppu, 144, 10);
    ppu.write_register(0xFF40, 0x11);
    assert_eq!(ppu.read_register(0xFF41), 0xC4, "flag kept");
    ppu.write_register(0xFF45, 0x00);
    assert_eq!(ppu.read_register(0xFF41), 0xC4, "no compare while off");
    ppu.take_interrupts();
    ppu.write_register(0xFF40, 0x91);
    ppu.tick(4);
    // LY 0 = LYC 0: the source stays high, so no new edge.
    assert_eq!(ppu.read_register(0xFF41), 0xC4);
    assert_eq!(ppu.take_interrupts(), 0);

    // Flag clear while off, then LY = LYC after LCD-on: an edge.
    ppu.write_register(0xFF45, 1);
    ppu.write_register(0xFF40, 0x11);
    assert_eq!(ppu.read_register(0xFF41), 0xC0);
    ppu.write_register(0xFF45, 0);
    ppu.take_interrupts();
    ppu.write_register(0xFF40, 0x91);
    ppu.tick(4);
    assert_eq!(ppu.read_register(0xFF41), 0xC4);
    assert_eq!(ppu.take_interrupts(), interrupt::STAT);
}

// ---- Background and window ----

#[test]
fn background_tiles_with_bgp() {
    let mut ppu = dmg();
    solid_tile(&mut ppu, 0x8000, 1, 3);
    solid_tile(&mut ppu, 0x8000, 2, 1);
    ppu.write_vram(0x9800, 1);
    ppu.write_vram(0x9801, 2);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[3]);
    assert_eq!(pixel(&ppu, 8, 0), DMG_GREEN[1]);
    assert_eq!(pixel(&ppu, 16, 0), DMG_GREEN[0]);
    // BGP remaps: color 3 -> shade 0.
    ppu.write_register(0xFF47, 0x24);
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 0, 1), DMG_GREEN[0]);
    // Custom shades.
    ppu.set_dmg_shades(DMG_GREY);
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 8, 2), DMG_GREY[1]);
}

#[test]
fn signed_tile_data_and_second_map() {
    let mut ppu = dmg();
    // LCDC.4 = 0: tile $FF is at $8FF0, tile $00 at $9000.
    ppu.write_register(0xFF40, 0x80 | lcdc::BG_MAP | lcdc::BG_ENABLE);
    solid_tile(&mut ppu, 0x9000, 0, 2);
    solid_tile(&mut ppu, 0x8000, 0xFF, 3);
    ppu.write_vram(0x9C00, 0x00);
    ppu.write_vram(0x9C01, 0xFF);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[2]);
    assert_eq!(pixel(&ppu, 8, 0), DMG_GREEN[3]);
}

#[test]
fn scroll_wraps_around_the_map() {
    let mut ppu = dmg();
    solid_tile(&mut ppu, 0x8000, 1, 3);
    // Tile (31, 31) of the map.
    ppu.write_vram(0x9800 + 31 * 32 + 31, 1);
    ppu.write_register(0xFF43, 0xF8);
    ppu.write_register(0xFF42, 0xF8);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[3]);
    assert_eq!(pixel(&ppu, 7, 0), DMG_GREEN[3]);
    assert_eq!(pixel(&ppu, 8, 0), DMG_GREEN[0]);
}

#[test]
fn fine_scroll_hides_first_pixels() {
    let mut ppu = dmg();
    // Tile 1 row 0: only the leftmost pixel is color 1.
    ppu.write_vram(0x8010, 0x80);
    ppu.write_vram(0x9800, 1);
    ppu.write_register(0xFF43, 1);
    render_to_line(&mut ppu, 0);
    // SCX = 1 hides the first pixel.
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[0]);
    assert_eq!(pixel(&ppu, 159, 0), DMG_GREEN[0]);
}

#[test]
fn dmg_bg_enable_off_blanks_bg_and_window() {
    let mut ppu = dmg();
    solid_tile(&mut ppu, 0x8000, 0, 3);
    ppu.write_register(0xFF40, 0x80 | lcdc::TILE_DATA | lcdc::WINDOW_ENABLE);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[0]);
}

#[test]
fn window_position_and_internal_line_counter() {
    let mut ppu = dmg();
    solid_tile(&mut ppu, 0x8000, 1, 3);
    // Window map at $9C00: rows 0 and 1 use tiles 1 and 0.
    ppu.write_vram(0x9C00, 1);
    ppu.write_register(
        0xFF40,
        0x80 | lcdc::WINDOW_MAP | lcdc::WINDOW_ENABLE | lcdc::TILE_DATA | lcdc::BG_ENABLE,
    );
    ppu.write_register(0xFF4A, 2);
    ppu.write_register(0xFF4B, 7 + 80);
    render_to_line(&mut ppu, 1);
    assert_eq!(pixel(&ppu, 100, 1), DMG_GREEN[0], "above WY");
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 79, 2), DMG_GREEN[0], "left of WX");
    assert_eq!(pixel(&ppu, 80, 2), DMG_GREEN[3], "window row 0");
    // Hide the window for lines 3-6: its line counter pauses.
    ppu.write_register(0xFF4B, 200);
    ppu.tick(4 * DOTS_PER_LINE);
    ppu.write_register(0xFF4B, 7 + 80);
    // Lines 7..=13 continue window rows 1..=7 (tile 1), line 14 is row 8.
    ppu.tick(7 * DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 80, 13), DMG_GREEN[3]);
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 80, 14), DMG_GREEN[0], "window tile row 1");
}

#[test]
fn window_wx_below_7_shifts_left() {
    let mut ppu = dmg();
    // Window tile 1: leftmost 2 pixels color 3.
    ppu.write_vram(0x8010, 0xC0);
    ppu.write_vram(0x8011, 0xC0);
    ppu.write_vram(0x9C00, 1);
    ppu.write_register(
        0xFF40,
        0x80 | lcdc::WINDOW_MAP | lcdc::WINDOW_ENABLE | lcdc::TILE_DATA | lcdc::BG_ENABLE,
    );
    ppu.write_register(0xFF4B, 6);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[3], "window column 1");
    assert_eq!(pixel(&ppu, 1, 0), DMG_GREEN[0]);
}

// ---- Sprites ----

fn with_sprites(cgb: bool) -> Ppu {
    let mut ppu = if cgb { Ppu::new(true) } else { dmg() };
    ppu.write_register(
        0xFF40,
        0x80 | lcdc::TILE_DATA | lcdc::OBJ_ENABLE | lcdc::BG_ENABLE,
    );
    ppu
}

#[test]
fn sprite_draws_with_obp_and_transparency() {
    let mut ppu = with_sprites(false);
    // Tile 2: left half color 1, right half transparent.
    for row in 0..8 {
        ppu.write_vram(0x8020 + row * 2, 0xF0);
    }
    sprite(&mut ppu, 0, 16, 8, 2, 0);
    sprite(&mut ppu, 1, 16, 40, 2, 0x10);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[1], "OBP0 = $E4");
    assert_eq!(pixel(&ppu, 4, 0), DMG_GREEN[0], "transparent");
    assert_eq!(pixel(&ppu, 32, 0), DMG_GREEN[2], "OBP1 = $1B");
}

#[test]
fn sprite_flips_and_8x16() {
    let mut ppu = with_sprites(false);
    ppu.write_register(
        0xFF40,
        0x80 | lcdc::OBJ_SIZE | lcdc::OBJ_ENABLE | lcdc::BG_ENABLE,
    );
    // Tile 4 row 0 leftmost pixel color 3; tile 5 (bottom half) row 7
    // leftmost pixel color 1.
    ppu.write_vram(0x8040, 0x80);
    ppu.write_vram(0x8041, 0x80);
    ppu.write_vram(0x805E, 0x80);
    // Tile index bit 0 is ignored in 8x16 mode.
    sprite(&mut ppu, 0, 16, 8, 5, 0);
    sprite(&mut ppu, 1, 16, 40, 4, 0x60);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[3]);
    // X+Y flipped: line 0 shows bottom tile row 7, mirrored.
    assert_eq!(pixel(&ppu, 39, 0), DMG_GREEN[1]);
    ppu.tick(15 * DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 0, 15), DMG_GREEN[1]);
    assert_eq!(pixel(&ppu, 39, 15), DMG_GREEN[3]);
}

#[test]
fn ten_sprites_per_line() {
    let mut ppu = with_sprites(false);
    solid_tile(&mut ppu, 0x8000, 1, 3);
    for i in 0..12u16 {
        sprite(&mut ppu, i, 16, 8 + 8 * i as u8, 1, 0);
    }
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 9 * 8, 0), DMG_GREEN[3], "10th sprite");
    assert_eq!(pixel(&ppu, 10 * 8, 0), DMG_GREEN[0], "11th dropped");
}

#[test]
fn dmg_priority_by_x_then_oam_index() {
    let mut ppu = with_sprites(false);
    solid_tile(&mut ppu, 0x8000, 1, 1);
    solid_tile(&mut ppu, 0x8000, 2, 2);
    // Slot 0 at X=12, slot 1 at X=8: the smaller X wins the overlap.
    sprite(&mut ppu, 0, 16, 12, 2, 0);
    sprite(&mut ppu, 1, 16, 8, 1, 0);
    // Same X: the lower OAM index wins.
    sprite(&mut ppu, 2, 16, 60, 1, 0);
    sprite(&mut ppu, 3, 16, 60, 2, 0);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 5, 0), DMG_GREEN[1]);
    assert_eq!(pixel(&ppu, 9, 0), DMG_GREEN[2]);
    assert_eq!(pixel(&ppu, 52, 0), DMG_GREEN[1]);
}

#[test]
fn cgb_priority_by_oam_index() {
    let mut ppu = with_sprites(true);
    cgb_palette(&mut ppu, 0xFF6A, 0, [0x0000, 0x001F, 0x03E0, 0x7C00]);
    solid_tile(&mut ppu, 0x8000, 1, 1);
    solid_tile(&mut ppu, 0x8000, 2, 2);
    sprite(&mut ppu, 0, 16, 12, 2, 0);
    sprite(&mut ppu, 1, 16, 8, 1, 0);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 2, 0), 0xFF0000, "slot 1 alone");
    assert_eq!(pixel(&ppu, 6, 0), 0x00FF00, "slot 0 wins despite larger X");
    // OPRI bit 0 switches to DMG-style X priority.
    ppu.write_register(0xFF6C, 1);
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 6, 1), 0xFF0000);
}

#[test]
fn transparent_higher_priority_sprite_shows_lower_one() {
    let mut ppu = with_sprites(false);
    solid_tile(&mut ppu, 0x8000, 1, 3);
    // Slot 0 (wins) uses empty tile 0.
    sprite(&mut ppu, 0, 16, 8, 0, 0);
    sprite(&mut ppu, 1, 16, 8, 1, 0);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[3]);
}

#[test]
fn dmg_obj_behind_bg_shows_only_over_color_0() {
    let mut ppu = with_sprites(false);
    solid_tile(&mut ppu, 0x8000, 1, 3);
    solid_tile(&mut ppu, 0x8000, 2, 1);
    ppu.write_vram(0x9800, 2);
    sprite(&mut ppu, 0, 16, 8, 1, 0x80);
    sprite(&mut ppu, 1, 16, 16, 1, 0x80);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), DMG_GREEN[1], "BG color 1 covers it");
    assert_eq!(pixel(&ppu, 8, 0), DMG_GREEN[3], "BG color 0: sprite shows");
}

// ---- CGB ----

/// Writes CGB palette `index` through `spec_reg` (`$FF68` or `$FF6A`)
/// with auto-increment.
fn cgb_palette(ppu: &mut Ppu, spec_reg: u16, index: u8, colors: [u16; 4]) {
    ppu.write_register(spec_reg, 0x80 | (index * 8));
    for c in colors {
        ppu.write_register(spec_reg + 1, c as u8);
        ppu.write_register(spec_reg + 1, (c >> 8) as u8);
    }
}

#[test]
fn cgb_palette_auto_increment_and_read_back() {
    let mut ppu = Ppu::new(true);
    ppu.write_register(0xFF68, 0x80 | 0x3E);
    assert_eq!(ppu.read_register(0xFF68), 0xFE, "bit 6 reads 1");
    ppu.write_register(0xFF69, 0x11);
    ppu.write_register(0xFF69, 0x22);
    assert_eq!(ppu.read_register(0xFF68), 0xC0, "wrapped to 0");
    ppu.write_register(0xFF69, 0x33);
    assert_eq!(ppu.bg_palette_ram()[0x3E], 0x11);
    assert_eq!(ppu.bg_palette_ram()[0x3F], 0x22);
    assert_eq!(ppu.bg_palette_ram()[0x00], 0x33);
    // Without bit 7 the index stays; reads never increment.
    ppu.write_register(0xFF6A, 0x05);
    ppu.write_register(0xFF6B, 0x44);
    ppu.write_register(0xFF6B, 0x55);
    assert_eq!(ppu.read_register(0xFF6A), 0x45);
    assert_eq!(ppu.read_register(0xFF6B), 0x55);
    assert_eq!(ppu.read_register(0xFF6B), 0x55);
    assert_eq!(ppu.obj_palette_ram()[5], 0x55);
}

#[test]
fn rgb555_conversion() {
    assert_eq!(rgb555_to_rgb888(0x0000), 0x000000);
    assert_eq!(rgb555_to_rgb888(0x7FFF), 0xFFFFFF);
    assert_eq!(rgb555_to_rgb888(0x001F), 0xFF0000);
    assert_eq!(rgb555_to_rgb888(0x03E0), 0x00FF00);
    assert_eq!(rgb555_to_rgb888(0x7C00), 0x0000FF);
    assert_eq!(rgb555_to_rgb888(0x0010), 0x840000);
}

#[test]
fn cgb_bg_attributes_palette_bank_and_flip() {
    let mut ppu = Ppu::new(true);
    cgb_palette(&mut ppu, 0xFF68, 3, [0x0000, 0x001F, 0x03E0, 0x7C00]);
    // Tile 1 in VRAM bank 1: leftmost pixel of row 0 is color 3.
    ppu.write_register(0xFF4F, 1);
    ppu.write_vram(0x8010, 0x80);
    ppu.write_vram(0x8011, 0x80);
    // Attribute: palette 3, bank 1, X flip.
    ppu.write_vram(0x9800, 0x03 | 0x08 | 0x20);
    ppu.write_register(0xFF4F, 0);
    ppu.write_vram(0x9800, 1);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 7, 0), 0x0000FF, "flipped to the right edge");
    assert_eq!(pixel(&ppu, 0, 0), 0x000000, "palette 3 color 0");
    // Y flip: line 7 shows row 0.
    ppu.write_register(0xFF4F, 1);
    ppu.write_vram(0x9800, 0x03 | 0x08 | 0x40);
    ppu.tick(7 * DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 0, 7), 0x0000FF);
}

#[test]
fn cgb_bg_attribute_priority_and_master_priority() {
    let mut ppu = with_sprites(true);
    cgb_palette(&mut ppu, 0xFF68, 0, [0x7FFF, 0x001F, 0x001F, 0x001F]);
    cgb_palette(&mut ppu, 0xFF6A, 0, [0x0000, 0x03E0, 0x03E0, 0x03E0]);
    solid_tile(&mut ppu, 0x8000, 1, 1);
    // Map: tile 1 at column 0 with BG priority, column 1 without.
    ppu.write_vram(0x9800, 1);
    ppu.write_vram(0x9801, 1);
    ppu.write_vram(0x9802, 1);
    ppu.write_register(0xFF4F, 1);
    ppu.write_vram(0x9800, 0x80);
    ppu.write_register(0xFF4F, 0);
    sprite(&mut ppu, 0, 16, 8, 1, 0);
    sprite(&mut ppu, 1, 16, 16, 1, 0);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), 0xFF0000, "BG attribute priority");
    assert_eq!(pixel(&ppu, 8, 0), 0x00FF00, "sprite over BG");
    // LCDC.0 clear on CGB: sprites always on top, BG still drawn.
    ppu.write_register(0xFF40, 0x80 | lcdc::TILE_DATA | lcdc::OBJ_ENABLE);
    ppu.tick(DOTS_PER_LINE);
    assert_eq!(pixel(&ppu, 0, 1), 0x00FF00);
    assert_eq!(pixel(&ppu, 20, 1), 0xFF0000, "BG still drawn");
}

#[test]
fn cgb_sprite_uses_vram_bank_and_palette() {
    let mut ppu = with_sprites(true);
    cgb_palette(&mut ppu, 0xFF6A, 5, [0x0000, 0x7C00, 0x7C00, 0x7C00]);
    ppu.write_register(0xFF4F, 1);
    solid_tile(&mut ppu, 0x8000, 3, 1);
    ppu.write_register(0xFF4F, 0);
    sprite(&mut ppu, 0, 16, 8, 3, 0x08 | 0x05);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), 0x0000FF);
}

#[test]
fn cgb_registers_absent_on_dmg() {
    let mut ppu = dmg();
    ppu.write_register(0xFF4F, 1);
    ppu.write_register(0xFF68, 0x80);
    ppu.write_register(0xFF69, 0x12);
    for reg in [0xFF4F, 0xFF68, 0xFF69, 0xFF6A, 0xFF6B, 0xFF6C] {
        assert_eq!(ppu.read_register(reg), 0xFF);
    }
    ppu.write_vram(0x8000, 0x42);
    assert_eq!(ppu.vram()[0x2000], 0, "still bank 0");
}
