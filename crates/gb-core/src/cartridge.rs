//! Cartridge header parsing and the cartridge (ROM, RAM and MBC).
//!
//! Reference: Pan Docs, "The Cartridge Header" and "MBCs".

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use crate::Error;
use crate::mbc::{self, CartMemory, Mbc};

/// First byte of the header (`$0100`, the entry point).
pub const HEADER_START: usize = 0x0100;
/// One past the last header byte (`$014F`); a ROM must be at least this
/// long.
pub const HEADER_END: usize = 0x0150;
/// Switchable ROM bank size.
pub const ROM_BANK_SIZE: usize = 0x4000;
/// Switchable external RAM bank size.
pub const RAM_BANK_SIZE: usize = 0x2000;
/// MBC2 built-in RAM: 512 half-bytes (one byte each here, upper nibble
/// unused).
pub const MBC2_RAM_SIZE: usize = 512;

/// `$0143`: what the game supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CgbSupport {
    /// Bit 7 clear: a monochrome game.
    DmgOnly,
    /// `$80` (or another value with bit 7 set): runs on both, with color on
    /// a CGB.
    CgbCompatible,
    /// `$C0`: needs a CGB.
    CgbOnly,
}

/// The memory bank controller family from the cartridge type byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MbcKind {
    RomOnly,
    Mbc1,
    Mbc2,
    Mbc3,
    Mbc5,
}

/// Decoded cartridge type byte (`$0147`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CartType {
    pub mbc: MbcKind,
    /// External RAM on the board (MBC2 always has its built-in RAM).
    pub ram: bool,
    /// RAM (and RTC) kept by a battery: worth saving.
    pub battery: bool,
    /// MBC3 real-time clock.
    pub rtc: bool,
    /// MBC5 rumble motor (driven by RAM bank bit 3).
    pub rumble: bool,
}

impl CartType {
    /// Decodes `$0147`; `None` for boards this core does not implement.
    pub fn from_byte(code: u8) -> Option<CartType> {
        let t = |mbc, ram, battery, rtc, rumble| CartType {
            mbc,
            ram,
            battery,
            rtc,
            rumble,
        };
        use MbcKind::*;
        Some(match code {
            0x00 => t(RomOnly, false, false, false, false),
            0x08 => t(RomOnly, true, false, false, false),
            0x09 => t(RomOnly, true, true, false, false),
            0x01 => t(Mbc1, false, false, false, false),
            0x02 => t(Mbc1, true, false, false, false),
            0x03 => t(Mbc1, true, true, false, false),
            0x05 => t(Mbc2, true, false, false, false),
            0x06 => t(Mbc2, true, true, false, false),
            0x0F => t(Mbc3, false, true, true, false),
            0x10 => t(Mbc3, true, true, true, false),
            0x11 => t(Mbc3, false, false, false, false),
            0x12 => t(Mbc3, true, false, false, false),
            0x13 => t(Mbc3, true, true, false, false),
            0x19 => t(Mbc5, false, false, false, false),
            0x1A => t(Mbc5, true, false, false, false),
            0x1B => t(Mbc5, true, true, false, false),
            0x1C => t(Mbc5, false, false, false, true),
            0x1D => t(Mbc5, true, false, false, true),
            0x1E => t(Mbc5, true, true, false, true),
            _ => return None,
        })
    }
}

/// Parsed cartridge header (`$0100-$014F`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    /// Title bytes (`$0134-$0143`, 15 bytes when `$0143` is a CGB flag),
    /// cut at the first NUL.
    pub title: [u8; 16],
    pub title_len: usize,
    pub cgb: CgbSupport,
    /// `$0146 == $03`.
    pub sgb: bool,
    /// Raw cartridge type byte `$0147`.
    pub cart_type_code: u8,
    pub cart_type: CartType,
    /// ROM size in bytes from `$0148` (32 KiB << n).
    pub rom_size: usize,
    /// External RAM size in bytes from `$0149` (MBC2: its 512 built-in
    /// cells).
    pub ram_size: usize,
    /// Checksum stored at `$014D`.
    pub header_checksum: u8,
    /// Checksum computed over `$0134-$014C`. The boot ROM locks up when it
    /// differs from [`Header::header_checksum`]; this core only reports it.
    pub computed_checksum: u8,
}

impl Header {
    /// Parses the header of a ROM image. Fails on short images and on
    /// cartridge types or sizes this core does not support.
    pub fn parse(rom: &[u8]) -> Result<Header, Error> {
        if rom.len() < HEADER_END {
            return Err(Error::Truncated {
                expected: HEADER_END,
                actual: rom.len(),
            });
        }
        let cgb_flag = rom[0x0143];
        let cgb = match cgb_flag {
            0xC0 => CgbSupport::CgbOnly,
            f if f & 0x80 != 0 => CgbSupport::CgbCompatible,
            _ => CgbSupport::DmgOnly,
        };
        let title_max = if cgb == CgbSupport::DmgOnly { 16 } else { 15 };
        let mut title = [0u8; 16];
        let mut title_len = 0;
        for &b in &rom[0x0134..0x0134 + title_max] {
            if b == 0 {
                break;
            }
            title[title_len] = b;
            title_len += 1;
        }

        let cart_type_code = rom[0x0147];
        let cart_type = CartType::from_byte(cart_type_code).ok_or(Error::UnsupportedCartType {
            code: cart_type_code,
        })?;
        let rom_code = rom[0x0148];
        if rom_code > 8 {
            return Err(Error::UnsupportedRomSize { code: rom_code });
        }
        let rom_size = (32 * 1024) << rom_code;
        let ram_code = rom[0x0149];
        let ram_size = if cart_type.mbc == MbcKind::Mbc2 {
            MBC2_RAM_SIZE
        } else {
            match ram_code {
                0 => 0,
                // Unofficial 2 KiB, seen in some homebrew.
                1 => 2 * 1024,
                2 => 8 * 1024,
                3 => 32 * 1024,
                4 => 128 * 1024,
                5 => 64 * 1024,
                code => return Err(Error::UnsupportedRamSize { code }),
            }
        };
        let computed_checksum = rom[0x0134..=0x014C]
            .iter()
            .fold(0u8, |x, &b| x.wrapping_sub(b).wrapping_sub(1));
        Ok(Header {
            title,
            title_len,
            cgb,
            sgb: rom[0x0146] == 0x03,
            cart_type_code,
            cart_type,
            rom_size,
            ram_size,
            header_checksum: rom[0x014D],
            computed_checksum,
        })
    }

    /// The title bytes (no NUL padding). Usually ASCII, not guaranteed.
    pub fn title(&self) -> &[u8] {
        &self.title[..self.title_len]
    }

    /// The stored header checksum matches the computed one.
    pub fn checksum_ok(&self) -> bool {
        self.header_checksum == self.computed_checksum
    }
}

/// A cartridge: ROM, external RAM and the MBC that banks them.
#[derive(Debug, Clone)]
pub struct Cartridge {
    header: Header,
    mem: CartMemory,
    mbc: Box<dyn Mbc>,
    /// CRC-32 of the ROM, the save-state fingerprint.
    fingerprint: u32,
}

impl Cartridge {
    /// Parses a ROM image (`.gb` / `.gbc`) and builds its MBC. Fails when
    /// the image is shorter than its header says.
    pub fn from_rom(data: &[u8]) -> Result<Cartridge, Error> {
        let header = Header::parse(data)?;
        if data.len() < header.rom_size {
            return Err(Error::Truncated {
                expected: header.rom_size,
                actual: data.len(),
            });
        }
        let ram_size = if header.cart_type.ram {
            header.ram_size
        } else {
            0
        };
        let mem = CartMemory {
            rom: data[..header.rom_size].to_vec(),
            ram: vec![0; ram_size],
        };
        let mbc = mbc::create(&header, &mem);
        let fingerprint = retro_state::crc32(&mem.rom);
        Ok(Cartridge {
            header,
            mem,
            mbc,
            fingerprint,
        })
    }

    /// CRC-32 of the ROM image (as trimmed to the header's ROM size):
    /// the fingerprint that ties save states to this game.
    pub fn fingerprint(&self) -> u32 {
        self.fingerprint
    }

    /// Moves the ROM out (left empty), so a machine can be copied without
    /// it; [`Cartridge::put_rom`] puts it back.
    pub(crate) fn take_rom(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.mem.rom)
    }

    pub(crate) fn put_rom(&mut self, rom: Vec<u8>) {
        self.mem.rom = rom;
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Copies what survives a power cycle from `old`: external RAM
    /// (when the sizes match) and the MBC3 clock, which has its own
    /// battery and keeps running (live and latched registers, halt,
    /// carry and the sub-second phase). No-op parts on other boards.
    pub(crate) fn keep_battery_state(&mut self, old: &Cartridge) {
        if self.mem.ram.len() == old.mem.ram.len() {
            self.mem.ram.copy_from_slice(&old.mem.ram);
        }
        if let (Some(live), Some(latched)) = (old.mbc.rtc(), old.mbc.rtc_latched()) {
            self.mbc.set_rtc_registers(live, latched);
            self.mbc.set_rtc_phase(old.mbc.rtc_phase());
        }
    }

    /// The MBC's registers (for debuggers and tests).
    pub fn mbc(&self) -> &dyn Mbc {
        self.mbc.as_ref()
    }

    /// CPU read in `$0000-$7FFF` (ROM) or `$A000-$BFFF` (external RAM).
    /// Other addresses read `$FF`.
    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x7FFF => self.mbc.read_rom(&self.mem, addr),
            0xA000..=0xBFFF => self.mbc.read_ram(&self.mem, addr),
            _ => 0xFF,
        }
    }

    /// CPU write: MBC registers in `$0000-$7FFF`, RAM / RTC in
    /// `$A000-$BFFF`.
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x7FFF => self.mbc.write_register(addr, value),
            0xA000..=0xBFFF => self.mbc.write_ram(&mut self.mem, addr, value),
            _ => {}
        }
    }

    /// Advances cartridge clocks (the MBC3 RTC) by `cycles` T-cycles of
    /// the 4.194304 MHz base clock (not doubled in CGB double speed).
    pub fn tick(&mut self, cycles: u32) {
        self.mbc.tick(cycles);
    }

    /// Rumble motor state (MBC5 rumble carts).
    pub fn rumble(&self) -> bool {
        self.mbc.rumble()
    }

    /// The RAM to save when the cartridge has a battery, else `None`.
    pub fn battery_ram(&self) -> Option<&[u8]> {
        (self.header.cart_type.battery && !self.mem.ram.is_empty()).then_some(&self.mem.ram[..])
    }

    /// Restores battery RAM from a save file. Fails without battery RAM
    /// or when `data` is not exactly the RAM size.
    pub fn load_battery_ram(&mut self, data: &[u8]) -> Result<(), Error> {
        let expected = match self.battery_ram() {
            Some(ram) => ram.len(),
            None => return Err(Error::NoBatteryRam),
        };
        if data.len() != expected {
            return Err(Error::SaveSize {
                expected,
                actual: data.len(),
            });
        }
        self.mem.ram.copy_from_slice(data);
        Ok(())
    }

    /// True if the board has an MBC3 clock (cartridge types `$0F` and
    /// `$10`).
    pub fn has_rtc(&self) -> bool {
        self.header.cart_type.rtc && self.mbc.rtc().is_some()
    }

    /// The 48-byte RTC footer for a `.sav` (see
    /// [`mbc::encode_rtc_footer`]), or `None` without a clock.
    pub fn rtc_footer(&self, now_unix: u64) -> Option<[u8; mbc::RTC_FOOTER_SIZE]> {
        if !self.has_rtc() {
            return None;
        }
        let live = self.mbc.rtc()?;
        let latched = self.mbc.rtc_latched()?;
        Some(mbc::encode_rtc_footer(&live, &latched, now_unix))
    }

    /// Restores the clock from a 48- or 44-byte footer and advances the
    /// live clock by the host time since it was saved, unless halted.
    /// A saved time after `now_unix` advances nothing.
    pub fn load_rtc_footer(&mut self, footer: &[u8], now_unix: u64) -> Result<(), Error> {
        if !self.has_rtc() {
            return Err(Error::NoRtc);
        }
        let (mut live, latched, saved) =
            mbc::decode_rtc_footer(footer).ok_or(Error::RtcFooterSize {
                actual: footer.len(),
            })?;
        if !live.halt {
            live.advance_seconds(now_unix.saturating_sub(saved));
        }
        self.mbc.set_rtc_registers(live, latched);
        Ok(())
    }

    /// Advances the MBC3 clock by `micros` microseconds of host time
    /// without running the CPU (see [`crate::GameBoy::advance_rtc`]).
    pub fn advance_rtc(&mut self, micros: u64) {
        if !self.has_rtc() {
            return;
        }
        let Some(mut rtc) = self.mbc.rtc() else {
            return;
        };
        if rtc.halt {
            return;
        }
        let (seconds, ticks) = rtc_micros_to_ticks(micros);
        let mut phase = self.mbc.rtc_phase() + ticks;
        let mut seconds = seconds;
        if phase >= mbc::CLOCK_HZ {
            phase -= mbc::CLOCK_HZ;
            seconds += 1;
        }
        rtc.advance_seconds(seconds);
        self.mbc.set_rtc(rtc);
        self.mbc.set_rtc_phase(phase);
    }

    /// All external RAM (empty without RAM).
    pub fn ram(&self) -> &[u8] {
        &self.mem.ram
    }

    /// The whole ROM image.
    pub fn rom(&self) -> &[u8] {
        &self.mem.rom
    }

    /// Mutable external RAM, for frontends that manage saves
    /// themselves.
    pub fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.mem.ram
    }
}

/// External RAM and the MBC registers; the ROM is not saved (the state
/// header carries its [`Cartridge::fingerprint`]).
impl Snapshot for Cartridge {
    fn save(&self, w: &mut StateWriter) {
        w.write_bytes(&self.mem.ram);
        self.mbc.save(w);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_bytes_into(&mut self.mem.ram)?;
        self.mbc.load(r)
    }
}

/// Splits `micros` into whole seconds and base-clock cycles
/// ([`mbc::CLOCK_HZ`]) of the remaining fraction, rounded down: the
/// cycle count is `rem * 4194304 / 1000000 = rem * 65536 / 15625`,
/// so each call drops less than one cycle (about 238 ns).
pub(crate) fn rtc_micros_to_ticks(micros: u64) -> (u64, u32) {
    let seconds = micros / 1_000_000;
    let rem = micros % 1_000_000;
    let ticks = rem * u64::from(mbc::CLOCK_HZ) / 1_000_000;
    (seconds, ticks as u32)
}
