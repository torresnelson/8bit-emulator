//! Ricoh 2C02 PPU (NTSC): registers, VRAM, OAM and a dot-based renderer.
//!
//! References: NESdev wiki "PPU registers", "PPU scrolling" (the loopy
//! `v`/`t`/`x`/`w` model), "PPU rendering", "PPU sprite evaluation",
//! "PPU frame timing" and "PPU palettes".
//!
//! Timing: 341 dots per scanline, 262 scanlines per frame. Scanlines
//! 0-239 are visible, 240 is idle, vblank starts at scanline 241 dot 1 and
//! ends on the pre-render scanline 261 dot 1. With rendering enabled, odd
//! frames skip the last dot of the pre-render scanline, as on the
//! composite 2C02 (the RGB 2C03/2C05 never skip it), and the sprites of
//! line 0 then show their first pixel at x = 0.
//!
//! The background is drawn through the usual 16-bit pattern and attribute
//! shift registers fed by fetches every 8 dots, so mid-frame scroll and
//! `PPUCTRL` changes take effect at the right dot. Sprites run dot by
//! dot too: secondary OAM is cleared on dots 1-64 and filled by the
//! evaluation state machine on dots 65-256 (from wherever `OAMADDR`
//! points, with the hardware's buggy overflow scan), the 8 slots are
//! fetched on dots 257-320 (range checked again with the height of
//! that moment) into 8 output units with X down-counters, which dot 339
//! arms. AccuracyCoin's sprite pages pin the details.
//!
//! Every address the PPU drives (rendering fetches, `PPUADDR` and
//! `PPUDATA` accesses) is reported to the cartridge through
//! [`Cartridge::notify_ppu_a12`] with a running dot counter, so mappers
//! that watch A12 (MMC3) need no PPU changes. The sprite fetches of
//! dots 257-320 are two garbage nametable fetches then the pattern low
//! and high bytes per 8-dot slot (tile `$FF` for an empty slot), so the
//! MMC3 counter clocks at dot 261 with sprites at `$1000`. Outside
//! rendering, `v` drives the address bus, so the new `v` after a
//! `PPUDATA` access is reported too.
//!
//! Output is a 256x240 buffer of palette indices (`$00-$3F`); convert with
//! [`NES_PALETTE`].

use alloc::vec;
use alloc::vec::Vec;
use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::cartridge::{Cartridge, Mirroring};

/// Visible width in pixels.
pub const SCREEN_WIDTH: usize = 256;
/// Visible height in pixels.
pub const SCREEN_HEIGHT: usize = 240;
/// Dots per scanline.
pub const DOTS_PER_SCANLINE: u16 = 341;
/// Scanlines per frame, including vblank and the pre-render line.
pub const SCANLINES_PER_FRAME: u16 = 262;
/// First vblank scanline; the vblank flag is set on its dot 1.
pub const VBLANK_SCANLINE: u16 = 241;
/// Pre-render scanline (sometimes numbered -1).
pub const PRE_RENDER_SCANLINE: u16 = 261;

/// `PPUCTRL` ($2000) bits.
pub mod ctrl {
    /// Base nametable select (bits 0-1).
    pub const NAMETABLE: u8 = 0x03;
    /// VRAM address increment per `PPUDATA` access: 0 = 1, 1 = 32.
    pub const INCREMENT_32: u8 = 0x04;
    /// Sprite pattern table for 8x8 sprites: 0 = `$0000`, 1 = `$1000`.
    pub const SPRITE_TABLE: u8 = 0x08;
    /// Background pattern table: 0 = `$0000`, 1 = `$1000`.
    pub const BG_TABLE: u8 = 0x10;
    /// Sprite size: 0 = 8x8, 1 = 8x16.
    pub const SPRITE_8X16: u8 = 0x20;
    /// Generate an NMI at the start of vblank.
    pub const NMI_ENABLE: u8 = 0x80;
}

/// `PPUMASK` ($2001) bits.
pub mod mask {
    pub const GRAYSCALE: u8 = 0x01;
    /// Show the background in the leftmost 8 pixels.
    pub const BG_LEFT: u8 = 0x02;
    /// Show sprites in the leftmost 8 pixels.
    pub const SPRITES_LEFT: u8 = 0x04;
    pub const SHOW_BG: u8 = 0x08;
    pub const SHOW_SPRITES: u8 = 0x10;
}

/// `PPUSTATUS` ($2002) bits.
pub mod status {
    pub const SPRITE_OVERFLOW: u8 = 0x20;
    pub const SPRITE_ZERO_HIT: u8 = 0x40;
    pub const VBLANK: u8 = 0x80;
}

/// Frames after which an I/O latch bit that is not driven decays to 0
/// (it reads 0 once more than this many frames started since). The
/// hardware varies: "At least one bit in this value decays after 3ms
/// to 30ms" (NESdev wiki, "PPU registers"), "about 600 milliseconds"
/// (blargg's `ppu_open_bus` readme); this is Mesen 2's "very
/// conservative estimate" (`NesPpu::SetOpenBus`), well inside the 1 s
/// that blargg's `ppu_open_bus` and AccuracyCoin's "PPU Register Open
/// Bus" allow.
pub(crate) const IO_DECAY_FRAMES: u64 = 3;

/// A common NTSC 2C02 palette as `0x00RRGGBB`, indexed by the 6-bit
/// palette index stored in the frame buffer.
pub const NES_PALETTE: [u32; 64] = [
    0x666666, 0x002A88, 0x1412A7, 0x3B00A4, 0x5C007E, 0x6E0040, 0x6C0600, 0x561D00, //
    0x333500, 0x0B4800, 0x005200, 0x004F08, 0x00404D, 0x000000, 0x000000, 0x000000, //
    0xADADAD, 0x155FD9, 0x4240FF, 0x7527FE, 0xA01ACC, 0xB71E7B, 0xB53120, 0x994E00, //
    0x6B6D00, 0x388700, 0x0C9300, 0x008F32, 0x007C8D, 0x000000, 0x000000, 0x000000, //
    0xFFFEFF, 0x64B0FF, 0x9290FF, 0xC676FF, 0xF36AFF, 0xFE6ECC, 0xFE8170, 0xEA9E22, //
    0xBCBE00, 0x88D800, 0x5CE430, 0x45E082, 0x48CDDE, 0x4F4F4F, 0x000000, 0x000000, //
    0xFFFEFF, 0xC0DFFF, 0xD3D2FF, 0xE8C8FF, 0xFBC2FF, 0xFEC4EA, 0xFECCC5, 0xF7D8A5, //
    0xE4E594, 0xCFEF96, 0xBDF4AB, 0xB3F3CC, 0xB5EBF2, 0xB8B8B8, 0x000000, 0x000000, //
];

/// Dots from the second `PPUADDR` write landing until `v` takes `t`:
/// from the second dot after, as the CPU's write cycle ends.
/// AccuracyCoin "Hybrid Addresses" pins it to the dot here (the new
/// `v` must reach the read dot of a nametable fetch, not its ALE dot);
/// the NESdev wiki ("PPU scrolling") says to wait "1 to 1.5 dots after
/// the write completes" and Mesen 2 uses 3 dots.
const V_DELAY: u8 = 3;

/// Dots from a `PPUDATA` read landing until its own read strobe
/// (/RD): on the fifth dot after. AccuracyCoin (`TEST_ALEAndRead`,
/// fa5e134) has a CPU read cycle on dots 223-225 strobe on dot 229
/// ("ALE" on 227); here that read lands on dot 224.
const PPUDATA_RD_DELAY: u8 = 6;

/// Dots from a `PPUDATA` write landing while rendering until `v`
/// increments. The write's state machine runs ALE on t2 and /WR on
/// t3.5-t4.5, counted from the end of the CPU cycle (AccuracyCoin
/// fa5e134, `$2007 write` timeline; lidnariq's Visual 2C02 timing on
/// the NESdev forum), and the tile counters step (TSTEP) on t4, half a
/// dot after /WR starts (Breaking NES PPU simulator, `vram_ctrl.cpp`),
/// the same dot a read's /RD strobe uses. A write lands one dot later
/// than a read ([`crate::WRITE_DOT`]), so on the fifth dot.
const PPUDATA_WR_DELAY: u8 = 5;

/// One of the 8 sprite output units: pattern shift registers (already
/// flipped horizontally if needed), attribute latch and X down-counter.
///
/// A unit is either counting (its counter is clocked on every visible
/// dot, rendering or not, until it reaches 0) or halted (drawing: its
/// shifters move one pixel per dot, but only while rendering). Dot 339
/// of a rendered line sets every unit counting, so a unit whose line
/// started in forced blank draws its stale pattern from x 0 as soon as
/// rendering resumes (AccuracyCoin "Stale Sprite Shift Registers",
/// from Fiskbit's Visual 2C02 findings).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SpriteUnit {
    lo: u8,
    hi: u8,
    attr: u8,
    x: u8,
    counting: bool,
}

/// 2C02 state.
#[derive(Debug, Clone)]
pub struct Ppu {
    ctrl: u8,
    mask: u8,
    status: u8,
    oam_addr: u8,
    /// Current VRAM address (15 bits): `yyy NN YYYYY XXXXX`.
    v: u16,
    /// Temporary VRAM address (top-left of the screen while rendering).
    t: u16,
    /// Fine X scroll (3 bits).
    x: u8,
    /// First/second write toggle shared by `PPUSCROLL` and `PPUADDR`.
    w: bool,
    /// `PPUDATA` read buffer.
    read_buffer: u8,
    /// A `PPUDATA` read made while rendering waits for its /RD strobe
    /// to fill `read_buffer` from `data_bus` and increment `v`.
    buffer_fill: bool,
    /// The last byte the PPU read from its memory (rendering fetches
    /// and `PPUDATA` reads).
    data_bus: u8,
    /// Dots left until `v` takes `t` after a `PPUADDR` write (0: none
    /// pending).
    v_delay: u8,
    /// Dots left until a `PPUDATA` read's /RD strobe (0: none).
    ppudata_rd_delay: u8,
    /// Dots left until a `PPUDATA` write made while rendering increments
    /// `v` (0: none).
    ppudata_wr_delay: u8,
    /// The octal latch holding the low 8 bits of the PPU address while
    /// AD0-AD7 carry data: set on a fetch's ALE dot, used on its read dot.
    bus_latch: u8,
    /// The last byte a background fetch read over AD0-AD7.
    bus_data: u8,
    /// Last value written to or read from a PPU register (I/O bus latch);
    /// write-only registers read back as this. Each bit decays to 0 when
    /// it is not driven for a while (see [`IO_DECAY_FRAMES`]).
    io_latch: u8,
    /// Per bit of `io_latch`, the `frame` it was last driven on.
    io_refresh: [u64; 8],

    /// Nametable RAM: the console's 2K CIRAM in the first half; the second
    /// half is only used by four-screen cartridges.
    vram: [u8; 4096],
    palette: [u8; 32],
    oam: [u8; 256],

    scanline: u16,
    dot: u16,
    odd_frame: bool,
    /// This frame's pre-render line skipped its last dot, so on dot 1
    /// of line 0 the sprite units glitch (see [`Ppu::clock_sprite_units`]).
    skipped_dot: bool,
    /// Frames completed (incremented when vblank starts).
    frame: u64,
    /// Dots since power-on, passed to [`Cartridge::notify_ppu_a12`].
    cycle: u64,
    /// A `PPUSTATUS` read landed on the dot just before vblank starts, so
    /// the vblank flag (and with it the NMI) is not set this frame.
    suppress_vblank: bool,

    // Background pipeline.
    nt_latch: u8,
    at_latch: u8,
    pattern_lo_latch: u8,
    pattern_hi_latch: u8,
    bg_shift_lo: u16,
    bg_shift_hi: u16,
    at_shift_lo: u16,
    at_shift_hi: u16,

    // Sprite evaluation (dots 1-256) and fetch (dots 257-320).
    /// Secondary OAM: the up to 8 sprites found for the next line.
    oam2: [u8; 32],
    /// Secondary OAM address (5 bits).
    oam2_addr: u8,
    /// The "OAM2 overflowed" flag: raised when `oam2_addr` wraps (a
    /// full secondary OAM, or the end of the sprite fetches on dot
    /// 321), and while raised `oam2_addr` cannot be incremented.
    /// Cleared when rendering is on at dots 63, 255 and 339
    /// (AccuracyCoin "Frozen OAM2 Increment").
    oam2_overflow: bool,
    /// Rendering was on at dot 255: dot 256 clears `oam2_overflow`
    /// once evaluation is done with it.
    oam2_unfreeze: bool,
    /// The OAM read buffer: the last byte evaluation read (`$FF` during
    /// the secondary OAM clear) or, from dot 257 on, the secondary OAM
    /// byte at `oam2_addr`. `OAMDATA` reads during rendering return it.
    oam_latch: u8,
    /// Evaluation's OAM address, as sprite number `n` (6 bits) and byte
    /// `m` (2 bits); written back to `OAMADDR` on every even dot.
    eval_n: u8,
    eval_m: u8,
    /// The sprite being evaluated is in range and still being copied.
    eval_in_range: bool,
    /// Every sprite has been evaluated (`n` wrapped to 0).
    eval_done: bool,
    /// Bytes left to read of an overflowing sprite.
    eval_overflow_count: u8,
    /// The first sprite evaluated (dot 66) is in range of the next line,
    /// whatever its OAM index: secondary OAM slot 0 is "sprite 0".
    sprite_zero_next: bool,
    /// `sprite_zero_next` of the line whose sprites the units draw.
    sprite_zero_line: bool,
    /// Sprite fetch latches: Y, tile and attributes read from secondary
    /// OAM, then the pattern address and range found on the slot's
    /// fifth dot.
    fetch_y: u8,
    fetch_tile: u8,
    fetch_attr: u8,
    fetch_addr: u16,
    fetch_in_range: bool,
    fetch_lo: u8,
    /// The sprite output units.
    sprite_units: [SpriteUnit; 8],
    /// Rendering as the fetch, evaluation and shifter logic see it:
    /// `PPUMASK`'s rendering bits as of the previous dot, so a write
    /// takes effect there one dot late (Mesen 2's `_renderingEnabled`;
    /// with writes landing one dot into their CPU cycle this matches
    /// AccuracyCoin's "Frozen OAM2 Increment" and "Misaligned OAM2
    /// Address" dot counts).
    pipeline_rendering: bool,
    /// `pipeline_rendering` of the previous dot. The background fetches
    /// and shifters see rendering changes through it, one dot after the
    /// sprite logic: the NESdev wiki ("PPU signals") lists their clock,
    /// "Handle background", as disabled in forced blank "with a 1-dot
    /// delay". AccuracyCoin's "BG Serial In" needs this extra dot.
    last_rendering: bool,
    /// OAM row (8 bytes) that the next rendered dot overwrites with row
    /// 0, after rendering was turned off on a rendered line.
    corrupt_row: Option<u8>,

    frame_buffer: Vec<u8>,
}

impl Default for Ppu {
    fn default() -> Self {
        Self::new()
    }
}

impl Ppu {
    /// Power-on state: scanline 0, dot 0, all registers and memories
    /// cleared.
    pub fn new() -> Self {
        Ppu {
            ctrl: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            v: 0,
            t: 0,
            x: 0,
            w: false,
            read_buffer: 0,
            buffer_fill: false,
            data_bus: 0,
            v_delay: 0,
            ppudata_rd_delay: 0,
            ppudata_wr_delay: 0,
            bus_latch: 0,
            bus_data: 0,
            io_latch: 0,
            io_refresh: [0; 8],
            vram: [0; 4096],
            palette: [0; 32],
            oam: [0; 256],
            scanline: 0,
            dot: 0,
            odd_frame: false,
            skipped_dot: false,
            frame: 0,
            cycle: 0,
            suppress_vblank: false,
            nt_latch: 0,
            at_latch: 0,
            pattern_lo_latch: 0,
            pattern_hi_latch: 0,
            bg_shift_lo: 0,
            bg_shift_hi: 0,
            at_shift_lo: 0,
            at_shift_hi: 0,
            oam2: [0xFF; 32],
            oam2_addr: 0,
            oam2_overflow: false,
            oam2_unfreeze: false,
            oam_latch: 0xFF,
            eval_n: 0,
            eval_m: 0,
            eval_in_range: false,
            eval_done: false,
            eval_overflow_count: 0,
            sprite_zero_next: false,
            sprite_zero_line: false,
            fetch_y: 0xFF,
            fetch_tile: 0xFF,
            fetch_attr: 0xFF,
            fetch_addr: 0,
            fetch_in_range: false,
            fetch_lo: 0,
            sprite_units: [SpriteUnit::default(); 8],
            pipeline_rendering: false,
            last_rendering: false,
            corrupt_row: None,
            frame_buffer: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT],
        }
    }

    /// Reset button: clears `PPUCTRL`, `PPUMASK`, the write toggle, the
    /// scroll and the read buffer. VRAM, OAM, palette and the vblank flag
    /// are left alone.
    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.w = false;
        self.t = 0;
        self.x = 0;
        self.read_buffer = 0;
        self.buffer_fill = false;
        self.odd_frame = false;
        self.skipped_dot = false;
    }

    // ---- Inspection ----

    /// Current scanline (0-261).
    pub fn scanline(&self) -> u16 {
        self.scanline
    }

    /// Current dot within the scanline (0-340).
    pub fn dot(&self) -> u16 {
        self.dot
    }

    /// Number of frames completed (incremented at the start of vblank).
    pub fn frame_count(&self) -> u64 {
        self.frame
    }

    /// 256x240 palette indices (`$00-$3F`), row-major. Fully drawn once
    /// vblank starts.
    pub fn frame_buffer(&self) -> &[u8] {
        &self.frame_buffer
    }

    /// The I/O bus latch: what the last register access left on the
    /// PPU's data bus.
    pub fn io_latch(&self) -> u8 {
        self.io_latch
    }

    /// Current VRAM address `v`.
    pub fn vram_addr(&self) -> u16 {
        self.v
    }

    /// Temporary VRAM address `t`.
    pub fn temp_vram_addr(&self) -> u16 {
        self.t
    }

    /// Fine X scroll.
    pub fn fine_x(&self) -> u8 {
        self.x
    }

    /// Write toggle `w` (true after the first `PPUSCROLL`/`PPUADDR` write).
    pub fn write_toggle(&self) -> bool {
        self.w
    }

    pub fn ctrl(&self) -> u8 {
        self.ctrl
    }

    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// `PPUSTATUS` flags (bits 5-7) without the read side effects.
    pub fn status(&self) -> u8 {
        self.status
    }

    pub fn oam_addr(&self) -> u8 {
        self.oam_addr
    }

    /// Object attribute memory (64 sprites x 4 bytes).
    pub fn oam(&self) -> &[u8; 256] {
        &self.oam
    }

    /// Level of the PPU's NMI output: asserted while the vblank flag and
    /// `PPUCTRL` bit 7 are both set. The CPU detects its rising edges, so
    /// enabling NMIs during vblank raises one, and so does vblank start
    /// with NMIs enabled, unless a `PPUSTATUS` read clears the flag
    /// first.
    pub fn nmi_line(&self) -> bool {
        self.status & status::VBLANK != 0 && self.ctrl & ctrl::NMI_ENABLE != 0
    }

    fn rendering_enabled(&self) -> bool {
        self.mask & (mask::SHOW_BG | mask::SHOW_SPRITES) != 0
    }

    /// Mask applied to palette entries as drawn and as read through
    /// `PPUDATA`: greyscale keeps only the brightness bits.
    fn palette_mask(&self) -> u8 {
        if self.mask & mask::GRAYSCALE != 0 {
            0x30
        } else {
            0x3F
        }
    }

    // ---- CPU-facing registers ----

    /// Puts `value` on the I/O bus for the bits in `driven`, refreshing
    /// them, and returns the latch: the other bits keep their value
    /// unless it has decayed (blargg's `ppu_open_bus` readme: "Each bit
    /// can be refreshed with a 0 or 1. If a bit isn't refreshed with a 1
    /// for about 600 milliseconds, it will decay to 0").
    fn drive_io(&mut self, driven: u8, value: u8) -> u8 {
        for (bit, refresh) in self.io_refresh.iter_mut().enumerate() {
            let m = 1 << bit;
            if driven & m != 0 {
                self.io_latch = (self.io_latch & !m) | (value & m);
                *refresh = self.frame;
            } else if self.frame.saturating_sub(*refresh) > IO_DECAY_FRAMES {
                self.io_latch &= !m;
            }
        }
        self.io_latch
    }

    /// Reads register `$2000 + (reg & 7)` with its side effects. Only
    /// the bits a register drives refresh the I/O latch; the others read
    /// back from it (blargg's `ppu_open_bus` readme).
    pub fn read_register(&mut self, reg: u16, cart: &mut Cartridge) -> u8 {
        let (value, driven) = match reg & 7 {
            // PPUSTATUS: flags in bits 5-7, stale bus in bits 0-4. Reading
            // clears vblank and the write toggle.
            2 => {
                let mut flags = self.status & 0xE0;
                // Vblank is latched as the read starts, the sprite flags
                // about 2 dots later as it ends (AccuracyCoin "$2002 flag
                // timing"), so a read just before the pre-render line's
                // dot 1 sees vblank but already sees the sprite flags
                // cleared. Flags set that late are not modeled.
                if self.scanline == PRE_RENDER_SCANLINE && self.dot == 1 {
                    flags &= !(status::SPRITE_ZERO_HIT | status::SPRITE_OVERFLOW);
                }
                self.status &= !status::VBLANK;
                // Reading one dot before the flag is set reads it clear
                // and keeps it from being set (NESdev "PPU frame
                // timing"; blargg's `ppu_vbl_nmi` 02 and 06).
                if self.scanline == VBLANK_SCANLINE && self.dot == 1 {
                    self.suppress_vblank = true;
                }
                self.w = false;
                (flags, 0xE0)
            }
            // OAMDATA: does not increment OAMADDR. While rendering it
            // reads the OAM bus of sprite evaluation and loading:
            // "Reading OAMDATA while the PPU is rendering will expose
            // internal OAM accesses during sprite evaluation and
            // loading" (NESdev wiki, "PPU registers"), that is `$FF` on
            // dots 1-64 ("PPU sprite evaluation"), the OAM and secondary
            // OAM bytes evaluation moves on 65-256 and secondary OAM on
            // 257-340. The PPU has run up to dot `self.dot - 1`, so the
            // read sees what that dot left on the bus (AccuracyCoin's
            // "$2004 Stress Test" key, read on each of 341 dots).
            4 if self.rendering_active() => (self.oam_latch, 0xFF),
            4 => (self.oam_data(), 0xFF),
            // PPUDATA: buffered below the palette; palette reads are
            // immediate and refill the buffer from the nametable below.
            // Greyscale applies to palette reads too: "the value is
            // returned after it is modified by greyscale mode, which
            // clears the bottom 4 bits if enabled" (NESdev wiki, "PPU
            // registers").
            7 => {
                let addr = self.v & 0x3FFF;
                self.finish_ppudata_write(cart);
                self.finish_buffer_fill(cart);
                self.ppudata_rd_delay = PPUDATA_RD_DELAY;
                if addr < 0x3F00 && self.rendering_active() {
                    // The PPU's own read waits for the /RD strobe, on a
                    // bus busy with rendering fetches: the buffer takes
                    // the byte read then and `v` increments then
                    // (AccuracyCoin's "$2007 Stress Test": "The PPU Read
                    // Buffer should be set up 4 ppu cycles after the CPU
                    // Read to $2007 ends").
                    self.buffer_fill = true;
                    (self.read_buffer, 0xFF)
                } else if addr >= 0x3F00 {
                    self.read_buffer = self.fetch(addr - 0x1000, cart);
                    self.increment_v_on_bus(cart);
                    // Bits 6-7 of a palette read are open bus.
                    (self.vram_read(addr, cart) & self.palette_mask(), 0x3F)
                } else {
                    let buffered = self.read_buffer;
                    self.read_buffer = self.fetch(addr, cart);
                    self.increment_v_on_bus(cart);
                    (buffered, 0xFF)
                }
            }
            // Write-only registers return the I/O latch.
            _ => (0, 0),
        };
        self.drive_io(driven, value)
    }

    /// Completes a `PPUDATA` read waiting for its /RD strobe: the
    /// buffer takes the byte on the data bus and `v` increments.
    fn finish_buffer_fill(&mut self, cart: &mut Cartridge) {
        if core::mem::take(&mut self.buffer_fill) {
            self.read_buffer = self.data_bus;
            self.increment_v_on_bus(cart);
        }
    }

    /// Byte at `OAMADDR` as read through `OAMDATA`. Attribute bits 2-4 do
    /// not exist and read back as 0.
    fn oam_data(&self) -> u8 {
        self.oam_byte(self.oam_addr)
    }

    /// OAM byte `addr`, without the attribute bits that do not exist.
    fn oam_byte(&self, addr: u8) -> u8 {
        let value = self.oam[usize::from(addr)];
        if addr & 3 == 2 { value & 0xE3 } else { value }
    }

    /// Rendering is on and the line is a visible or the pre-render one:
    /// the PPU's fetches own VRAM and OAM.
    fn rendering_active(&self) -> bool {
        self.rendering_enabled() && (self.scanline < 240 || self.scanline == PRE_RENDER_SCANLINE)
    }

    /// What a read of register `$2000 + (reg & 7)` would return, without
    /// side effects (for debuggers and traces). For `PPUDATA` this is the
    /// read buffer, which is what a read below the palette returns.
    pub fn peek_register(&self, reg: u16) -> u8 {
        match reg & 7 {
            2 => (self.status & 0xE0) | (self.io_latch & 0x1F),
            4 => self.oam_data(),
            7 => self.read_buffer,
            _ => self.io_latch,
        }
    }

    /// Writes register `$2000 + (reg & 7)`.
    pub fn write_register(&mut self, reg: u16, value: u8, cart: &mut Cartridge) {
        self.drive_io(0xFF, value);
        match reg & 7 {
            0 => {
                self.ctrl = value;
                // t: ...GH.. ........ <- d: ......GH
                self.t = (self.t & !0x0C00) | (u16::from(value & ctrl::NAMETABLE) << 10);
            }
            1 => self.mask = value,
            2 => {}
            3 => self.oam_addr = value,
            4 => self.write_oam(value),
            5 => {
                if !self.w {
                    // t: ....... ...ABCDE <- d: ABCDE...; x <- d: .....FGH
                    self.t = (self.t & !0x001F) | u16::from(value >> 3);
                    self.x = value & 0x07;
                } else {
                    // t: FGH..AB CDE..... <- d: ABCDEFGH
                    self.t = (self.t & !0x73E0)
                        | (u16::from(value & 0x07) << 12)
                        | (u16::from(value & 0xF8) << 2);
                }
                self.w = !self.w;
            }
            6 => {
                if !self.w {
                    // t: .CDEFGH ........ <- d: ..CDEFGH; bit 14 cleared.
                    self.t = (self.t & 0x00FF) | (u16::from(value & 0x3F) << 8);
                } else {
                    self.t = (self.t & 0xFF00) | u16::from(value);
                    // `v` takes `t` in `tick`; the CPU cannot write `t`
                    // again before that.
                    self.v_delay = V_DELAY;
                }
                self.w = !self.w;
            }
            // PPUDATA. While rendering `v` increments on the write's
            // TSTEP, [`PPUDATA_WR_DELAY`] dots later. Where the data goes
            // then is not known: not to `v`, which is not on the bus,
            // but the fetch address and the byte on AD0-AD7 are
            // unverified (Mesen 2 writes the address's low byte, "not
            // confirmed"), so the write still goes to `v` at once.
            _ => {
                self.finish_ppudata_write(cart);
                self.vram_write(self.v & 0x3FFF, value, cart);
                if self.rendering_active() {
                    self.ppudata_wr_delay = PPUDATA_WR_DELAY;
                } else {
                    self.increment_v_on_bus(cart);
                }
            }
        }
    }

    /// Increments `v` for a `PPUDATA` write still waiting for it, before
    /// another `PPUDATA` access.
    fn finish_ppudata_write(&mut self, cart: &mut Cartridge) {
        if core::mem::take(&mut self.ppudata_wr_delay) > 0 {
            self.increment_v_on_bus(cart);
        }
    }

    /// Writes one byte at `OAMADDR` and increments it (`OAMDATA` and OAM
    /// DMA). While rendering the write is dropped and `OAMADDR` bumped:
    /// "Writes to OAMDATA during rendering (on the pre-render line and
    /// the visible lines 0-239, provided either sprite or background
    /// rendering is enabled) do not modify values in OAM, but do perform
    /// a glitchy increment of OAMADDR, bumping only the high 6 bits"
    /// (NESdev wiki, "PPU registers"). The low 2 bits are cleared too:
    /// AccuracyCoin's "Address $2004 behavior" test A ("increments the
    /// OAM address by 4, and bitwise AND the OAM Address with $FC").
    pub fn write_oam(&mut self, value: u8) {
        if self.rendering_active() {
            self.oam_addr = self.oam_addr.wrapping_add(4) & 0xFC;
            return;
        }
        self.oam[usize::from(self.oam_addr)] = value;
        self.oam_addr = self.oam_addr.wrapping_add(1);
    }

    fn increment_v(&mut self) {
        let step = if self.ctrl & ctrl::INCREMENT_32 != 0 {
            32
        } else {
            1
        };
        self.v = self.v.wrapping_add(step) & 0x7FFF;
    }

    // ---- PPU address space ----

    /// Index into `vram` for a nametable address in `$2000-$3EFF`.
    fn nametable_index(addr: u16, mirroring: Mirroring) -> usize {
        let addr = usize::from(addr & 0x0FFF);
        match mirroring {
            // $2000=$2800 (A), $2400=$2C00 (B).
            Mirroring::Vertical => addr & 0x07FF,
            // $2000=$2400 (A), $2800=$2C00 (B).
            Mirroring::Horizontal => ((addr >> 1) & 0x0400) | (addr & 0x03FF),
            Mirroring::FourScreen => addr,
            Mirroring::SingleScreenLower => addr & 0x03FF,
            Mirroring::SingleScreenUpper => 0x0400 | (addr & 0x03FF),
        }
    }

    /// Index into palette RAM; `$3F10/$14/$18/$1C` mirror `$3F00/04/08/0C`.
    fn palette_index(addr: u16) -> usize {
        let index = usize::from(addr & 0x1F);
        if index & 0x13 == 0x10 {
            index & 0x0F
        } else {
            index
        }
    }

    /// Reads the PPU address space (`$0000-$3FFF`) without side effects.
    pub fn vram_read(&self, addr: u16, cart: &Cartridge) -> u8 {
        let addr = addr & 0x3FFF;
        match addr {
            0x0000..=0x1FFF => cart.chr_read(addr),
            0x2000..=0x3EFF => self.vram[Self::nametable_index(addr, cart.mirroring())],
            _ => self.palette[Self::palette_index(addr)],
        }
    }

    /// A read the PPU drives on its bus: tells the mapper the address
    /// (A12 watchers such as MMC3), then reads it.
    fn fetch(&mut self, addr: u16, cart: &mut Cartridge) -> u8 {
        cart.notify_ppu_a12(addr & 0x3FFF, self.cycle);
        self.data_bus = self.vram_read(addr, cart);
        self.data_bus
    }

    /// Writes the PPU address space (`$0000-$3FFF`) and tells the mapper
    /// the address.
    pub fn vram_write(&mut self, addr: u16, value: u8, cart: &mut Cartridge) {
        let addr = addr & 0x3FFF;
        cart.notify_ppu_a12(addr, self.cycle);
        match addr {
            0x0000..=0x1FFF => cart.chr_write(addr, value),
            0x2000..=0x3EFF => {
                self.vram[Self::nametable_index(addr, cart.mirroring())] = value;
            }
            _ => self.palette[Self::palette_index(addr)] = value & 0x3F,
        }
    }

    // ---- Timing and rendering ----

    /// Advances one PPU dot.
    pub fn tick(&mut self, cart: &mut Cartridge) {
        let visible = self.scanline < 240;
        let pre_render = self.scanline == PRE_RENDER_SCANLINE;
        let dot = self.dot;

        if self.v_delay > 0 {
            self.v_delay -= 1;
            if self.v_delay == 0 {
                self.v = self.t;
                // Outside rendering `v` drives the PPU address bus;
                // games toggle A12 this way to clock the MMC3 counter.
                cart.notify_ppu_a12(self.v & 0x3FFF, self.cycle);
            }
        }
        let ppudata_rd = self.ppudata_rd_delay == 1;
        self.ppudata_rd_delay = self.ppudata_rd_delay.saturating_sub(1);
        let ppudata_wr = self.ppudata_wr_delay == 1;
        self.ppudata_wr_delay = self.ppudata_wr_delay.saturating_sub(1);
        if pre_render && dot == 1 {
            self.status &= !(status::VBLANK | status::SPRITE_ZERO_HIT | status::SPRITE_OVERFLOW);
        }
        if self.scanline == VBLANK_SCANLINE && dot == 1 {
            if !core::mem::take(&mut self.suppress_vblank) {
                self.status |= status::VBLANK;
            }
            self.frame += 1;
        }

        // The background shifters move before the pixel is composed, so
        // pixel `dot - 1` reads bit `15 - x` after `dot - 1` shifts.
        let now = self.rendering_enabled();
        let rendering = core::mem::replace(&mut self.pipeline_rendering, now);
        if visible || pre_render {
            self.oam_corruption(dot, rendering);
        }
        let bg_rendering = core::mem::replace(&mut self.last_rendering, rendering);
        if bg_rendering && (visible || pre_render) {
            self.background_fetch(dot, pre_render, ppudata_rd, cart);
        }
        if visible && (1..=256).contains(&dot) {
            let glitch = self.scanline == 0 && dot == 1 && core::mem::take(&mut self.skipped_dot);
            self.render_pixel(rendering, glitch);
        }
        if rendering && (visible || pre_render) {
            self.sprite_dot(dot, pre_render, cart);
        }
        if ppudata_rd {
            self.finish_buffer_fill(cart);
        }
        if ppudata_wr {
            self.increment_v_on_bus(cart);
        }

        self.advance();
    }

    fn advance(&mut self) {
        self.cycle += 1;
        self.dot += 1;
        // Odd frames with rendering on jump from (261, 339) to (0, 0).
        if self.scanline == PRE_RENDER_SCANLINE
            && self.dot == DOTS_PER_SCANLINE - 1
            && self.odd_frame
            && self.rendering_enabled()
        {
            self.dot = DOTS_PER_SCANLINE;
            self.skipped_dot = true;
        }
        if self.dot >= DOTS_PER_SCANLINE {
            self.dot = 0;
            self.scanline += 1;
            if self.scanline >= SCANLINES_PER_FRAME {
                self.scanline = 0;
                self.odd_frame = !self.odd_frame;
            }
        }
    }

    /// Background tile fetches, shifter updates and `v` increments for one
    /// dot of a visible or pre-render scanline (rendering enabled).
    ///
    /// Each fetch takes 2 dots (NESdev wiki, "PPU rendering"): on the
    /// first (ALE) the address goes out and the octal latch keeps its
    /// low 8 bits; on the second the read uses the latch and the high 6
    /// bits as they are then. So a `PPUADDR` write that changes `v`
    /// between the two reads a "hybrid address" (AccuracyCoin "Hybrid
    /// Addresses"), and a `PPUDATA` read whose /RD strobe (`ppudata_rd`)
    /// meets an ALE dot leaves the latch with the byte on the data bus
    /// ("ALE + Read": the low 8 bits and the data share AD0-AD7).
    fn background_fetch(
        &mut self,
        dot: u16,
        pre_render: bool,
        ppudata_rd: bool,
        cart: &mut Cartridge,
    ) {
        let shifting = (2..=257).contains(&dot) || (321..=337).contains(&dot);
        if shifting {
            self.shift_background();
        }
        // Dots 258 and 338 read the nametable bytes of the ALE dots 257
        // and 337.
        if shifting || dot == 258 || dot == 338 {
            let slot = ((dot - 1) % 8) / 2;
            let addr = self.bg_fetch_addr(slot);
            if dot % 2 == 1 {
                if slot == 0 {
                    self.load_background_shifters();
                }
                cart.notify_ppu_a12(addr & 0x3FFF, self.cycle);
                self.bus_latch = if ppudata_rd {
                    self.bus_data
                } else {
                    addr as u8
                };
            } else {
                let value = self.vram_read((addr & 0x3F00) | u16::from(self.bus_latch), cart);
                self.bus_data = value;
                self.data_bus = value;
                match slot {
                    0 => self.nt_latch = value,
                    1 => {
                        let shift = ((self.v >> 4) & 0x04) | (self.v & 0x02);
                        self.at_latch = (value >> shift) & 0x03;
                    }
                    2 => self.pattern_lo_latch = value,
                    _ => {
                        self.pattern_hi_latch = value;
                        self.increment_coarse_x();
                    }
                }
            }
        }
        if dot == 256 {
            self.increment_y();
        }
        if dot == 257 {
            self.load_background_shifters();
            // v: ....A.. ...BCDEF <- t: ....A.. ...BCDEF
            self.v = (self.v & !0x041F) | (self.t & 0x041F);
        }
        if pre_render && (280..=304).contains(&dot) {
            // v: GHIA.BC DEF..... <- t: GHIA.BC DEF.....
            self.v = (self.v & !0x7BE0) | (self.t & 0x7BE0);
        }
    }

    /// The address of background fetch `slot` (0 nametable, 1
    /// attribute, 2 and 3 pattern low and high) for the current `v`,
    /// `PPUCTRL` and nametable byte.
    fn bg_fetch_addr(&self, slot: u16) -> u16 {
        let v = self.v;
        match slot {
            0 => 0x2000 | (v & 0x0FFF),
            1 => 0x23C0 | (v & 0x0C00) | ((v >> 4) & 0x38) | ((v >> 2) & 0x07),
            2 => self.bg_pattern_addr(),
            _ => self.bg_pattern_addr() + 8,
        }
    }

    fn bg_pattern_addr(&self) -> u16 {
        let table = if self.ctrl & ctrl::BG_TABLE != 0 {
            0x1000
        } else {
            0
        };
        let fine_y = (self.v >> 12) & 0x07;
        table + u16::from(self.nt_latch) * 16 + fine_y
    }

    /// One background shift. The pattern shifters shift in a constant
    /// 0 (low plane) and 1 (high plane), and the attribute shifters the
    /// 1-bit attribute latches, which bit 0 of each holds (NESdev wiki,
    /// "PPU rendering"). A reload replaces the low byte every 8 shifts,
    /// so the constants only show when toggling rendering skips one.
    fn shift_background(&mut self) {
        self.bg_shift_lo <<= 1;
        self.bg_shift_hi = (self.bg_shift_hi << 1) | 1;
        self.at_shift_lo = (self.at_shift_lo << 1) | (self.at_shift_lo & 1);
        self.at_shift_hi = (self.at_shift_hi << 1) | (self.at_shift_hi & 1);
    }

    fn load_background_shifters(&mut self) {
        let fill = |bit: bool| if bit { 0xFF } else { 0x00 };
        self.bg_shift_lo = (self.bg_shift_lo & 0xFF00) | u16::from(self.pattern_lo_latch);
        self.bg_shift_hi = (self.bg_shift_hi & 0xFF00) | u16::from(self.pattern_hi_latch);
        self.at_shift_lo = (self.at_shift_lo & 0xFF00) | fill(self.at_latch & 1 != 0);
        self.at_shift_hi = (self.at_shift_hi & 0xFF00) | fill(self.at_latch & 2 != 0);
    }

    fn increment_coarse_x(&mut self) {
        if self.v & 0x001F == 31 {
            self.v &= !0x001F;
            self.v ^= 0x0400;
        } else {
            self.v += 1;
        }
    }

    fn increment_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v += 0x1000;
            return;
        }
        self.v &= !0x7000;
        let mut coarse_y = (self.v & 0x03E0) >> 5;
        if coarse_y == 29 {
            coarse_y = 0;
            self.v ^= 0x0800;
        } else if coarse_y == 31 {
            // Coarse Y in the attribute area wraps without switching
            // nametables.
            coarse_y = 0;
        } else {
            coarse_y += 1;
        }
        self.v = (self.v & !0x03E0) | (coarse_y << 5);
    }

    fn sprite_height(&self) -> u16 {
        if self.ctrl & ctrl::SPRITE_8X16 != 0 {
            16
        } else {
            8
        }
    }

    /// Whether a sprite at OAM Y `y` covers the line after `line`: OAM
    /// Y is the sprite's top minus one. A 9-bit compare, so `$FF` is
    /// never in range.
    fn sprite_in_range(&self, line: u16, y: u8) -> bool {
        line.wrapping_sub(u16::from(y)) < self.sprite_height()
    }

    /// OAM corruption (AccuracyCoin "OAM Corruption", NESdev "Errata"):
    /// turning rendering off on a rendered line leaves the OAM address
    /// logic pointing at the row of the secondary OAM address (rounded
    /// up to a whole sprite during evaluation), and the next rendered
    /// dot of a visible or pre-render line copies OAM row 0 (8 bytes)
    /// over that row, and secondary OAM byte 0 over that byte.
    fn oam_corruption(&mut self, dot: u16, rendering: bool) {
        if self.last_rendering && !rendering {
            let addr = if (65..=256).contains(&dot) {
                (self.oam2_addr + 3) & !3 & 31
            } else {
                self.oam2_addr
            };
            self.corrupt_row = (addr != 0).then_some(addr);
        } else if rendering && let Some(row) = self.corrupt_row.take() {
            let row = usize::from(row);
            self.oam.copy_within(0..8, row * 8);
            self.oam2[row] = self.oam2[0];
        }
    }

    /// Steps the secondary OAM address unless the "OAM2 overflowed"
    /// flag freezes it; wrapping raises the flag.
    fn increment_oam2_addr(&mut self) {
        if !self.oam2_overflow {
            self.oam2_addr = (self.oam2_addr + 1) & 31;
            self.oam2_overflow = self.oam2_addr == 0;
        }
    }

    /// The sprite half of a rendered dot on a visible or pre-render line
    /// (NESdev "PPU sprite evaluation"): secondary OAM clear on dots
    /// 1-64, evaluation on 65-256 (neither on the pre-render line),
    /// pattern fetches on 257-320 and arming the X counters on 339.
    fn sprite_dot(&mut self, dot: u16, pre_render: bool, cart: &mut Cartridge) {
        if dot == 63 {
            self.oam2_overflow = false;
        }
        if dot == 255 {
            self.oam2_unfreeze = true;
        }
        match dot {
            1..=64 if !pre_render => {
                // Evaluation's reads are forced to $FF, so its writes
                // fill secondary OAM with $FF, one byte per 2 dots.
                self.oam_latch = 0xFF;
                self.oam2_addr = ((dot - 1) >> 1) as u8;
                self.oam2[usize::from(self.oam2_addr)] = 0xFF;
            }
            65..=256 if !pre_render => self.evaluate_dot(dot),
            // The pre-render line evaluates nothing, so the next line has
            // no sprite 0 (unless rendering starts after this dot).
            65 => self.sprite_zero_next = false,
            257..=320 => {
                self.oam_addr = 0;
                self.fetch_sprite_dot(dot, pre_render, cart);
            }
            321..=340 => {
                // The fetches' last increment, on dot 321, wraps the
                // address and raises the overflow flag; dot 339 resets
                // both.
                if dot == 321 {
                    self.increment_oam2_addr();
                }
                if dot == 339 {
                    self.oam2_addr = 0;
                    self.oam2_overflow = false;
                    for unit in &mut self.sprite_units {
                        unit.counting = true;
                    }
                }
                self.oam_latch = self.oam2[usize::from(self.oam2_addr)];
            }
            _ => {}
        }
        if dot == 256 && core::mem::take(&mut self.oam2_unfreeze) {
            self.oam2_overflow = false;
        }
    }

    /// One dot of sprite evaluation (dots 65-256 of a visible line,
    /// rendering on), after Mesen 2's `ProcessSpriteEvaluation` with its
    /// default (2C02C and later) settings. Odd dots read `OAM[OAMADDR]`;
    /// even dots copy the byte to secondary OAM and step `n` and `m`,
    /// which go back to `OAMADDR`. Evaluation starts wherever `OAMADDR`
    /// points on dot 65, reading that byte as a Y coordinate, and the
    /// first sprite evaluated counts as sprite 0. Once secondary OAM is
    /// full its writes turn into reads, and an out-of-range sprite steps
    /// `n` and `m` together, the hardware's buggy overflow scan.
    fn evaluate_dot(&mut self, dot: u16) {
        if dot & 1 == 1 {
            if dot == 65 {
                self.sprite_zero_next = false;
                self.eval_in_range = false;
                self.oam2_addr = 0;
                self.eval_overflow_count = 0;
                self.eval_done = false;
                self.eval_n = self.oam_addr >> 2;
                self.eval_m = self.oam_addr & 3;
            }
            // Attribute bits 2-4 do not exist in OAM.
            self.oam_latch = self.oam_byte(self.oam_addr);
            return;
        }
        let line = self.scanline;
        if self.eval_done {
            self.eval_n = (self.eval_n + 1) & 0x3F;
            // OAM writes are disabled, which turns secondary OAM writes
            // into reads before secondary OAM is full too: AccuracyCoin's
            // "$2004 Stress Test" key has the byte last copied on every
            // even dot (Mesen 2 only reads once it is full).
            self.oam_latch = self.oam2[usize::from(self.oam2_addr)];
        } else {
            if !self.eval_in_range && self.sprite_in_range(line, self.oam_latch) {
                self.eval_in_range = true;
            }
            if !self.oam2_overflow {
                // Every Y is copied; only an in-range sprite advances.
                self.oam2[usize::from(self.oam2_addr)] = self.oam_latch;
                if self.eval_in_range {
                    if dot == 66 {
                        self.sprite_zero_next = true;
                    }
                    self.eval_m += 1;
                    self.increment_oam2_addr();
                    if self.eval_m == 4 {
                        self.eval_m = 0;
                        self.next_eval_sprite();
                    }
                    if self.oam2_addr & 3 == 0 {
                        self.eval_in_range = false;
                        // Misaligned evaluation realigns unless the last
                        // byte copied (X), read as a Y, is in range.
                        if self.eval_m != 0 && !self.sprite_in_range(line, self.oam_latch) {
                            self.eval_m = 0;
                        }
                    }
                } else {
                    self.eval_m = 0;
                    self.next_eval_sprite();
                }
            } else {
                self.oam_latch = self.oam2[usize::from(self.oam2_addr)];
                if self.eval_in_range {
                    self.status |= status::SPRITE_OVERFLOW;
                    self.eval_m += 1;
                    if self.eval_m == 4 {
                        self.eval_m = 0;
                        self.eval_n = (self.eval_n + 1) & 0x3F;
                    }
                    if self.eval_overflow_count == 0 {
                        self.eval_overflow_count = 3;
                    } else {
                        self.eval_overflow_count -= 1;
                        if self.eval_overflow_count == 0 {
                            self.eval_done = true;
                            self.eval_m = 0;
                        }
                    }
                } else {
                    // The overflow bug: `m` steps along with `n`.
                    self.eval_m = (self.eval_m + 1) & 3;
                    self.next_eval_sprite();
                }
            }
        }
        self.oam_addr = (self.eval_n << 2) | self.eval_m;
    }

    /// Moves evaluation to the next sprite; past sprite 63 it is done.
    fn next_eval_sprite(&mut self) {
        self.eval_n = (self.eval_n + 1) & 0x3F;
        if self.eval_n == 0 {
            self.eval_done = true;
        }
    }

    /// One dot of the sprite fetches (dots 257-320, rendering on): per
    /// 8-dot slot, two garbage nametable fetches while Y, tile,
    /// attributes and X come from secondary OAM, then the pattern low
    /// and high bytes. Secondary OAM is read at `oam2_addr`, reset on
    /// dot 257 and stepped on the slot's dots 2-4 and on the next
    /// slot's first dot (AccuracyCoin's sprite fetch notes), so a
    /// frozen address fetches byte 0 for every field of every slot, and
    /// dots spent in forced blank leave it behind (AccuracyCoin "Frozen
    /// OAM2 Increment", "Misaligned OAM2 Address"). The range check is made again here, with the
    /// sprite height of the slot's fifth dot, so changing it during
    /// HBlank affects only the slots not fetched yet (AccuracyCoin
    /// "Suddenly Resize Sprite"); an out-of-range slot loads a
    /// transparent pattern. The pre-render line fetches whatever
    /// secondary OAM still holds, checked against line 261 & 255 = 5,
    /// so a sprite can show on line 0 (AccuracyCoin "Sprites On
    /// Scanline 0", NESdev forum thread 26291).
    fn fetch_sprite_dot(&mut self, dot: u16, pre_render: bool, cart: &mut Cartridge) {
        let offset = dot - 257;
        let slot = usize::from(offset / 8);
        let step = offset % 8;
        if dot == 257 {
            self.sprite_zero_line = self.sprite_zero_next;
            self.oam2_addr = 0;
        } else if matches!((dot - 258) % 8, 0..=2 | 7) {
            self.increment_oam2_addr();
        }
        let byte = self.oam2[usize::from(self.oam2_addr)];
        self.oam_latch = byte;
        match step {
            0 => {
                self.fetch_y = byte;
                cart.notify_ppu_a12(0x2000 | (self.v & 0x0FFF), self.cycle);
            }
            1 => {
                self.fetch_tile = byte;
                // The garbage nametable fetches' bytes only reach the
                // data bus (a delayed `PPUDATA` read); the background
                // fetch reads dot 258's.
                if dot != 258 {
                    self.data_bus = self.vram_read(0x2000 | (self.v & 0x0FFF), cart);
                }
            }
            2 => {
                self.fetch_attr = byte;
                cart.notify_ppu_a12(0x2000 | (self.v & 0x0FFF), self.cycle);
            }
            3 => {
                self.sprite_units[slot].x = byte;
                self.data_bus = self.vram_read(0x2000 | (self.v & 0x0FFF), cart);
            }
            4 => {
                let line = if pre_render {
                    PRE_RENDER_SCANLINE & 0xFF
                } else {
                    self.scanline
                };
                let height = self.sprite_height();
                self.fetch_in_range = self.sprite_in_range(line, self.fetch_y);
                let row = if !self.fetch_in_range {
                    0
                } else if self.fetch_attr & 0x80 != 0 {
                    height - 1 - line.wrapping_sub(u16::from(self.fetch_y))
                } else {
                    line.wrapping_sub(u16::from(self.fetch_y))
                };
                let tile = self.fetch_tile;
                self.fetch_addr = if height == 16 {
                    let table = u16::from(tile & 1) * 0x1000;
                    table + (u16::from(tile & 0xFE) + row / 8) * 16 + (row & 7)
                } else {
                    let table = if self.ctrl & ctrl::SPRITE_TABLE != 0 {
                        0x1000
                    } else {
                        0
                    };
                    table + u16::from(tile) * 16 + row
                };
                cart.notify_ppu_a12(self.fetch_addr, self.cycle);
                self.fetch_lo = self.vram_read(self.fetch_addr, cart);
            }
            // The pattern bytes reach the data bus on the fetches'
            // second dots.
            5 => self.data_bus = self.fetch_lo,
            7 => self.data_bus = self.vram_read(self.fetch_addr + 8, cart),
            6 => {
                cart.notify_ppu_a12(self.fetch_addr + 8, self.cycle);
                let mut hi = self.vram_read(self.fetch_addr + 8, cart);
                let mut lo = self.fetch_lo;
                if !self.fetch_in_range {
                    (lo, hi) = (0, 0);
                } else if self.fetch_attr & 0x40 != 0 {
                    lo = lo.reverse_bits();
                    hi = hi.reverse_bits();
                }
                let unit = &mut self.sprite_units[slot];
                unit.lo = lo;
                unit.hi = hi;
                unit.attr = self.fetch_attr;
            }
            _ => {}
        }
    }

    /// Clocks the sprite units for one visible dot and returns the first
    /// opaque sprite pixel (color, attributes, from sprite 0). Counters
    /// run even in forced blank; shifters only move while rendering.
    ///
    /// `glitch` is dot 1 (x = 0) of line 0 after the composite 2C02
    /// skipped the pre-render line's last dot: the units, armed on dot
    /// 339, start the line as if expired, so each outputs its first
    /// pixel at x = 0 and shifts, while its X counter holds and starts
    /// one dot late. The other 7 pixels land where they belong, pixel 0's
    /// own place shows nothing, and a sprite 0 hit can occur at x = 0
    /// (NESdev forum thread 26291, Fiskbit; AccuracyCoin "Sprites On
    /// Scanline 0", composite success code 1; TriCNES). The RGB PPUs
    /// never skip the dot.
    fn clock_sprite_units(&mut self, rendering: bool, glitch: bool) -> (u8, u8, bool) {
        let zero_line = self.sprite_zero_line;
        let mut out = (0, 0, false);
        for (i, unit) in self.sprite_units.iter_mut().enumerate() {
            if unit.counting && !glitch {
                if unit.x != 0 {
                    unit.x -= 1;
                    continue;
                }
                unit.counting = false;
            }
            if !rendering {
                continue;
            }
            let pixel = ((unit.hi >> 7) << 1) | (unit.lo >> 7);
            unit.lo <<= 1;
            unit.hi <<= 1;
            if out.0 == 0 && pixel != 0 {
                out = (pixel, unit.attr, i == 0 && zero_line);
            }
        }
        out
    }

    /// Outside rendering `v` drives the PPU address bus, so a `PPUDATA`
    /// increment can raise A12 (MMC3 counter clock).
    fn increment_v_on_bus(&mut self, cart: &mut Cartridge) {
        if !self.rendering_enabled() {
            self.increment_v();
            cart.notify_ppu_a12(self.v & 0x3FFF, self.cycle);
        } else if self.scanline < 240 || self.scanline == PRE_RENDER_SCANLINE {
            self.increment_coarse_x();
            self.increment_y();
        } else {
            self.increment_v();
        }
    }

    /// Composes the pixel at `dot - 1` of the current visible scanline.
    /// `glitch`: see [`Ppu::clock_sprite_units`].
    fn render_pixel(&mut self, rendering: bool, glitch: bool) {
        let x = usize::from(self.dot - 1);
        let left = x < 8;

        let mut bg = 0u8;
        let mut bg_palette = 0u8;
        if self.mask & mask::SHOW_BG != 0 && !(left && self.mask & mask::BG_LEFT == 0) {
            let bit = 15 - u16::from(self.x);
            bg = (((self.bg_shift_hi >> bit) & 1) << 1) as u8
                | ((self.bg_shift_lo >> bit) & 1) as u8;
            bg_palette = (((self.at_shift_hi >> bit) & 1) << 1) as u8
                | ((self.at_shift_lo >> bit) & 1) as u8;
        }

        let (mut sprite, mut sprite_attr, mut sprite_zero) =
            self.clock_sprite_units(rendering, glitch);
        if self.mask & mask::SHOW_SPRITES == 0 || (left && self.mask & mask::SPRITES_LEFT == 0) {
            (sprite, sprite_attr, sprite_zero) = (0, 0, false);
        }

        if sprite_zero && bg != 0 && sprite != 0 && x != 255 {
            self.status |= status::SPRITE_ZERO_HIT;
        }

        let palette_addr = match (bg, sprite) {
            (0, 0) => 0,
            (0, _) => 0x10 | ((sprite_attr & 3) << 2) | sprite,
            (_, 0) => (bg_palette << 2) | bg,
            _ if sprite_attr & 0x20 == 0 => 0x10 | ((sprite_attr & 3) << 2) | sprite,
            _ => (bg_palette << 2) | bg,
        };
        let color = self.palette[Self::palette_index(u16::from(palette_addr))];
        self.frame_buffer[usize::from(self.scanline) * SCREEN_WIDTH + x] =
            color & self.palette_mask();
    }
}

impl Ppu {
    /// Saves the state added in save state version 8: the pending
    /// `PPUADDR` and `PPUDATA` effects and the address bus latches.
    pub(crate) fn save_v8(&self, w: &mut StateWriter) {
        w.write_u8(self.v_delay);
        w.write_u8(self.ppudata_rd_delay);
        w.write_u8(self.bus_latch);
        w.write_u8(self.bus_data);
    }

    /// Loads the state [`Ppu::save_v8`] saved; `None` for an older
    /// state, whose writes and reads took effect at once and whose
    /// fetches read in one dot.
    pub(crate) fn load_v8(&mut self, r: Option<&mut StateReader<'_>>) -> Result<(), StateError> {
        match r {
            Some(r) => {
                self.v_delay = r.read_u8()?;
                ensure(self.v_delay <= V_DELAY, "PPUADDR delay")?;
                self.ppudata_rd_delay = r.read_u8()?;
                ensure(self.ppudata_rd_delay <= PPUDATA_RD_DELAY, "PPUDATA delay")?;
                self.bus_latch = r.read_u8()?;
                self.bus_data = r.read_u8()?;
            }
            None => {
                self.v_delay = 0;
                self.ppudata_rd_delay = 0;
                // A step may end between a fetch's two dots: latch the
                // address of the fetch this dot belongs to.
                self.bus_latch = self.bg_fetch_addr((self.dot + 7) % 8 / 2) as u8;
                self.bus_data = 0;
            }
        }
        Ok(())
    }
}

impl Ppu {
    /// Saves what NES save state version 9 added after the cartridge:
    /// the age of each I/O latch bit (frames since it was driven, capped
    /// at 255), then whether a `PPUDATA` read waits for its /RD strobe
    /// and the data bus.
    pub(crate) fn save_v9(&self, w: &mut StateWriter) {
        for &refresh in &self.io_refresh {
            w.write_u8(self.frame.saturating_sub(refresh).min(255) as u8);
        }
        w.write_bool(self.buffer_fill);
        w.write_u8(self.data_bus);
    }

    /// Loads what [`Ppu::save_v9`] saved, after [`Snapshot::load`].
    /// `None` (older states) takes every I/O latch bit as just driven,
    /// with no `PPUDATA` read waiting.
    pub(crate) fn load_v9(&mut self, r: Option<&mut StateReader<'_>>) -> Result<(), StateError> {
        let mut ages = [0; 8];
        let (mut buffer_fill, mut data_bus) = (false, 0);
        if let Some(r) = r {
            r.read_array_into(&mut ages)?;
            buffer_fill = r.read_bool()?;
            data_bus = r.read_u8()?;
        }
        self.buffer_fill = buffer_fill;
        self.data_bus = data_bus;
        for (refresh, age) in self.io_refresh.iter_mut().zip(ages) {
            *refresh = self.frame.saturating_sub(u64::from(age));
        }
        Ok(())
    }
}

impl Ppu {
    /// Saves what NES save state version 10 added at the end: whether
    /// this frame's pre-render line skipped its last dot.
    pub(crate) fn save_v10(&self, w: &mut StateWriter) {
        w.write_bool(self.skipped_dot);
    }

    /// Loads what [`Ppu::save_v10`] saved; `None` (older states) takes
    /// no dot as skipped.
    pub(crate) fn load_v10(&mut self, r: Option<&mut StateReader<'_>>) -> Result<(), StateError> {
        self.skipped_dot = match r {
            Some(r) => r.read_bool()?,
            None => false,
        };
        Ok(())
    }

    /// Saves what NES save state version 11 added after version 10's
    /// state: the dots until a `PPUDATA` write's `v` increment.
    pub(crate) fn save_v11(&self, w: &mut StateWriter) {
        w.write_u8(self.ppudata_wr_delay);
    }

    /// Loads what [`Ppu::save_v11`] saved; `None` for an older state,
    /// whose writes incremented `v` at once.
    pub(crate) fn load_v11(&mut self, r: Option<&mut StateReader<'_>>) -> Result<(), StateError> {
        self.ppudata_wr_delay = match r {
            Some(r) => r.read_u8()?,
            None => 0,
        };
        ensure(
            self.ppudata_wr_delay <= PPUDATA_WR_DELAY,
            "PPUDATA write delay",
        )
    }
}

/// Saves every register, memory, latch and the frame buffer, so a frontend
/// can show the saved picture before running a frame. Loaded positions
/// and indices are range checked.
impl Snapshot for Ppu {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.ctrl);
        w.write_u8(self.mask);
        w.write_u8(self.status);
        w.write_u8(self.oam_addr);
        w.write_u16(self.v);
        w.write_u16(self.t);
        w.write_u8(self.x);
        w.write_bool(self.w);
        w.write_u8(self.read_buffer);
        w.write_u8(self.io_latch);
        w.write_array(&self.vram);
        w.write_array(&self.palette);
        w.write_array(&self.oam);
        w.write_u16(self.scanline);
        w.write_u16(self.dot);
        w.write_bool(self.odd_frame);
        w.write_u64(self.frame);
        w.write_u64(self.cycle);
        // Save state version 1 had the PPU's NMI request latch here,
        // which was always clear between steps.
        w.write_bool(self.suppress_vblank);
        w.write_u8(self.nt_latch);
        w.write_u8(self.at_latch);
        w.write_u8(self.pattern_lo_latch);
        w.write_u8(self.pattern_hi_latch);
        w.write_u16(self.bg_shift_lo);
        w.write_u16(self.bg_shift_hi);
        w.write_u16(self.at_shift_lo);
        w.write_u16(self.at_shift_hi);
        // Version 7 replaced the sprites selected at dot 257 (5 bytes
        // each, a count and 8 fetch addresses) with the sprite
        // evaluation, fetch and output state.
        self.save_sprite_state(w);
        w.write_array(&self.frame_buffer);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.load_version(r, crate::SAVE_STATE_VERSION)
    }
}

impl Ppu {
    /// [`Snapshot::load`] for a state of layout `version`.
    pub(crate) fn load_version(
        &mut self,
        r: &mut StateReader<'_>,
        version: u16,
    ) -> Result<(), StateError> {
        self.ctrl = r.read_u8()?;
        self.mask = r.read_u8()?;
        self.status = r.read_u8()?;
        self.oam_addr = r.read_u8()?;
        self.v = r.read_u16()? & 0x7FFF;
        self.t = r.read_u16()? & 0x7FFF;
        self.x = r.read_u8()?;
        ensure(self.x < 8, "PPU fine X")?;
        self.w = r.read_bool()?;
        self.read_buffer = r.read_u8()?;
        self.io_latch = r.read_u8()?;
        r.read_array_into(&mut self.vram)?;
        r.read_array_into(&mut self.palette)?;
        for entry in &mut self.palette {
            *entry &= 0x3F;
        }
        r.read_array_into(&mut self.oam)?;
        self.scanline = r.read_u16()?;
        ensure(self.scanline < SCANLINES_PER_FRAME, "PPU scanline")?;
        self.dot = r.read_u16()?;
        ensure(self.dot < DOTS_PER_SCANLINE, "PPU dot")?;
        self.odd_frame = r.read_bool()?;
        self.frame = r.read_u64()?;
        self.cycle = r.read_u64()?;
        self.suppress_vblank = r.read_bool()?;
        self.nt_latch = r.read_u8()?;
        self.at_latch = r.read_u8()?;
        self.pattern_lo_latch = r.read_u8()?;
        self.pattern_hi_latch = r.read_u8()?;
        self.bg_shift_lo = r.read_u16()?;
        self.bg_shift_hi = r.read_u16()?;
        self.at_shift_lo = r.read_u16()?;
        self.at_shift_hi = r.read_u16()?;
        if version >= 7 {
            self.load_sprite_state(r)?;
        } else {
            self.load_legacy_sprites(r)?;
        }
        r.read_array_into(&mut self.frame_buffer)?;
        for pixel in &mut self.frame_buffer {
            *pixel &= 0x3F;
        }
        Ok(())
    }
}

impl Ppu {
    fn save_sprite_state(&self, w: &mut StateWriter) {
        w.write_array(&self.oam2);
        w.write_u8(self.oam2_addr);
        w.write_bool(self.oam2_overflow);
        w.write_bool(self.oam2_unfreeze);
        w.write_u8(self.oam_latch);
        w.write_u8(self.eval_n);
        w.write_u8(self.eval_m);
        w.write_bool(self.eval_in_range);
        w.write_bool(self.eval_done);
        w.write_u8(self.eval_overflow_count);
        w.write_bool(self.sprite_zero_next);
        w.write_bool(self.sprite_zero_line);
        w.write_u8(self.fetch_y);
        w.write_u8(self.fetch_tile);
        w.write_u8(self.fetch_attr);
        w.write_u16(self.fetch_addr);
        w.write_bool(self.fetch_in_range);
        w.write_u8(self.fetch_lo);
        for unit in &self.sprite_units {
            w.write_u8(unit.lo);
            w.write_u8(unit.hi);
            w.write_u8(unit.attr);
            w.write_u8(unit.x);
            w.write_bool(unit.counting);
        }
        w.write_bool(self.pipeline_rendering);
        w.write_bool(self.last_rendering);
        w.write_u8(self.corrupt_row.unwrap_or(0));
    }

    fn load_sprite_state(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_array_into(&mut self.oam2)?;
        self.oam2_addr = r.read_u8()?;
        ensure(self.oam2_addr < 32, "PPU secondary OAM address")?;
        self.oam2_overflow = r.read_bool()?;
        self.oam2_unfreeze = r.read_bool()?;
        self.oam_latch = r.read_u8()?;
        self.eval_n = r.read_u8()?;
        self.eval_m = r.read_u8()?;
        ensure(
            self.eval_n < 64 && self.eval_m < 4,
            "PPU evaluation address",
        )?;
        self.eval_in_range = r.read_bool()?;
        self.eval_done = r.read_bool()?;
        self.eval_overflow_count = r.read_u8()?;
        ensure(self.eval_overflow_count <= 3, "PPU overflow count")?;
        self.sprite_zero_next = r.read_bool()?;
        self.sprite_zero_line = r.read_bool()?;
        self.fetch_y = r.read_u8()?;
        self.fetch_tile = r.read_u8()?;
        self.fetch_attr = r.read_u8()?;
        self.fetch_addr = r.read_u16()? & 0x3FFF;
        self.fetch_in_range = r.read_bool()?;
        self.fetch_lo = r.read_u8()?;
        for unit in &mut self.sprite_units {
            unit.lo = r.read_u8()?;
            unit.hi = r.read_u8()?;
            unit.attr = r.read_u8()?;
            unit.x = r.read_u8()?;
            unit.counting = r.read_bool()?;
        }
        self.pipeline_rendering = r.read_bool()?;
        self.last_rendering = r.read_bool()?;
        let row = r.read_u8()?;
        ensure(row < 32, "PPU OAM corruption row")?;
        self.corrupt_row = (row != 0).then_some(row);
        Ok(())
    }

    /// Loads the sprite block of a state before version 7: the sprites
    /// selected for the current line, drawn wherever their X falls.
    /// They become output units counted down to the saved dot; the
    /// evaluation state starts afresh (secondary OAM empty).
    fn load_legacy_sprites(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let mut sprites = [(SpriteUnit::default(), false); 8];
        for (unit, zero) in &mut sprites {
            unit.x = r.read_u8()?;
            unit.attr = r.read_u8()?;
            unit.lo = r.read_u8()?;
            unit.hi = r.read_u8()?;
            unit.counting = true;
            *zero = r.read_bool()?;
        }
        let count = usize::from(r.read_u8()?);
        ensure(count <= sprites.len(), "PPU sprite count")?;
        for _ in 0..8 {
            r.read_u16()?;
        }
        // Pixels of this line already drawn.
        let drawn = if self.scanline < 240 {
            self.dot.saturating_sub(1).min(256)
        } else {
            0
        };
        for (i, (mut unit, _)) in sprites.into_iter().enumerate() {
            if i >= count {
                (unit.lo, unit.hi) = (0, 0);
            }
            let x = u16::from(unit.x);
            if drawn > x {
                let shift = (drawn - x).min(8);
                unit.lo = unit.lo.checked_shl(u32::from(shift)).unwrap_or(0);
                unit.hi = unit.hi.checked_shl(u32::from(shift)).unwrap_or(0);
                unit.x = 0;
                unit.counting = false;
            } else {
                unit.x = (x - drawn) as u8;
            }
            self.sprite_units[i] = unit;
        }
        self.sprite_zero_line = count > 0 && sprites[0].1;
        self.pipeline_rendering = self.rendering_enabled();
        self.last_rendering = self.pipeline_rendering;
        self.corrupt_row = None;
        self.sprite_zero_next = false;
        self.oam2 = [0xFF; 32];
        self.oam2_addr = 0;
        self.oam2_overflow = false;
        self.oam2_unfreeze = false;
        self.oam_latch = 0xFF;
        self.eval_n = 0;
        self.eval_m = 0;
        self.eval_in_range = false;
        self.eval_done = false;
        self.eval_overflow_count = 0;
        self.fetch_y = 0xFF;
        self.fetch_tile = 0xFF;
        self.fetch_attr = 0xFF;
        self.fetch_addr = 0;
        self.fetch_in_range = false;
        self.fetch_lo = 0;
        Ok(())
    }
}
