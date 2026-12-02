//! The CPU address space ([`GbBus`]): memory map, I/O registers,
//! interrupts, OAM DMA, CGB HDMA and the double-speed switch.
//!
//! | Range         | Device                                            |
//! |---------------|---------------------------------------------------|
//! | `$0000-$7FFF` | cartridge ROM, MBC registers on write             |
//! | `$8000-$9FFF` | VRAM (CGB: bank picked by VBK `$FF4F`); `$FF` in mode 3 |
//! | `$A000-$BFFF` | cartridge RAM / RTC                               |
//! | `$C000-$CFFF` | WRAM bank 0                                       |
//! | `$D000-$DFFF` | WRAM bank 1 (CGB: 1-7 picked by SVBK `$FF70`)     |
//! | `$E000-$FDFF` | echo of `$C000-$DDFF`                             |
//! | `$FE00-$FE9F` | OAM; `$FF` in modes 2-3 and while OAM DMA runs     |
//! | `$FEA0-$FEFF` | unusable, reads `$00`                             |
//! | `$FF00-$FF7F` | I/O registers                                     |
//! | `$FF80-$FFFE` | HRAM                                              |
//! | `$FFFF`       | IE                                                |
//!
//! Timing: [`GbBus::tick`] advances everything by CPU M-cycles. The
//! timer, serial port and OAM DMA run at CPU speed; the PPU and the
//! cartridge clock get 4 dots per M-cycle at normal speed and 2 in CGB
//! double speed. A CPU adapter should call `tick(1)` once per M-cycle,
//! before that cycle's memory access (or for an internal cycle), so
//! timer quirks land on the right cycle.
//!
//! Not modeled: OAM DMA bus conflicts (on hardware the CPU can only use
//! HRAM during DMA; here only OAM is blocked) and the boot ROM (the bus
//! starts in the post-boot state).

use alloc::vec;
use alloc::vec::Vec;

use gb_apu::Apu;
use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::apu;
use crate::cartridge::{Cartridge, CgbSupport};
use crate::interrupt;
use crate::joypad::Joypad;
use crate::ppu::{DOTS_PER_LINE, OAM_SIZE, Ppu};
use crate::serial::Serial;
use crate::system::STATE_VERSION;
use crate::timer::Timer;
use crate::{Error, Model};

/// WRAM size: 8 banks of 4 KiB on CGB (DMG uses the first two).
pub const WRAM_SIZE: usize = 0x8000;
pub const HRAM_SIZE: usize = 0x7F;
/// M-cycles of an OAM DMA transfer (one byte per cycle), not counting
/// the start-up cycle.
pub const OAM_DMA_MCYCLES: u32 = 160;
/// M-cycles the CPU is stalled per 16-byte HDMA block at normal speed
/// (twice as many in double speed).
pub const HDMA_BLOCK_MCYCLES: u32 = 8;
/// The DMG's internal DIV counter at `$0100` (DIV = `$AB`), in phase
/// with the first CPU fetch so Mooneye's `boot_div-dmgABCmgb` sees DIV
/// increment right before its first read.
pub const POST_BOOT_DMG_COUNTER: u16 = 0xABC8;
/// The DMG0's internal DIV counter at `$0100` (DIV = `$18`, Pan Docs),
/// phased for Mooneye's `boot_div-dmg0`.
pub const POST_BOOT_DMG0_COUNTER: u16 = 0x182C;
/// The SGB's internal DIV counter at `$0100` for a header whose count
/// of zero bits is a multiple of 8; each further zero bit (modulo 8)
/// adds one M-cycle.
pub const POST_BOOT_SGB_COUNTER: u16 = 0xD844;
/// The CGB's internal DIV counter at `$0100` for a CGB cartridge (CGB
/// mode, DIV = `$1E`). Gambatte's hwtests `div/start_inc_1_cgb04c_out1E`
/// and `start_inc_2_cgb04c_out1F` (verified on a CPU CGB C) read DIV in
/// the 24th and the 25th M-cycle from `$0100` and see it step between
/// the two; this is the only counter value in M-cycle steps that passes
/// both. It is Gambatte's skip-boot state (`setPostBiosState`: cycle
/// counter `$102A0`, DIV base `-$1C00`) one M-cycle earlier, since here
/// the M-cycle is ticked before its access.
pub const POST_BOOT_CGB_COUNTER: u16 = 0x1E9C;
/// The CGB's internal DIV counter at `$0100` for a DMG cartridge
/// (compatibility mode, DIV = `$26`), fitted to Mooneye
/// `boot_div-cgbABCDE`: the only counter value in M-cycle steps that
/// passes it (the AGB's one M-cycle later then passes `boot_div-A`).
/// It holds for Mooneye's header (licensee `"ZZ"`, palette triplet
/// 28). Other triplets, a button combination and the logo tilemap
/// rewrite move it with the PPU (`compat_boot_mcycles`); other
/// licensees and Nintendo titles move it alone, by the header lookup
/// that runs before the LCD is on (`compat_lookup_mcycles`).
pub const POST_BOOT_CGB_COMPAT_COUNTER: u16 = 0x2674;
/// How much later the CGB0 boot ROM ends, in counter steps (131
/// M-cycles), fitted to Mooneye `boot_div-cgb0` (DMG cartridge). CGB
/// cartridges get the same delay, which no test checks.
pub const POST_BOOT_CGB0_EXTRA: u16 = 0x020C;
/// PPU dots from power-on ([`Ppu::new`], line 0 dot 3) to where the
/// DMG-ABC and MGB boot ROMs leave the PPU: line 153, dot 399, in
/// VBlank with LY already reading 0. Gambatte's hwtests
/// `display_startstate/` (DMG-CPU-08) read STAT `$85` in the 14th
/// M-cycle from `$0100` and `$84` (line 0, mode 0) in the 15th, and LY
/// 0 in the 11th; one M-cycle earlier or later fails one of them, and
/// one dot off fails Mooneye's DMG `ppu/` timing tests. It equals
/// Gambatte's `setPostBiosState` (`videoCycles = 153 * 456 + 396`),
/// mapped as for [`POST_BOOT_CGB_PPU_DOTS`].
const POST_BOOT_DMG_PPU_DOTS: u32 = 153 * DOTS_PER_LINE + 396;
/// PPU dots from power-on (line 0, dot 3) to where the DMG0 boot ROM
/// leaves the PPU: in VBlank on line 145 (LY = `$91`, STAT = `$81`,
/// Pan Docs). Mooneye's `boot_hwio-dmg0` (LY = 1 in mode 3 when it
/// reads STAT) passes for dots 88-252 of the line; this is the middle.
const POST_BOOT_DMG0_PPU_DOTS: u32 = 145 * DOTS_PER_LINE + 168;
/// PPU dots from power-on (line 0, dot 3) to where the SGB boot
/// ROM ends: its last LY poll sees line 144, then 35 M-cycles of code
/// run before `$0100`. The poll's own phase adds `4 * sgb_boot_phase`
/// dots. Every offset is a multiple of 4 dots: the PPU's dot phase
/// within an M-cycle is fixed by the hardware, not by the boot ROM.
const POST_BOOT_SGB_PPU_DOTS: u32 = 144 * DOTS_PER_LINE + 4 * 35;
/// PPU dots from power-on (line 0, dot 3) to where the CGB boot
/// ROM leaves the PPU for a CGB cartridge (CGB mode): line 144, dot
/// 167, in VBlank. Gambatte's hwtests `display_startstate/` (CPU CGB C)
/// read LY = 144 in the 11th M-cycle from `$0100`, and STAT `$87` then
/// `$84` one M-cycle later (mode 3 -> mode 0 on line 0, with SCX 0, 2,
/// 3 and 5) around the 1160th; this is the only offset within lines
/// 143-145 that passes all of them. It equals Gambatte's
/// `setPostBiosState` (`videoCycles = 144 * 456 + 164`). A DMG
/// cartridge (compatibility mode) adds [`compat_boot_mcycles`].
const POST_BOOT_CGB_PPU_DOTS: u32 = 144 * DOTS_PER_LINE + 164;
/// M-cycles the CGB boot ROM's compatibility-mode tail runs past its
/// CGB-mode tail, for palette triplet 0 and no logo tilemap rewrite.
///
/// Counted on ISSOtm's `gb-bootroms` `src/cgb.asm` (commit e10154ee,
/// a disassembly that rebuilds the dump byte for byte). Both modes
/// leave the last `WaitVBlank` (in `SetupCompatibility`) the same way;
/// from the M-cycle its `bit 0, [hl]` sees the VBlank flag to the
/// `$0100` fetch, the CGB-mode tail takes 36 M-cycles and the DMG one
/// `317 + 8 * N`, `N` the palette triplet (`AddPalTripletOffset` loops
/// N times, then 16 OBJ and 8 BG palette bytes and two misses in the
/// `LogoTilemapChecksums` loop): `317 - 36 = 281`.
///
/// The polling phase moves too: the `WaitVBlank` loop reads IF every
/// 6 M-cycles, a frame is 17556 M-cycles (a multiple of 6), and since
/// the LCD went on only the compatibility mode runs `PickDMGPalette`
/// (80 M-cycles with no button pressed) in each of the 68 animation
/// steps: `68 * 80 = 5440`, 4 mod 6, so the last poll lands 4 M-cycles
/// later or 2 earlier. The two DIV values Mooneye and Gambatte verify
/// on hardware settle it: `POST_BOOT_CGB_COMPAT_COUNTER -
/// POST_BOOT_CGB_COUNTER` is `$7D8` T-cycles = 502 M-cycles = `-1`
/// (Mooneye's licensee `$33`/`"ZZ"` vs Gambatte's `$00`, before the
/// LCD is on) `+ 505` (`281 + 8 * 28` for Mooneye's triplet 28) `- 2`.
/// So `281 - 2 = 279`; the default triplet 28 gives 503 M-cycles,
/// line 148 dot 352 (`144 * 456 + 164 + 4 * 503 = 148 * 456 + 352`).
const POST_BOOT_CGB_COMPAT_MCYCLES: u32 = 279;
/// [`compat_boot_mcycles`] for Mooneye's header, which
/// [`POST_BOOT_CGB_COMPAT_COUNTER`] is fitted to: triplet 28.
const POST_BOOT_CGB_COMPAT_DEFAULT_MCYCLES: u32 = POST_BOOT_CGB_COMPAT_MCYCLES + 8 * 28;
/// M-cycles a held button combination adds to the compatibility-mode
/// tail: the phase of the last `WaitVBlank` poll, not the work.
///
/// Holding a combination from power-on, the first `DoLogoAnimation`
/// step's `PollJoypad` sees new buttons and `PickDMGPalette` finds
/// the combination at index `i` (ISSOtm's `src/cgb.asm`): `151 + 12 *
/// i` M-cycles of its own code (call included), then
/// `WriteShuffledPalTriplets` (`28 + 30 * p + 11429`, `p` the pass for
/// the combination's shuffle flags, 11429 the `GetPalettes` call) and
/// `ApplyPaletteOverride` (560), against 83 for the `PickDMGPalette`
/// call with no new button: `12085 + 12 * i + 30 * p` more, under a
/// frame, so the step's second `WaitVBlank` still catches the next
/// VBlank. Later steps see no change and take 83 again; the 30-step
/// `wPreventTerminationCounter` it arms costs 10 more in each of the
/// next 30 steps (300, 0 mod 6) and runs out long before the last
/// step, so it cannot extend the animation. The extra work is 1 mod
/// 6 for every combination, so each later IF poll (every 6 M-cycles,
/// a frame being 17556 = 6 * 2926) lands one M-cycle later. With the
/// default phase the last poll reads the VBlank flag at most 3
/// M-cycles after it becomes visible (the CGB-mode tail, 2 M-cycles
/// later in the phase, reads it at most 5 after), so one M-cycle
/// later the poll before it still misses: the tail ends one M-cycle
/// later.
///
/// A held mask that matches no combination searches all 12 entries
/// in that step instead (230 M-cycles, 147 more: 3 mod 6), so its
/// last poll lands 3 M-cycles earlier or later depending on exactly
/// when the flag becomes visible, which the hardware-verified values
/// leave open (this model would pick earlier). It is not modelled.
const POST_BOOT_CGB_COMBO_PHASE_MCYCLES: u32 = 1;
/// [`compat_lookup_mcycles`] for Mooneye's header (old licensee
/// `$33`, new licensee `"ZZ"`: 19 M-cycles to `.useDefaultIndex`, 2
/// there, then palettes ID 0's shuffle flags `%011`, 43 per pass),
/// which [`POST_BOOT_CGB_COMPAT_COUNTER`] is fitted to.
const POST_BOOT_CGB_COMPAT_LOOKUP_MCYCLES: u32 = 19 + 2 + 30 * 43;
/// M-cycles `WriteLogoTilemap` and the `LogoTilemapChecksums` loop it
/// corrupts (it returns with C = `$0C`, so 11 more passes) add for
/// title checksum `$58` (first entry) and `$43` (second entry): 247 for
/// the function, 3 for the taken `call z`, then 1 + 3 + 109 for the
/// loop instead of 19 for two misses, plus 10 for the `$43` entry's
/// first, missed pass: 350 and 360 (ISSOtm's `src/cgb.asm`).
const POST_BOOT_CGB_LOGO_MAP_MCYCLES: [(u8, u32); 2] = [(0x58, 350), (0x43, 360)];
/// M-cycles the AGB boot ROM runs after the CGB one would hand over:
/// its extra `INC B` (Pan Docs "Power Up Sequence"). Mooneye's
/// `boot_div-A` reads DIV one M-cycle earlier than `boot_div-cgbABCDE`
/// for the same values.
const AGB_BOOT_EXTRA_MCYCLES: u16 = 1;
/// SC bits a CGB-mode boot leaves set: internal and fast clock, which
/// read back as `$7F` with the unused bits.
const POST_BOOT_CGB_SC: u8 = 0x03;
/// About how many M-cycles a CGB speed switch keeps the CPU stopped.
pub const SPEED_SWITCH_MCYCLES: u32 = 2050;

/// Title checksums ([`crate::system::compat_b`]) of the Nintendo DMG
/// games for which the CGB boot ROM also writes the DMG logo map: the
/// compatibility IDs `$43` and `$58` (Pan Docs, "Power Up Sequence";
/// the `$80`-flagged `PalettePerChecksum` entries in SameBoy
/// `BootROMs/cgb_boot.asm`). Neither needs the 4th-letter check.
const CGB_COMPAT_DMG_MAP_IDS: [u8; 2] = [0x43, 0x58];

/// Writes the VRAM the boot ROM of `model` leaves behind. Every boot
/// ROM decompresses the cartridge's header logo, not a built-in copy.
/// The DMG, MGB, DMG0, SGB and SGB2 ones also map it the same way (Pan
/// Docs "Power Up Sequence": the SGB ones "set up the Nintendo logo in
/// VRAM from the header just like the monochrome boot ROMs", only
/// skipping the scroll and the logo check). Only the DMG0 boot ROM
/// lacks the (R) tile and its map entry (ISSOtm's `gb-bootroms`
/// `src/dmg.asm` and `src/sgb.asm`, disassemblies that rebuild the
/// dumps byte for byte; SameBoy `BootROMs/sgb_boot.asm`). The
/// CGB-family boot ROMs leave the same tiles but clear the map, which
/// compatibility mode restores for a few titles
/// ([`Ppu::load_cgb_boot_vram`], [`CGB_COMPAT_DMG_MAP_IDS`]).
fn load_boot_vram(ppu: &mut Ppu, model: Model, cartridge: &Cartridge) {
    let mut logo = [0; 48];
    if let Some(header) = cartridge.rom().get(0x0104..0x0134) {
        logo.copy_from_slice(header);
    }
    match model {
        Model::Dmg | Model::Mgb | Model::Sgb | Model::Sgb2 => ppu.load_dmg_boot_vram(&logo, true),
        Model::Dmg0 => ppu.load_dmg_boot_vram(&logo, false),
        Model::Cgb | Model::Cgb0 | Model::Agb => {
            let compat = cartridge.header().cgb == CgbSupport::DmgOnly;
            let id = crate::system::compat_b(cartridge.rom());
            let dmg_map = compat && CGB_COMPAT_DMG_MAP_IDS.contains(&id);
            ppu.load_cgb_boot_vram(&logo, dmg_map);
        }
    }
}

/// The compatibility palettes the CGB boot ROM loads for `cartridge`
/// with `buttons` held.
fn compat_colors(cartridge: &Cartridge, buttons: u8) -> [u16; 12] {
    crate::compat::boot_colors(cartridge.rom(), buttons)
}

/// M-cycles a CGB-family boot ROM runs after the last VBlank for a
/// DMG cartridge beyond those for a CGB cartridge
/// ([`POST_BOOT_CGB_COMPAT_MCYCLES`]): 8 per palette triplet index
/// (the one `buttons` select, else the title's) plus the logo tilemap
/// rewrite for title checksums `$58` and `$43`, plus
/// [`POST_BOOT_CGB_COMBO_PHASE_MCYCLES`] for a button combination.
fn compat_boot_mcycles(cartridge: &Cartridge, buttons: u8) -> u32 {
    let rom = cartridge.rom();
    let triplet = u32::from(crate::compat::boot_entry(rom, buttons) & 0x1F);
    let combo = match crate::compat::combo_entry(buttons) {
        Some(_) => POST_BOOT_CGB_COMBO_PHASE_MCYCLES,
        None => 0,
    };
    let id = crate::system::compat_b(rom);
    let logo_map = POST_BOOT_CGB_LOGO_MAP_MCYCLES
        .iter()
        .find(|&&(c, _)| c == id)
        .map_or(0, |&(_, m)| m);
    POST_BOOT_CGB_COMPAT_MCYCLES + 8 * triplet + logo_map + combo
}

/// M-cycles the CGB boot ROM's header lookup takes for `cartridge`
/// ([`crate::compat::lookup_mcycles`]). It runs before the LCD is on,
/// so it moves DIV but not the PPU; [`POST_BOOT_CGB_COMPAT_COUNTER`]
/// holds for [`POST_BOOT_CGB_COMPAT_LOOKUP_MCYCLES`].
fn compat_lookup_mcycles(cartridge: &Cartridge) -> u32 {
    crate::compat::lookup_mcycles(cartridge.rom())
}

/// The internal DIV counter the boot ROM of `model` leaves at `$0100`
/// with `buttons` held from power-on.
fn post_boot_counter(model: Model, cartridge: &Cartridge, buttons: u8) -> u16 {
    let cgb_counter = || {
        if cartridge.header().cgb == CgbSupport::DmgOnly {
            // The counter wraps at `$10000` T-cycles, like DIV.
            let mcycles =
                compat_boot_mcycles(cartridge, buttons) + compat_lookup_mcycles(cartridge);
            let default =
                POST_BOOT_CGB_COMPAT_DEFAULT_MCYCLES + POST_BOOT_CGB_COMPAT_LOOKUP_MCYCLES;
            POST_BOOT_CGB_COMPAT_COUNTER
                .wrapping_add((4 * mcycles) as u16)
                .wrapping_sub((4 * default) as u16)
        } else {
            POST_BOOT_CGB_COUNTER
        }
    };
    match model {
        Model::Dmg | Model::Mgb => POST_BOOT_DMG_COUNTER,
        Model::Dmg0 => POST_BOOT_DMG0_COUNTER,
        Model::Sgb | Model::Sgb2 => {
            POST_BOOT_SGB_COUNTER + 4 * u16::from(sgb_boot_phase(cartridge))
        }
        Model::Cgb => cgb_counter(),
        Model::Cgb0 => cgb_counter() + POST_BOOT_CGB0_EXTRA,
        Model::Agb => {
            post_boot_counter(Model::Cgb, cartridge, buttons) + 4 * AGB_BOOT_EXTRA_MCYCLES
        }
    }
}

/// Where in its 8 M-cycle LY polling loop the SGB boot ROM ends, in
/// M-cycles (0-7).
///
/// The boot ROM sends the header (`$0104-$014F`) to the SNES and waits
/// for four VBlanks (polling LY) after each packet. Sending a 0 bit takes
/// one M-cycle more than a 1 bit (Pan Docs "Power Up Sequence"), and the
/// polls keep that delay modulo the loop length, so the boot ends
/// `zero bits mod 8` M-cycles later. Which residue the poll catches
/// first is not known; offset 0 is fitted to Mooneye's `boot_div-S` and
/// `boot_div2-S`, whose headers differ by four zero bits.
fn sgb_boot_phase(cartridge: &Cartridge) -> u8 {
    let header = cartridge.rom().get(0x0104..0x0150).unwrap_or(&[]);
    let zeros: u32 = header.iter().map(|b| b.count_zeros()).sum();
    (zeros % 8) as u8
}

#[derive(Debug, Clone, Default)]
struct OamDma {
    /// Last value written to `$FF46`.
    reg: u8,
    source: u16,
    /// Bytes copied so far.
    index: u8,
    active: bool,
    /// M-cycles before the first byte moves.
    delay: u8,
    /// OAM is cut off from the CPU: from the first transfer cycle to the
    /// last one, and through the start-up cycle of a restart.
    blocking: bool,
}

#[derive(Debug, Clone, Default)]
struct Hdma {
    source: u16,
    /// Offset into VRAM (`$0000-$1FF0`).
    dest: u16,
    /// 16-byte blocks left.
    remaining: u8,
    /// HBlank mode transfer in progress.
    hblank_active: bool,
}

/// The Game Boy address space and every device on it except the CPU.
#[derive(Debug, Clone)]
pub struct GbBus {
    pub cartridge: Cartridge,
    pub ppu: Ppu,
    pub timer: Timer,
    pub joypad: Joypad,
    pub serial: Serial,
    /// Sound ([`crate::apu`]).
    pub apu: Apu,
    wram: Vec<u8>,
    hram: [u8; HRAM_SIZE],
    /// IF bits 0-4.
    interrupt_flag: u8,
    interrupt_enable: u8,
    model: Model,
    cgb_mode: bool,
    /// SVBK bits 0-2 as written.
    wram_bank: u8,
    key1_prepare: bool,
    double_speed: bool,
    dma: OamDma,
    hdma: Hdma,
    /// CPU M-cycles the CPU must idle for (HDMA).
    stall: u32,
    mcycles: u64,
    /// IF where a halted CPU samples it in the last M-cycle: the middle
    /// of the cycle on DMG, its start on CGB.
    halt_sampled_if: u8,
    /// The undocumented CGB registers `$FF72-$FF75` as written (Pan
    /// Docs "Undocumented registers").
    undocumented: [u8; 4],
    /// [`crate::buttons`] held at power-on
    /// ([`GbBus::with_model_and_boot_buttons`]); kept for a reset, not
    /// saved in states.
    boot_buttons: u8,
}

impl GbBus {
    /// Builds the bus for `cartridge` with the model its header asks for
    /// ([`Model::for_cartridge`]).
    pub fn new(cartridge: Cartridge) -> Self {
        let model = Model::for_cartridge(&cartridge);
        Self::with_model(cartridge, model)
    }

    /// Parses a ROM image and builds the bus.
    pub fn from_rom(data: &[u8]) -> Result<Self, Error> {
        Ok(Self::new(Cartridge::from_rom(data)?))
    }

    /// Rewrites the compatibility palettes in palette RAM, keeping BCPS
    /// and OCPS, when a CGB runs a DMG cartridge. Compatibility mode
    /// locks palette RAM, so it still holds what the boot ROM wrote;
    /// this fixes states saved before the palettes were emulated (all
    /// `$FF`, a white screen). Needs the ROM, which a state lacks. Any
    /// other contents are what the boot ROM wrote (no boot colour has
    /// bit 15 set) and stay, so a state keeps a button-combination
    /// palette without storing the buttons.
    pub(crate) fn reload_compat_palettes(&mut self) {
        let unset = self.ppu.bg_palette_ram()[..8].iter().all(|&v| v == 0xFF)
            && self.ppu.obj_palette_ram()[..16].iter().all(|&v| v == 0xFF);
        if self.model.is_cgb() && !self.cgb_mode && unset {
            let bcps = self.ppu.compat_palette_index(0xFF68);
            let ocps = self.ppu.compat_palette_index(0xFF6A);
            self.ppu
                .load_compat_palettes(&compat_colors(&self.cartridge, 0));
            self.ppu.set_compat_palette_index(0xFF68, bcps);
            self.ppu.set_compat_palette_index(0xFF6A, ocps);
        }
    }

    /// Builds the bus for a given model. A CGB or AGB runs CGB-aware
    /// cartridges in CGB mode; DMG-only cartridges run in DMG
    /// compatibility mode, colored with the palettes the CGB boot ROM
    /// picks from the header (`compat.rs`), with no button held.
    pub fn with_model(cartridge: Cartridge, model: Model) -> Self {
        Self::with_model_and_boot_buttons(cartridge, model, 0)
    }

    /// [`GbBus::with_model`] with `buttons` ([`crate::buttons`]
    /// mask) held from power-on. On a CGB, CGB0 or AGB running a
    /// DMG-only cartridge, one of the boot ROM's 12 combinations (a
    /// direction alone or with A or B, nothing else) picks the
    /// compatibility palettes instead of the title checksum; other
    /// masks and other setups boot as with no input.
    pub fn with_model_and_boot_buttons(cartridge: Cartridge, model: Model, buttons: u8) -> Self {
        let cgb_mode = model.is_cgb() && cartridge.header().cgb != CgbSupport::DmgOnly;
        let counter = post_boot_counter(model, &cartridge, buttons);
        let mut ppu = Ppu::new(cgb_mode);
        // `Ppu::new` starts at line 0 dot 3 (power-on); each boot ROM
        // leaves the PPU elsewhere in the frame. The CGB0 gets the
        // CGB's position: the code it runs longer
        // (`POST_BOOT_CGB0_EXTRA`, no wave RAM init and a nested logo
        // copy) all runs before the LCD is turned on.
        let cgb_dots = if cgb_mode {
            POST_BOOT_CGB_PPU_DOTS
        } else {
            POST_BOOT_CGB_PPU_DOTS + 4 * compat_boot_mcycles(&cartridge, buttons)
        };
        let ppu_dots = match model {
            Model::Dmg0 => POST_BOOT_DMG0_PPU_DOTS,
            Model::Sgb | Model::Sgb2 => {
                POST_BOOT_SGB_PPU_DOTS + 4 * u32::from(sgb_boot_phase(&cartridge))
            }
            Model::Dmg | Model::Mgb => POST_BOOT_DMG_PPU_DOTS,
            Model::Cgb | Model::Cgb0 => cgb_dots,
            // The CGB's position plus the extra `INC B`.
            Model::Agb => cgb_dots + 4 * u32::from(AGB_BOOT_EXTRA_MCYCLES),
        };
        ppu.tick(ppu_dots);
        ppu.take_interrupts();
        ppu.take_frame_ready();
        ppu.take_hblank();
        if model.is_cgb() && !cgb_mode {
            ppu.load_compat_palettes(&compat_colors(&cartridge, buttons));
            ppu.blank_frame();
        }
        load_boot_vram(&mut ppu, model, &cartridge);
        let mut joypad = Joypad::new();
        if matches!(model, Model::Dmg0 | Model::Dmg | Model::Mgb) {
            // These boot ROMs never write P1, so both lines stay
            // selected (`$CF`); the SGB's leaves them off (`$FF`).
            joypad.write(0x00);
        }
        // The fast serial clock (SC bit 1) exists in CGB mode only. A
        // CGB-mode boot leaves SC reading `$7F` (Pan Docs, "Power Up
        // Sequence"): internal clock and fast clock selected, no
        // transfer. A DMG cartridge on a CGB sees `$7E`, as on a DMG.
        let mut serial = Serial::new(cgb_mode);
        if cgb_mode {
            serial.write(0xFF02, POST_BOOT_CGB_SC);
        }
        GbBus {
            cartridge,
            ppu,
            timer: Timer::new(counter),
            joypad,
            serial,
            apu: apu::post_boot(model),
            wram: vec![0; WRAM_SIZE],
            hram: [0; HRAM_SIZE],
            interrupt_flag: interrupt::VBLANK,
            interrupt_enable: 0,
            model,
            cgb_mode,
            wram_bank: 1,
            key1_prepare: false,
            double_speed: false,
            dma: OamDma::default(),
            hdma: Hdma::default(),
            stall: 0,
            mcycles: 0,
            halt_sampled_if: 0,
            undocumented: [0; 4],
            boot_buttons: buttons,
        }
    }

    /// Buttons held at power-on ([`GbBus::with_model_and_boot_buttons`]).
    pub fn boot_buttons(&self) -> u8 {
        self.boot_buttons
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// CGB features active (CGB model and a CGB-aware cartridge).
    pub fn cgb_mode(&self) -> bool {
        self.cgb_mode
    }

    /// CPU M-cycles ticked so far.
    pub fn mcycles(&self) -> u64 {
        self.mcycles
    }

    // ---- Interrupts ----

    /// IF bits 0-4 ([`interrupt`] constants).
    pub fn interrupt_flag(&self) -> u8 {
        self.interrupt_flag
    }

    pub fn set_interrupt_flag(&mut self, value: u8) {
        self.interrupt_flag = value & interrupt::ALL;
    }

    /// IE as written (all 8 bits).
    pub fn interrupt_enable(&self) -> u8 {
        self.interrupt_enable
    }

    pub fn set_interrupt_enable(&mut self, value: u8) {
        self.interrupt_enable = value;
    }

    /// Sets IF bits.
    pub fn request_interrupt(&mut self, bits: u8) {
        self.interrupt_flag |= bits & interrupt::ALL;
    }

    /// Requested and enabled interrupts (`IE & IF`, bits 0-4). The CPU
    /// services the lowest set bit first; any bit wakes HALT.
    pub fn pending_interrupts(&self) -> u8 {
        self.interrupt_enable & self.interrupt_flag & interrupt::ALL
    }

    /// `IE & IF` as a halted CPU samples it during the last M-cycle
    /// ([`sm83::Bus::halt_pending_interrupts`]): IF from the middle of the
    /// cycle on DMG, from its start on CGB (SameBoy, Mooneye
    /// `halt_ime*_timing*`).
    pub fn halt_pending_interrupts(&self) -> u8 {
        self.interrupt_enable & self.halt_sampled_if & interrupt::ALL
    }

    /// Clears IF bits (the CPU does this when it dispatches).
    pub fn acknowledge_interrupt(&mut self, bits: u8) {
        self.interrupt_flag &= !bits;
    }

    // ---- Host side ----

    /// Sets the pressed buttons ([`crate::buttons`] mask) and requests
    /// the joypad interrupt on a press of a selected line.
    pub fn set_buttons(&mut self, pressed: u8) {
        if self.joypad.set_buttons(pressed) {
            self.request_interrupt(interrupt::JOYPAD);
        }
    }

    /// 160x144 frame, `0x00RRGGBB`.
    pub fn frame_buffer(&self) -> &[u32] {
        self.ppu.frame_buffer()
    }

    /// Returns and clears the frame-ready flag.
    pub fn take_frame_ready(&mut self) -> bool {
        self.ppu.take_frame_ready()
    }

    // ---- Speed switch ----

    pub fn double_speed(&self) -> bool {
        self.double_speed
    }

    /// KEY1 bit 0: a speed switch is armed.
    pub fn speed_switch_armed(&self) -> bool {
        self.key1_prepare
    }

    /// Called by the CPU's `STOP`. In CGB mode with KEY1 armed, toggles
    /// the CPU speed, disarms KEY1, resets DIV and returns `true`; the
    /// CPU then idles about [`SPEED_SWITCH_MCYCLES`] and continues.
    /// Otherwise returns `false` (a real `STOP`).
    pub fn speed_switch(&mut self) -> bool {
        if !self.cgb_mode || !self.key1_prepare {
            return false;
        }
        self.double_speed = !self.double_speed;
        self.key1_prepare = false;
        let before = self.div_apu_bit();
        let counter = self.timer.counter();
        self.timer.reset_counter();
        self.div_apu_edge(before);
        self.serial_clock(counter);
        true
    }

    /// Returns and clears the M-cycles the CPU must idle (while ticking
    /// the bus) because of a general-purpose or HBlank HDMA transfer.
    pub fn take_stall(&mut self) -> u32 {
        core::mem::take(&mut self.stall)
    }

    // ---- Timing ----

    /// Advances all devices by `mcycles` CPU M-cycles.
    pub fn tick(&mut self, mcycles: u32) {
        for _ in 0..mcycles {
            self.tick_mcycle();
        }
    }

    fn tick_mcycle(&mut self) {
        self.mcycles += 1;
        let cgb = self.model.is_cgb();
        if cgb {
            self.halt_sampled_if = self.interrupt_flag;
        }
        let before = self.div_apu_bit();
        let counter = self.timer.counter();
        if self.timer.tick_mcycle() {
            self.request_interrupt(interrupt::TIMER);
        }
        self.div_apu_edge(before);
        self.serial_clock(counter);
        self.step_oam_dma();
        let dots = if self.double_speed { 2 } else { 4 };
        // The PPU runs in two halves so the DMG mid-cycle IF is exact.
        self.ppu.tick(dots / 2);
        let ppu_irq = self.ppu.take_interrupts();
        self.request_interrupt(ppu_irq);
        if !cgb {
            self.halt_sampled_if = self.interrupt_flag;
        }
        self.ppu.tick(dots - dots / 2);
        self.apu.tick(dots);
        let ppu_irq = self.ppu.take_interrupts();
        self.request_interrupt(ppu_irq);
        if self.ppu.take_hblank() && self.hdma.hblank_active {
            self.hdma_block();
        }
        self.cartridge.tick(dots);
    }

    /// The DIV bit whose falling edge clocks the APU frame sequencer:
    /// DIV bit 4 (counter bit 12), bit 5 in double speed.
    fn div_apu_bit(&self) -> bool {
        let bit = if self.double_speed { 13 } else { 12 };
        self.timer.counter() & (1 << bit) != 0
    }

    /// Sends the APU a DIV event if the DIV-APU bit fell since `before`.
    fn div_apu_edge(&mut self, before: bool) {
        if before && !self.div_apu_bit() {
            self.apu.div_event();
        }
    }

    /// Clocks the serial port from the counter value `before` the last
    /// change to the current one.
    fn serial_clock(&mut self, before: u16) {
        if self.serial.clock(before, self.timer.counter()) {
            self.request_interrupt(interrupt::SERIAL);
        }
    }

    // ---- Memory map ----

    fn wram_index(&self, addr: u16) -> usize {
        let offset = usize::from(addr & 0x0FFF);
        if addr & 0x1000 == 0 {
            offset
        } else {
            let bank = if self.cgb_mode {
                usize::from(self.wram_bank.max(1))
            } else {
                1
            };
            bank * 0x1000 + offset
        }
    }

    /// Reads without side effects (debuggers, DMA sources). The same as
    /// [`GbBus::read`]: no register here changes on read.
    pub fn peek(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF | 0xA000..=0xBFFF => self.cartridge.read(addr),
            0x8000..=0x9FFF => self.ppu.cpu_read_vram(addr),
            0xC000..=0xFDFF => self.wram[self.wram_index(addr)],
            0xFE00..=0xFE9F => {
                if self.dma.blocking {
                    0xFF
                } else {
                    self.ppu.cpu_read_oam(addr)
                }
            }
            0xFEA0..=0xFEFF => 0x00,
            0xFF80..=0xFFFE => self.hram[usize::from(addr - 0xFF80)],
            0xFFFF => self.interrupt_enable,
            _ => self.read_io(addr),
        }
    }

    /// CPU read.
    pub fn read(&mut self, addr: u16) -> u8 {
        self.peek(addr)
    }

    /// CPU write.
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x7FFF | 0xA000..=0xBFFF => self.cartridge.write(addr, value),
            0x8000..=0x9FFF => self.ppu.cpu_write_vram(addr, value),
            0xC000..=0xFDFF => {
                let i = self.wram_index(addr);
                self.wram[i] = value;
            }
            0xFE00..=0xFE9F => {
                if !self.dma.blocking {
                    self.ppu.cpu_write_oam(addr, value);
                }
            }
            0xFEA0..=0xFEFF => {}
            0xFF80..=0xFFFE => self.hram[usize::from(addr - 0xFF80)] = value,
            0xFFFF => self.interrupt_enable = value,
            _ => self.write_io(addr, value),
        }
    }

    fn read_io(&self, addr: u16) -> u8 {
        match addr {
            0xFF00 => self.joypad.read(),
            0xFF01 | 0xFF02 => self.serial.read(addr),
            0xFF04..=0xFF07 => self.timer.read(addr),
            0xFF0F => 0xE0 | self.interrupt_flag,
            0xFF10..=0xFF3F | 0xFF76 | 0xFF77 => self.apu.read(addr),
            0xFF46 => self.dma.reg,
            0xFF40..=0xFF4B => self.ppu.read_register(addr),
            0xFF4F | 0xFF68..=0xFF6C if self.cgb_mode => self.ppu.read_register(addr),
            0xFF4D if self.cgb_mode => {
                0x7E | if self.double_speed { 0x80 } else { 0 } | u8::from(self.key1_prepare)
            }
            0xFF55 if self.cgb_mode => self.hdma_status(),
            0xFF70 if self.cgb_mode => 0xF8 | self.wram_bank,
            // A CGB in DMG compatibility mode keeps VBK reading bank 0
            // and the palette index registers working.
            0xFF4F if self.model.is_cgb() => 0xFE,
            0xFF68 | 0xFF6A if self.model.is_cgb() => self.ppu.compat_palette_index(addr),
            0xFF72 | 0xFF73 if self.model.is_cgb() => self.undocumented[usize::from(addr - 0xFF72)],
            0xFF74 if self.cgb_mode => self.undocumented[2],
            0xFF75 if self.model.is_cgb() => 0x8F | self.undocumented[3],
            _ => 0xFF,
        }
    }

    fn write_io(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF00 => {
                if self.joypad.write(value) {
                    self.request_interrupt(interrupt::JOYPAD);
                }
            }
            0xFF01 | 0xFF02 => self.serial.write(addr, value),
            0xFF04..=0xFF07 => {
                let before = self.div_apu_bit();
                let counter = self.timer.counter();
                self.timer.write(addr, value);
                self.div_apu_edge(before);
                self.serial_clock(counter);
            }
            0xFF0F => self.set_interrupt_flag(value),
            0xFF10..=0xFF3F => self.apu.write(addr, value),
            0xFF46 => self.start_oam_dma(value),
            0xFF40..=0xFF4B => self.write_ppu(addr, value),
            0xFF4F | 0xFF68..=0xFF6C if self.cgb_mode => self.write_ppu(addr, value),
            0xFF4D if self.cgb_mode => self.key1_prepare = value & 0x01 != 0,
            0xFF51 if self.cgb_mode => {
                self.hdma.source = (self.hdma.source & 0x00FF) | u16::from(value) << 8;
            }
            0xFF52 if self.cgb_mode => {
                self.hdma.source = (self.hdma.source & 0xFF00) | u16::from(value & 0xF0);
            }
            0xFF53 if self.cgb_mode => {
                self.hdma.dest = (self.hdma.dest & 0x00FF) | u16::from(value & 0x1F) << 8;
            }
            0xFF54 if self.cgb_mode => {
                self.hdma.dest = (self.hdma.dest & 0x1F00) | u16::from(value & 0xF0);
            }
            0xFF55 if self.cgb_mode => self.start_hdma(value),
            0xFF70 if self.cgb_mode => self.wram_bank = value & 0x07,
            0xFF68 | 0xFF6A if self.model.is_cgb() => {
                self.ppu.set_compat_palette_index(addr, value);
            }
            0xFF72 | 0xFF73 if self.model.is_cgb() => {
                self.undocumented[usize::from(addr - 0xFF72)] = value;
            }
            0xFF74 if self.cgb_mode => self.undocumented[2] = value,
            0xFF75 if self.model.is_cgb() => self.undocumented[3] = value & 0x70,
            _ => {}
        }
    }

    fn write_ppu(&mut self, addr: u16, value: u8) {
        self.ppu.write_register(addr, value);
        let irq = self.ppu.take_interrupts();
        self.request_interrupt(irq);
    }

    // ---- OAM DMA ----

    fn start_oam_dma(&mut self, value: u8) {
        let mut source = u16::from(value) << 8;
        // `$E000-$FFFF` sources read the WRAM echo.
        if source >= 0xE000 {
            source -= 0x2000;
        }
        self.dma = OamDma {
            reg: value,
            source,
            index: 0,
            active: true,
            delay: 1,
            // A restart keeps OAM blocked through its start-up cycle.
            blocking: self.dma.blocking,
        };
    }

    /// OAM DMA in progress (OAM reads `$FF` to the CPU while bytes
    /// move).
    pub fn oam_dma_active(&self) -> bool {
        self.dma.active
    }

    fn step_oam_dma(&mut self) {
        if !self.dma.active {
            return;
        }
        if self.dma.delay > 0 {
            self.dma.delay -= 1;
            return;
        }
        // OAM stays blocked for the CPU access of the last transfer
        // cycle and is released one M-cycle later (Mooneye
        // `oam_dma_timing`).
        if usize::from(self.dma.index) == OAM_SIZE {
            self.dma.active = false;
            self.dma.blocking = false;
            return;
        }
        self.dma.blocking = true;
        let i = self.dma.index;
        let value = self.dma_source_read(self.dma.source + u16::from(i));
        self.ppu.write_oam(u16::from(i), value);
        self.dma.index += 1;
    }

    /// What a DMA unit reads at `addr`: ROM, VRAM, cartridge RAM or WRAM;
    /// `$FF` elsewhere.
    fn dma_source_read(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF | 0xA000..=0xBFFF => self.cartridge.read(addr),
            0x8000..=0x9FFF => self.ppu.read_vram(addr),
            0xC000..=0xDFFF => self.wram[self.wram_index(addr)],
            _ => 0xFF,
        }
    }

    // ---- CGB HDMA ----

    fn hdma_status(&self) -> u8 {
        if self.hdma.remaining == 0 {
            0xFF
        } else {
            let left = self.hdma.remaining - 1;
            if self.hdma.hblank_active {
                left
            } else {
                0x80 | left
            }
        }
    }

    fn start_hdma(&mut self, value: u8) {
        if self.hdma.hblank_active && value & 0x80 == 0 {
            // Cancel: the remaining length stays readable with bit 7 set.
            self.hdma.hblank_active = false;
            return;
        }
        self.hdma.remaining = (value & 0x7F) + 1;
        if value & 0x80 != 0 {
            self.hdma.hblank_active = true;
            if !self.ppu.lcd_on() {
                self.hdma_block();
            }
        } else {
            while self.hdma.remaining > 0 {
                self.hdma_block();
            }
        }
    }

    /// Copies one 16-byte block and charges its CPU stall.
    fn hdma_block(&mut self) {
        for _ in 0..16 {
            let value = self.dma_source_read(self.hdma.source);
            self.ppu.write_vram(0x8000 | self.hdma.dest, value);
            self.hdma.source = self.hdma.source.wrapping_add(1);
            self.hdma.dest = (self.hdma.dest + 1) & 0x1FFF;
        }
        let per_block = if self.double_speed {
            2 * HDMA_BLOCK_MCYCLES
        } else {
            HDMA_BLOCK_MCYCLES
        };
        self.stall += per_block;
        self.hdma.remaining -= 1;
        if self.hdma.remaining == 0 {
            self.hdma.hblank_active = false;
        }
    }
}

/// The whole bus: every device, memory and DMA state, including the
/// model (so a state restores CGB or DMG mode as saved).
impl Snapshot for GbBus {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(match self.model {
            Model::Dmg => 0,
            Model::Cgb => 1,
            Model::Dmg0 => 2,
            Model::Mgb => 3,
            Model::Sgb => 4,
            Model::Sgb2 => 5,
            Model::Cgb0 => 6,
            Model::Agb => 7,
        });
        w.write_bool(self.cgb_mode);
        self.cartridge.save(w);
        self.ppu.save(w);
        self.timer.save(w);
        self.joypad.save(w);
        self.serial.save(w);
        self.apu.save(w);
        w.write_bytes(&self.wram);
        w.write_array(&self.hram);
        w.write_u8(self.interrupt_flag);
        w.write_u8(self.interrupt_enable);
        w.write_u8(self.wram_bank);
        w.write_bool(self.key1_prepare);
        w.write_bool(self.double_speed);
        let dma = &self.dma;
        w.write_u8(dma.reg);
        w.write_u16(dma.source);
        w.write_u8(dma.index);
        w.write_bool(dma.active);
        w.write_u8(dma.delay);
        w.write_bool(dma.blocking);
        let hdma = &self.hdma;
        w.write_u16(hdma.source);
        w.write_u16(hdma.dest);
        w.write_u8(hdma.remaining);
        w.write_bool(hdma.hblank_active);
        w.write_u32(self.stall);
        w.write_u64(self.mcycles);
        w.write_u8(self.halt_sampled_if);
        w.write_array(&self.undocumented);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.load_version(r, STATE_VERSION)
    }
}

impl GbBus {
    /// [`Snapshot::load`] for a state of layout `version`: version 1
    /// lacks `$FF72-$FF75`, which then read as after boot.
    pub(crate) fn load_version(
        &mut self,
        r: &mut StateReader<'_>,
        version: u16,
    ) -> Result<(), StateError> {
        self.model = match r.read_u8()? {
            0 => Model::Dmg,
            1 => Model::Cgb,
            2 => Model::Dmg0,
            3 => Model::Mgb,
            4 => Model::Sgb,
            5 => Model::Sgb2,
            6 => Model::Cgb0,
            7 => Model::Agb,
            _ => return Err(StateError::Invalid("model")),
        };
        self.cgb_mode = r.read_bool()?;
        self.cartridge.load(r)?;
        self.ppu.load(r)?;
        self.ppu.set_compat(self.model.is_cgb() && !self.cgb_mode);
        self.timer.load(r)?;
        self.joypad.load(r)?;
        self.serial.load(r)?;
        self.apu.load(r)?;
        r.read_bytes_into(&mut self.wram)?;
        r.read_array_into(&mut self.hram)?;
        self.interrupt_flag = r.read_u8()? & interrupt::ALL;
        self.interrupt_enable = r.read_u8()?;
        self.wram_bank = r.read_u8()? & 0x07;
        self.key1_prepare = r.read_bool()?;
        self.double_speed = r.read_bool()?;
        self.dma = OamDma {
            reg: r.read_u8()?,
            source: r.read_u16()?,
            index: r.read_u8()?,
            active: r.read_bool()?,
            delay: r.read_u8()?,
            blocking: r.read_bool()?,
        };
        self.hdma = Hdma {
            source: r.read_u16()?,
            dest: r.read_u16()?,
            remaining: r.read_u8()?,
            hblank_active: r.read_bool()?,
        };
        self.stall = r.read_u32()?;
        self.mcycles = r.read_u64()?;
        self.halt_sampled_if = r.read_u8()? & interrupt::ALL;
        self.undocumented = if version >= 2 {
            r.read_array()?
        } else {
            [0; 4]
        };
        self.undocumented[3] &= 0x70;
        let cgb = self.model.is_cgb();
        ensure(
            (cgb || !self.cgb_mode)
                && self.ppu.is_cgb() == self.cgb_mode
                && (self.apu.model() == gb_apu::Model::Cgb) == cgb,
            "model flags disagree",
        )?;
        ensure(
            usize::from(self.dma.index) <= OAM_SIZE
                && self.dma.source & 0xFF == 0
                && self.dma.source <= 0xDF00,
            "OAM DMA out of range",
        )?;
        ensure(
            self.hdma.dest <= 0x1FFF
                && self.hdma.remaining <= 0x80
                && (self.hdma.remaining > 0 || !self.hdma.hblank_active),
            "HDMA out of range",
        )
    }
}
