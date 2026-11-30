use alloc::vec::Vec;

use super::*;

#[test]
fn vram_word_writes_increment_on_high_byte() {
    let mut ppu = Ppu::new();
    ppu.write(0x15, 0x80);
    ppu.write(0x16, 0x00);
    ppu.write(0x17, 0x20);
    for w in [0x1234u16, 0x5678] {
        ppu.write(0x18, w as u8);
        ppu.write(0x19, (w >> 8) as u8);
    }
    assert_eq!(ppu.vram[0x2000], 0x1234);
    assert_eq!(ppu.vram[0x2001], 0x5678);
    assert_eq!(ppu.vram_address(), 0x2002);
}

#[test]
fn vram_increment_steps_and_low_byte_mode() {
    let mut ppu = Ppu::new();
    ppu.write(0x15, 0x01); // +32, increment after low byte
    ppu.write(0x16, 0);
    ppu.write(0x17, 0);
    ppu.write(0x18, 0xAA);
    ppu.write(0x18, 0xBB);
    assert_eq!(ppu.vram[0] & 0xFF, 0xAA);
    assert_eq!(ppu.vram[32] & 0xFF, 0xBB);
    assert_eq!(ppu.vram_address(), 64);
    ppu.write(0x15, 0x82); // +128 on high
    ppu.write(0x19, 0x01);
    assert_eq!(ppu.vram_address(), 192);
}

#[test]
fn vram_address_remapping() {
    let mut ppu = Ppu::new();
    // Mode 1 (8-bit rotate): aaaaaaaaBBBccccc -> aaaaaaaacccccBBB.
    ppu.write(0x15, 0x84);
    ppu.write(0x16, 0b0010_0001); // BBB = 001, ccccc = 00001
    ppu.write(0x17, 0x01);
    ppu.write(0x18, 0x00);
    ppu.write(0x19, 0x77);
    assert_eq!(ppu.vram[0x0100 | (0b00001 << 3) | 0b001], 0x7700);
    // Mode 2 (9-bit) and mode 3 (10-bit).
    ppu.write(0x15, 0x88);
    ppu.write(0x16, 0b0100_0001); // BBB = 001, cccccc = 000001
    ppu.write(0x17, 0x00);
    ppu.write(0x19, 0x66);
    assert_eq!(ppu.vram[(0b000001 << 3) | 0b001], 0x6600);
    ppu.write(0x15, 0x8C);
    ppu.write(0x16, 0b1000_0010); // BBB = 001, ccccccc = 0000010
    ppu.write(0x17, 0x00);
    ppu.write(0x19, 0x55);
    assert_eq!(ppu.vram[(0b0000010 << 3) | 0b001], 0x5500);
}

#[test]
fn vram_reads_are_prefetched() {
    let mut ppu = Ppu::new();
    ppu.vram[0x10] = 0x2211;
    ppu.vram[0x11] = 0x4433;
    ppu.write(0x15, 0x80);
    ppu.write(0x16, 0x10);
    ppu.write(0x17, 0x00);
    // The latch reloads before VMADD increments, so the first word is
    // returned twice (SNESdev wiki "VMDATAREAD").
    let words: Vec<(u8, u8)> = (0..3).map(|_| (ppu.read(0x39), ppu.read(0x3A))).collect();
    assert_eq!(words, [(0x11, 0x22), (0x11, 0x22), (0x33, 0x44)]);
}

#[test]
fn cgram_write_latch_and_read() {
    let mut ppu = Ppu::new();
    ppu.write(0x21, 5);
    ppu.write(0x22, 0x1F);
    assert_eq!(ppu.cgram[5], 0, "low byte only latched");
    ppu.write(0x22, 0xFC);
    assert_eq!(ppu.cgram[5], 0x7C1F, "bit 15 dropped");
    ppu.write(0x21, 5);
    assert_eq!(ppu.read(0x3B), 0x1F);
    assert_eq!(ppu.read(0x3B) & 0x7F, 0x7C);
}

#[test]
fn oam_low_table_word_latch_and_high_table() {
    let mut ppu = Ppu::new();
    ppu.write(0x02, 0x01); // word 1 -> byte 2
    ppu.write(0x03, 0x00);
    ppu.write(0x04, 0x11);
    assert_eq!(ppu.oam[2], 0, "even byte waits for the odd one");
    ppu.write(0x04, 0x22);
    assert_eq!(&ppu.oam[2..4], &[0x11, 0x22]);
    // High table: word $100 -> byte $200, written directly.
    ppu.write(0x02, 0x00);
    ppu.write(0x03, 0x01);
    ppu.write(0x04, 0x99);
    assert_eq!(ppu.oam[0x200], 0x99);
    // The high table mirrors every 32 bytes up to $3FF.
    ppu.write(0x02, 0x10);
    ppu.write(0x03, 0x01);
    ppu.write(0x04, 0x5A);
    assert_eq!(ppu.oam[0x200], 0x5A);
    ppu.write(0x02, 0x01);
    ppu.write(0x03, 0x00);
    assert_eq!(ppu.read(0x38), 0x11);
    assert_eq!(ppu.read(0x38), 0x22);
}

#[test]
fn oam_address_reloads_at_vblank() {
    let mut ppu = Ppu::new();
    ppu.write(0x00, 0x0F);
    ppu.write(0x02, 0x04);
    ppu.write(0x04, 1);
    ppu.write(0x04, 2);
    ppu.vblank_start();
    assert_eq!(ppu.read(0x38), 1);
}

#[test]
fn bg_scroll_write_latch() {
    let mut ppu = Ppu::new();
    // BG1HOFS = $0123 then BG1VOFS = $03FF.
    ppu.write(0x0D, 0x23);
    ppu.write(0x0D, 0x01);
    assert_eq!(ppu.bg_hofs[0], 0x0123);
    ppu.write(0x0E, 0xFF);
    ppu.write(0x0E, 0x03);
    assert_eq!(ppu.bg_vofs[0], 0x03FF);
    // The H latch keeps the low 3 bits from the shared PPU2 latch.
    ppu.write(0x0F, 0x07);
    ppu.write(0x0F, 0x00);
    assert_eq!(ppu.bg_hofs[1], 0x0007);
    // Mode 7 offsets go through their own latch, 13-bit signed.
    ppu.write(0x0D, 0xFF);
    ppu.write(0x0D, 0x1F);
    assert_eq!(ppu.m7_ofs[0], -1);
}

#[test]
fn mode7_matrix_and_multiply_result() {
    let mut ppu = Ppu::new();
    // M7A = -2 (as 8.8: $FE00), M7B high byte = 3.
    ppu.write(0x1B, 0x00);
    ppu.write(0x1B, 0xFE);
    ppu.write(0x1C, 0x00);
    ppu.write(0x1C, 0x03);
    assert_eq!(ppu.m7[0], -0x200);
    // -512 * 3 = -1536 = $FFFA00.
    assert_eq!(ppu.read(0x34), 0x00);
    assert_eq!(ppu.read(0x35), 0xFA);
    assert_eq!(ppu.read(0x36), 0xFF);
    assert_eq!(ppu.peek(0x35), 0xFA);
    ppu.write(0x1F, 0x00);
    ppu.write(0x1F, 0x10); // $1000 -> sign bit of 13 bits
    assert_eq!(ppu.m7_center[0], -0x1000);
}

#[test]
fn coldata_sets_selected_channels() {
    let mut ppu = Ppu::new();
    ppu.write(0x32, 0xE0 | 0x10);
    assert_eq!(ppu.fixed_color, 0x4210);
    ppu.write(0x32, 0x20 | 0x1F);
    assert_eq!(ppu.fixed_color, 0x421F);
}

#[test]
fn stat_registers() {
    let mut ppu = Ppu::new();
    assert_eq!(ppu.read(0x3E) & 0x0F, 1);
    ppu.pal = true;
    assert_eq!(ppu.read(0x3F) & 0x1F, 0x13);
    ppu.time_over = true;
    ppu.range_over = true;
    assert_eq!(ppu.read(0x3E) & 0xC0, 0xC0);
    ppu.frame_start();
    assert_eq!(ppu.read(0x3E) & 0xC0, 0);
}

#[test]
fn placeholder_line_shows_backdrop_with_brightness() {
    let mut ppu = Ppu::new();
    ppu.write(0x21, 0);
    ppu.write(0x22, 0x1F);
    ppu.write(0x22, 0x00);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0, "force blank");
    ppu.write(0x00, 0x0F);
    ppu.render_line(1);
    assert_eq!(ppu.frame_buffer()[0], 0xFF0000);
    ppu.write(0x00, 0x00);
    ppu.render_line(2);
    assert_eq!(ppu.frame_buffer()[SCREEN_WIDTH], 0);
    assert_eq!(bgr555_to_rgb(0x7FFF), 0xFFFFFF);
    assert_eq!(bgr555_to_rgb(0x7C00), 0x0000FF);
}
