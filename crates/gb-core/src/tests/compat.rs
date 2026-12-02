//! The CGB boot ROM's compatibility palettes for DMG cartridges.

use alloc::vec::Vec;

use super::ppu::{pixel, render_to_line, solid_tile, sprite};
use super::{fix_checksum, rom_image};
use crate::compat::{boot_colors, colors, combo_entry, lookup_mcycles, palette_id};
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

#[test]
fn header_lookup_mcycles_per_path() {
    // `SetupGameBoyLogo` (ISSOtm's `src/cgb.asm`) from the licensee
    // check to `.gotIndex`, then 30 `WriteShuffledPalTriplets` passes
    // of 43 (flags `%011`), 55 (`%000`), 58 (`%101`) or 64 (`%100`).
    let mut mooneye = titled(0x33, 0x00, 0);
    mooneye[0x0144..0x0146].copy_from_slice(b"ZZ");
    // Not Nintendo: 19 for `$33` and not `"0?"`, 20 for another old
    // licensee, 28 for `$33` with `"0?"` but not `"01"`; then 2 for
    // `.useDefaultIndex` and ID 0's flags `%011`.
    assert_eq!(lookup_mcycles(&mooneye), 19 + 2 + 30 * 43);
    assert_eq!(lookup_mcycles(&titled(0x00, 0xDB, b'R')), 20 + 2 + 30 * 43);
    let mut rom = titled(0x33, 0xDB, b'R');
    rom[0x0144..0x0146].copy_from_slice(b"02");
    assert_eq!(lookup_mcycles(&rom), 28 + 2 + 30 * 43);
    // TETRIS (`$DB`, index 5, ID 5 `$07`: flags `%000`): licensee 19
    // (`$01`) or 27 (`"01"`), 153 to sum, search and check the index,
    // 12 per checksum before it.
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0xDB, b'R')),
        19 + 153 + 12 * 5 + 30 * 55
    );
    rom[0x0145] = b'1';
    assert_eq!(lookup_mcycles(&rom), 27 + 153 + 12 * 5 + 30 * 55);
    // An unknown sum: 141 to sum, 79 misses of 12 less the last `jr`
    // not taken, `jr` 3, `.useDefaultIndex` 2.
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0x12, b'A')),
        19 + 141 + 79 * 12 - 1 + 3 + 2 + 30 * 43
    );
    // Ambiguous `$46` (index 66): 160 + 12 * 66 to reach the letters,
    // 23 per row missed, 11 for the hit. Row 0 is ID 66 (`$6A`,
    // `%011`), row 1 ID 80 (`$B4`, `%101`); no hit tries both rows
    // (23 + 22) and takes the default.
    let lead = 19 + 160 + 12 * 66;
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0x46, b'E')),
        lead + 11 + 30 * 43
    );
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0x46, b'R')),
        lead + 23 + 11 + 30 * 58
    );
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0x46, b'X')),
        lead + 45 + 2 + 30 * 43
    );
    // `$B3` (index 65) has a third row: `R` is ID 93 (`$85`, `%100`);
    // no hit tries all three (23 + 23 + 22).
    let lead = 19 + 160 + 12 * 65;
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0xB3, b'R')),
        lead + 2 * 23 + 11 + 30 * 64
    );
    assert_eq!(
        lookup_mcycles(&titled(0x01, 0xB3, b'X')),
        lead + 68 + 2 + 30 * 43
    );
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
fn compatibility_mode_blank_background_uses_palette_ram() {
    let colors = colors(66);
    let rgb = |i: usize| rgb555_to_rgb888(colors[i]);
    let mut ppu = Ppu::new(false);
    ppu.load_compat_palettes(&colors);
    // LCDC bit 0 clear: BG and window draw color 0, which BGP `$E7`
    // maps to shade 3 -> BG palette 0 color 3 (SameBoy, Gambatte).
    ppu.write_register(0xFF47, 0xE7);
    ppu.write_register(0xFF40, 0x92);
    solid_tile(&mut ppu, 0x8000, 1, 1);
    ppu.write_vram(0x9800, 1);
    render_to_line(&mut ppu, 0);
    assert_eq!(pixel(&ppu, 0, 0), rgb(8 + 3));
    assert_eq!(pixel(&ppu, 159, 0), rgb(8 + 3));
    // A DMG goes through BGP too.
    let mut dmg = Ppu::new(false);
    dmg.write_register(0xFF47, 0xE7);
    dmg.write_register(0xFF40, 0x92);
    render_to_line(&mut dmg, 0);
    assert_eq!(pixel(&dmg, 0, 0), DMG_GREEN[3]);
}

#[test]
fn compatibility_mode_starts_with_a_white_frame() {
    let gb = GameBoy::with_model(&titled(0x01, 0x14, b'K'), Model::Cgb).unwrap();
    assert!(gb.framebuffer().iter().all(|&px| px == 0xFFFFFF));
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

/// Every combination with the 12 colours it loads (OBJ 0, OBJ 1, BG),
/// computed from SameBoy's `KeyCombinationPalettes` and checked
/// against ISSOtm's `JoypadCombos` bytes.
const COMBO_COLORS: [(u8, [u16; 12]); 12] = {
    use crate::buttons::{A, B, DOWN, LEFT, RIGHT, UP};
    [
        (
            UP,
            [
                0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x7FFF, 0x32BF,
                0x00D0, 0x0000,
            ],
        ),
        (
            UP | A,
            [
                0x7FFF, 0x1BEF, 0x0200, 0x0000, 0x7FFF, 0x7E8C, 0x7C00, 0x0000, 0x7FFF, 0x421F,
                0x1CF2, 0x0000,
            ],
        ),
        (
            UP | B,
            [
                0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x639F, 0x4279,
                0x15B0, 0x04CB,
            ],
        ),
        (
            LEFT,
            [
                0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x1BEF, 0x0200, 0x0000, 0x7FFF, 0x7E8C,
                0x7C00, 0x0000,
            ],
        ),
        (
            LEFT | A,
            [
                0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x7FFF, 0x6E31,
                0x454A, 0x0000,
            ],
        ),
        (
            LEFT | B,
            [
                0x7FFF, 0x5294, 0x294A, 0x0000, 0x7FFF, 0x5294, 0x294A, 0x0000, 0x7FFF, 0x5294,
                0x294A, 0x0000,
            ],
        ),
        (
            DOWN,
            [
                0x53FF, 0x4A5F, 0x7E52, 0x0000, 0x53FF, 0x4A5F, 0x7E52, 0x0000, 0x53FF, 0x4A5F,
                0x7E52, 0x0000,
            ],
        ),
        (
            DOWN | A,
            [
                0x7FFF, 0x03FF, 0x001F, 0x0000, 0x7FFF, 0x03FF, 0x001F, 0x0000, 0x7FFF, 0x03FF,
                0x001F, 0x0000,
            ],
        ),
        (
            DOWN | B,
            [
                0x7FFF, 0x7E8C, 0x7C00, 0x0000, 0x7FFF, 0x1BEF, 0x0200, 0x0000, 0x7FFF, 0x03FF,
                0x012F, 0x0000,
            ],
        ),
        (
            RIGHT,
            [
                0x7FFF, 0x03EA, 0x011F, 0x0000, 0x7FFF, 0x03EA, 0x011F, 0x0000, 0x7FFF, 0x03EA,
                0x011F, 0x0000,
            ],
        ),
        (
            RIGHT | A,
            [
                0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x1BEF,
                0x6180, 0x0000,
            ],
        ),
        (
            RIGHT | B,
            [
                0x0000, 0x4200, 0x037F, 0x7FFF, 0x0000, 0x4200, 0x037F, 0x7FFF, 0x0000, 0x4200,
                0x037F, 0x7FFF,
            ],
        ),
    ]
};

fn combo_bus(rom: &[u8], model: Model, buttons: u8) -> GbBus {
    GbBus::with_model_and_boot_buttons(Cartridge::from_rom(rom).unwrap(), model, buttons)
}

#[test]
fn every_button_combination_loads_its_palettes() {
    // An unknown title and a Nintendo one (TETRIS, ID 5): the
    // combination wins over the checksum either way.
    let roms = [titled(0x00, 0x12, b'A'), titled(0x01, 0xDB, b'R')];
    for (buttons, expected) in COMBO_COLORS {
        assert!(combo_entry(buttons).is_some(), "{buttons:#04X}");
        for rom in &roms {
            assert_eq!(boot_colors(rom, buttons), expected, "{buttons:#04X}");
            for model in [Model::Cgb, Model::Cgb0, Model::Agb] {
                let bus = combo_bus(rom, model, buttons);
                assert_eq!(palette_ram(&bus), expected, "{buttons:#04X}");
                assert_eq!(bus.boot_buttons(), buttons);
            }
        }
    }
}

#[test]
fn other_button_masks_keep_the_checksum_palettes() {
    use crate::buttons::{A, B, DOWN, LEFT, RIGHT, SELECT, START, UP};
    let rom = titled(0x01, 0xDB, b'R');
    let tetris = colors(5);
    // The boot ROM compares the whole held mask: no input, buttons
    // without a direction, two directions, A and B together, or Start
    // or Select added all match no combination.
    for buttons in [
        0,
        A,
        B,
        START,
        A | B,
        UP | LEFT,
        DOWN | RIGHT,
        UP | A | B,
        LEFT | START,
        RIGHT | A | SELECT,
        0xFF,
    ] {
        assert_eq!(combo_entry(buttons), None, "{buttons:#04X}");
        assert_eq!(boot_colors(&rom, buttons), tetris, "{buttons:#04X}");
        let bus = combo_bus(&rom, Model::Cgb, buttons);
        assert_eq!(palette_ram(&bus), tetris, "{buttons:#04X}");
    }
    // Without input the constructors are unchanged.
    let plain = GameBoy::with_model(&rom, Model::Cgb).unwrap();
    let none = GameBoy::with_model_and_boot_buttons(&rom, Model::Cgb, 0).unwrap();
    assert_eq!(palette_ram(&plain.bus), palette_ram(&none.bus));
    assert_eq!(plain.save_state(), none.save_state());
}

#[test]
fn button_combinations_change_only_the_palettes() {
    use crate::buttons::{DOWN, UP};
    // A Nintendo title with the DMG logo map ($43 is ID 43).
    let rom = titled(0x01, 0x43, b'A');
    for model in [Model::Cgb, Model::Agb, Model::Dmg, Model::Sgb] {
        let mut plain = GameBoy::with_model(&rom, model).unwrap();
        let mut combo = GameBoy::with_model_and_boot_buttons(&rom, model, DOWN).unwrap();
        // Registers (B is the title checksum), joypad and VRAM are as
        // without input: `PickDMGPalette` saves BC and HL, the logo
        // map follows `wTitleChecksum`, and a combination held from
        // power-on is seen in the first animation frame, so the
        // 30-frame extension it arms runs out before the animation ends.
        assert_eq!(plain.cpu, combo.cpu);
        assert_eq!(plain.bus.read(0xFF00), combo.bus.read(0xFF00));
        assert_eq!(plain.bus.ppu.vram(), combo.bus.ppu.vram());
        if model.is_cgb() {
            assert_ne!(palette_ram(&plain.bus), palette_ram(&combo.bus));
            // Down picks triplet 23 instead of the title's 15: the
            // boot ROM's `AddPalTripletOffset` loops 8 more times, 64
            // M-cycles, and finding the combination moves the last
            // VBlank poll one M-cycle later: 65, which DIV and the PPU
            // both see.
            let at = |gb: &GameBoy| {
                let line = u32::from(gb.bus.ppu.line());
                (
                    line * DOTS_PER_LINE + gb.bus.ppu.dot(),
                    gb.bus.timer.counter(),
                )
            };
            let ((plain_dots, plain_div), (combo_dots, combo_div)) = (at(&plain), at(&combo));
            assert_eq!(combo_dots - plain_dots, 4 * 65, "{model:?}");
            assert_eq!(combo_div - plain_div, 4 * 65, "{model:?}");
        } else {
            assert_eq!(plain.save_state(), combo.save_state());
        }
    }
    // A CGB cartridge never polls the buttons.
    let mut cgb_rom = rom.clone();
    cgb_rom[0x0143] = 0x80;
    fix_checksum(&mut cgb_rom);
    let plain = GameBoy::with_model(&cgb_rom, Model::Cgb).unwrap();
    let combo = GameBoy::with_model_and_boot_buttons(&cgb_rom, Model::Cgb, UP).unwrap();
    assert_eq!(plain.save_state(), combo.save_state());
}

#[test]
fn button_combination_palettes_survive_state_and_reset() {
    use crate::buttons::{B, LEFT};
    let rom = titled(0x01, 0x14, b'K');
    let mut gb = GameBoy::with_model_and_boot_buttons(&rom, Model::Cgb, LEFT | B).unwrap();
    let expected = COMBO_COLORS[5].1;
    assert_eq!(palette_ram(&gb.bus), expected);
    let state = gb.save_state();
    // Loaded into a machine booted without input, the state keeps the
    // palettes its boot ROM wrote.
    let mut other = GameBoy::with_model(&rom, Model::Cgb).unwrap();
    other.load_state(&state).unwrap();
    assert_eq!(palette_ram(&other.bus), expected);
    // A power cycle holds the same buttons again.
    gb.reset();
    assert_eq!(palette_ram(&gb.bus), expected);
    assert_eq!(gb.bus.boot_buttons(), LEFT | B);
}
