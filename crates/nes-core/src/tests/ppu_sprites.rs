//! Dot-level sprite evaluation, fetch and output unit tests (NESdev
//! "PPU sprite evaluation", AccuracyCoin's sprite pages).

use super::*;

/// [`render_setup`] with every sprite hidden, rendering on and one
/// frame run so the next frame starts from a known state.
fn sprite_setup() -> (Ppu, Cartridge) {
    let (mut ppu, mut cart) = render_setup(0);
    hide_sprites(&mut ppu, &mut cart);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    render(&mut ppu, &mut cart);
    (ppu, cart)
}

/// Runs to the end of the frame (vblank start) and returns the sprite 0
/// hit flag.
fn frame_hit(ppu: &mut Ppu, cart: &mut Cartridge) -> bool {
    tick_until(ppu, cart, 241, 2);
    ppu.status() & status::SPRITE_ZERO_HIT != 0
}

#[test]
fn first_sprite_evaluated_is_sprite_zero() {
    let (mut ppu, mut cart) = sprite_setup();
    // Background tile at column 10, row 5 (x 80-87, y 40-47).
    ppu.vram_write(0x2000 + 5 * 32 + 10, 1, &mut cart);
    // Sprite 32 over the tile; sprite 0 hidden.
    set_sprite(&mut ppu, &mut cart, 32, [39, 1, 0, 80]);
    render(&mut ppu, &mut cart);
    assert_eq!(ppu.status() & status::SPRITE_ZERO_HIT, 0, "not sprite 0");
    // Evaluation of line 39 starts at OAMADDR = $80: sprite 32 is the
    // first sprite processed, so it counts as sprite 0 on line 40.
    tick_until(&mut ppu, &mut cart, 39, 60);
    ppu.write_register(3, 0x80, &mut cart);
    tick_until(&mut ppu, &mut cart, 40, 0);
    assert_eq!(ppu.oam_addr(), 0, "reset during the sprite fetches");
    assert!(frame_hit(&mut ppu, &mut cart));
    assert_eq!(pixel(&ppu, 80, 40), RED);
}

#[test]
fn misaligned_evaluation_reads_bytes_as_a_sprite() {
    let (mut ppu, mut cart) = sprite_setup();
    // Starting at OAMADDR = 1, bytes 1-4 read as Y, tile, attributes
    // and X: Y = 99 (line 100), tile 1, attributes 0, X = 120.
    set_sprite(&mut ppu, &mut cart, 0, [0xFF, 99, 1, 0]);
    set_sprite(&mut ppu, &mut cart, 1, [120, 0xFF, 0, 0]);
    tick_until(&mut ppu, &mut cart, 99, 60);
    ppu.write_register(3, 1, &mut cart);
    tick_until(&mut ppu, &mut cart, 101, 0);
    assert_eq!(pixel(&ppu, 120, 100), RED);
    assert_eq!(pixel(&ppu, 119, 100), BACKDROP);
}

#[test]
fn overflow_scan_reads_the_wrong_byte_as_y() {
    // blargg's `4.Obscure` case: sprites 0-7 on line 60, sprite 8 not;
    // then the second byte of sprite 9 is taken as its Y.
    let (mut ppu, mut cart) = sprite_setup();
    for n in 0..8 {
        set_sprite(&mut ppu, &mut cart, n, [60, 1, 0, n * 10]);
    }
    set_sprite(&mut ppu, &mut cart, 9, [0xFF, 58, 0xFF, 0xFF]);
    render(&mut ppu, &mut cart);
    assert_ne!(ppu.status() & status::SPRITE_OVERFLOW, 0);
    // With that byte out of range too there is no overflow.
    set_sprite(&mut ppu, &mut cart, 9, [0xFF, 0xF0, 0xFF, 0xFF]);
    render(&mut ppu, &mut cart);
    assert_eq!(ppu.status() & status::SPRITE_OVERFLOW, 0);
}

#[test]
fn overflow_is_set_during_evaluation() {
    let (mut ppu, mut cart) = sprite_setup();
    for n in 0..9 {
        set_sprite(&mut ppu, &mut cart, n, [60, 1, 0, n * 10]);
    }
    // 8 sprites copied over dots 65-128, the 9th Y read on dot 129 and
    // found in range on dot 130.
    tick_until(&mut ppu, &mut cart, 60, 130);
    assert_eq!(ppu.status() & status::SPRITE_OVERFLOW, 0);
    ppu.tick(&mut cart);
    assert_ne!(ppu.status() & status::SPRITE_OVERFLOW, 0);
}

#[test]
fn sprite_height_is_checked_again_at_fetch_time() {
    let (mut ppu, mut cart) = sprite_setup();
    // 8x16 sprite with tile index $02 (tiles 2 and 3 of `$0000`, tile 3
    // made solid color 1 here) at Y = 34: its row 15 lands on line 50.
    for row in 0..8 {
        cart.chr_write(48 + row, 0xFF);
    }
    set_sprite(&mut ppu, &mut cart, 0, [34, 0x02, 0, 100]);
    ppu.write_register(0, ctrl::SPRITE_8X16, &mut cart);
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 100, 50), RED, "row 15 drawn on line 50");

    // Back to 8x8 at the start of line 49's HBlank: the sprite was found
    // in range during evaluation, but the fetch drops it.
    tick_until(&mut ppu, &mut cart, 49, 258);
    ppu.write_register(0, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 51, 0);
    assert_eq!(pixel(&ppu, 100, 50), BACKDROP);

    // After slot 0's fetch (dot 280) the change no longer matters.
    ppu.write_register(0, ctrl::SPRITE_8X16, &mut cart);
    tick_until(&mut ppu, &mut cart, 49, 280);
    ppu.write_register(0, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 51, 0);
    assert_eq!(pixel(&ppu, 100, 50), RED);
}

#[test]
fn pre_render_fetch_draws_stale_secondary_oam_on_line_0() {
    let (mut ppu, mut cart) = sprite_setup();
    // Line 2's evaluation puts a Y = 0 sprite in secondary OAM; rendering
    // then stays off until the pre-render line, which fetches it checked
    // against line 261 & 255 = 5: row 5 of the sprite shows on line 0.
    cart.chr_write(16 + 5, 0x80);
    for row in [0, 1, 2, 3, 4, 6, 7] {
        cart.chr_write(16 + row, 0);
    }
    set_sprite(&mut ppu, &mut cart, 0, [0, 1, 0, 64]);
    tick_until(&mut ppu, &mut cart, 2, 300);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 261, 100);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 1, 0);
    assert_eq!(pixel(&ppu, 64, 0), RED);
    assert_eq!(pixel(&ppu, 65, 0), BACKDROP);

    // With rendering on all along, line 239 left nothing in range.
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 64, 0), BACKDROP);
}

/// One frame of the stale secondary OAM setup above, which puts a
/// sprite on line 0: rendering off after line 2's evaluation, on again
/// on the pre-render line. Stops on line 1 and returns whether the
/// pre-render line skipped its last dot (odd frames).
fn line_0_sprite_frame(ppu: &mut Ppu, cart: &mut Cartridge) -> bool {
    tick_until(ppu, cart, 2, 300);
    ppu.write_register(1, 0, cart);
    tick_until(ppu, cart, 261, 100);
    ppu.write_register(1, SHOW_ALL, cart);
    tick_until(ppu, cart, 261, 339);
    ppu.tick(cart);
    let skipped = ppu.scanline() == 0;
    tick_until(ppu, cart, 1, 0);
    skipped
}

#[test]
fn skipped_dot_draws_line_0_sprites_first_pixel_at_x_0() {
    let (mut ppu, mut cart) = sprite_setup();
    // Sprite 0 at X 64 with pixels 0 and 1 opaque in row 5 (line 0),
    // and a solid background tile at x 0-7.
    cart.chr_write(16 + 5, 0xC0);
    for row in [0, 1, 2, 3, 4, 6, 7] {
        cart.chr_write(16 + row, 0);
    }
    for row in 0..8 {
        cart.chr_write(32 + row, 0xFF);
        cart.chr_write(40 + row, 0);
    }
    ppu.vram_write(0x2000, 2, &mut cart);
    set_sprite(&mut ppu, &mut cart, 0, [0, 1, 0, 64]);
    let mut seen = [false; 2];
    for _ in 0..2 {
        let skipped = line_0_sprite_frame(&mut ppu, &mut cart);
        seen[usize::from(skipped)] = true;
        let hit = ppu.status() & status::SPRITE_ZERO_HIT != 0;
        if skipped {
            // Composite 2C02 (NESdev forum thread 26291): pixel 0 at
            // x 0, where it hits the background, nothing at x 64,
            // pixel 1 in place.
            assert_eq!(pixel(&ppu, 0, 0), RED);
            assert_eq!(pixel(&ppu, 64, 0), BACKDROP);
            assert!(hit);
        } else {
            assert_eq!(pixel(&ppu, 0, 0), BLUE);
            assert_eq!(pixel(&ppu, 64, 0), RED);
            assert!(!hit);
        }
        assert_eq!(pixel(&ppu, 1, 0), BLUE);
        assert_eq!(pixel(&ppu, 65, 0), RED);
        assert_eq!(pixel(&ppu, 66, 0), BACKDROP);
    }
    assert_eq!(seen, [true, true], "one frame of each parity");
}

#[test]
fn skipped_dot_leaves_x_0_sprites_alone() {
    let (mut ppu, mut cart) = sprite_setup();
    cart.chr_write(16 + 5, 0xC0);
    for row in [0, 1, 2, 3, 4, 6, 7] {
        cart.chr_write(16 + row, 0);
    }
    set_sprite(&mut ppu, &mut cart, 0, [0, 1, 0, 0]);
    for _ in 0..2 {
        line_0_sprite_frame(&mut ppu, &mut cart);
        assert_eq!(pixel(&ppu, 0, 0), RED);
        assert_eq!(pixel(&ppu, 1, 0), RED);
        assert_eq!(pixel(&ppu, 2, 0), BACKDROP);
    }
}

#[test]
fn sprite_shifters_keep_stale_data_through_forced_blank() {
    let (mut ppu, mut cart) = sprite_setup();
    // Sprite on line 10 at x 48, loaded during line 9's fetches.
    set_sprite(&mut ppu, &mut cart, 0, [9, 1, 0, 48]);
    tick_until(&mut ppu, &mut cart, 10, 0);
    ppu.write_register(1, 0, &mut cart);
    // Forced blank over dot 339 of lines 10-19: the counter reached 0 on
    // line 10 but nothing shifted, so the sprite shows from x 0 when
    // rendering resumes on line 20.
    tick_until(&mut ppu, &mut cart, 19, 340);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 21, 0);
    for x in 0..8 {
        assert_eq!(pixel(&ppu, x, 20), RED, "x {x}");
    }
    assert_eq!(pixel(&ppu, 8, 20), BACKDROP);
    assert_eq!(pixel(&ppu, 48, 20), BACKDROP);
}

#[test]
fn sprite_counters_run_during_forced_blank() {
    let (mut ppu, mut cart) = sprite_setup();
    set_sprite(&mut ppu, &mut cart, 0, [9, 1, 0, 48]);
    // Off for pixels 10-29 of line 10: the counter keeps running, so the
    // sprite still starts at x 48.
    tick_until(&mut ppu, &mut cart, 10, 11);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 10, 31);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 11, 0);
    assert_eq!(pixel(&ppu, 47, 10), BACKDROP);
    assert_eq!(pixel(&ppu, 48, 10), RED);
    assert_eq!(pixel(&ppu, 55, 10), RED);
    assert_eq!(pixel(&ppu, 56, 10), BACKDROP);
}

#[test]
fn oamdata_reads_secondary_oam_at_the_end_of_a_line() {
    let (mut ppu, mut cart) = sprite_setup();
    // Nothing in range: every Y evaluated is copied to secondary OAM
    // slot 0, so it ends up holding sprite 63's.
    set_sprite(&mut ppu, &mut cart, 63, [0x5A, 0, 0, 0]);
    set_sprite(&mut ppu, &mut cart, 0, [0xF0, 0, 0, 0]);
    tick_until(&mut ppu, &mut cart, 0, 324);
    assert_eq!(ppu.read_register(4, &mut cart), 0x5A);
    // Without rendering OAMDATA reads OAM at OAMADDR.
    ppu.write_register(1, 0, &mut cart);
    ppu.write_register(3, 0, &mut cart);
    assert_eq!(ppu.read_register(4, &mut cart), 0xF0);
}

#[test]
fn rendering_changes_reach_the_pipelines_one_dot_late() {
    let (mut ppu, mut cart) = sprite_setup();
    // Turning rendering off just before dot 256: that dot still renders
    // and increments fine Y.
    tick_until(&mut ppu, &mut cart, 10, 256);
    let fine_y = |ppu: &Ppu| ppu.vram_addr() >> 12;
    let y = fine_y(&ppu);
    ppu.write_register(1, 0, &mut cart);
    ppu.tick(&mut cart);
    assert_eq!(fine_y(&ppu), y + 1);
    // Turning it back on just before dot 256 of a later line: that dot
    // still runs in forced blank, so fine Y stays.
    tick_until(&mut ppu, &mut cart, 12, 256);
    let v = ppu.vram_addr();
    ppu.write_register(1, SHOW_ALL, &mut cart);
    ppu.tick(&mut cart);
    assert_eq!(ppu.vram_addr(), v, "no fetches either");
}

#[test]
fn full_secondary_oam_freezes_its_address_for_the_fetches() {
    let (mut ppu, mut cart) = sprite_setup();
    // Tile $30 solid color 1; tile 0 empty.
    for row in 0..8 {
        cart.chr_write(0x300 + row, 0xFF);
        cart.chr_write(row, 0);
        cart.chr_write(8 + row, 0);
    }
    // Sprite 0 has the empty tile; byte 0 ($30) read as every field
    // gives Y = 48, tile $30, attributes $30 and X = 48. Seven more
    // sprites fill secondary OAM on line 48.
    set_sprite(&mut ppu, &mut cart, 0, [0x30, 0, 0x30, 0x30]);
    for n in 1..8 {
        set_sprite(&mut ppu, &mut cart, n, [0x30, 0, 0, 200]);
    }
    render(&mut ppu, &mut cart);
    assert_eq!(pixel(&ppu, 48, 49), BACKDROP, "normal fetch: empty tile");

    // Off after line 48's evaluation filled secondary OAM (raising the
    // flag), back on for dot 257 of line 50: dot 255 was in forced
    // blank, so the flag stays and every fetch reads byte 0.
    tick_until(&mut ppu, &mut cart, 48, 245);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 50, 256);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 52, 0);
    assert_eq!(pixel(&ppu, 48, 51), RED);
    assert_eq!(pixel(&ppu, 47, 51), BACKDROP);
}

#[test]
fn oam2_address_pauses_in_forced_blank_during_the_fetches() {
    let (mut ppu, mut cart) = sprite_setup();
    // AccuracyCoin's layout: sprites 0-7 are Y = n, then $n1-$n3 with
    // n in the high 3 bits, all in range on line 7.
    for n in 0..8u8 {
        let hi = n << 5;
        set_sprite(&mut ppu, &mut cart, n, [n, hi | 1, hi | 2, hi | 3]);
    }
    tick_until(&mut ppu, &mut cart, 7, 333);
    assert_eq!(
        ppu.read_register(4, &mut cart),
        0x00,
        "address wrapped to 0"
    );
    // Next frame, off for dots 269-286 of line 7: 8 increments are
    // lost, so the fetches end on address $18 (sprite 6's Y).
    tick_until(&mut ppu, &mut cart, 8, 0);
    tick_until(&mut ppu, &mut cart, 7, 268);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 7, 286);
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 7, 333);
    assert_eq!(ppu.read_register(4, &mut cart), 0x06);
}

#[test]
fn rendering_off_mid_frame_corrupts_an_oam_row() {
    let (mut ppu, mut cart) = sprite_setup();
    for i in 0..8 {
        set_sprite(&mut ppu, &mut cart, i, [0xF0, i, i, i]);
    }
    let row0: [u8; 8] = ppu.oam()[..8].try_into().unwrap();
    let row3: [u8; 8] = ppu.oam()[24..32].try_into().unwrap();
    // Off on dot 7 of line 0 (the fetch logic stops after dot 7, while
    // the secondary OAM clear is at address 3).
    tick_until(&mut ppu, &mut cart, 0, 7);
    ppu.write_register(1, 0, &mut cart);
    tick_until(&mut ppu, &mut cart, 245, 0);
    assert_eq!(ppu.oam()[24..32], row3, "not while rendering is off");
    // Back on in vblank: still nothing until the pre-render line.
    ppu.write_register(1, SHOW_ALL, &mut cart);
    tick_until(&mut ppu, &mut cart, 261, 0);
    assert_eq!(ppu.oam()[24..32], row3);
    ppu.tick(&mut cart);
    assert_eq!(ppu.oam()[24..32], row0);
    assert_eq!(ppu.oam()[..8], row0);
    // A frame rendered from start to end corrupts nothing.
    set_sprite(&mut ppu, &mut cart, 6, [0xF0, 6, 6, 6]);
    let oam = *ppu.oam();
    render(&mut ppu, &mut cart);
    assert_eq!(*ppu.oam(), oam);
}

#[test]
fn status_read_samples_the_sprite_flags_as_it_ends() {
    let (mut ppu, mut cart) = sprite_setup();
    for n in 0..9 {
        set_sprite(&mut ppu, &mut cart, n, [60, 1, 0, n * 10]);
    }
    let flags = status::VBLANK | status::SPRITE_OVERFLOW;
    render(&mut ppu, &mut cart);
    // One dot earlier: all flags set.
    tick_until(&mut ppu, &mut cart, 261, 0);
    assert_eq!(ppu.read_register(2, &mut cart) & 0xE0, flags);
    // Next frame, just before dot 1: vblank is latched as the read
    // starts, the sprite flags are read after dot 1 cleared them.
    render(&mut ppu, &mut cart);
    tick_until(&mut ppu, &mut cart, 261, 1);
    assert_eq!(ppu.status() & flags, flags);
    assert_eq!(ppu.read_register(2, &mut cart) & 0xE0, status::VBLANK);
}
