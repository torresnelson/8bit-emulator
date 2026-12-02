//! The CGB boot ROM's compatibility palettes: the colours a CGB-family
//! console (CGB, CGB0, AGB) gives a DMG-only cartridge.
//!
//! The boot ROM sums the 16 title bytes of a Nintendo cartridge
//! ([`crate::system::compat_b`]), looks the sum up in a table, breaks
//! ties between colliding sums with the title's 4th letter, and maps
//! the resulting palettes ID to three palettes: OBJ 0, OBJ 1 and BG 0.
//! Other cartridges and unknown sums get ID 0. Pan Docs "Power Up
//! Sequence" ("Compatibility palettes") describes the lookup. The
//! tables are transcribed from ISSOtm's `gb-bootroms` `src/cgb.asm`
//! (commit 443d7f05, a disassembly that rebuilds the dump byte for
//! byte; `TitleChecksums`, `TitleFourthLetters`,
//! `PaletteIndexesAndFlags`, `PaletteIndexes`, `Palettes`) and checked
//! against SameBoy's `BootROMs/cgb_boot.asm` (`TitleChecksums`,
//! `PalettePerChecksum`, `PaletteCombinations`, `Palettes`), a
//! reimplementation with a different table layout: both give the same
//! 12 colours for every checksum and 4th letter.
//!
//!
//! Holding one of 12 button combinations during the logo animation
//! overrides the choice for any DMG-only cartridge, Nintendo or not
//! ([`combo_entry`]).

/// Title checksums the boot ROM knows. Entries from
/// [`FIRST_AMBIGUOUS`] on also need [`FOURTH_LETTERS`].
const TITLE_CHECKSUMS: [u8; 79] = [
    0x00, 0x88, 0x16, 0x36, 0xD1, 0xDB, 0xF2, 0x3C, 0x8C, 0x92, 0x3D, 0x5C, 0x58, 0xC9, 0x3E, 0x70,
    0x1D, 0x59, 0x69, 0x19, 0x35, 0xA8, 0x14, 0xAA, 0x75, 0x95, 0x99, 0x34, 0x6F, 0x15, 0xFF, 0x97,
    0x4B, 0x90, 0x17, 0x10, 0x39, 0xF7, 0xF6, 0xA2, 0x49, 0x4E, 0x43, 0x68, 0xE0, 0x8B, 0xF0, 0xCE,
    0x0C, 0x29, 0xE8, 0xB7, 0x86, 0x9A, 0x52, 0x01, 0x9D, 0x71, 0x9C, 0xBD, 0x5D, 0x6D, 0x67, 0x3F,
    0x6B, // The 14 ambiguous checksums.
    0xB3, 0x46, 0x28, 0xA5, 0xC6, 0xD3, 0x27, 0x61, 0x18, 0x66, 0x6A, 0xBF, 0x0D, 0xF4,
];

/// Index of the first checksum that needs the 4th-letter check.
const FIRST_AMBIGUOUS: usize = 65;

/// 4th title letters, in rows of 14 (one column per ambiguous
/// checksum). A match in row `r` adds `14 * r` to the checksum's index;
/// the last row only has a letter for the first column.
const FOURTH_LETTERS: &[u8; 29] = b"BEFAARBEKEK R-URAR INAILICE R";

/// Per palettes ID: bits 0-4 select a [`PALETTE_TRIPLETS`] entry,
/// bits 5-7 how its three palettes are shuffled (see [`colors`]).
const PALETTE_IDS: [u8; 94] = [
    0x7C, 0x08, 0x12, 0xA3, 0xA2, 0x07, 0x87, 0x4B, 0x20, 0x12, 0x65, 0xA8, 0x16, 0xA9, 0x86, 0xB1,
    0x68, 0xA0, 0x87, 0x66, 0x12, 0xA1, 0x30, 0x3C, 0x12, 0x85, 0x12, 0x64, 0x1B, 0x07, 0x06, 0x6F,
    0x6E, 0x6E, 0xAE, 0xAF, 0x6F, 0xB2, 0xAF, 0xB2, 0xA8, 0xAB, 0x6F, 0xAF, 0x86, 0xAE, 0xA2, 0xA2,
    0x12, 0xAF, 0x13, 0x12, 0xA1, 0x6E, 0xAF, 0xAF, 0xAD, 0x06, 0x4C, 0x6E, 0xAF, 0xAF, 0x12, 0x7C,
    0xAC, 0xA8, 0x6A, 0x6E, 0x13, 0xA0, 0x2D, 0xA8, 0x2B, 0xAC, 0x64, 0xAC, 0x6D, 0x87, 0xBC, 0x60,
    0xB4, 0x13, 0x72, 0x7C, 0xB5, 0xAE, 0xAE, 0x7C, 0x7C, 0x65, 0xA2, 0x6C, 0x64, 0x85,
];

/// Palette triplets as byte offsets into [`COLORS`] (2 bytes per
/// colour). Some are not multiples of 8, so a palette can start in
/// the middle of another one.
const PALETTE_TRIPLETS: [[u8; 3]; 29] = [
    [0x80, 0xB0, 0x40],
    [0x88, 0x20, 0x68],
    [0xDE, 0x00, 0x70],
    [0xDE, 0x20, 0x78],
    [0x20, 0x20, 0x38],
    [0x20, 0xB0, 0x90],
    [0x20, 0xB0, 0xA0],
    [0xE0, 0xB0, 0xC0],
    [0x98, 0xB6, 0x48],
    [0x80, 0xE0, 0x50],
    [0x1E, 0x1E, 0x58],
    [0x20, 0xB8, 0xE0],
    [0x88, 0xB0, 0x10],
    [0x20, 0x00, 0x10],
    [0x20, 0xE0, 0x18],
    [0xE0, 0x18, 0x00],
    [0x18, 0xE0, 0x20],
    [0xA8, 0xE0, 0x20],
    [0x18, 0xE0, 0x00],
    [0x20, 0x18, 0xD8],
    [0xC8, 0x18, 0xE0],
    [0x00, 0xE0, 0x40],
    [0x28, 0x28, 0x28],
    [0x18, 0xE0, 0x60],
    [0x20, 0x18, 0xE0],
    [0x00, 0x00, 0x08],
    [0xE0, 0x18, 0x30],
    [0xD0, 0xD0, 0xD0],
    [0x20, 0xE0, 0xE8],
];

/// The boot ROM's 30 four-colour palettes, RGB555 (red in bits 0-4).
const COLORS: [u16; 120] = [
    0x7FFF, 0x32BF, 0x00D0, 0x0000, 0x639F, 0x4279, 0x15B0, 0x04CB, // 0-1
    0x7FFF, 0x6E31, 0x454A, 0x0000, 0x7FFF, 0x1BEF, 0x0200, 0x0000, // 2-3
    0x7FFF, 0x421F, 0x1CF2, 0x0000, 0x7FFF, 0x5294, 0x294A, 0x0000, // 4-5
    0x7FFF, 0x03FF, 0x012F, 0x0000, 0x7FFF, 0x03EF, 0x01D6, 0x0000, // 6-7
    0x7FFF, 0x42B5, 0x3DC8, 0x0000, 0x7E74, 0x03FF, 0x0180, 0x0000, // 8-9
    0x67FF, 0x77AC, 0x1A13, 0x2D6B, 0x7ED6, 0x4BFF, 0x2175, 0x0000, // 10-11
    0x53FF, 0x4A5F, 0x7E52, 0x0000, 0x4FFF, 0x7ED2, 0x3A4C, 0x1CE0, // 12-13
    0x03ED, 0x7FFF, 0x255F, 0x0000, 0x036A, 0x021F, 0x03FF, 0x7FFF, // 14-15
    0x7FFF, 0x01DF, 0x0112, 0x0000, 0x231F, 0x035F, 0x00F2, 0x0009, // 16-17
    0x7FFF, 0x03EA, 0x011F, 0x0000, 0x299F, 0x001A, 0x000C, 0x0000, // 18-19
    0x7FFF, 0x027F, 0x001F, 0x0000, 0x7FFF, 0x03E0, 0x0206, 0x0120, // 20-21
    0x7FFF, 0x7EEB, 0x001F, 0x7C00, 0x7FFF, 0x3FFF, 0x7E00, 0x001F, // 22-23
    0x7FFF, 0x03FF, 0x001F, 0x0000, 0x03FF, 0x001F, 0x000C, 0x0000, // 24-25
    0x7FFF, 0x033F, 0x0193, 0x0000, 0x0000, 0x4200, 0x037F, 0x7FFF, // 26-27
    0x7FFF, 0x7E8C, 0x7C00, 0x0000, 0x7FFF, 0x1BEF, 0x6180, 0x0000, // 28-29
];

/// The button combinations `PickDMGPalette` (ISSOtm's `cgb.asm`)
/// recognises, as [`crate::buttons`] masks, with the
/// [`PALETTE_IDS`]-format byte each one loads (`JoypadCombos` and the
/// 12 bytes after it, which ISSOtm labels "unused data": the code
/// reads them at `JoypadCombos + 12 + index`). SameBoy's
/// `KeyCombinationPalettes` gives the same 12 colours for each.
const COMBOS: [(u8, u8); 12] = {
    use crate::joypad::buttons::{A, B, DOWN, LEFT, RIGHT, UP};
    [
        (UP, 0x12),
        (UP | A, 0xB0),
        (UP | B, 0x79),
        (LEFT, 0xB8),
        (LEFT | A, 0xAD),
        (LEFT | B, 0x16),
        (DOWN, 0x17),
        (DOWN | A, 0x07),
        (DOWN | B, 0xBA),
        (RIGHT, 0x05),
        (RIGHT | A, 0x7C),
        (RIGHT | B, 0x13),
    ]
};

/// The palettes byte (bits 0-4 triplet, 5-7 shuffle flags) that
/// `buttons` held through the logo animation selects, if any. The boot
/// ROM compares the whole held mask with each combination, so any
/// extra button (a second direction, A and B together, Start, Select)
/// matches none and the checksum choice stands.
pub(crate) fn combo_entry(buttons: u8) -> Option<u8> {
    COMBOS
        .iter()
        .find(|&&(mask, _)| mask == buttons)
        .map(|&(_, entry)| entry)
}

/// The 12 colours the boot ROM loads for `rom` with `buttons` held
/// from power-on: a combination's palettes, else the checksum's.
pub(crate) fn boot_colors(rom: &[u8], buttons: u8) -> [u16; 12] {
    match combo_entry(buttons) {
        Some(entry) => entry_colors(entry),
        None => colors(palette_id(rom)),
    }
}

/// The [`PALETTE_IDS`]-format byte the boot ROM ends up with for `rom`
/// with `buttons` held from power-on: a combination's, else the
/// checksum's. Bits 0-4 are the triplet index `wWhichPalTriplet`.
pub(crate) fn boot_entry(rom: &[u8], buttons: u8) -> u8 {
    combo_entry(buttons).unwrap_or_else(|| id_entry(palette_id(rom)))
}

/// The palettes ID the boot ROM picks for `rom`: 0 for a cartridge
/// from another licensee, an unknown title checksum or an ambiguous
/// checksum whose 4th letter is not listed.
pub(crate) fn palette_id(rom: &[u8]) -> u8 {
    lookup(rom).0
}

/// M-cycles the boot ROM's header lookup takes for `rom`, before it
/// turns the LCD on ([`lookup`] plus the 30 `WriteShuffledPalTriplets`
/// passes for the shuffle flags of the ID it finds). Everything else
/// in that stretch (`GetPalettes`, the logo) takes the same time for
/// every header, so only differences of this count matter.
pub(crate) fn lookup_mcycles(rom: &[u8]) -> u32 {
    let (id, mcycles) = lookup(rom);
    mcycles + 30 * shuffle_pass_mcycles(id_entry(id) >> 5)
}

/// The palettes ID `SetupGameBoyLogo` (ISSOtm's `src/cgb.asm`) picks
/// for `rom` and the M-cycles it takes from `ld hl, HeaderOldLicensee`
/// to `.gotIndex`, path by path:
/// - licensee: old `$33` with new licensee not `"0?"` 19, not `"01"`
///   28, `"01"` 27 (Nintendo); old `$01` 19 (Nintendo), any other 20;
/// - Nintendo: 141 to sum the title and start the search, 12 per
///   checksum missed, 6 for the hit and 6 (5 for the ambiguous ones)
///   for the index check: `L + 153 + 12 * k` for index `k` < 65;
/// - an ambiguous index `k`: `L + 160 + 12 * k`, then 23 per 4th
///   letter missed and 11 for the hit;
/// - no hit: `L + 141 + 79 * 12 - 1 + 3` for the checksums, or 45
///   (two rows) or 68 (three, `$B3` only) for the letters; then 2 for
///   `.useDefaultIndex`, as for any other licensee.
fn lookup(rom: &[u8]) -> (u8, u32) {
    let byte = |addr: usize| rom.get(addr).copied().unwrap_or(0);
    // To `.checkMadeByNintendo`'s `jr nz`, or `.useDefaultIndex`.
    let licensee = match (byte(0x014B), byte(0x0144), byte(0x0145)) {
        (0x33, b'0', b'1') => Ok(27),
        (0x33, b'0', _) => Err(28),
        (0x33, ..) => Err(19),
        (0x01, ..) => Ok(19),
        _ => Err(20),
    };
    let default = |mcycles: u32| (0, mcycles + 2);
    let lead = match licensee {
        Ok(m) => m,
        Err(m) => return default(m),
    };
    // `ld l` 2, `ld bc` 3, 16 passes of 8 less 1, `ld [nn], a` 4,
    // `ld hl` 3, `ld c` 2.
    let lead = lead + 2 + 3 + (16 * 8 - 1) + 4 + 3 + 2;
    let checksum = crate::system::compat_b(rom);
    let Some(index) = TITLE_CHECKSUMS.iter().position(|&c| c == checksum) else {
        // 79 misses, the last `jr nz` not taken, then `jr` 3.
        return default(lead + 79 * 12 - 1 + 3);
    };
    // The hit 6, `ld a, c` 1, `sub` 2, then `jr c` 3 when taken.
    let lead = lead + 12 * index as u32 + 6 + 1 + 2;
    if index < FIRST_AMBIGUOUS {
        return (index as u8, lead + 3);
    }
    // `jr c` 2, `ld hl` 3, `ld d` 2, `ld e, a` 1, `add hl, de` 2.
    let mut mcycles = lead + 2 + 3 + 2 + 1 + 2;
    let letter = byte(0x0137);
    for i in (index - FIRST_AMBIGUOUS..FOURTH_LETTERS.len()).step_by(14) {
        // `ld a, [nn]` 4, `ld d, a` 1, `ld a, [hl]` 2, `cp d` 1.
        mcycles += 8;
        if FOURTH_LETTERS[i] == letter {
            return ((FIRST_AMBIGUOUS + i) as u8, mcycles + 3);
        }
        // `jr z` 2, `ld de` 3, `add hl, de` 2, `ld a, c` 1,
        // `add a, e` 1, `ld c, a` 1, `sub` 2, `jr c` 3 (2 at the end).
        mcycles += 2 + 3 + 2 + 1 + 1 + 1 + 2 + 3;
    }
    default(mcycles - 1)
}

/// M-cycles of one `.get3Indexes` pass of `WriteShuffledPalTriplets`
/// for shuffle flags `flags` (bits 5-7 of a [`PALETTE_IDS`] byte):
/// bit 0 takes 12 set or 18 clear, bit 1 16 or 22, bit 2 14 or 5, and
/// the shared tail 10 (`ld a, [de]`, `ld [hli], a`, `inc de`, `dec c`,
/// `jr nz`; the last pass's 1 less is the same for every header).
fn shuffle_pass_mcycles(flags: u8) -> u32 {
    let bit = |n: u8, set: u32, clear: u32| if flags & (1 << n) != 0 { set } else { clear };
    bit(0, 12, 18) + bit(1, 16, 22) + bit(2, 14, 5) + 10
}

/// The 12 colours palettes ID `id` loads, in the order the boot ROM
/// writes them: OBJ palette 0, OBJ palette 1, BG palette 0. With the
/// triplet `(a, b, c)`: BG is `c`; OBJ 0 is `a` if flag bit 0 is set,
/// else `c`; OBJ 1 is `b` if flag bit 2 is set, else `a` if bit 1 is
/// set, else `c` (the code of `WriteShuffledPalTriplets`; its comment
/// has bits 0 and 1 the other way round, which SameBoy's ID 0 default
/// of OBJ 4, OBJ 4, BG 29 rules out).
pub(crate) fn colors(id: u8) -> [u16; 12] {
    entry_colors(id_entry(id))
}

/// The [`PALETTE_IDS`] byte of palettes ID `id`.
fn id_entry(id: u8) -> u8 {
    PALETTE_IDS.get(usize::from(id)).copied().unwrap_or(0x7C)
}

/// [`colors`] for a [`PALETTE_IDS`] byte.
fn entry_colors(entry: u8) -> [u16; 12] {
    let [a, b, c] = PALETTE_TRIPLETS[usize::from(entry & 0x1F) % PALETTE_TRIPLETS.len()];
    let flags = entry >> 5;
    let obj0 = if flags & 1 != 0 { a } else { c };
    let obj1 = match flags {
        f if f & 4 != 0 => b,
        f if f & 2 != 0 => a,
        _ => c,
    };
    let mut out = [0; 12];
    for (chunk, offset) in out.chunks_mut(4).zip([obj0, obj1, c]) {
        let start = usize::from(offset) / 2;
        chunk.copy_from_slice(&COLORS[start..start + 4]);
    }
    out
}
