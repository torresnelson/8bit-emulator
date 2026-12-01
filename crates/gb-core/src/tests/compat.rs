//! The CGB boot ROM's compatibility palettes for DMG cartridges.

use alloc::vec::Vec;

use super::ppu::{pixel, render_to_line, solid_tile, sprite};
use super::{fix_checksum, rom_image};
use crate::compat::{colors, palette_id};
use crate::*;

/// A DMG-only ROM whose title sums to `checksum` with 4th letter
/// `letter`, from old licensee `licensee` (`$01` is Nintendo).
fn titled(licensee: u8, checksum: u8, letter: u8) -> Vec<u8> {
    let mut rom = rom_image(0x00, 0, 0);
    rom[0x0134..0x0144].fill(0);
    rom[0x0137] = letter;
    rom[0x0134] = checksum.wrapping_sub(letter);
    rom[0x014B] = licensee;
    fix_checksum(&mut rom);
    rom
}

/// The default palettes (ID 0): red OBJ palettes, green/blue BG.
const DEFAULT: [u16; 12] = [
    0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x1BEF, 0x6180, 0x0000,
];

#[test]
fn checksum_selects_the_palettes_id() {
    // TETRIS sums to $DB, index 5 of the checksum table.
    assert_eq!(palette_id(&titled(0x01, 0xDB, b'R')), 5);
    // Unknown sum.
    assert_eq!(palette_id(&titled(0x01, 0x12, b'A')), 0);
    // New licensee "01" counts as Nintendo; "02" does not.
    let mut rom = titled(0x33, 0xDB, b'R');
    rom[0x0144..0x0146].copy_from_slice(b"01");
    assert_eq!(palette_id(&rom), 5);
    rom[0x0145] = b'2';
    assert_eq!(palette_id(&rom), 0);
}

#[test]
fn colliding_checksums_use_the_fourth_letter() {
    // $46 is SUP[E]R MARIOLAND (column 1, row 0) and a [R] title
    // (row 1, +14); any other 4th letter gets the default.
    assert_eq!(palette_id(&titled(0x01, 0x46, b'E')), 66);
    assert_eq!(palette_id(&titled(0x01, 0x46, b'R')), 80);
    assert_eq!(palette_id(&titled(0x01, 0x46, b'X')), 0);
    // $B3 is the only checksum with a third row: [B], [U], [R].
    assert_eq!(palette_id(&titled(0x01, 0xB3, b'B')), 65);
    assert_eq!(palette_id(&titled(0x01, 0xB3, b'U')), 79);
    assert_eq!(palette_id(&titled(0x01, 0xB3, b'R')), 93);
    // The two IDs give different colors.
    assert_ne!(colors(66), colors(80));
}

#[test]
fn non_nintendo_cartridges_get_the_default() {
    assert_eq!(palette_id(&titled(0x00, 0xDB, b'R')), 0);
    assert_eq!(palette_id(&titled(0x33, 0xDB, b'R')), 0);
    assert_eq!(colors(0), DEFAULT);
    // Out-of-range IDs never panic.
    assert_eq!(colors(0xFF), DEFAULT);
}

/// BG palette 0 and OBJ palettes 0-1 as RGB555 (OBJ 0, OBJ 1, BG).
fn palette_ram(bus: &GbBus) -> [u16; 12] {
    let word = |ram: &[u8; 64], i: usize| u16::from_le_bytes([ram[2 * i], ram[2 * i + 1]]);
    core::array::from_fn(|i| match i {
        0..8 => word(bus.ppu.obj_palette_ram(), i),
        _ => word(bus.ppu.bg_palette_ram(), i - 8),
    })
}

#[test]
fn hand_over_leaves_the_palettes_in_palette_ram() {
    let bus = |rom: &[u8], model| GbBus::with_model(Cartridge::from_rom(rom).unwrap(), model);
    // TETRIS (ID 5): white, yellow, red, black everywhere.
    let tetris = [0x7FFF, 0x03FF, 0x001F, 0x0000];
    let mut b = bus(&titled(0x01, 0xDB, b'R'), Model::Cgb);
    assert_eq!(palette_ram(&b), [tetris, tetris, tetris].concat()[..]);
    // POKEMON RED (sum $14, ID 22): green OBJ 0, red OBJ 1 and BG.
    let red = [0x7FFF, 0x421F, 0x1CF2, 0x0000];
    let green = [0x7FFF, 0x1BEF, 0x0200, 0x0000];
    for model in [Model::Cgb0, Model::Agb] {
        let b = bus(&titled(0x01, 0x14, b'K'), model);
        assert_eq!(palette_ram(&b), [green, red, red].concat()[..]);
    }
    // SUPER MARIOLAND (ID 66): OBJ palettes starting mid-palette.
    let b2 = bus(&titled(0x01, 0x46, b'E'), Model::Cgb);
    assert_eq!(
        palette_ram(&b2),
        [
            0x0000, 0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x421F, 0x1CF2, 0x7ED6, 0x4BFF, 0x2175,
            0x0000
        ]
    );
    assert_eq!(
        palette_ram(&bus(&titled(0x00, 0xDB, b'R'), Model::Cgb)),
        DEFAULT
    );
    // The rest of palette RAM is untouched; 24 auto-incremented writes
    // leave BCPS at `$C8` and OCPS at `$D0`.
    assert!(b.ppu.bg_palette_ram()[8..].iter().all(|&v| v == 0xFF));
    assert!(b.ppu.obj_palette_ram()[16..].iter().all(|&v| v == 0xFF));
    assert_eq!((b.read(0xFF68), b.read(0xFF6A)), (0xC8, 0xD0));
    // Palette data stays locked in compatibility mode.
    b.write(0xFF68, 0x80);
    b.write(0xFF69, 0x00);
    assert_eq!(b.ppu.bg_palette_ram()[0], 0xFF);
    // A DMG or a CGB cartridge gets no compatibility palettes.
    let dmg = bus(&titled(0x01, 0xDB, b'R'), Model::Dmg);
    assert!(dmg.ppu.bg_palette_ram().iter().all(|&v| v == 0xFF));
}

#[test]
fn compatibility_mode_renders_through_palette_ram() {
    let colors = colors(66);
    let rgb = |i: usize| rgb555_to_rgb888(colors[i]);
    let mut ppu = Ppu::new(false);
    ppu.load_compat_palettes(&colors);
    // BG: tile 1 is color 1, which BGP `$E4` maps to shade 1; OBJ 0
    // (OBP0 `$1B`, color 3 -> shade 0) and OBJ 1 (OBP1 `$E4`).
    ppu.write_register(0xFF47, 0xE4);
    ppu.write_register(0xFF48, 0x1B);
    ppu.write_register(0xFF49, 0xE4);
    ppu.write_register(0xFF40, 0x93);
    solid_tile(&mut ppu, 0x8000, 1, 1);
    solid_tile(&mut ppu, 0x8000, 2, 3);
    ppu.write_vram(0x9800, 1);
    sprite(&mut ppu, 0, 16, 8 + 16, 2, 0x00);
    sprite(&mut ppu, 1, 16, 8 + 32, 2, 0x10);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), rgb(8 + 1));
    assert_eq!(pixel(&ppu, 8, 0), rgb(8));
    assert_eq!(pixel(&ppu, 16, 0), rgb(0));
    assert_eq!(pixel(&ppu, 32, 0), rgb(4 + 3));
    // A plain DMG PPU keeps the shades.
    let mut dmg = Ppu::new(false);
    dmg.write_register(0xFF47, 0xE4);
    dmg.write_vram(0x9800, 1);
    solid_tile(&mut dmg, 0x8000, 1, 1);
    render_to_line(&mut dmg, 0);
    assert_eq!(pixel(&dmg, 0, 0), DMG_GREEN[1]);
}

#[test]
fn compatibility_palettes_survive_a_state_round_trip() {
    let rom = titled(0x01, 0x14, b'K');
    let mut gb = GameBoy::with_model(&rom, Model::Cgb).unwrap();
    gb.bus.write(0xFF68, 0x03);
    let state = gb.save_state();
    let mut other = GameBoy::with_model(&rom, Model::Cgb).unwrap();
    other.load_state(&state).unwrap();
    assert_eq!(palette_ram(&other.bus), palette_ram(&gb.bus));
    assert_eq!(other.bus.read(0xFF68), 0x43);
    // The compatibility flag follows the loaded state, not the target.
    let mut dmg_gb = GameBoy::with_model(&rom, Model::Dmg).unwrap();
    dmg_gb.load_state(&state).unwrap();
    assert_eq!(palette_ram(&dmg_gb.bus), palette_ram(&gb.bus));
    // A state saved before the palettes were emulated has palette RAM
    // at `$FF`; loading it restores the boot ROM's palettes.
    let mut old = GameBoy::with_model(&rom, Model::Cgb).unwrap();
    old.bus.ppu = Ppu::new(false);
    old.bus.write(0xFF68, 0x05);
    let state = old.save_state();
    other.load_state(&state).unwrap();
    assert_eq!(palette_ram(&other.bus), palette_ram(&gb.bus));
    assert_eq!(other.bus.read(0xFF68), 0x45);
}
