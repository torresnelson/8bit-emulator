//! The GBA memory map and the system I/O registers (interrupts,
//! WAITCNT, timers, DMA, keypad, HALTCNT/POSTFLG).
//!
//! Display (`0x000-0x056`) and sound (`0x060-0x0A7`) registers are kept
//! in a plain register array for now; all their traffic goes through
//! the private `display_read16`, `display_write16`, `sound_read16` and
//! `sound_write16` methods, the seam where the system slice forwards to
//! the PPU and APU. Likewise Game Pak save memory traffic
//! (`0x0E-0x0F`) goes through `save_read8` and `save_write8`, which back
//! it with plain SRAM until the `gba-save` chips are wired in. EEPROM
//! (top of `0x0D` on carts that use it) is not decoded yet: `0x0D`
//! reads the ROM mirror and ignores writes.

use alloc::vec;
use alloc::vec::Vec;

use crate::cartridge::{Cartridge, SRAM_SIZE, SaveType};
use crate::dma::{self, Dma, DmaChannel, DmaTrigger};
use crate::timer::{self, Timer, Timers};
use crate::waitstate::{self, Width};
use crate::{Error, irq, keypad};

/// BIOS ROM size.
pub const BIOS_SIZE: usize = 16 * 1024;
/// On-board work RAM (`0x02`).
pub const EWRAM_SIZE: usize = 256 * 1024;
/// On-chip work RAM (`0x03`).
pub const IWRAM_SIZE: usize = 32 * 1024;
/// I/O register space (`0x04000000-0x040003FF`).
pub const IO_SIZE: usize = 0x400;
/// Palette RAM (`0x05`).
pub const PALETTE_SIZE: usize = 1024;
/// VRAM (`0x06`).
pub const VRAM_SIZE: usize = 96 * 1024;
/// OAM (`0x07`).
pub const OAM_SIZE: usize = 1024;
/// End (exclusive) of the display register block, offset in I/O space.
pub const DISPLAY_REGS_END: u32 = 0x058;
/// Start of the sound register block, offset in I/O space.
pub const SOUND_REGS_START: u32 = 0x060;
/// End (exclusive) of the sound register block (includes the FIFOs).
pub const SOUND_REGS_END: u32 = 0x0A8;
/// BIOS read latch after boot: the opcode fetched at `0xDC+8` when the
/// BIOS jumps to the cartridge (GBATEK "BIOS Memory").
pub const DEFAULT_BIOS_LATCH: u32 = 0xE129_F000;

const KEYINPUT: u32 = 0x130;
const KEYCNT: u32 = 0x132;
const IE: u32 = 0x200;
const IF: u32 = 0x202;
const WAITCNT: u32 = 0x204;
const IME: u32 = 0x208;
const POSTFLG: u32 = 0x300;

/// What a write to HALTCNT asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HaltMode {
    /// Halt until `IE & IF != 0` ([`Bus::halt_wakeup`]).
    Halt,
    /// Stop until a keypad, Game Pak or serial interrupt.
    Stop,
}

/// Offset into the 96 KiB VRAM for `addr`: VRAM mirrors every 128 KiB,
/// and `0x18000-0x1FFFF` of each mirror repeats `0x10000-0x17FFF` (the
/// OBJ area).
pub fn vram_offset(addr: u32) -> usize {
    let off = addr & 0x1_FFFF;
    (if off >= 0x1_8000 { off - 0x8000 } else { off }) as usize
}

fn merge(old: u16, value: u16, mask: u16) -> u16 {
    (old & !mask) | (value & mask)
}

fn rd16(buf: &[u8], off: usize) -> u16 {
    match (buf.get(off), buf.get(off + 1)) {
        (Some(&lo), Some(&hi)) => u16::from_le_bytes([lo, hi]),
        _ => 0,
    }
}

fn wr16(buf: &mut [u8], off: usize, value: u16) {
    if let Some(dst) = buf.get_mut(off..off + 2) {
        dst.copy_from_slice(&value.to_le_bytes());
    }
}

/// The GBA memory map and system I/O, without the CPU, PPU and APU.
#[derive(Debug, Clone)]
pub struct Bus {
    bios: Vec<u8>,
    bios_latch: u32,
    pc: u32,
    open_bus: u32,
    ewram: Vec<u8>,
    iwram: Vec<u8>,
    palette: Vec<u8>,
    vram: Vec<u8>,
    oam: Vec<u8>,
    sram: Vec<u8>,
    cart: Cartridge,
    /// Raw halfword storage for I/O registers without dedicated state
    /// (display, sound, serial, ...).
    regs: Vec<u16>,
    ie: u16,
    if_: u16,
    ime: u16,
    waitcnt: u16,
    postflg: u8,
    halt: Option<HaltMode>,
    keys_pressed: u16,
    keycnt: u16,
    timers: Timers,
    dma: Dma,
}

impl Bus {
    /// A bus with `cart` inserted, no BIOS image, RAM cleared and SRAM
    /// erased to `0xFF`.
    pub fn new(cart: Cartridge) -> Bus {
        Bus {
            bios: Vec::new(),
            bios_latch: DEFAULT_BIOS_LATCH,
            pc: 0x0800_0000,
            open_bus: 0,
            ewram: vec![0; EWRAM_SIZE],
            iwram: vec![0; IWRAM_SIZE],
            palette: vec![0; PALETTE_SIZE],
            vram: vec![0; VRAM_SIZE],
            oam: vec![0; OAM_SIZE],
            sram: vec![0xFF; SRAM_SIZE],
            cart,
            regs: vec![0; IO_SIZE / 2],
            ie: 0,
            if_: 0,
            ime: 0,
            waitcnt: 0,
            postflg: 0,
            halt: None,
            keys_pressed: 0,
            keycnt: 0,
            timers: Timers::default(),
            dma: Dma::default(),
        }
    }

    /// Installs a 16 KiB BIOS image. Without one, BIOS reads return the
    /// read-protection latch ([`DEFAULT_BIOS_LATCH`]), which is what a
    /// cartridge reading the BIOS sees after a real boot, so a direct
    /// boot (PC at `0x08000000`) works; BIOS calls (SWI) then need HLE
    /// in the CPU slice.
    pub fn load_bios(&mut self, bios: &[u8]) -> Result<(), Error> {
        if bios.len() != BIOS_SIZE {
            return Err(Error::BadBiosSize { size: bios.len() });
        }
        self.bios = bios.to_vec();
        Ok(())
    }

    /// Whether a BIOS image is installed.
    pub fn has_bios(&self) -> bool {
        !self.bios.is_empty()
    }

    /// Tells the bus the address of the instruction being executed. BIOS
    /// reads are only allowed while it is inside the BIOS; otherwise they
    /// return the last opcode the BIOS fetched.
    pub fn set_pc(&mut self, pc: u32) {
        self.pc = pc;
    }

    /// Sets the open-bus value returned by unmapped reads (the CPU's last
    /// prefetched opcode; for Thumb code the caller duplicates the
    /// halfword as GBATEK describes).
    pub fn set_open_bus(&mut self, value: u32) {
        self.open_bus = value;
    }

    /// The inserted cartridge.
    pub fn cartridge(&self) -> &Cartridge {
        &self.cart
    }

    /// Detected save type of the cartridge.
    pub fn save_type(&self) -> SaveType {
        self.cart.save_type
    }

    /// The placeholder SRAM behind `0x0E000000` (32 KiB).
    pub fn sram(&self) -> &[u8] {
        &self.sram
    }

    /// Mutable SRAM, for loading a battery save.
    pub fn sram_mut(&mut self) -> &mut [u8] {
        &mut self.sram
    }

    /// VRAM (96 KiB), for the PPU.
    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    /// Mutable VRAM.
    pub fn vram_mut(&mut self) -> &mut [u8] {
        &mut self.vram
    }

    /// Palette RAM (1 KiB: 256 BG colors then 256 OBJ colors, BGR555).
    pub fn palette(&self) -> &[u8] {
        &self.palette
    }

    /// Mutable palette RAM.
    pub fn palette_mut(&mut self) -> &mut [u8] {
        &mut self.palette
    }

    /// OAM (1 KiB: 128 entries of 8 bytes, affine parameters
    /// interleaved).
    pub fn oam(&self) -> &[u8] {
        &self.oam
    }

    /// Mutable OAM.
    pub fn oam_mut(&mut self) -> &mut [u8] {
        &mut self.oam
    }

    /// EWRAM (256 KiB).
    pub fn ewram(&self) -> &[u8] {
        &self.ewram
    }

    /// IWRAM (32 KiB).
    pub fn iwram(&self) -> &[u8] {
        &self.iwram
    }

    /// Display registers `0x000-0x057` as halfwords (DISPCNT first).
    pub fn display_regs(&self) -> &[u16] {
        &self.regs[..(DISPLAY_REGS_END / 2) as usize]
    }

    /// Sound registers `0x060-0x0A7` as halfwords (SOUND1CNT_L first).
    pub fn sound_regs(&self) -> &[u16] {
        &self.regs[(SOUND_REGS_START / 2) as usize..(SOUND_REGS_END / 2) as usize]
    }

    /// Raw stored halfword of a plain I/O register at `offset` (from
    /// `0x04000000`), without side effects. Meaningful for registers
    /// without dedicated state (display, sound, serial).
    pub fn io_reg(&self, offset: u32) -> u16 {
        self.regs
            .get((offset as usize & (IO_SIZE - 1)) / 2)
            .copied()
            .unwrap_or(0)
    }

    /// Stores a raw halfword for a plain I/O register, without side
    /// effects; the PPU uses it to publish DISPSTAT flags and VCOUNT.
    pub fn set_io_reg(&mut self, offset: u32, value: u16) {
        if let Some(r) = self.regs.get_mut((offset as usize & (IO_SIZE - 1)) / 2) {
            *r = value;
        }
    }

    // ---- CPU accessors -------------------------------------------------

    /// Reads a byte.
    pub fn read8(&mut self, addr: u32) -> u8 {
        if matches!(addr >> 24, 0x0E | 0x0F) {
            return self.save_read8(addr);
        }
        (self.read16(addr & !1) >> ((addr & 1) * 8)) as u8
    }

    /// Reads a halfword at `addr & !1`. On the 8-bit SRAM bus the byte
    /// at `addr` is returned in both halves.
    pub fn read16(&mut self, addr: u32) -> u16 {
        if matches!(addr >> 24, 0x0E | 0x0F) {
            return u16::from(self.save_read8(addr)) * 0x0101;
        }
        let addr = addr & !1;
        match addr >> 24 {
            0x00 => (self.read_bios_word(addr) >> ((addr & 2) * 8)) as u16,
            0x02 => rd16(&self.ewram, (addr & 0x3_FFFF) as usize),
            0x03 => rd16(&self.iwram, (addr & 0x7FFF) as usize),
            0x04 if addr & 0x00FF_FFFF < IO_SIZE as u32 => self.io_read16(addr & 0x3FE),
            0x05 => rd16(&self.palette, (addr & 0x3FF) as usize),
            0x06 => rd16(&self.vram, vram_offset(addr)),
            0x07 => rd16(&self.oam, (addr & 0x3FF) as usize),
            0x08..=0x0D => self.cart.read16(addr),
            _ => (self.open_bus >> ((addr & 2) * 8)) as u16,
        }
    }

    /// Reads a word at `addr & !3` (two halfword reads, low first). On
    /// the 8-bit SRAM bus the byte at `addr` fills all four lanes.
    pub fn read32(&mut self, addr: u32) -> u32 {
        if matches!(addr >> 24, 0x0E | 0x0F) {
            return u32::from(self.save_read8(addr)) * 0x0101_0101;
        }
        let addr = addr & !3;
        let lo = self.read16(addr);
        let hi = self.read16(addr | 2);
        u32::from(lo) | (u32::from(hi) << 16)
    }

    /// Writes a byte. Palette and BG VRAM store the byte in both halves
    /// of the halfword; OBJ VRAM and OAM ignore byte writes.
    pub fn write8(&mut self, addr: u32, value: u8) {
        let dup = u16::from(value) * 0x0101;
        match addr >> 24 {
            0x02 => self.ewram[(addr & 0x3_FFFF) as usize] = value,
            0x03 => self.iwram[(addr & 0x7FFF) as usize] = value,
            0x04 if addr & 0x00FF_FFFF < IO_SIZE as u32 => {
                let shift = (addr & 1) * 8;
                self.io_write16(addr & 0x3FE, u16::from(value) << shift, 0xFF << shift);
            }
            0x05 => wr16(&mut self.palette, (addr & 0x3FE) as usize, dup),
            0x06 => {
                let off = vram_offset(addr & !1);
                let bitmap_mode = self.regs[0] & 7 >= 3;
                let bg_end = if bitmap_mode { 0x1_4000 } else { 0x1_0000 };
                if off < bg_end {
                    wr16(&mut self.vram, off, dup);
                }
            }
            0x0E | 0x0F => self.save_write8(addr, value),
            _ => {}
        }
    }

    /// Writes a halfword at `addr & !1`. On the 8-bit SRAM bus only the
    /// byte lane selected by `addr` is stored.
    pub fn write16(&mut self, addr: u32, value: u16) {
        if matches!(addr >> 24, 0x0E | 0x0F) {
            self.save_write8(addr, (value >> ((addr & 1) * 8)) as u8);
            return;
        }
        let addr = addr & !1;
        match addr >> 24 {
            0x02 => wr16(&mut self.ewram, (addr & 0x3_FFFF) as usize, value),
            0x03 => wr16(&mut self.iwram, (addr & 0x7FFF) as usize, value),
            0x04 if addr & 0x00FF_FFFF < IO_SIZE as u32 => {
                self.io_write16(addr & 0x3FE, value, 0xFFFF)
            }
            0x05 => wr16(&mut self.palette, (addr & 0x3FF) as usize, value),
            0x06 => wr16(&mut self.vram, vram_offset(addr), value),
            0x07 => wr16(&mut self.oam, (addr & 0x3FF) as usize, value),
            _ => {}
        }
    }

    /// Writes a word at `addr & !3` (two halfword writes, low first, so
    /// a 32-bit write to a DMA CNT_L sets the count before enabling).
    /// On the 8-bit SRAM bus only the byte lane selected by `addr` is
    /// stored.
    pub fn write32(&mut self, addr: u32, value: u32) {
        if matches!(addr >> 24, 0x0E | 0x0F) {
            self.save_write8(addr, (value >> ((addr & 3) * 8)) as u8);
            return;
        }
        let addr = addr & !3;
        self.write16(addr, value as u16);
        self.write16(addr | 2, (value >> 16) as u16);
    }

    /// Cycles one access of `width` at `addr` costs under the current
    /// WAITCNT (see [`waitstate::access_cycles`]).
    pub fn access_cycles(&self, addr: u32, width: Width, sequential: bool) -> u32 {
        waitstate::access_cycles(self.waitcnt, addr, width, sequential)
    }

    fn read_bios_word(&mut self, addr: u32) -> u32 {
        if addr as usize >= BIOS_SIZE {
            return self.open_bus;
        }
        if self.pc < BIOS_SIZE as u32 && !self.bios.is_empty() {
            let off = (addr & 0x3FFC) as usize;
            let b = &self.bios[off..off + 4];
            self.bios_latch = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
        }
        self.bios_latch
    }

    // ---- Seams for the save chips, PPU and APU ---------------------------

    /// Game Pak save memory read (`0x0E000000-0x0FFFFFFF`, 8-bit bus).
    /// Placeholder: plain SRAM, mirrored every 32 KiB.
    fn save_read8(&mut self, addr: u32) -> u8 {
        self.sram[addr as usize & (SRAM_SIZE - 1)]
    }

    /// Game Pak save memory write. Placeholder: plain SRAM.
    fn save_write8(&mut self, addr: u32, value: u8) {
        self.sram[addr as usize & (SRAM_SIZE - 1)] = value;
    }

    /// Display register read (`0x000-0x057`). Placeholder: the stored
    /// value.
    fn display_read16(&self, offset: u32) -> u16 {
        self.regs[(offset / 2) as usize]
    }

    /// Display register write. Placeholder: stores the masked bits.
    fn display_write16(&mut self, offset: u32, value: u16, mask: u16) {
        let r = &mut self.regs[(offset / 2) as usize];
        *r = merge(*r, value, mask);
    }

    /// Sound register read (`0x060-0x0A7`). Placeholder: the stored
    /// value.
    fn sound_read16(&self, offset: u32) -> u16 {
        self.regs[(offset / 2) as usize]
    }

    /// Sound register write, including the FIFO A/B data ports at
    /// `0x0A0-0x0A7` (DMA1/2 write their samples here). Placeholder:
    /// stores the masked bits.
    fn sound_write16(&mut self, offset: u32, value: u16, mask: u16) {
        let r = &mut self.regs[(offset / 2) as usize];
        *r = merge(*r, value, mask);
    }

    // ---- I/O registers ---------------------------------------------------

    fn io_read16(&self, offset: u32) -> u16 {
        match offset {
            0x000..DISPLAY_REGS_END => self.display_read16(offset),
            SOUND_REGS_START..SOUND_REGS_END => self.sound_read16(offset),
            0x0B0..=0x0DE => self.dma.read16(offset),
            0x100..=0x10E => self.timers.read16(offset),
            KEYINPUT => !self.keys_pressed & keypad::ALL,
            KEYCNT => self.keycnt,
            IE => self.ie,
            IF => self.if_,
            WAITCNT => self.waitcnt,
            IME => self.ime,
            POSTFLG => u16::from(self.postflg),
            _ => self.regs[(offset / 2) as usize],
        }
    }

    /// Writes the bits of `value` selected by `mask` to the halfword I/O
    /// register at `offset` (byte writes use a one-byte mask, so
    /// write-1-to-clear IF and enable latches see only that byte).
    fn io_write16(&mut self, offset: u32, value: u16, mask: u16) {
        match offset {
            0x000..DISPLAY_REGS_END => self.display_write16(offset, value, mask),
            SOUND_REGS_START..SOUND_REGS_END => self.sound_write16(offset, value, mask),
            0x0B0..=0x0DE => self.dma.write16(offset, value, mask),
            0x100..=0x10E => self.timers.write16(offset, value, mask),
            KEYINPUT => {}
            KEYCNT => {
                self.keycnt = merge(self.keycnt, value, mask) & 0xC3FF;
                self.check_keypad_irq();
            }
            IE => self.ie = merge(self.ie, value, mask) & irq::ALL,
            IF => self.if_ &= !(value & mask),
            WAITCNT => self.waitcnt = merge(self.waitcnt, value, mask) & 0x5FFF,
            IME => self.ime = merge(self.ime, value, mask) & 1,
            POSTFLG => {
                if mask & 0x00FF != 0 {
                    self.postflg = (value & 1) as u8;
                }
                if mask & 0xFF00 != 0 {
                    self.halt = Some(if value & 0x8000 != 0 {
                        HaltMode::Stop
                    } else {
                        HaltMode::Halt
                    });
                }
            }
            _ => {
                let r = &mut self.regs[(offset / 2) as usize];
                *r = merge(*r, value, mask);
            }
        }
    }

    // ---- Interrupts ----------------------------------------------------

    /// Raises the IF bits in `mask` (see [`irq`]).
    pub fn request_irq(&mut self, mask: u16) {
        self.if_ |= mask & irq::ALL;
    }

    /// IE register.
    pub fn ie(&self) -> u16 {
        self.ie
    }

    /// IF register.
    pub fn if_flags(&self) -> u16 {
        self.if_
    }

    /// Whether the CPU should take an IRQ (IME set and `IE & IF != 0`);
    /// the CPU also checks its own CPSR I bit.
    pub fn irq_pending(&self) -> bool {
        self.ime & 1 != 0 && self.halt_wakeup()
    }

    /// Whether a halted CPU wakes up: `IE & IF != 0`, regardless of IME.
    pub fn halt_wakeup(&self) -> bool {
        self.ie & self.if_ & irq::ALL != 0
    }

    /// Takes the pending HALTCNT request, if the program wrote one.
    pub fn take_halt(&mut self) -> Option<HaltMode> {
        self.halt.take()
    }

    /// WAITCNT register.
    pub fn waitcnt(&self) -> u16 {
        self.waitcnt
    }

    // ---- Keypad --------------------------------------------------------

    /// Sets the held buttons (bits of [`keypad`], 1 = pressed) and raises
    /// the keypad interrupt when KEYCNT's condition holds.
    pub fn set_keys(&mut self, pressed: u16) {
        self.keys_pressed = pressed & keypad::ALL;
        self.check_keypad_irq();
    }

    fn check_keypad_irq(&mut self) {
        if keypad::keycnt_match(self.keycnt, self.keys_pressed) {
            self.request_irq(irq::KEYPAD);
        }
    }

    // ---- Timers --------------------------------------------------------

    /// Runs the timers for `cycles` CPU cycles, raising their overflow
    /// interrupts. Returns the number of overflows per timer; feed timer
    /// 0/1 overflows to the sound FIFOs.
    pub fn step_timers(&mut self, cycles: u32) -> [u32; 4] {
        let overflows = self.timers.step(cycles);
        for (n, &count) in overflows.iter().enumerate() {
            if count > 0 && self.timers.timers[n].control & timer::IRQ != 0 {
                self.request_irq(irq::timer(n));
            }
        }
        overflows
    }

    /// Timer `n` (0-3) state.
    pub fn timer(&self, n: usize) -> Timer {
        self.timers.timers[n & 3]
    }

    // ---- DMA -----------------------------------------------------------

    /// DMA channel `n` (0-3) state.
    pub fn dma_channel(&self, n: usize) -> DmaChannel {
        self.dma.channels[n & 3]
    }

    /// Whether any DMA channel is waiting to run.
    pub fn dma_pending(&self) -> bool {
        self.dma.pending != 0
    }

    /// Reports a hardware event; channels waiting for it become pending.
    pub fn dma_trigger(&mut self, trigger: DmaTrigger) {
        self.dma.trigger(trigger);
    }

    /// Runs every pending DMA channel to completion, lowest channel
    /// (highest priority) first. Returns the cycles the transfers took
    /// (the CPU is stalled meanwhile).
    pub fn run_pending_dma(&mut self) -> u32 {
        let mut cycles = 0u32;
        while self.dma.pending != 0 {
            let n = self.dma.pending.trailing_zeros() as usize;
            self.dma.pending &= !(1 << n);
            cycles = cycles.saturating_add(self.run_dma_channel(n));
        }
        cycles
    }

    fn run_dma_channel(&mut self, n: usize) -> u32 {
        let ch = self.dma.channels[n];
        if !ch.enabled() {
            return 0;
        }
        let fifo = ch.timing() == dma::TIMING_SPECIAL && (n == 1 || n == 2);
        let word = fifo || ch.control & dma::WORD != 0;
        let (width, size) = if word {
            (Width::Word, 4u32)
        } else {
            (Width::Half, 2)
        };
        let units = if fifo { 4 } else { ch.remaining };
        let step = |ctrl: u16| match ctrl & 3 {
            1 => size.wrapping_neg(),
            2 => 0,
            _ => size,
        };
        let src_ctrl = (ch.control >> 7) & 3;
        // The Game Pak only increments (GBATEK "GBA DMA Transfers").
        let src_step = if (0x0800_0000..0x0E00_0000).contains(&ch.src) && src_ctrl != 2 {
            size
        } else {
            step(src_ctrl)
        };
        let dst_ctrl = (ch.control >> 5) & 3;
        let dst_step = if fifo { 0 } else { step(dst_ctrl) };
        let (smask, dmask) = (dma::src_mask(n), dma::dst_mask(n));

        let (mut src, mut dst) = (ch.src, ch.dst);
        let mut cycles = 2u32;
        for i in 0..units {
            let seq = i > 0;
            if word {
                let v = self.read32(src & !3);
                self.write32(dst & !3, v);
            } else {
                let v = self.read16(src & !1);
                self.write16(dst & !1, v);
            }
            cycles = cycles
                .saturating_add(self.access_cycles(src, width, seq))
                .saturating_add(self.access_cycles(dst, width, seq));
            src = src.wrapping_add(src_step) & smask;
            dst = dst.wrapping_add(dst_step) & dmask;
        }

        let ch = &mut self.dma.channels[n];
        ch.src = src;
        ch.dst = dst;
        if ch.control & dma::REPEAT != 0 && ch.timing() != dma::TIMING_IMMEDIATE {
            ch.remaining = dma::unit_count(n, ch.count);
            if dst_ctrl == 3 && !fifo {
                ch.dst = ch.dad & dmask;
            }
        } else {
            ch.control &= !dma::ENABLE;
        }
        let raise = ch.control & dma::IRQ != 0;
        if raise {
            self.request_irq(irq::dma(n));
        }
        cycles
    }
}
