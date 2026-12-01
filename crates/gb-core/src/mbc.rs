//! Memory bank controllers.
//!
//! An [`Mbc`] holds only a controller's registers; the ROM and RAM it
//! banks live in [`CartMemory`], which the [`Cartridge`] passes in on
//! every access (the same split as `nes-core`'s mappers). Bank numbers
//! wrap at the ROM / RAM size, as boards leave the extra bank lines
//! unconnected. To add a controller, add a type here and one arm to
//! [`create`].
//!
//! Reference: Pan Docs, "MBCs", "MBC1", "MBC2", "MBC3", "MBC5".
//!
//! [`Cartridge`]: crate::Cartridge

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::fmt;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use crate::cartridge::{Header, MbcKind, RAM_BANK_SIZE, ROM_BANK_SIZE};

/// Base clock in Hz: the MBC3 RTC counts one second per this many
/// [`Mbc::tick`] cycles.
pub const CLOCK_HZ: u32 = 4_194_304;

/// The Nintendo logo at `$0104`; MBC1 multicarts repeat it in every game.
pub const NINTENDO_LOGO: [u8; 48] = [
    0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B, 0x03, 0x73, 0x00, 0x83, 0x00, 0x0C, 0x00, 0x0D,
    0x00, 0x08, 0x11, 0x1F, 0x88, 0x89, 0x00, 0x0E, 0xDC, 0xCC, 0x6E, 0xE6, 0xDD, 0xDD, 0xD9, 0x99,
    0xBB, 0xBB, 0x67, 0x63, 0x6E, 0x0E, 0xEC, 0xCC, 0xDD, 0xDC, 0x99, 0x9F, 0xBB, 0xB9, 0x33, 0x3E,
];

/// ROM and external RAM on the cartridge.
#[derive(Debug, Clone, Default)]
pub struct CartMemory {
    pub rom: Vec<u8>,
    /// External RAM (MBC2: 512 cells, one per byte); empty without RAM.
    pub ram: Vec<u8>,
}

impl CartMemory {
    /// Byte `addr & $3FFF` of 16 KiB ROM bank `bank`, wrapping at the ROM
    /// size. `$FF` without ROM.
    pub fn rom_read(&self, bank: usize, addr: u16) -> u8 {
        if self.rom.is_empty() {
            return 0xFF;
        }
        let offset = bank * ROM_BANK_SIZE + usize::from(addr) % ROM_BANK_SIZE;
        self.rom[offset % self.rom.len()]
    }

    /// Index of byte `addr & $1FFF` of 8 KiB RAM bank `bank`, wrapping at
    /// the RAM size (smaller RAMs mirror). `None` without RAM.
    pub fn ram_index(&self, bank: usize, addr: u16) -> Option<usize> {
        if self.ram.is_empty() {
            return None;
        }
        let offset = bank * RAM_BANK_SIZE + usize::from(addr) % RAM_BANK_SIZE;
        Some(offset % self.ram.len())
    }

    fn ram_read(&self, bank: usize, addr: u16) -> u8 {
        self.ram_index(bank, addr).map_or(0xFF, |i| self.ram[i])
    }

    fn ram_write(&mut self, bank: usize, addr: u16, value: u8) {
        if let Some(i) = self.ram_index(bank, addr) {
            self.ram[i] = value;
        }
    }
}

/// Builds the controller for `header`. Every [`MbcKind`] is supported, so
/// this cannot fail once the header parsed.
pub fn create(header: &Header, mem: &CartMemory) -> Box<dyn Mbc> {
    match header.cart_type.mbc {
        MbcKind::RomOnly => Box::new(RomOnly),
        MbcKind::Mbc1 => Box::new(Mbc1::new(is_mbc1_multicart(&mem.rom))),
        MbcKind::Mbc2 => Box::new(Mbc2::new()),
        MbcKind::Mbc3 => Box::new(Mbc3::new()),
        MbcKind::Mbc5 => Box::new(Mbc5::new(header.cart_type.rumble)),
    }
}

/// MBC1M detection: a 1 MiB image whose second game (bank `$10`) starts
/// with its own Nintendo logo.
pub fn is_mbc1_multicart(rom: &[u8]) -> bool {
    rom.len() == 0x10_0000 && rom[0x4_0104..0x4_0134] == NINTENDO_LOGO
}

/// A memory bank controller. [`Snapshot`] saves its registers (and the
/// RTC); board wiring that follows from the ROM header is not saved.
pub trait Mbc: fmt::Debug + MbcClone + Snapshot {
    /// CPU read in `$0000-$7FFF`.
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8;

    /// CPU write in `$0000-$7FFF`: controller registers.
    fn write_register(&mut self, addr: u16, value: u8);

    /// CPU read in `$A000-$BFFF`: RAM or RTC; `$FF` when disabled.
    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8;

    /// CPU write in `$A000-$BFFF`.
    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8);

    /// Advances board clocks by `cycles` base-clock T-cycles
    /// ([`CLOCK_HZ`]). Default: nothing.
    fn tick(&mut self, cycles: u32) {
        let _ = cycles;
    }

    /// Rumble motor output. Default: off.
    fn rumble(&self) -> bool {
        false
    }

    /// Current ROM bank mapped at `$4000-$7FFF` (before wrapping), for
    /// debuggers and tests.
    fn rom_bank(&self) -> usize;

    /// RTC state for saving, on boards with a clock.
    fn rtc(&self) -> Option<Rtc> {
        None
    }

    /// Restores the RTC state (ignored on boards without a clock).
    fn set_rtc(&mut self, rtc: Rtc) {
        let _ = rtc;
    }

    /// Latched RTC registers (what the CPU reads), on boards with a
    /// clock.
    fn rtc_latched(&self) -> Option<Rtc> {
        None
    }

    /// Restores the live and latched RTC registers from a battery save
    /// and restarts the current second (ignored without a clock).
    fn set_rtc_registers(&mut self, live: Rtc, latched: Rtc) {
        let _ = (live, latched);
    }

    /// Base-clock cycles into the current RTC second. Default: 0.
    fn rtc_phase(&self) -> u32 {
        0
    }

    /// Restores the sub-second phase (ignored without a clock).
    fn set_rtc_phase(&mut self, cycles: u32) {
        let _ = cycles;
    }
}

/// Size of the RTC footer appended to a `.sav` (64-bit timestamp).
pub const RTC_FOOTER_SIZE: usize = 48;
/// Size of the older footer variant with a 32-bit timestamp.
pub const RTC_FOOTER_SIZE_32: usize = 44;

/// Encodes the VBA-M / BGB / mGBA / SameBoy RTC footer: little-endian
/// `u32` S, M, H, DL, DH of the live clock, the same five for the
/// latched clock, then the host time as a `u64` in seconds since the
/// epoch. DH is the `$0C` register: bit 0 day bit 8, bit 6 halt,
/// bit 7 day carry.
pub fn encode_rtc_footer(live: &Rtc, latched: &Rtc, now_unix: u64) -> [u8; RTC_FOOTER_SIZE] {
    let mut out = [0; RTC_FOOTER_SIZE];
    let regs = (0x08..=0x0C)
        .map(|r| live.register(r))
        .chain((0x08..=0x0C).map(|r| latched.register(r)));
    for (chunk, value) in out.as_chunks_mut::<4>().0.iter_mut().zip(regs) {
        chunk.copy_from_slice(&u32::from(value).to_le_bytes());
    }
    out[40..].copy_from_slice(&now_unix.to_le_bytes());
    out
}

/// Decodes a 48-byte (`u64` timestamp) or 44-byte (`u32` timestamp)
/// RTC footer into (live, latched, saved time). Register values are
/// masked like CPU writes. `None` for any other length.
pub fn decode_rtc_footer(footer: &[u8]) -> Option<(Rtc, Rtc, u64)> {
    let word = |i: usize| {
        let b = &footer[4 * i..4 * i + 4];
        u32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    let saved = match footer.len() {
        RTC_FOOTER_SIZE => {
            let b = &footer[40..48];
            u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
        }
        RTC_FOOTER_SIZE_32 => u64::from(word(10)),
        _ => return None,
    };
    let clock = |first: usize| {
        let mut rtc = Rtc::default();
        for (i, reg) in (0x08..=0x0C).enumerate() {
            // Values are bytes stored in 32-bit slots; keep the low byte.
            rtc.set_register(reg, word(first + i) as u8);
        }
        rtc
    };
    Some((clock(0), clock(5), saved))
}

/// Lets `Box<dyn Mbc>` be cloned; implemented for every `Clone` MBC.
pub trait MbcClone {
    fn clone_box(&self) -> Box<dyn Mbc>;
}

impl<T: Mbc + Clone + 'static> MbcClone for T {
    fn clone_box(&self) -> Box<dyn Mbc> {
        Box::new(self.clone())
    }
}

impl Clone for Box<dyn Mbc> {
    fn clone(&self) -> Self {
        self.clone_box()
    }
}

/// RAM enable as MBC1/2/3 decode it: low nibble `$A`.
fn ram_enable_value(value: u8) -> bool {
    value & 0x0F == 0x0A
}

/// 32 KiB ROM without a controller, optionally with up to 8 KiB RAM
/// (types `$08`/`$09`), always enabled.
#[derive(Debug, Clone)]
pub struct RomOnly;

impl Mbc for RomOnly {
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.rom_read(usize::from(addr >> 14), addr)
    }

    fn write_register(&mut self, _addr: u16, _value: u8) {}

    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.ram_read(0, addr)
    }

    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        mem.ram_write(0, addr, value);
    }

    fn rom_bank(&self) -> usize {
        1
    }
}

/// MBC1: up to 2 MiB ROM and 32 KiB RAM.
#[derive(Debug, Clone)]
pub struct Mbc1 {
    ram_enabled: bool,
    /// BANK1, 5 bits, never 0.
    bank1: u8,
    /// BANK2, 2 bits: RAM bank or ROM bank bits 5-6.
    bank2: u8,
    /// Mode 1: BANK2 also applies to `$0000-$3FFF` and RAM.
    mode: bool,
    /// MBC1M wiring: BANK1 uses 4 bits and BANK2 starts at bit 4.
    multicart: bool,
}

impl Mbc1 {
    pub fn new(multicart: bool) -> Self {
        Mbc1 {
            ram_enabled: false,
            bank1: 1,
            bank2: 0,
            mode: false,
            multicart,
        }
    }

    pub fn is_multicart(&self) -> bool {
        self.multicart
    }

    fn high_bits(&self) -> usize {
        let shift = if self.multicart { 4 } else { 5 };
        usize::from(self.bank2) << shift
    }

    fn low_bits(&self) -> usize {
        let mask = if self.multicart { 0x0F } else { 0x1F };
        usize::from(self.bank1 & mask)
    }
}

impl Mbc for Mbc1 {
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8 {
        if addr < 0x4000 {
            let bank = if self.mode { self.high_bits() } else { 0 };
            mem.rom_read(bank, addr)
        } else {
            mem.rom_read(self.rom_bank(), addr)
        }
    }

    fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x1FFF => self.ram_enabled = ram_enable_value(value),
            0x2000..=0x3FFF => {
                // The zero check sees all 5 bits, so on small ROMs `$20`
                // style values can still select bank 0 after wrapping.
                self.bank1 = (value & 0x1F).max(1);
            }
            0x4000..=0x5FFF => self.bank2 = value & 0x03,
            _ => self.mode = value & 0x01 != 0,
        }
    }

    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8 {
        if !self.ram_enabled {
            return 0xFF;
        }
        let bank = if self.mode { self.bank2 } else { 0 };
        mem.ram_read(usize::from(bank), addr)
    }

    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if self.ram_enabled {
            let bank = if self.mode { self.bank2 } else { 0 };
            mem.ram_write(usize::from(bank), addr, value);
        }
    }

    fn rom_bank(&self) -> usize {
        self.high_bits() | self.low_bits()
    }
}

/// MBC2: up to 256 KiB ROM and 512x4 bits of built-in RAM.
#[derive(Debug, Clone)]
pub struct Mbc2 {
    ram_enabled: bool,
    rom_bank: u8,
}

impl Mbc2 {
    pub fn new() -> Self {
        Mbc2 {
            ram_enabled: false,
            rom_bank: 1,
        }
    }
}

impl Default for Mbc2 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mbc for Mbc2 {
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8 {
        let bank = if addr < 0x4000 { 0 } else { self.rom_bank };
        mem.rom_read(usize::from(bank), addr)
    }

    fn write_register(&mut self, addr: u16, value: u8) {
        // Only `$0000-$3FFF` decodes; address bit 8 picks the register.
        if addr >= 0x4000 {
            return;
        }
        if addr & 0x0100 == 0 {
            self.ram_enabled = ram_enable_value(value);
        } else {
            self.rom_bank = (value & 0x0F).max(1);
        }
    }

    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8 {
        if !self.ram_enabled || mem.ram.is_empty() {
            return 0xFF;
        }
        // 512 cells mirrored through `$A000-$BFFF`; the upper nibble is
        // not connected and reads 1.
        0xF0 | mem.ram[usize::from(addr & 0x01FF) % mem.ram.len()]
    }

    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if self.ram_enabled && !mem.ram.is_empty() {
            let len = mem.ram.len();
            mem.ram[usize::from(addr & 0x01FF) % len] = value & 0x0F;
        }
    }

    fn rom_bank(&self) -> usize {
        usize::from(self.rom_bank)
    }
}

/// MBC3 real-time clock registers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rtc {
    /// 0-59 (6 bits stored; out-of-range values count up to 63 and wrap
    /// to 0 without a carry).
    pub seconds: u8,
    pub minutes: u8,
    /// 0-23 (5 bits stored).
    pub hours: u8,
    /// Day counter, 9 bits.
    pub days: u16,
    /// DH bit 6: clock stopped.
    pub halt: bool,
    /// DH bit 7: day counter overflowed (sticky until written).
    pub carry: bool,
}

impl Rtc {
    /// Register `$08-$0C` as the CPU reads it (unused bits read 0).
    pub fn register(&self, reg: u8) -> u8 {
        match reg {
            0x08 => self.seconds & 0x3F,
            0x09 => self.minutes & 0x3F,
            0x0A => self.hours & 0x1F,
            0x0B => self.days as u8,
            _ => {
                ((self.days >> 8) as u8 & 0x01)
                    | if self.halt { 0x40 } else { 0 }
                    | if self.carry { 0x80 } else { 0 }
            }
        }
    }

    fn set_register(&mut self, reg: u8, value: u8) {
        match reg {
            0x08 => self.seconds = value & 0x3F,
            0x09 => self.minutes = value & 0x3F,
            0x0A => self.hours = value & 0x1F,
            0x0B => self.days = (self.days & 0x100) | u16::from(value),
            _ => {
                self.days = (self.days & 0xFF) | (u16::from(value & 0x01) << 8);
                self.halt = value & 0x40 != 0;
                self.carry = value & 0x80 != 0;
            }
        }
    }

    /// Counts one second, carrying into minutes, hours and days.
    pub fn advance_second(&mut self) {
        self.seconds = (self.seconds + 1) & 0x3F;
        if self.seconds != 60 {
            return;
        }
        self.seconds = 0;
        self.minutes = (self.minutes + 1) & 0x3F;
        if self.minutes != 60 {
            return;
        }
        self.minutes = 0;
        self.hours = (self.hours + 1) & 0x1F;
        if self.hours != 24 {
            return;
        }
        self.hours = 0;
        self.days += 1;
        if self.days > 0x1FF {
            self.days = 0;
            self.carry = true;
        }
    }

    /// Counts `n` seconds at once (for host time that passed while the
    /// emulator was off), with the same carries as `n` calls of
    /// [`Rtc::advance_second`]. Any `n` is fine: the day counter wraps
    /// at 512 and sets the carry flag, as on hardware.
    pub fn advance_seconds(&mut self, mut n: u64) {
        // Out-of-range counters count up to their bit limit and wrap
        // without a carry: step one second at a time until all are in
        // range (at most 8 hours of steps).
        while n > 0 && (self.seconds >= 60 || self.minutes >= 60 || self.hours >= 24) {
            self.advance_second();
            n -= 1;
        }
        if n == 0 {
            return;
        }
        let day = 24 * 60 * 60;
        let mut days = n / day;
        let mut time = u64::from(self.hours) * 3600
            + u64::from(self.minutes) * 60
            + u64::from(self.seconds)
            + n % day;
        if time >= day {
            time -= day;
            days += 1;
        }
        let days = u64::from(self.days) + days;
        if days > 0x1FF {
            self.carry = true;
        }
        self.days = (days & 0x1FF) as u16;
        self.hours = (time / 3600) as u8;
        self.minutes = (time / 60 % 60) as u8;
        self.seconds = (time % 60) as u8;
    }
}

/// MBC3: up to 2 MiB ROM, 32 KiB RAM (64 KiB on MBC30) and an optional
/// real-time clock. The clock runs from [`Mbc::tick`], not a host clock.
#[derive(Debug, Clone)]
pub struct Mbc3 {
    ram_enabled: bool,
    rom_bank: u8,
    /// `$00-$07` RAM bank, `$08-$0C` RTC register.
    select: u8,
    rtc: Rtc,
    latched: Rtc,
    /// Last value written to `$6000-$7FFF`; `$00` then `$01` latches.
    latch_write: u8,
    /// Base-clock cycles into the current second.
    subsecond: u32,
}

impl Mbc3 {
    pub fn new() -> Self {
        Mbc3 {
            ram_enabled: false,
            rom_bank: 1,
            select: 0,
            rtc: Rtc::default(),
            latched: Rtc::default(),
            latch_write: 0xFF,
            subsecond: 0,
        }
    }

    /// The latched clock (what the CPU reads).
    pub fn latched(&self) -> Rtc {
        self.latched
    }
}

impl Default for Mbc3 {
    fn default() -> Self {
        Self::new()
    }
}

impl Mbc for Mbc3 {
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8 {
        let bank = if addr < 0x4000 { 0 } else { self.rom_bank };
        mem.rom_read(usize::from(bank), addr)
    }

    fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x1FFF => self.ram_enabled = ram_enable_value(value),
            0x2000..=0x3FFF => self.rom_bank = (value & 0x7F).max(1),
            0x4000..=0x5FFF => self.select = value & 0x0F,
            _ => {
                if self.latch_write == 0x00 && value == 0x01 {
                    self.latched = self.rtc;
                }
                self.latch_write = value;
            }
        }
    }

    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8 {
        if !self.ram_enabled {
            return 0xFF;
        }
        match self.select {
            0x00..=0x07 => mem.ram_read(usize::from(self.select), addr),
            0x08..=0x0C => self.latched.register(self.select),
            _ => 0xFF,
        }
    }

    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if !self.ram_enabled {
            return;
        }
        match self.select {
            0x00..=0x07 => mem.ram_write(usize::from(self.select), addr, value),
            0x08..=0x0C => {
                if self.select == 0x08 {
                    self.subsecond = 0;
                }
                self.rtc.set_register(self.select, value);
                self.latched.set_register(self.select, value);
            }
            _ => {}
        }
    }

    fn tick(&mut self, cycles: u32) {
        if self.rtc.halt {
            return;
        }
        self.subsecond += cycles;
        while self.subsecond >= CLOCK_HZ {
            self.subsecond -= CLOCK_HZ;
            self.rtc.advance_second();
        }
    }

    fn rom_bank(&self) -> usize {
        usize::from(self.rom_bank)
    }

    fn rtc(&self) -> Option<Rtc> {
        Some(self.rtc)
    }

    fn set_rtc(&mut self, rtc: Rtc) {
        self.rtc = rtc;
    }

    fn rtc_latched(&self) -> Option<Rtc> {
        Some(self.latched)
    }

    fn set_rtc_registers(&mut self, live: Rtc, latched: Rtc) {
        self.rtc = live;
        self.latched = latched;
        self.subsecond = 0;
    }

    fn rtc_phase(&self) -> u32 {
        self.subsecond
    }

    fn set_rtc_phase(&mut self, cycles: u32) {
        self.subsecond = cycles % CLOCK_HZ;
    }
}

/// MBC5: up to 8 MiB ROM (9-bit bank, bank 0 selectable) and 128 KiB
/// RAM. On rumble carts RAM bank bit 3 drives the motor.
#[derive(Debug, Clone)]
pub struct Mbc5 {
    ram_enabled: bool,
    rom_bank: u16,
    ram_bank: u8,
    has_rumble: bool,
    rumble: bool,
}

impl Mbc5 {
    pub fn new(has_rumble: bool) -> Self {
        Mbc5 {
            ram_enabled: false,
            rom_bank: 1,
            ram_bank: 0,
            has_rumble,
            rumble: false,
        }
    }
}

impl Mbc for Mbc5 {
    fn read_rom(&self, mem: &CartMemory, addr: u16) -> u8 {
        let bank = if addr < 0x4000 { 0 } else { self.rom_bank };
        mem.rom_read(usize::from(bank), addr)
    }

    fn write_register(&mut self, addr: u16, value: u8) {
        match addr {
            // MBC5 compares all 8 bits.
            0x0000..=0x1FFF => self.ram_enabled = value == 0x0A,
            0x2000..=0x2FFF => self.rom_bank = (self.rom_bank & 0x100) | u16::from(value),
            0x3000..=0x3FFF => {
                self.rom_bank = (self.rom_bank & 0xFF) | (u16::from(value & 0x01) << 8);
            }
            0x4000..=0x5FFF => {
                if self.has_rumble {
                    self.rumble = value & 0x08 != 0;
                    self.ram_bank = value & 0x07;
                } else {
                    self.ram_bank = value & 0x0F;
                }
            }
            _ => {}
        }
    }

    fn read_ram(&self, mem: &CartMemory, addr: u16) -> u8 {
        if !self.ram_enabled {
            return 0xFF;
        }
        mem.ram_read(usize::from(self.ram_bank), addr)
    }

    fn write_ram(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        if self.ram_enabled {
            mem.ram_write(usize::from(self.ram_bank), addr, value);
        }
    }

    fn rumble(&self) -> bool {
        self.rumble
    }

    fn rom_bank(&self) -> usize {
        usize::from(self.rom_bank)
    }
}

// ---- Save states ----

impl Snapshot for RomOnly {
    fn save(&self, _w: &mut StateWriter) {}

    fn load(&mut self, _r: &mut StateReader<'_>) -> Result<(), StateError> {
        Ok(())
    }
}

impl Snapshot for Mbc1 {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.ram_enabled);
        w.write_u8(self.bank1);
        w.write_u8(self.bank2);
        w.write_bool(self.mode);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.ram_enabled = r.read_bool()?;
        self.bank1 = r.read_u8()?;
        self.bank2 = r.read_u8()?;
        self.mode = r.read_bool()?;
        Ok(())
    }
}

impl Snapshot for Mbc2 {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.ram_enabled);
        w.write_u8(self.rom_bank);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.ram_enabled = r.read_bool()?;
        self.rom_bank = r.read_u8()?;
        Ok(())
    }
}

impl Snapshot for Rtc {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.seconds);
        w.write_u8(self.minutes);
        w.write_u8(self.hours);
        w.write_u16(self.days);
        w.write_bool(self.halt);
        w.write_bool(self.carry);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        // Masked like register writes so the counters cannot overflow.
        self.seconds = r.read_u8()? & 0x3F;
        self.minutes = r.read_u8()? & 0x3F;
        self.hours = r.read_u8()? & 0x1F;
        self.days = r.read_u16()? & 0x1FF;
        self.halt = r.read_bool()?;
        self.carry = r.read_bool()?;
        Ok(())
    }
}

impl Snapshot for Mbc3 {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.ram_enabled);
        w.write_u8(self.rom_bank);
        w.write_u8(self.select);
        self.rtc.save(w);
        self.latched.save(w);
        w.write_u8(self.latch_write);
        w.write_u32(self.subsecond);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.ram_enabled = r.read_bool()?;
        self.rom_bank = r.read_u8()?;
        self.select = r.read_u8()?;
        self.rtc.load(r)?;
        self.latched.load(r)?;
        self.latch_write = r.read_u8()?;
        self.subsecond = r.read_u32()?;
        retro_state::ensure(self.subsecond < CLOCK_HZ, "RTC sub-second count")
    }
}

impl Snapshot for Mbc5 {
    fn save(&self, w: &mut StateWriter) {
        w.write_bool(self.ram_enabled);
        w.write_u16(self.rom_bank);
        w.write_u8(self.ram_bank);
        w.write_bool(self.rumble);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.ram_enabled = r.read_bool()?;
        self.rom_bank = r.read_u16()?;
        self.ram_bank = r.read_u8()?;
        self.rumble = r.read_bool()?;
        Ok(())
    }
}
