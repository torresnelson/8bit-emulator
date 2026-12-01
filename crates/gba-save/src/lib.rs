//! Game Boy Advance cartridge save chips: battery SRAM, Flash and
//! serial EEPROM.
//!
//! [`Save`] holds one chip of a given [`SaveType`] and exposes the two
//! ways a GBA cartridge talks to its save memory:
//!
//! - SRAM and Flash sit on the 8-bit bus at `0x0E000000-0x0FFFFFFF`:
//!   use [`Save::read8`] and [`Save::write8`] with the full bus address
//!   (only the low 16 bits are decoded). The bus is 8 bits wide; the
//!   memory map, not this crate, handles 16/32-bit CPU accesses (a
//!   wide read returns the byte repeated, a wide write stores one byte).
//! - EEPROM is a serial chip in the ROM area, driven one bit per
//!   halfword by DMA3: use [`Save::eeprom_read16`] and
//!   [`Save::eeprom_write16`] (only bit 0 is used). See [`is_eeprom_addr`]
//!   for which addresses hit the EEPROM and
//!   [`Save::eeprom_dma_hint`] for size auto-detection.
//!
//! The crate performs no I/O, has no dependencies besides
//! `retro-state`, and never panics on any input.
//!
//! References: GBATEK ("GBA Cart Backup IDs", "GBA Cart Backup SRAM/
//! FRAM", "GBA Cart Backup Flash ROM", "GBA Cart Backup EEPROM"), and the
//! behaviour of mGBA and VBA-M for details GBATEK leaves open (erase
//! and program complete instantly, the `.sav` byte order of EEPROM).
//!
//! # EEPROM protocol
//!
//! Bits travel MSB first, one per halfword (bit 0):
//!
//! - read request: `1 1`, address (6 bits for 512 B, 14 bits for
//!   8 KiB, of which the low 10 are used), stop bit `0`. The game then
//!   reads 68 bits: 4 junk bits (0) and the 64 data bits.
//! - write request: `1 0`, address, 64 data bits, stop bit `0`. Reads
//!   then return the ready bit (1); this crate completes writes
//!   instantly, so the chip is never busy.
//!
//! The `.sav` image ([`Save::data`]) stores each 64-bit block as 8
//! bytes, first transmitted bit in bit 7 of the first byte (the mGBA
//! and VBA-M layout).
//!
//! # Persistence
//!
//! Frontends load a `.sav` file with [`Save::load`], and after each
//! frame check [`Save::dirty`]; when set they write [`Save::data`] to
//! disk and call [`Save::clear_dirty`].

#![no_std]

extern crate alloc;

#[cfg(test)]
mod tests;

use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

/// The kind of save chip on the cartridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SaveType {
    /// No save memory: reads return `0xFF`, writes are ignored.
    #[default]
    None,
    /// 32 KiB battery SRAM (or FRAM), `SRAM_V` in the ROM.
    Sram32K,
    /// 64 KiB Flash, `FLASH_V` or `FLASH512_V` in the ROM.
    Flash64K,
    /// 128 KiB Flash (two 64 KiB banks), `FLASH1M_V` in the ROM.
    Flash128K,
    /// 512 byte EEPROM (6-bit addresses).
    Eeprom512B,
    /// 8 KiB EEPROM (14-bit addresses).
    Eeprom8K,
    /// `EEPROM_V` in the ROM: 512 B or 8 KiB, decided by the first
    /// request (see [`Save::eeprom_dma_hint`]) or by [`Save::load`].
    EepromUnknownSize,
}

impl SaveType {
    /// Size of the chip in bytes. [`SaveType::EepromUnknownSize`] reports
    /// the largest EEPROM, 8 KiB.
    pub const fn size(self) -> usize {
        match self {
            SaveType::None => 0,
            SaveType::Sram32K => 0x8000,
            SaveType::Flash64K => 0x1_0000,
            SaveType::Flash128K => 0x2_0000,
            SaveType::Eeprom512B => 0x200,
            SaveType::Eeprom8K | SaveType::EepromUnknownSize => 0x2000,
        }
    }

    /// True for the three EEPROM variants.
    pub const fn is_eeprom(self) -> bool {
        matches!(
            self,
            SaveType::Eeprom512B | SaveType::Eeprom8K | SaveType::EepromUnknownSize
        )
    }

    const fn tag(self) -> u8 {
        match self {
            SaveType::None => 0,
            SaveType::Sram32K => 1,
            SaveType::Flash64K => 2,
            SaveType::Flash128K => 3,
            SaveType::Eeprom512B => 4,
            SaveType::Eeprom8K => 5,
            SaveType::EepromUnknownSize => 6,
        }
    }

    const fn from_tag(tag: u8) -> Option<SaveType> {
        Some(match tag {
            0 => SaveType::None,
            1 => SaveType::Sram32K,
            2 => SaveType::Flash64K,
            3 => SaveType::Flash128K,
            4 => SaveType::Eeprom512B,
            5 => SaveType::Eeprom8K,
            6 => SaveType::EepromUnknownSize,
            _ => return None,
        })
    }
}

/// Flash manufacturer and device IDs, returned at offsets 0 and 1 in ID
/// mode. Games use them to pick their write routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashId {
    pub manufacturer: u8,
    pub device: u8,
}

impl FlashId {
    /// Panasonic MN63F805MNP, 64 KiB (the default for [`SaveType::Flash64K`]).
    pub const PANASONIC_64K: FlashId = FlashId {
        manufacturer: 0x32,
        device: 0x1B,
    };
    /// SST 39VF512, 64 KiB.
    pub const SST_64K: FlashId = FlashId {
        manufacturer: 0xBF,
        device: 0xD4,
    };
    /// Macronix MX29L512, 64 KiB.
    pub const MACRONIX_64K: FlashId = FlashId {
        manufacturer: 0xC2,
        device: 0x1C,
    };
    /// Sanyo LE26FV10N1TS, 128 KiB (the default for [`SaveType::Flash128K`]).
    pub const SANYO_128K: FlashId = FlashId {
        manufacturer: 0x62,
        device: 0x13,
    };
    /// Macronix MX29L010, 128 KiB.
    pub const MACRONIX_128K: FlashId = FlashId {
        manufacturer: 0xC2,
        device: 0x09,
    };
}

/// Why [`Save::load`] rejected a save file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The cartridge has no save memory ([`SaveType::None`]).
    NoSaveMemory,
    /// The file size does not match the chip.
    SizeMismatch { expected: usize, found: usize },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoSaveMemory => write!(f, "cartridge has no save memory"),
            Error::SizeMismatch { expected, found } => write!(
                f,
                "save file is {found} bytes, the cartridge expects {expected}"
            ),
        }
    }
}

impl core::error::Error for Error {}

/// Is `addr` (a bus address in `0x08000000-0x0DFFFFFF`) an EEPROM
/// access, for a cartridge with an EEPROM and a ROM of `rom_size`
/// bytes? GBATEK: on ROMs up to 16 MiB the whole `0x0D000000-0x0DFFFFFF`
/// region maps to the EEPROM; on larger (32 MiB) ROMs only
/// `0x0DFFFF00-0x0DFFFFFF` does, the rest of `0x0D` is ROM.
pub const fn is_eeprom_addr(addr: u32, rom_size: usize) -> bool {
    if rom_size > 0x100_0000 {
        addr >= 0x0DFF_FF00 && addr <= 0x0DFF_FFFF
    } else {
        addr >= 0x0D00_0000 && addr <= 0x0DFF_FFFF
    }
}

/// Number of bits the game reads after a read request: 4 junk bits
/// then 64 data bits.
const EEPROM_READ_BITS: u8 = 68;

/// Flash erased byte.
const ERASED: u8 = 0xFF;

/// Flash command state after the `0x5555=AA`, `0x2AAA=55` unlock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Pending {
    /// No single-write command armed.
    #[default]
    None,
    /// `0xA0`: the next write programs one byte.
    Program,
    /// `0xB0`: the next write to `0x0000` selects the bank.
    Bank,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct FlashState {
    /// Unlock progress: 0 idle, 1 after `AA`, 2 after `55`.
    unlock: u8,
    /// `0x80` received: the next unlocked `0x10`/`0x30` erases.
    erase_armed: bool,
    /// `0x90` received: offsets 0 and 1 read the IDs.
    id_mode: bool,
    pending: Pending,
    /// Selected 64 KiB bank (128 KiB chips only).
    bank: u8,
}

/// EEPROM serial state machine phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Phase {
    /// Waiting for the start bit `1`.
    #[default]
    Idle,
    /// Got the start bit, waiting for read (`1`) or write (`0`).
    Command,
    /// Shifting in the address.
    Address,
    /// Shifting in 64 data bits (write requests).
    Data,
    /// Waiting for the stop bit.
    Stop,
}

impl Phase {
    const fn tag(self) -> u8 {
        match self {
            Phase::Idle => 0,
            Phase::Command => 1,
            Phase::Address => 2,
            Phase::Data => 3,
            Phase::Stop => 4,
        }
    }

    const fn from_tag(tag: u8) -> Option<Phase> {
        Some(match tag {
            0 => Phase::Idle,
            1 => Phase::Command,
            2 => Phase::Address,
            3 => Phase::Data,
            4 => Phase::Stop,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EepromState {
    phase: Phase,
    /// Request is a read (`1 1`) rather than a write (`1 0`).
    is_read: bool,
    /// Bits shifted in during the current phase.
    count: u8,
    addr: u16,
    data: u64,
    /// Next bit of the read-out, `EEPROM_READ_BITS` when done.
    read_pos: u8,
    read_data: u64,
}

impl Default for EepromState {
    fn default() -> Self {
        EepromState {
            phase: Phase::Idle,
            is_read: false,
            count: 0,
            addr: 0,
            data: 0,
            read_pos: EEPROM_READ_BITS,
            read_data: 0,
        }
    }
}

/// A cartridge save chip. See the crate docs for the bus interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Save {
    kind: SaveType,
    mem: Vec<u8>,
    dirty: bool,
    flash_id: FlashId,
    flash: FlashState,
    eeprom: EepromState,
}

impl Save {
    /// A blank chip, every byte `0xFF` (erased Flash and EEPROM; SRAM
    /// too, as in mGBA), which is what games expect from a new
    /// cartridge. Flash IDs default to [`FlashId::PANASONIC_64K`] and
    /// [`FlashId::SANYO_128K`].
    pub fn new(kind: SaveType) -> Save {
        let flash_id = match kind {
            SaveType::Flash128K => FlashId::SANYO_128K,
            _ => FlashId::PANASONIC_64K,
        };
        Save {
            kind,
            mem: vec![ERASED; kind.size()],
            dirty: false,
            flash_id,
            flash: FlashState::default(),
            eeprom: EepromState::default(),
        }
    }

    /// The chip type. An [`SaveType::EepromUnknownSize`] chip reports
    /// its resolved size once the first request or [`Save::load`]
    /// decided it.
    pub fn save_type(&self) -> SaveType {
        self.kind
    }

    /// Overrides the Flash IDs (for games that only accept a specific
    /// chip). Ignored by other chip types.
    pub fn set_flash_id(&mut self, id: FlashId) {
        self.flash_id = id;
    }

    /// The Flash IDs reported in ID mode.
    pub fn flash_id(&self) -> FlashId {
        self.flash_id
    }

    /// The battery-backed contents, to write to a `.sav` file. Empty for
    /// [`SaveType::None`].
    pub fn data(&self) -> &[u8] {
        &self.mem
    }

    /// Restores the contents from a `.sav` file. The size must match the
    /// chip exactly; an [`SaveType::EepromUnknownSize`] chip accepts 512
    /// or 8192 bytes and takes that size. Does not set [`Save::dirty`].
    pub fn load(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.kind == SaveType::None {
            return Err(Error::NoSaveMemory);
        }
        if self.kind == SaveType::EepromUnknownSize {
            if data.len() == SaveType::Eeprom512B.size() {
                self.resolve_eeprom(SaveType::Eeprom512B);
            } else if data.len() == SaveType::Eeprom8K.size() {
                self.resolve_eeprom(SaveType::Eeprom8K);
            }
        }
        if data.len() != self.mem.len() {
            return Err(Error::SizeMismatch {
                expected: self.mem.len(),
                found: data.len(),
            });
        }
        self.mem.copy_from_slice(data);
        Ok(())
    }

    /// True when the contents changed since the last
    /// [`Save::clear_dirty`].
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// Called by the frontend after it wrote [`Save::data`] to disk.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    // ---- 8-bit bus: SRAM and Flash ----------------------------------

    /// Reads the save region `0x0E000000-0x0FFFFFFF` (8-bit bus).
    pub fn read8(&self, addr: u32) -> u8 {
        let off = (addr & 0xFFFF) as usize;
        match self.kind {
            SaveType::Sram32K => self.mem.get(off & 0x7FFF).copied().unwrap_or(ERASED),
            SaveType::Flash64K | SaveType::Flash128K => {
                if self.flash.id_mode && off < 2 {
                    if off == 0 {
                        self.flash_id.manufacturer
                    } else {
                        self.flash_id.device
                    }
                } else {
                    self.mem
                        .get(self.flash_base() + off)
                        .copied()
                        .unwrap_or(ERASED)
                }
            }
            _ => ERASED,
        }
    }

    /// Writes the save region `0x0E000000-0x0FFFFFFF` (8-bit bus).
    pub fn write8(&mut self, addr: u32, value: u8) {
        let off = (addr & 0xFFFF) as usize;
        match self.kind {
            SaveType::Sram32K => {
                if let Some(b) = self.mem.get_mut(off & 0x7FFF)
                    && *b != value
                {
                    *b = value;
                    self.dirty = true;
                }
            }
            SaveType::Flash64K | SaveType::Flash128K => self.flash_write(off, value),
            _ => {}
        }
    }

    /// Offset of the selected Flash bank in `mem`.
    fn flash_base(&self) -> usize {
        if self.kind == SaveType::Flash128K {
            usize::from(self.flash.bank & 1) * 0x1_0000
        } else {
            0
        }
    }

    fn flash_write(&mut self, off: usize, value: u8) {
        match core::mem::take(&mut self.flash.pending) {
            Pending::Program => {
                // Real Flash can only clear bits until erased; like
                // mGBA we store the byte as written, which is what every
                // game that erases first observes.
                let i = self.flash_base() + off;
                if let Some(b) = self.mem.get_mut(i)
                    && *b != value
                {
                    *b = value;
                    self.dirty = true;
                }
                return;
            }
            Pending::Bank => {
                if off == 0 {
                    self.flash.bank = value & 1;
                    return;
                }
                // Not a bank write: fall through as a normal write.
            }
            Pending::None => {}
        }

        let f = &mut self.flash;
        match (f.unlock, off, value) {
            (0, 0x5555, 0xAA) => f.unlock = 1,
            (1, 0x2AAA, 0x55) => f.unlock = 2,
            (2, 0x5555, cmd) => {
                f.unlock = 0;
                self.flash_command(cmd);
            }
            (2, _, 0x30) if f.erase_armed => {
                f.unlock = 0;
                f.erase_armed = false;
                let start = self.flash_base() + (off & 0xF000);
                self.erase(start, 0x1000);
            }
            (_, _, 0xF0) => {
                // Reset / exit ID mode; accepted without the unlock
                // sequence too (Sanyo and some games' exit routine).
                f.unlock = 0;
                f.erase_armed = false;
                f.id_mode = false;
            }
            _ => f.unlock = 0,
        }
    }

    fn flash_command(&mut self, cmd: u8) {
        let armed = core::mem::take(&mut self.flash.erase_armed);
        match cmd {
            0x90 => self.flash.id_mode = true,
            0xF0 => self.flash.id_mode = false,
            0x80 => self.flash.erase_armed = true,
            0x10 if armed => {
                let len = self.mem.len();
                self.erase(0, len);
            }
            0xA0 => self.flash.pending = Pending::Program,
            0xB0 if self.kind == SaveType::Flash128K => self.flash.pending = Pending::Bank,
            _ => {}
        }
    }

    fn erase(&mut self, start: usize, len: usize) {
        let end = start.saturating_add(len).min(self.mem.len());
        if let Some(range) = self.mem.get_mut(start..end)
            && range.iter().any(|&b| b != ERASED)
        {
            range.fill(ERASED);
            self.dirty = true;
        }
    }

    // ---- EEPROM serial interface ------------------------------------

    /// Tells an [`SaveType::EepromUnknownSize`] chip the length (in
    /// halfwords) of a DMA3 transfer that is about to write to it.
    /// gba-core calls this when DMA3 starts with its destination in the
    /// EEPROM range ([`is_eeprom_addr`]), passing the word count
    /// register (`DMA3CNT_L`, 0 meaning 0x10000). Lengths 9 (read
    /// request) and 73 (write) select 512 B, 17 and 81 select 8 KiB;
    /// other lengths and chips of known size are ignored. Without a
    /// hint the first request assumes 8 KiB.
    pub fn eeprom_dma_hint(&mut self, halfwords: u32) {
        if self.kind != SaveType::EepromUnknownSize {
            return;
        }
        match halfwords {
            9 | 73 => self.resolve_eeprom(SaveType::Eeprom512B),
            17 | 81 => self.resolve_eeprom(SaveType::Eeprom8K),
            _ => {}
        }
    }

    fn resolve_eeprom(&mut self, kind: SaveType) {
        self.kind = kind;
        self.mem.resize(kind.size(), ERASED);
    }

    /// Address width in bits; resolves an unknown size to 8 KiB.
    fn eeprom_addr_bits(&mut self) -> u8 {
        match self.kind {
            SaveType::Eeprom512B => 6,
            SaveType::EepromUnknownSize => {
                self.resolve_eeprom(SaveType::Eeprom8K);
                14
            }
            _ => 14,
        }
    }

    /// A halfword read from the EEPROM: during a read-out, 4 zero bits
    /// then the 64 data bits MSB first; otherwise the ready bit (1).
    /// Only bit 0 carries data. Chips that are not EEPROM return 0.
    pub fn eeprom_read16(&mut self) -> u16 {
        if !self.kind.is_eeprom() {
            return 0;
        }
        let e = &mut self.eeprom;
        if e.read_pos >= EEPROM_READ_BITS {
            return 1;
        }
        let pos = e.read_pos;
        e.read_pos += 1;
        if pos < 4 {
            0
        } else {
            ((e.read_data >> (63 - (pos - 4))) & 1) as u16
        }
    }

    /// A halfword written to the EEPROM; bit 0 is the next serial bit.
    /// Ignored by chips that are not EEPROM.
    pub fn eeprom_write16(&mut self, value: u16) {
        if !self.kind.is_eeprom() {
            return;
        }
        let bit = value & 1;
        match self.eeprom.phase {
            Phase::Idle => {
                if bit == 1 {
                    self.eeprom.phase = Phase::Command;
                }
            }
            Phase::Command => {
                let e = &mut self.eeprom;
                e.is_read = bit == 1;
                e.phase = Phase::Address;
                e.count = 0;
                e.addr = 0;
                e.data = 0;
                // A new request aborts any pending read-out.
                e.read_pos = EEPROM_READ_BITS;
            }
            Phase::Address => {
                let width = self.eeprom_addr_bits();
                let e = &mut self.eeprom;
                e.addr = (e.addr << 1) | bit;
                e.count += 1;
                if e.count >= width {
                    e.count = 0;
                    e.phase = if e.is_read { Phase::Stop } else { Phase::Data };
                }
            }
            Phase::Data => {
                let e = &mut self.eeprom;
                e.data = (e.data << 1) | u64::from(bit);
                e.count += 1;
                if e.count >= 64 {
                    e.count = 0;
                    e.phase = Phase::Stop;
                }
            }
            Phase::Stop => {
                // The stop bit's value is not checked, as on mGBA.
                self.eeprom.phase = Phase::Idle;
                self.eeprom_finish();
            }
        }
    }

    /// Byte offset of the 8-byte block the current request addresses.
    fn eeprom_block(&self) -> usize {
        let mask = if self.kind == SaveType::Eeprom512B {
            0x3F
        } else {
            0x3FF
        };
        usize::from(self.eeprom.addr & mask) * 8
    }

    fn eeprom_finish(&mut self) {
        let start = self.eeprom_block();
        let Some(block) = self.mem.get_mut(start..start + 8) else {
            return;
        };
        if self.eeprom.is_read {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(block);
            self.eeprom.read_data = u64::from_be_bytes(bytes);
            self.eeprom.read_pos = 0;
        } else {
            let bytes = self.eeprom.data.to_be_bytes();
            if block != bytes {
                block.copy_from_slice(&bytes);
                self.dirty = true;
            }
        }
    }

    // ---- Save states --------------------------------------------------

    /// Appends the chip state (type, contents and protocol state) to
    /// `out`, in the [`Snapshot`] layout.
    pub fn save_state(&self, out: &mut Vec<u8>) {
        let mut w = StateWriter::new();
        self.save(&mut w);
        out.extend_from_slice(&w.finish());
    }

    /// Restores a state written by [`Save::save_state`]; `data` must
    /// hold exactly that state. On error `self` is unchanged.
    pub fn load_state(&mut self, data: &[u8]) -> Result<(), StateError> {
        let mut copy = self.clone();
        let mut r = StateReader::new(data);
        Snapshot::load(&mut copy, &mut r)?;
        r.finish()?;
        *self = copy;
        Ok(())
    }
}

impl Snapshot for Save {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.kind.tag());
        w.write_bytes(&self.mem);
        let f = &self.flash;
        w.write_u8(f.unlock);
        w.write_bool(f.erase_armed);
        w.write_bool(f.id_mode);
        w.write_u8(match f.pending {
            Pending::None => 0,
            Pending::Program => 1,
            Pending::Bank => 2,
        });
        w.write_u8(f.bank);
        let e = &self.eeprom;
        w.write_u8(e.phase.tag());
        w.write_bool(e.is_read);
        w.write_u8(e.count);
        w.write_u16(e.addr);
        w.write_u64(e.data);
        w.write_u8(e.read_pos);
        w.write_u64(e.read_data);
    }

    /// Loads any save type (an unknown-size EEPROM may come back
    /// resolved); the ROM fingerprint in the machine's header guards
    /// against states from other games. Marks the chip dirty when the
    /// contents change, so the frontend rewrites the `.sav` file.
    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        let kind =
            SaveType::from_tag(r.read_u8()?).ok_or(StateError::Invalid("unknown save type"))?;
        let mem = r.read_bytes()?;
        ensure(mem.len() == kind.size(), "save memory size mismatch")?;
        let unlock = r.read_u8()?;
        ensure(unlock <= 2, "flash unlock state out of range")?;
        let erase_armed = r.read_bool()?;
        let id_mode = r.read_bool()?;
        let pending = match r.read_u8()? {
            0 => Pending::None,
            1 => Pending::Program,
            2 => Pending::Bank,
            _ => return Err(StateError::Invalid("flash command out of range")),
        };
        let bank = r.read_u8()?;
        ensure(bank <= 1, "flash bank out of range")?;
        let phase = Phase::from_tag(r.read_u8()?)
            .ok_or(StateError::Invalid("eeprom phase out of range"))?;
        let is_read = r.read_bool()?;
        let count = r.read_u8()?;
        ensure(count < 64, "eeprom bit count out of range")?;
        let addr = r.read_u16()?;
        let data = r.read_u64()?;
        let read_pos = r.read_u8()?;
        ensure(
            read_pos <= EEPROM_READ_BITS,
            "eeprom read position out of range",
        )?;
        let read_data = r.read_u64()?;

        if self.mem.as_slice() != mem {
            self.dirty = true;
        }
        self.kind = kind;
        self.mem.clear();
        self.mem.extend_from_slice(mem);
        self.flash = FlashState {
            unlock,
            erase_armed,
            id_mode,
            pending,
            bank,
        };
        self.eeprom = EepromState {
            phase,
            is_read,
            count,
            addr,
            data,
            read_pos,
            read_data,
        };
        Ok(())
    }
}
