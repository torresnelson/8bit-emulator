//! PPU: LCD timing, STAT / LY / LYC, VRAM, OAM, palettes and a scanline
//! renderer.
//!
//! # Timing
//!
//! 456 dots per line, 154 lines per frame. Dots below count from the
//! start of a line as the PPU sees it (the DMG timeline measured by
//! SameBoy and Mooneye's `ppu/*` tests). On lines 0-143:
//!
//! | Dot          | Event                                                |
//! |--------------|------------------------------------------------------|
//! | 3            | LY changes, STAT reads mode 0, OAM reads blocked,    |
//! |              | LY = LYC flag clears, mode 2 interrupt (lines 1-143) |
//! | 4            | STAT mode 2, LY = LYC compared, OAM writes blocked,  |
//! |              | mode 2 interrupt on line 0                           |
//! | 80           | VRAM reads blocked, OAM writes allowed again (DMG)   |
//! | 84           | STAT mode 3, VRAM and OAM blocked                    |
//! | 89           | pixel transfer starts (the line is rendered here)    |
//! | 256 + p      | STAT mode 0, VRAM and OAM open, HBlank DMA           |
//! | 257 + p      | mode 0 interrupt                                     |
//!
//! `p` is the mode 3 penalty: `SCX % 8`, 6 dots when the window starts
//! on the line, and per object 6 dots plus `5 - x % 8` (floored at 0)
//! for the first object in each BG or window tile (Pan Docs, "Mode 3
//! length"). So mode 3 lasts `172 + p` dots.
//!
//! Lines 144-152: LY changes at dot 2 and is compared at dot 4; line 144
//! enters mode 1 and requests VBlank at dot 5. Line 153 reads LY = 153
//! only for dots 2-5 and 0 after that; LYC = 153 matches during dots
//! 6-7 and LYC = 0 from dot 12.
//!
//! Turning the LCD on starts line 0 without mode 2: STAT reads mode 0
//! until dot 79, mode 3 runs from dot 79 (rendering at 84) and the line
//! is 449 dots long, so later lines start 7 dots earlier than usual.
//!
//! The STAT interrupt is the rising edge of the OR of the enabled
//! sources (the LY = LYC line and the current mode's source), so a
//! source that turns on while another holds the line high is
//! "blocked". Interrupts are requested at the event's dot; the `sm83`
//! core samples them at the end of each opcode fetch cycle (mid-cycle
//! while halted on DMG), which lines up with Mooneye's `ppu/intr_*`
//! tests.
//!
//! CPU access: [`Ppu::cpu_read_vram`] and friends return `$FF` (reads)
//! or drop the write while the PPU owns VRAM or OAM, and CGB palette
//! data is blocked during mode 3.
//!
//! Colors are `0x00RRGGBB` (the same convention as `nes-core`'s
//! palette, ready for `minifb`). DMG shades come from
//! [`Ppu::set_dmg_shades`] (default [`DMG_GREEN`]); CGB colors convert
//! RGB555 by bit replication, without LCD color correction.
//!
//! Not modeled: mid-line register changes (the whole line is rendered
//! at dot 89 from the registers at that moment), CGB-specific PPU
//! timing (a CGB uses the DMG timeline above), the blank first frame
//! after turning the LCD on, the DMG STAT write interrupt bug, the OAM
//! corruption bug and window corner cases (`WX` = 0 or 166).
//!
//! Reference: Pan Docs, "Rendering", "LCD Control", "LCD Status
//! Registers", "Palettes", "VRAM Tile Data", "VRAM Tile Maps", "OAM";
//! SameBoy `Core/display.c`.

use alloc::vec;
use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::interrupt;

pub const SCREEN_WIDTH: usize = 160;
pub const SCREEN_HEIGHT: usize = 144;
pub const DOTS_PER_LINE: u32 = 456;
pub const LINES_PER_FRAME: u8 = 154;
pub const DOTS_PER_FRAME: u32 = DOTS_PER_LINE * LINES_PER_FRAME as u32;
/// Dots of mode 2.
pub const OAM_SCAN_DOTS: u32 = 80;
/// Shortest mode 3.
pub const MODE3_MIN_DOTS: u32 = 172;
/// VRAM size: one 8 KiB bank on DMG, two on CGB.
pub const VRAM_SIZE: usize = 0x4000;
pub const OAM_SIZE: usize = 0xA0;

/// Dot of a visible line where LY changes.
pub const LY_DOT: u32 = 3;
/// Dot of a visible line where STAT starts reading mode 2.
pub const MODE2_DOT: u32 = 4;
/// Dot of a visible line where STAT starts reading mode 3.
pub const MODE3_DOT: u32 = MODE2_DOT + OAM_SCAN_DOTS;
/// Dot of a visible line where the pixel transfer (and rendering)
/// starts.
pub const RENDER_DOT: u32 = MODE3_DOT + 5;
/// Dots from [`RENDER_DOT`] to mode 0 without any penalty.
const TRANSFER_DOTS: u32 = MODE3_MIN_DOTS - 5;
/// Dot where VRAM reads become blocked (DMG).
const VRAM_READ_BLOCK_DOT: u32 = MODE3_DOT - 4;
/// Dot where CGB palette data becomes blocked.
const PALETTE_BLOCK_DOT: u32 = MODE3_DOT + 3;
/// Length of line 0 after the LCD is turned on.
pub const LCD_ON_LINE_DOTS: u32 = DOTS_PER_LINE - 7;
/// Dot of the LCD-on line 0 where STAT starts reading mode 3.
const LCD_ON_MODE3_DOT: u32 = 79;
/// Dot of the LCD-on line 0 where rendering starts.
const LCD_ON_RENDER_DOT: u32 = 84;
/// Dot of a visible line where the next line's mode 2 source is armed.
const MODE2_ARM_DOT: u32 = DOTS_PER_LINE - 2;
/// [`MODE2_ARM_DOT`] for the LCD-on line 0.
const LCD_ON_MODE2_ARM_DOT: u32 = LCD_ON_LINE_DOTS - 2;

/// The CGB's LCD-off color.
const WHITE: u32 = 0xFFFFFF;

/// Classic green DMG shades, lightest first.
pub const DMG_GREEN: [u32; 4] = [0xE0F8D0, 0x88C070, 0x346856, 0x081820];
/// Neutral grey shades, lightest first.
pub const DMG_GREY: [u32; 4] = [0xFFFFFF, 0xAAAAAA, 0x555555, 0x000000];

/// LCDC (`$FF40`) bits.
pub mod lcdc {
    pub const ENABLE: u8 = 0x80;
    pub const WINDOW_MAP: u8 = 0x40;
    pub const WINDOW_ENABLE: u8 = 0x20;
    /// 1: tiles at `$8000` (unsigned); 0: `$9000` (signed).
    pub const TILE_DATA: u8 = 0x10;
    pub const BG_MAP: u8 = 0x08;
    pub const OBJ_SIZE: u8 = 0x04;
    pub const OBJ_ENABLE: u8 = 0x02;
    /// DMG: BG and window enable. CGB: BG / window master priority.
    pub const BG_ENABLE: u8 = 0x01;
}

/// STAT (`$FF41`) bits.
pub mod stat {
    pub const LYC_INT: u8 = 0x40;
    pub const MODE2_INT: u8 = 0x20;
    pub const MODE1_INT: u8 = 0x10;
    pub const MODE0_INT: u8 = 0x08;
    pub const LYC_EQUAL: u8 = 0x04;
}

/// PPU mode as reported in STAT bits 0-1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    HBlank = 0,
    VBlank = 1,
    OamScan = 2,
    Drawing = 3,
}

/// A sprite pixel that won the sprite-vs-sprite priority.
#[derive(Debug, Clone, Copy)]
struct ObjPixel {
    color: u32,
    behind_bg: bool,
}

/// Which CPU accesses the PPU currently blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Blocked {
    oam_read: bool,
    oam_write: bool,
    vram_read: bool,
    vram_write: bool,
    palette: bool,
}

impl Blocked {
    const ALL: Blocked = Blocked {
        oam_read: true,
        oam_write: true,
        vram_read: true,
        vram_write: true,
        palette: true,
    };
}

#[derive(Debug, Clone)]
pub struct Ppu {
    vram: Vec<u8>,
    vram_bank: u8,
    oam: [u8; OAM_SIZE],
    lcdc: u8,
    /// Writable STAT bits 3-6.
    stat: u8,
    scy: u8,
    scx: u8,
    /// LY as the CPU reads it.
    ly: u8,
    lyc: u8,
    bgp: u8,
    obp0: u8,
    obp1: u8,
    wy: u8,
    wx: u8,
    bg_palette: [u8; 64],
    obj_palette: [u8; 64],
    bcps: u8,
    ocps: u8,
    /// OPRI bit 0: 1 = DMG-style sprite priority by X.
    opri: u8,
    cgb: bool,
    /// A CGB in DMG compatibility mode: BGP, OBP0 and OBP1 pick colors
    /// from BG palette 0 and OBJ palettes 0 and 1 instead of the DMG
    /// shades (Pan Docs "Power Up Sequence"). Not saved: the bus
    /// derives it from the model and mode.
    compat: bool,
    /// Mode as STAT bits 0-1 read it.
    mode: Mode,
    /// Line being timed (0-153); LY follows it a few dots later.
    line: u8,
    /// Dot within the current line.
    dot: u32,
    /// The current line is line 0 right after the LCD was turned on.
    lcd_on_line: bool,
    /// Dot where mode 3 of the current line ends.
    mode0_dot: u32,
    /// Value compared with LYC, or `None` while the comparison is
    /// between lines (the flag reads 0).
    ly_compare: Option<u8>,
    /// STAT bit 2.
    lyc_flag: bool,
    /// The LY = LYC interrupt source.
    lyc_line: bool,
    /// Mode whose STAT interrupt source is active, if any.
    irq_mode: Option<Mode>,
    stat_line: bool,
    blocked: Blocked,
    window_line: u8,
    /// LY matched WY at some point this frame.
    wy_triggered: bool,
    /// Dots counted while the LCD is off, for blank frame pacing.
    off_dots: u32,
    frame: Vec<u32>,
    frame_ready: bool,
    frame_count: u64,
    dmg_shades: [u32; 4],
    /// Interrupt bits requested since the last [`Ppu::take_interrupts`].
    interrupts: u8,
    /// Mode 0 started since the last [`Ppu::take_hblank`].
    hblank: bool,
}

/// Bitplane-0 rows of the (R) tile the DMG boot ROM copies from its own
/// data to tile 25 (`$8190`, even bytes). Gambatte's dump
/// (`libgambatte/src/mem_dumps.h`, `setInitialVram`, the last eight
/// entries of `even_numbered_8010_to_81a0_dump`) and SameBoy's
/// `BootROMs/dmg_boot.asm` (`TrademarkSymbol`) agree on these rows.
const BOOT_TRADEMARK_TILE: [u8; 8] = [0x3C, 0x42, 0xB9, 0xA5, 0xB9, 0xA5, 0x42, 0x3C];

/// Doubles each of the 4 bits of `nibble` into an 8-bit row
/// (`%abcd` -> `%aabbccdd`), as the boot ROM scales the logo.
fn double_bits(nibble: u8) -> u8 {
    (0..4).fold(0, |row, bit| {
        if nibble & (1 << bit) != 0 {
            row | (0b11 << (2 * bit))
        } else {
            row
        }
    })
}

impl Ppu {
    /// A PPU as the boot ROM leaves it right after turning the LCD on
    /// (LCDC = `$91`, BGP = `$FC`): at dot 3 of line 0, in the dot
    /// phase the LCD-on write leaves (see [`Ppu::write_register`]). The
    /// bus then advances it to each boot ROM's hand-over position.
    /// `cgb` selects CGB mode (VRAM bank 1, color palettes, CGB
    /// priorities).
    pub fn new(cgb: bool) -> Self {
        Ppu {
            vram: vec![0; VRAM_SIZE],
            vram_bank: 0,
            oam: [0; OAM_SIZE],
            lcdc: 0x91,
            stat: 0,
            scy: 0,
            scx: 0,
            ly: 0,
            lyc: 0,
            bgp: 0xFC,
            obp0: 0xFF,
            obp1: 0xFF,
            wy: 0,
            wx: 0,
            bg_palette: [0xFF; 64],
            obj_palette: [0xFF; 64],
            bcps: 0,
            ocps: 0,
            opri: 0,
            cgb,
            compat: false,
            mode: Mode::HBlank,
            line: 0,
            dot: LY_DOT,
            lcd_on_line: false,
            mode0_dot: u32::MAX,
            ly_compare: Some(0),
            lyc_flag: true,
            lyc_line: true,
            irq_mode: None,
            stat_line: false,
            blocked: Blocked {
                oam_read: true,
                ..Blocked::default()
            },
            window_line: 0,
            wy_triggered: false,
            off_dots: 0,
            frame: vec![if cgb { WHITE } else { DMG_GREEN[0] }; SCREEN_WIDTH * SCREEN_HEIGHT],
            frame_ready: false,
            frame_count: 0,
            dmg_shades: DMG_GREEN,
            interrupts: 0,
            hblank: false,
        }
    }

    pub fn is_cgb(&self) -> bool {
        self.cgb
    }

    /// Mode as STAT reports it.
    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// LY as the CPU reads it.
    pub fn ly(&self) -> u8 {
        self.ly
    }

    /// Line being timed (0-153). Differs from [`Ppu::ly`] for a few
    /// dots at each line start and on line 153.
    pub fn line(&self) -> u8 {
        self.line
    }

    /// Dot within the current line (0-455; the line after LCD-on ends
    /// at [`LCD_ON_LINE_DOTS`]).
    pub fn dot(&self) -> u32 {
        self.dot
    }

    pub fn lcd_on(&self) -> bool {
        self.lcdc & lcdc::ENABLE != 0
    }

    /// 160x144 colors, `0x00RRGGBB`, row-major.
    pub fn frame_buffer(&self) -> &[u32] {
        &self.frame
    }

    /// Frames completed (VBlank starts, or 70224 dots with the LCD off).
    pub fn frame_count(&self) -> u64 {
        self.frame_count
    }

    /// Returns and clears the frame-ready flag, set when a frame
    /// completes.
    pub fn take_frame_ready(&mut self) -> bool {
        core::mem::take(&mut self.frame_ready)
    }

    /// Sets the four DMG shades, lightest first. Affects lines drawn
    /// from now on, except on a CGB in compatibility mode, which
    /// colors through palette RAM.
    pub fn set_dmg_shades(&mut self, shades: [u32; 4]) {
        self.dmg_shades = shades;
    }

    /// Returns and clears requested interrupt bits ([`interrupt`]).
    pub fn take_interrupts(&mut self) -> u8 {
        core::mem::take(&mut self.interrupts)
    }

    /// Returns and clears the "mode 0 started" flag (drives HBlank DMA).
    pub fn take_hblank(&mut self) -> bool {
        core::mem::take(&mut self.hblank)
    }

    pub fn oam(&self) -> &[u8; OAM_SIZE] {
        &self.oam
    }

    /// Writes the VRAM the monochrome and SGB boot ROMs leave behind:
    /// the 48-byte header logo `logo` (`$0104-$0133`) decompressed into
    /// tiles 1-24 and the logo's tile map, plus, when `trademark` is
    /// set, the (R) tile 25 and its map entry. Each logo nibble becomes
    /// one 8-pixel row in bitplane 0 (bitplane 1 stays 0), written
    /// twice, so a byte pair makes the top or bottom half of a tile.
    /// The map holds `$01-$0C` at `$9904`, `$0D-$18` at `$9924` and
    /// `$19` at `$9910` (Pan Docs, "Power Up Sequence"; SameBoy
    /// `BootROMs/dmg_boot.asm`; Gambatte `setInitialVram`, whose dump
    /// matches this for the standard logo). The DMG0 boot ROM has no
    /// (R) (Pan Docs; ISSOtm's `gb-bootroms` `src/dmg.asm`).
    pub(crate) fn load_dmg_boot_vram(&mut self, logo: &[u8; 48], trademark: bool) {
        self.write_boot_logo_tiles(logo, trademark);
        self.write_boot_logo_map(trademark);
    }

    /// Writes the VRAM the CGB, CGB0 and AGB boot ROMs leave behind.
    /// They unpack the header logo into bank 0 tiles 1-24 and the (R)
    /// tile 25 as the DMG boot ROM does (Pan Docs, "Power Up
    /// Sequence"; Gambatte `setInitialVram` keeps the same `$8010`
    /// dump with `cgb` set). The big "GAME BOY" logo tiles live in bank
    /// 1, and the boot ROM ends by HDMA-copying zeroed WRAM bank 2 over
    /// bank 1 tiles `$8000-$840F` and the logo map rows `$98A0-$99CF`
    /// of both banks, so the bank 0 map, the attribute map and the rest
    /// of bank 1 end up zero (SameBoy `BootROMs/cgb_boot.asm`
    /// `Preboot`; Gambatte's dump). In compatibility mode the DMG logo
    /// map ([`Ppu::load_dmg_boot_vram`]) follows when `dmg_map` is set.
    pub(crate) fn load_cgb_boot_vram(&mut self, logo: &[u8; 48], dmg_map: bool) {
        self.write_boot_logo_tiles(logo, true);
        if dmg_map {
            self.write_boot_logo_map(true);
        }
    }

    /// Bank 0 tiles 1-24 from the header logo, and the (R) tile 25
    /// when `trademark` is set.
    fn write_boot_logo_tiles(&mut self, logo: &[u8; 48], trademark: bool) {
        let mut addr = 0x0010;
        for &byte in logo {
            for nibble in [byte >> 4, byte & 0x0F] {
                let row = double_bits(nibble);
                self.vram[addr] = row;
                self.vram[addr + 2] = row;
                addr += 4;
            }
        }
        if trademark {
            for (i, &row) in BOOT_TRADEMARK_TILE.iter().enumerate() {
                self.vram[0x0190 + 2 * i] = row;
            }
        }
    }

    /// The DMG logo map in bank 0: `$01-$0C` at `$9904`, `$0D-$18` at
    /// `$9924` and, when `trademark` is set, the (R) `$19` at `$9910`.
    fn write_boot_logo_map(&mut self, trademark: bool) {
        for i in 0..12u8 {
            self.vram[0x1904 + usize::from(i)] = 0x01 + i;
            self.vram[0x1924 + usize::from(i)] = 0x0D + i;
        }
        if trademark {
            self.vram[0x1910] = 0x19;
        }
    }

    /// Both VRAM banks (bank 1 at offset `$2000`; unused on DMG).
    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    /// CGB background palette RAM (8 palettes x 4 colors x 2 bytes).
    pub fn bg_palette_ram(&self) -> &[u8; 64] {
        &self.bg_palette
    }

    /// CGB object palette RAM.
    pub fn obj_palette_ram(&self) -> &[u8; 64] {
        &self.obj_palette
    }

    // ---- CPU access ----

    fn vram_index(&self, addr: u16) -> usize {
        usize::from(self.vram_bank) * 0x2000 + usize::from(addr & 0x1FFF)
    }

    /// Reads `$8000-$9FFF` in the bank selected by VBK, ignoring PPU
    /// blocking (DMA, debuggers).
    pub fn read_vram(&self, addr: u16) -> u8 {
        self.vram[self.vram_index(addr)]
    }

    /// Writes `$8000-$9FFF` in the bank selected by VBK, ignoring PPU
    /// blocking (DMA, tests).
    pub fn write_vram(&mut self, addr: u16, value: u8) {
        let i = self.vram_index(addr);
        self.vram[i] = value;
    }

    /// CPU read of VRAM: `$FF` while the PPU owns it.
    pub fn cpu_read_vram(&self, addr: u16) -> u8 {
        if self.blocked.vram_read {
            0xFF
        } else {
            self.read_vram(addr)
        }
    }

    /// CPU write to VRAM: dropped while the PPU owns it.
    pub fn cpu_write_vram(&mut self, addr: u16, value: u8) {
        if !self.blocked.vram_write {
            self.write_vram(addr, value);
        }
    }

    /// Reads `$FE00-$FE9F` (low address byte, modulo the OAM size),
    /// ignoring PPU blocking.
    pub fn read_oam(&self, addr: u16) -> u8 {
        self.oam[usize::from(addr & 0xFF) % OAM_SIZE]
    }

    /// Writes OAM, ignoring PPU blocking (OAM DMA, tests).
    pub fn write_oam(&mut self, addr: u16, value: u8) {
        self.oam[usize::from(addr & 0xFF) % OAM_SIZE] = value;
    }

    /// CPU read of OAM: `$FF` while the PPU owns it.
    pub fn cpu_read_oam(&self, addr: u16) -> u8 {
        if self.blocked.oam_read {
            0xFF
        } else {
            self.read_oam(addr)
        }
    }

    /// CPU write to OAM: dropped while the PPU owns it.
    pub fn cpu_write_oam(&mut self, addr: u16, value: u8) {
        if !self.blocked.oam_write {
            self.write_oam(addr, value);
        }
    }

    /// Reads a PPU register (`$FF40-$FF4B`, `$FF4F`, `$FF68-$FF6C`).
    pub fn read_register(&self, addr: u16) -> u8 {
        match addr {
            0xFF40 => self.lcdc,
            0xFF41 => {
                let lyc = if self.lyc_flag { stat::LYC_EQUAL } else { 0 };
                0x80 | self.stat | lyc | self.mode as u8
            }
            0xFF42 => self.scy,
            0xFF43 => self.scx,
            0xFF44 => self.ly,
            0xFF45 => self.lyc,
            0xFF47 => self.bgp,
            0xFF48 => self.obp0,
            0xFF49 => self.obp1,
            0xFF4A => self.wy,
            0xFF4B => self.wx,
            0xFF4F if self.cgb => 0xFE | self.vram_bank,
            0xFF68 if self.cgb => 0x40 | self.bcps,
            0xFF69 if self.cgb && !self.blocked.palette => {
                self.bg_palette[usize::from(self.bcps & 0x3F)]
            }
            0xFF6A if self.cgb => 0x40 | self.ocps,
            0xFF6B if self.cgb && !self.blocked.palette => {
                self.obj_palette[usize::from(self.ocps & 0x3F)]
            }
            0xFF6C if self.cgb => 0xFE | self.opri,
            _ => 0xFF,
        }
    }

    /// Writes a PPU register. `$FF46` (OAM DMA) belongs to the bus.
    ///
    /// Turning the LCD on starts line 0 at dot 0 at the moment of the
    /// write, so with the bus ticking 4 dots before each CPU access the
    /// CPU sees dots that are multiples of 4 from then on.
    pub fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF40 => self.write_lcdc(value),
            0xFF41 => {
                self.stat = value & 0x78;
                self.update_stat();
            }
            0xFF42 => self.scy = value,
            0xFF43 => self.scx = value,
            0xFF44 => {}
            0xFF45 => {
                self.lyc = value;
                self.update_stat();
            }
            0xFF47 => self.bgp = value,
            0xFF48 => self.obp0 = value,
            0xFF49 => self.obp1 = value,
            0xFF4A => self.wy = value,
            0xFF4B => self.wx = value,
            0xFF4F if self.cgb => self.vram_bank = value & 0x01,
            0xFF68 if self.cgb => self.bcps = value & 0xBF,
            0xFF69 if self.cgb => {
                // A blocked write is lost but still advances the index.
                if !self.blocked.palette {
                    self.bg_palette[usize::from(self.bcps & 0x3F)] = value;
                }
                self.bcps = auto_increment(self.bcps);
            }
            0xFF6A if self.cgb => self.ocps = value & 0xBF,
            0xFF6B if self.cgb => {
                if !self.blocked.palette {
                    self.obj_palette[usize::from(self.ocps & 0x3F)] = value;
                }
                self.ocps = auto_increment(self.ocps);
            }
            0xFF6C if self.cgb => self.opri = value & 0x01,
            _ => {}
        }
    }

    /// BCPS (`$FF68`) or OCPS (`$FF6A`) on a CGB in DMG compatibility
    /// mode, where the palette index registers stay readable and
    /// writable but the data registers are locked (Mooneye
    /// `boot_hwio-C`, `bits/unused_hwio-C`; SameBoy).
    pub(crate) fn compat_palette_index(&self, addr: u16) -> u8 {
        0x40 | if addr == 0xFF68 { self.bcps } else { self.ocps }
    }

    /// Writes BCPS or OCPS in DMG compatibility mode (see
    /// [`Ppu::compat_palette_index`]).
    pub(crate) fn set_compat_palette_index(&mut self, addr: u16, value: u8) {
        if addr == 0xFF68 {
            self.bcps = value & 0xBF;
        } else {
            self.ocps = value & 0xBF;
        }
    }

    /// Turns CGB compatibility-mode coloring on or off (see
    /// [`Ppu::load_compat_palettes`]).
    pub(crate) fn set_compat(&mut self, compat: bool) {
        self.compat = compat;
    }

    /// Puts a DMG-mode PPU on a CGB in compatibility mode with the boot
    /// ROM's palettes `colors` (RGB555: OBJ 0, OBJ 1, BG 0), written
    /// as the boot ROM does: 16 bytes to OCPD from OCPS = `$80`, then 8
    /// to BCPD from BCPS = `$80`. That leaves OCPS at `$90` and BCPS at
    /// `$88` (`$D0` and `$C8` as read; Mooneye `boot_hwio-C`).
    pub(crate) fn load_compat_palettes(&mut self, colors: &[u16; 12]) {
        self.compat = true;
        let (obj, bg) = colors.split_at(8);
        for (ram, spec, colors) in [
            (&mut self.obj_palette, &mut self.ocps, obj),
            (&mut self.bg_palette, &mut self.bcps, bg),
        ] {
            *spec = 0x80;
            for byte in colors.iter().flat_map(|c| c.to_le_bytes()) {
                ram[usize::from(*spec & 0x3F)] = byte;
                *spec = auto_increment(*spec);
            }
        }
    }

    fn write_lcdc(&mut self, value: u8) {
        let was_on = self.lcd_on();
        self.lcdc = value;
        if was_on && !self.lcd_on() {
            // LY resets, STAT reads mode 0 and the screen goes blank
            // (lightest color). The LY = LYC flag keeps its value.
            self.ly = 0;
            self.line = 0;
            self.dot = 0;
            self.mode = Mode::HBlank;
            self.blocked = Blocked::default();
            self.off_dots = 0;
            let blank = self.blank_color();
            self.frame.fill(blank);
        } else if !was_on && self.lcd_on() {
            self.line = 0;
            self.dot = 0;
            self.lcd_on_line = true;
            self.mode0_dot = u32::MAX;
            self.irq_mode = None;
            self.window_line = 0;
            self.wy_triggered = false;
        }
    }

    /// Fills the frame with the LCD-off color, for a frame shown
    /// before the first line is drawn (a CGB in compatibility mode
    /// after [`Ppu::load_compat_palettes`]).
    pub(crate) fn blank_frame(&mut self) {
        let blank = self.blank_color();
        self.frame.fill(blank);
    }

    fn blank_color(&self) -> u32 {
        if self.cgb || self.compat {
            WHITE
        } else {
            self.dmg_shades[0]
        }
    }

    // ---- Timing ----

    /// Advances `dots` PPU dots (4.194304 MHz, not doubled in CGB double
    /// speed).
    pub fn tick(&mut self, dots: u32) {
        for _ in 0..dots {
            self.step_dot();
        }
    }

    fn step_dot(&mut self) {
        if !self.lcd_on() {
            self.off_dots += 1;
            if self.off_dots >= DOTS_PER_FRAME {
                self.off_dots = 0;
                self.frame_ready = true;
                self.frame_count += 1;
            }
            return;
        }
        self.dot += 1;
        let line_dots = if self.lcd_on_line {
            LCD_ON_LINE_DOTS
        } else {
            DOTS_PER_LINE
        };
        if self.dot == line_dots {
            self.dot = 0;
            self.lcd_on_line = false;
            self.line += 1;
            if self.line == LINES_PER_FRAME {
                self.line = 0;
                self.window_line = 0;
                self.wy_triggered = false;
            }
        }
        match self.line {
            0..=143 if self.lcd_on_line => self.lcd_on_line_event(),
            0..=143 => self.visible_line_event(),
            144..=152 => self.vblank_line_event(),
            _ => self.last_line_event(),
        }
    }

    /// Lines 0-143.
    fn visible_line_event(&mut self) {
        match self.dot {
            LY_DOT => {
                self.ly = self.line;
                self.mode = Mode::HBlank;
                self.blocked.oam_read = true;
                if self.line != 0 {
                    // The mode 2 interrupt comes one dot before STAT
                    // changes, except on line 0.
                    self.irq_mode = Some(Mode::OamScan);
                    self.ly_compare = None;
                } else {
                    self.ly_compare = Some(0);
                }
                self.update_stat();
            }
            MODE2_DOT => {
                self.mode = Mode::OamScan;
                self.blocked.oam_write = true;
                self.ly_compare = Some(self.line);
                self.irq_mode = Some(Mode::OamScan);
                self.update_stat();
                self.irq_mode = None;
                self.update_stat();
            }
            VRAM_READ_BLOCK_DOT => {
                self.blocked.vram_read = !self.cgb;
                self.blocked.oam_write = self.cgb;
            }
            MODE3_DOT => {
                self.mode = Mode::Drawing;
                self.blocked = Blocked {
                    palette: false,
                    ..Blocked::ALL
                };
                self.update_stat();
            }
            PALETTE_BLOCK_DOT => self.blocked.palette = true,
            RENDER_DOT => self.start_transfer(),
            // The mode 2 source is armed at the end of the line (but
            // only checked when something updates the STAT line).
            MODE2_ARM_DOT => {
                if self.line != 143 {
                    self.irq_mode = Some(Mode::OamScan);
                }
            }
            dot => self.mode0_event(dot),
        }
    }

    /// Line 0 right after the LCD is turned on: no mode 2.
    fn lcd_on_line_event(&mut self) {
        match self.dot {
            1 => {
                self.mode = Mode::HBlank;
                self.irq_mode = None;
                self.blocked = Blocked::default();
                self.ly_compare = Some(0);
                self.update_stat();
            }
            77 => self.blocked.oam_write = true,
            LCD_ON_MODE3_DOT => {
                self.mode = Mode::Drawing;
                self.blocked = Blocked {
                    vram_read: !self.cgb,
                    vram_write: !self.cgb,
                    palette: false,
                    ..Blocked::ALL
                };
            }
            81 => self.blocked.palette = true,
            LCD_ON_RENDER_DOT => {
                self.blocked.vram_read = true;
                self.blocked.vram_write = true;
                self.start_transfer();
            }
            LCD_ON_MODE2_ARM_DOT => self.irq_mode = Some(Mode::OamScan),
            dot => self.mode0_event(dot),
        }
    }

    fn mode0_event(&mut self, dot: u32) {
        if dot == self.mode0_dot {
            self.mode = Mode::HBlank;
            self.irq_mode = Some(Mode::HBlank);
            self.blocked = Blocked::default();
            self.hblank = true;
        } else if dot == self.mode0_dot.wrapping_add(1) {
            self.update_stat();
        }
    }

    /// Renders the line and schedules the end of mode 3.
    fn start_transfer(&mut self) {
        let penalty = self.render_line();
        self.mode0_dot = self.dot + TRANSFER_DOTS + penalty;
    }

    /// Lines 144-152.
    fn vblank_line_event(&mut self) {
        match self.dot {
            0 => {
                self.ly_compare = None;
                self.update_stat();
            }
            2 => {
                self.ly = self.line;
                // VBlank start also counts as a mode 2 event.
                if self.line == 144 && !self.stat_line && self.stat & stat::MODE2_INT != 0 {
                    self.raise(interrupt::STAT);
                }
            }
            4 => {
                self.ly_compare = Some(self.line);
                self.update_stat();
            }
            5 if self.line == 144 => {
                self.mode = Mode::VBlank;
                self.raise(interrupt::VBLANK);
                if !self.stat_line && self.stat & stat::MODE2_INT != 0 {
                    self.raise(interrupt::STAT);
                }
                self.irq_mode = Some(Mode::VBlank);
                self.update_stat();
                self.frame_ready = true;
                self.frame_count += 1;
            }
            _ => {}
        }
    }

    /// Line 153: LY reads 0 early.
    fn last_line_event(&mut self) {
        match self.dot {
            0 => {
                self.ly_compare = None;
                self.update_stat();
            }
            2 => self.ly = 153,
            6 => {
                self.ly = 0;
                self.ly_compare = Some(153);
                self.update_stat();
            }
            8 => {
                self.ly_compare = None;
                self.update_stat();
            }
            12 => {
                self.ly_compare = Some(0);
                self.update_stat();
            }
            _ => {}
        }
    }

    fn raise(&mut self, bits: u8) {
        self.interrupts |= bits;
    }

    /// Recomputes the LY = LYC flag and the STAT interrupt line, and
    /// requests the STAT interrupt on its rising edge. Frozen while the
    /// LCD is off.
    fn update_stat(&mut self) {
        if !self.lcd_on() {
            return;
        }
        match self.ly_compare {
            Some(ly) => {
                self.lyc_flag = ly == self.lyc;
                self.lyc_line = self.lyc_flag;
            }
            // Between lines the flag reads 0 but the interrupt source
            // keeps its level.
            None => self.lyc_flag = false,
        }
        let mode_source = match self.irq_mode {
            Some(Mode::HBlank) => stat::MODE0_INT,
            Some(Mode::VBlank) => stat::MODE1_INT,
            Some(Mode::OamScan) => stat::MODE2_INT,
            Some(Mode::Drawing) | None => 0,
        };
        let line =
            self.stat & mode_source != 0 || (self.stat & stat::LYC_INT != 0 && self.lyc_line);
        if line && !self.stat_line {
            self.raise(interrupt::STAT);
        }
        self.stat_line = line;
    }

    // ---- Rendering ----

    /// Color `index` through DMG palette register `palette`: a DMG
    /// shade, or in compatibility mode a color of CGB palette `cgb`
    /// in `ram`.
    fn dmg_color(&self, palette: u8, index: u8, ram: &[u8; 64], cgb: u8) -> u32 {
        let shade = (palette >> (index * 2)) & 0x03;
        if self.compat {
            cgb_color(ram, cgb, shade)
        } else {
            self.dmg_shades[usize::from(shade)]
        }
    }

    /// Tile row bytes (low, high) for `tile_addr` (offset into a VRAM
    /// bank) in `bank`.
    fn tile_row(&self, bank: usize, tile_addr: usize, row: usize) -> (u8, u8) {
        let i = bank * 0x2000 + ((tile_addr + row * 2) & 0x1FFF);
        (self.vram[i], self.vram[(i + 1) & (VRAM_SIZE - 1)])
    }

    /// Up to 10 OAM indices on line `ly`, in OAM order.
    fn scan_oam(&self, height: i16) -> ([u8; 10], usize) {
        let mut found = [0u8; 10];
        let mut count = 0;
        let ly = i16::from(self.ly);
        for i in 0..40 {
            let y = i16::from(self.oam[i * 4]) - 16;
            if ly >= y && ly < y + height {
                found[count] = i as u8;
                count += 1;
                if count == 10 {
                    break;
                }
            }
        }
        (found, count)
    }

    /// Draws line LY into the frame and returns the mode 3 penalty in
    /// dots (fine scroll, window start, objects).
    fn render_line(&mut self) -> u32 {
        let ly = usize::from(self.ly);
        let mut bg_index = [0u8; SCREEN_WIDTH];
        let mut bg_priority = [false; SCREEN_WIDTH];
        let mut row = [0u32; SCREEN_WIDTH];

        if self.ly == self.wy {
            self.wy_triggered = true;
        }
        let bg_on = self.cgb || self.lcdc & lcdc::BG_ENABLE != 0;
        let window_on =
            bg_on && self.lcdc & lcdc::WINDOW_ENABLE != 0 && self.wy_triggered && self.wx <= 166;
        let mut window_drawn = false;
        let bg_map = if self.lcdc & lcdc::BG_MAP != 0 {
            0x1C00
        } else {
            0x1800
        };
        let win_map = if self.lcdc & lcdc::WINDOW_MAP != 0 {
            0x1C00
        } else {
            0x1800
        };

        for x in 0..SCREEN_WIDTH {
            if !bg_on {
                // Blank BG and window: color 0 still goes through BGP,
                // and in compatibility mode through BG palette 0
                // (SameBoy `render_pixel_if_possible`; Gambatte
                // `bgPalette[0]`).
                row[x] = self.dmg_color(self.bgp, 0, &self.bg_palette, 0);
                continue;
            }
            let (map, px, py) = if window_on && x + 7 >= usize::from(self.wx) {
                window_drawn = true;
                (
                    win_map,
                    x + 7 - usize::from(self.wx),
                    usize::from(self.window_line),
                )
            } else {
                (
                    bg_map,
                    (x + usize::from(self.scx)) & 0xFF,
                    (ly + usize::from(self.scy)) & 0xFF,
                )
            };
            let map_addr = map + (py / 8) * 32 + px / 8;
            let tile = self.vram[map_addr];
            let attr = if self.cgb {
                self.vram[0x2000 + map_addr]
            } else {
                0
            };
            let tile_addr = if self.lcdc & lcdc::TILE_DATA != 0 {
                usize::from(tile) * 16
            } else {
                (0x1000 + i32::from(tile as i8) * 16) as usize
            };
            let mut line = py % 8;
            if attr & 0x40 != 0 {
                line = 7 - line;
            }
            let (lo, hi) = self.tile_row(usize::from(attr >> 3 & 1), tile_addr, line);
            let mut bit = px % 8;
            if attr & 0x20 != 0 {
                bit = 7 - bit;
            }
            let shift = 7 - bit;
            let index = ((hi >> shift) & 1) << 1 | ((lo >> shift) & 1);
            bg_index[x] = index;
            bg_priority[x] = attr & 0x80 != 0;
            row[x] = if self.cgb {
                cgb_color(&self.bg_palette, attr & 0x07, index)
            } else {
                self.dmg_color(self.bgp, index, &self.bg_palette, 0)
            };
        }
        if window_drawn {
            self.window_line = self.window_line.wrapping_add(1);
        }

        let height: i16 = if self.lcdc & lcdc::OBJ_SIZE != 0 {
            16
        } else {
            8
        };
        let (mut sprites, count) = self.scan_oam(height);
        let mut penalty = u32::from(self.scx & 7);
        let window_start = if window_drawn {
            penalty += 6;
            Some(u32::from(self.wx.saturating_sub(7)))
        } else {
            None
        };
        // The DMG skips object fetches when objects are off; the CGB
        // still pays for them.
        if self.cgb || self.lcdc & lcdc::OBJ_ENABLE != 0 {
            penalty += self.obj_penalty(&sprites[..count], window_start);
        }

        if self.lcdc & lcdc::OBJ_ENABLE != 0 && count > 0 {
            let by_x = !self.cgb || self.opri & 1 != 0;
            if by_x {
                // Stable insertion sort by X; ties keep OAM order.
                for i in 1..count {
                    let mut j = i;
                    while j > 0
                        && self.oam[usize::from(sprites[j - 1]) * 4 + 1]
                            > self.oam[usize::from(sprites[j]) * 4 + 1]
                    {
                        sprites.swap(j - 1, j);
                        j -= 1;
                    }
                }
            }
            let mut obj: [Option<ObjPixel>; SCREEN_WIDTH] = [None; SCREEN_WIDTH];
            // Lowest priority first, so higher priority opaque pixels
            // overwrite: the first opaque sprite in priority order wins.
            for &index in sprites[..count].iter().rev() {
                self.draw_sprite(usize::from(index), height, &mut obj);
            }
            let master = !self.cgb || self.lcdc & lcdc::BG_ENABLE != 0;
            for x in 0..SCREEN_WIDTH {
                if let Some(p) = obj[x] {
                    let bg_wins =
                        master && bg_index[x] != 0 && (p.behind_bg || (self.cgb && bg_priority[x]));
                    if !bg_wins {
                        row[x] = p.color;
                    }
                }
            }
        }

        self.frame[ly * SCREEN_WIDTH..(ly + 1) * SCREEN_WIDTH].copy_from_slice(&row);
        penalty
    }

    /// Mode 3 dots spent fetching `sprites` (Pan Docs, "Mode 3 length"):
    /// 6 per object, plus, for the first object whose leftmost pixel
    /// falls in a given BG or window tile, the pixels of that tile right
    /// of it minus 2 (at least 0). OAM X = 0 counts as the tile's first
    /// pixel whatever SCX is; X >= 168 is never fetched.
    /// `window_start` is the screen X where the window begins.
    fn obj_penalty(&self, sprites: &[u8], window_start: Option<u32>) -> u32 {
        let scx = u32::from(self.scx & 7);
        // Bits 0-21: BG tiles; bits 32-52: window tiles.
        let mut seen: u64 = 0;
        let mut dots = 0;
        for &index in sprites {
            let x = u32::from(self.oam[usize::from(index) * 4 + 1]);
            if x >= 168 {
                continue;
            }
            let (tile, offset) = match window_start {
                Some(start) if x >= start + 8 => {
                    let p = x - 8 - start;
                    (32 + p / 8, p % 8)
                }
                _ if x == 0 => (0, 0),
                _ => ((x + scx) / 8, (x + scx) % 8),
            };
            if seen & (1 << tile) == 0 {
                seen |= 1 << tile;
                dots += 5u32.saturating_sub(offset);
            }
            dots += 6;
        }
        dots
    }

    fn draw_sprite(&self, index: usize, height: i16, obj: &mut [Option<ObjPixel>; SCREEN_WIDTH]) {
        let y = i16::from(self.oam[index * 4]) - 16;
        let x0 = i16::from(self.oam[index * 4 + 1]) - 8;
        let mut tile = self.oam[index * 4 + 2];
        let attr = self.oam[index * 4 + 3];
        if height == 16 {
            tile &= 0xFE;
        }
        let mut line = (i16::from(self.ly) - y) as usize;
        if attr & 0x40 != 0 {
            line = height as usize - 1 - line;
        }
        let bank = if self.cgb {
            usize::from(attr >> 3 & 1)
        } else {
            0
        };
        let (lo, hi) = self.tile_row(bank, usize::from(tile) * 16, line);
        for col in 0..8i16 {
            let x = x0 + col;
            if !(0..SCREEN_WIDTH as i16).contains(&x) {
                continue;
            }
            let bit = if attr & 0x20 != 0 { col } else { 7 - col };
            let color_index = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
            if color_index == 0 {
                continue;
            }
            let color = if self.cgb {
                cgb_color(&self.obj_palette, attr & 0x07, color_index)
            } else {
                let (palette, cgb) = if attr & 0x10 != 0 {
                    (self.obp1, 1)
                } else {
                    (self.obp0, 0)
                };
                self.dmg_color(palette, color_index, &self.obj_palette, cgb)
            };
            obj[x as usize] = Some(ObjPixel {
                color,
                behind_bg: attr & 0x80 != 0,
            });
        }
    }
}

/// Next BCPS / OCPS value after a data write: bits 0-5 count up when
/// bit 7 (auto-increment) is set, wrapping within the 64 bytes.
fn auto_increment(spec: u8) -> u8 {
    if spec & 0x80 != 0 {
        0x80 | (spec.wrapping_add(1) & 0x3F)
    } else {
        spec
    }
}

/// Color `index` of CGB palette `palette` in palette RAM `ram`, as
/// `0x00RRGGBB`.
fn cgb_color(ram: &[u8; 64], palette: u8, index: u8) -> u32 {
    let i = usize::from(palette) * 8 + usize::from(index) * 2;
    rgb555_to_rgb888(u16::from(ram[i]) | u16::from(ram[i + 1]) << 8)
}

/// Expands a little-endian RGB555 color (red in bits 0-4) to
/// `0x00RRGGBB` by bit replication, so 31 maps to 255.
pub fn rgb555_to_rgb888(color: u16) -> u32 {
    let expand = |c: u16| -> u32 {
        let c = u32::from(c & 0x1F);
        (c << 3) | (c >> 2)
    };
    expand(color) << 16 | expand(color >> 5) << 8 | expand(color >> 10)
}

fn mode_from_u8(v: u8) -> Result<Mode, StateError> {
    Ok(match v {
        0 => Mode::HBlank,
        1 => Mode::VBlank,
        2 => Mode::OamScan,
        3 => Mode::Drawing,
        _ => return Err(StateError::Invalid("PPU mode")),
    })
}

/// Everything but the DMG shades (a host setting). The frame buffer is
/// saved so the picture is complete right after a load.
impl Snapshot for Ppu {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.cgb);
        w.write_bytes(&self.vram);
        w.write_u8(self.vram_bank);
        w.write_array(&self.oam);
        for v in [
            self.lcdc, self.stat, self.scy, self.scx, self.ly, self.lyc, self.bgp, self.obp0,
            self.obp1, self.wy, self.wx,
        ] {
            w.write_u8(v);
        }
        w.write_array(&self.bg_palette);
        w.write_array(&self.obj_palette);
        w.write_u8(self.bcps);
        w.write_u8(self.ocps);
        w.write_u8(self.opri);
        w.write_u8(self.mode as u8);
        w.write_u8(self.line);
        w.write_u32(self.dot);
        w.write_bool(self.lcd_on_line);
        w.write_u32(self.mode0_dot);
        w.write_bool(self.ly_compare.is_some());
        w.write_u8(self.ly_compare.unwrap_or(0));
        w.write_bool(self.lyc_flag);
        w.write_bool(self.lyc_line);
        w.write_u8(self.irq_mode.map_or(0xFF, |m| m as u8));
        w.write_bool(self.stat_line);
        let b = self.blocked;
        for v in [
            b.oam_read,
            b.oam_write,
            b.vram_read,
            b.vram_write,
            b.palette,
        ] {
            w.write_bool(v);
        }
        w.write_u8(self.window_line);
        w.write_bool(self.wy_triggered);
        w.write_u32(self.off_dots);
        for &pixel in &self.frame {
            w.write_u32(pixel);
        }
        w.write_bool(self.frame_ready);
        w.write_u64(self.frame_count);
        w.write_u8(self.interrupts);
        w.write_bool(self.hblank);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.cgb = r.read_bool()?;
        self.compat = false;
        r.read_bytes_into(&mut self.vram)?;
        self.vram_bank = r.read_u8()?;
        r.read_array_into(&mut self.oam)?;
        for v in [
            &mut self.lcdc,
            &mut self.stat,
            &mut self.scy,
            &mut self.scx,
            &mut self.ly,
            &mut self.lyc,
            &mut self.bgp,
            &mut self.obp0,
            &mut self.obp1,
            &mut self.wy,
            &mut self.wx,
        ] {
            *v = r.read_u8()?;
        }
        r.read_array_into(&mut self.bg_palette)?;
        r.read_array_into(&mut self.obj_palette)?;
        self.bcps = r.read_u8()?;
        self.ocps = r.read_u8()?;
        self.opri = r.read_u8()?;
        self.mode = mode_from_u8(r.read_u8()?)?;
        self.line = r.read_u8()?;
        self.dot = r.read_u32()?;
        self.lcd_on_line = r.read_bool()?;
        self.mode0_dot = r.read_u32()?;
        let has_compare = r.read_bool()?;
        let compare = r.read_u8()?;
        self.ly_compare = has_compare.then_some(compare);
        self.lyc_flag = r.read_bool()?;
        self.lyc_line = r.read_bool()?;
        self.irq_mode = match r.read_u8()? {
            0xFF => None,
            v => Some(mode_from_u8(v)?),
        };
        self.stat_line = r.read_bool()?;
        self.blocked = Blocked {
            oam_read: r.read_bool()?,
            oam_write: r.read_bool()?,
            vram_read: r.read_bool()?,
            vram_write: r.read_bool()?,
            palette: r.read_bool()?,
        };
        self.window_line = r.read_u8()?;
        self.wy_triggered = r.read_bool()?;
        self.off_dots = r.read_u32()?;
        for pixel in &mut self.frame {
            *pixel = r.read_u32()?;
        }
        self.frame_ready = r.read_bool()?;
        self.frame_count = r.read_u64()?;
        self.interrupts = r.read_u8()?;
        self.hblank = r.read_bool()?;
        let line_dots = if self.lcd_on_line {
            LCD_ON_LINE_DOTS
        } else {
            DOTS_PER_LINE
        };
        ensure(
            self.vram_bank <= 1
                && self.line < LINES_PER_FRAME
                && self.ly < LINES_PER_FRAME
                && self.dot < line_dots
                && self.off_dots < DOTS_PER_FRAME,
            "PPU position out of range",
        )
    }
}
