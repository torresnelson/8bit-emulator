//! Save-state (snapshot) encoding shared by the retrobox cores.
//!
//! A save state is a flat little-endian byte string: a [`StateHeader`]
//! followed by the components of the machine in a fixed order, each
//! written by [`Snapshot::save`] and read back by [`Snapshot::load`].
//! There are no field names or per-component tags; the header's
//! `version` changes whenever a core changes its layout.
//!
//! Header layout ([`HEADER_SIZE`] bytes):
//!
//! | Offset | Size | Contents                                          |
//! |--------|------|---------------------------------------------------|
//! | 0      | 4    | [`MAGIC`] `"RBXS"`                                |
//! | 4      | 4    | system tag (see [`system`])                       |
//! | 8      | 2    | format version of that system's layout            |
//! | 10     | 4    | ROM fingerprint ([`crc32`] of the ROM data)       |
//!
//! ROM data is never stored: the fingerprint makes loading a state into
//! a different game fail with [`StateError::RomMismatch`].
//!
//! [`StateReader`] never panics: running out of data gives
//! [`StateError::Truncated`] and impossible values (a `bool` that is not
//! 0 or 1, a length that does not match) give [`StateError::Invalid`].
//! Components validate anything that would later index an array or
//! underflow, so a corrupt state cannot crash the core.
//!
//! The crate is `no_std` (with `alloc`) and has no dependencies.

#![no_std]

extern crate alloc;

#[cfg(test)]
mod tests;

use alloc::vec::Vec;
use core::fmt;

/// First four bytes of every save state.
pub const MAGIC: [u8; 4] = *b"RBXS";
/// Size of the [`StateHeader`].
pub const HEADER_SIZE: usize = 14;

/// System tags stored in the header.
pub mod system {
    pub const NES: [u8; 4] = *b"NES\0";
    pub const GB: [u8; 4] = *b"GB\0\0";
    pub const SNES: [u8; 4] = *b"SNES";
}

/// Why a save state could not be loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateError {
    /// The data does not start with [`MAGIC`].
    BadMagic,
    /// The state belongs to another system.
    WrongSystem { expected: [u8; 4], found: [u8; 4] },
    /// The layout version is 0 or newer than this build supports.
    UnsupportedVersion { found: u16, supported: u16 },
    /// The state was saved with a different ROM.
    RomMismatch { expected: u32, found: u32 },
    /// The data ends early.
    Truncated,
    /// A value is out of range, a length does not match, or bytes are
    /// left over; the text names what was wrong.
    Invalid(&'static str),
}

/// Writes a system tag, dropping trailing NULs.
fn write_tag(f: &mut fmt::Formatter<'_>, tag: &[u8; 4]) -> fmt::Result {
    for &b in tag.iter().filter(|&&b| b != 0) {
        if b.is_ascii_graphic() {
            write!(f, "{}", char::from(b))?;
        } else {
            write!(f, "\\x{b:02X}")?;
        }
    }
    Ok(())
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StateError::BadMagic => write!(f, "not a retrobox save state (bad magic)"),
            StateError::WrongSystem { expected, found } => {
                write!(f, "save state is for ")?;
                write_tag(f, found)?;
                write!(f, ", not ")?;
                write_tag(f, expected)
            }
            StateError::UnsupportedVersion { found, supported } => write!(
                f,
                "save state version {found} is not supported (this build reads 1 to {supported})"
            ),
            StateError::RomMismatch { expected, found } => write!(
                f,
                "save state is for another ROM (CRC32 {found:08X}, loaded ROM {expected:08X})"
            ),
            StateError::Truncated => write!(f, "save state is truncated"),
            StateError::Invalid(what) => write!(f, "save state is invalid: {what}"),
        }
    }
}

impl core::error::Error for StateError {}

/// Returns `Err(StateError::Invalid(what))` unless `ok` holds. For
/// component loaders checking ranges.
pub fn ensure(ok: bool, what: &'static str) -> Result<(), StateError> {
    if ok {
        Ok(())
    } else {
        Err(StateError::Invalid(what))
    }
}

/// A component that can be saved to and restored from a save state.
///
/// `load` reads exactly what `save` wrote, in the same order. It may
/// leave `self` partly updated when it fails; machines get atomic loads
/// by loading into a copy (see `nes_core::Nes::load_state`).
pub trait Snapshot {
    fn save(&self, w: &mut StateWriter);
    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError>;
}

/// The fixed header at the start of a save state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StateHeader {
    /// System tag, for example [`system::NES`].
    pub system: [u8; 4],
    /// Layout version of the system's state, starting at 1.
    pub version: u16,
    /// [`crc32`] of the ROM the state was saved with.
    pub rom_fingerprint: u32,
}

impl StateHeader {
    /// Reads the header at the start of `data`, checking only the magic
    /// (for frontends that want to show what a file is).
    pub fn parse(data: &[u8]) -> Result<StateHeader, StateError> {
        StateReader::new(data).header()
    }

    /// Checks the header against the running machine: the system tag, a
    /// version in `1..=max_version` and the ROM fingerprint, in that
    /// order.
    pub fn check(
        &self,
        system: [u8; 4],
        max_version: u16,
        rom_fingerprint: u32,
    ) -> Result<(), StateError> {
        if self.system != system {
            return Err(StateError::WrongSystem {
                expected: system,
                found: self.system,
            });
        }
        if self.version == 0 || self.version > max_version {
            return Err(StateError::UnsupportedVersion {
                found: self.version,
                supported: max_version,
            });
        }
        if self.rom_fingerprint != rom_fingerprint {
            return Err(StateError::RomMismatch {
                expected: rom_fingerprint,
                found: self.rom_fingerprint,
            });
        }
        Ok(())
    }
}

/// Builds a save state.
#[derive(Debug, Clone, Default)]
pub struct StateWriter {
    buf: Vec<u8>,
}

impl StateWriter {
    /// An empty writer (no header), for nested components and tests.
    pub fn new() -> Self {
        Self::default()
    }

    /// A writer that starts with the header.
    pub fn with_header(system: [u8; 4], version: u16, rom_fingerprint: u32) -> Self {
        let mut w = Self::new();
        w.write_array(&MAGIC);
        w.write_array(&system);
        w.write_u16(version);
        w.write_u32(rom_fingerprint);
        w
    }

    /// Bytes written so far.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// The encoded state.
    pub fn finish(self) -> Vec<u8> {
        self.buf
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_u64(&mut self, v: u64) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_i8(&mut self, v: i8) {
        self.write_u8(v as u8);
    }

    pub fn write_i16(&mut self, v: i16) {
        self.write_u16(v as u16);
    }

    pub fn write_i32(&mut self, v: i32) {
        self.write_u32(v as u32);
    }

    pub fn write_i64(&mut self, v: i64) {
        self.write_u64(v as u64);
    }

    /// One byte, 0 or 1.
    pub fn write_bool(&mut self, v: bool) {
        self.write_u8(u8::from(v));
    }

    /// IEEE bit pattern, so the value round-trips exactly.
    pub fn write_f32(&mut self, v: f32) {
        self.write_u32(v.to_bits());
    }

    /// IEEE bit pattern, so the value round-trips exactly.
    pub fn write_f64(&mut self, v: f64) {
        self.write_u64(v.to_bits());
    }

    /// A variable-length byte string: `u32` length, then the bytes.
    pub fn write_bytes(&mut self, data: &[u8]) {
        // Saved memories are far below 4 GiB; saturate rather than wrap so
        // an impossible length can never read back as a valid one.
        self.write_u32(u32::try_from(data.len()).unwrap_or(u32::MAX));
        self.buf.extend_from_slice(data);
    }

    /// Bytes whose length the reader knows (fixed arrays), no prefix.
    pub fn write_array(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }
}

/// Reads a save state. Every read is bounds checked.
#[derive(Debug, Clone)]
pub struct StateReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> StateReader<'a> {
    /// A reader at the start of `data` (no header check).
    pub fn new(data: &'a [u8]) -> Self {
        StateReader { data, pos: 0 }
    }

    /// Reads the header and checks it with [`StateHeader::check`]. On
    /// success the reader is positioned after the header and the header
    /// is returned, so the caller can branch on its version.
    pub fn open(
        data: &'a [u8],
        system: [u8; 4],
        max_version: u16,
        rom_fingerprint: u32,
    ) -> Result<(Self, StateHeader), StateError> {
        let mut r = Self::new(data);
        let header = r.header()?;
        header.check(system, max_version, rom_fingerprint)?;
        Ok((r, header))
    }

    /// Reads a header at the current position, checking only the magic.
    pub fn header(&mut self) -> Result<StateHeader, StateError> {
        if self.read_array::<4>()? != MAGIC {
            return Err(StateError::BadMagic);
        }
        Ok(StateHeader {
            system: self.read_array()?,
            version: self.read_u16()?,
            rom_fingerprint: self.read_u32()?,
        })
    }

    /// Bytes not read yet.
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    /// Ends reading: fails with [`StateError::Invalid`] if bytes are left
    /// over (the state was written by a different layout).
    pub fn finish(self) -> Result<(), StateError> {
        ensure(self.remaining() == 0, "trailing data")
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], StateError> {
        if n > self.remaining() {
            return Err(StateError::Truncated);
        }
        let bytes = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(bytes)
    }

    /// `N` bytes without a length prefix.
    pub fn read_array<const N: usize>(&mut self) -> Result<[u8; N], StateError> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    /// Fills `out` from bytes written by [`StateWriter::write_array`].
    pub fn read_array_into(&mut self, out: &mut [u8]) -> Result<(), StateError> {
        out.copy_from_slice(self.take(out.len())?);
        Ok(())
    }

    /// A byte string written by [`StateWriter::write_bytes`].
    pub fn read_bytes(&mut self) -> Result<&'a [u8], StateError> {
        let len = usize::try_from(self.read_u32()?).map_err(|_| StateError::Truncated)?;
        self.take(len)
    }

    /// Like [`StateReader::read_bytes`], but into `out`, whose length must
    /// equal the stored one (for memories whose size is fixed by the
    /// ROM, such as cartridge RAM).
    pub fn read_bytes_into(&mut self, out: &mut [u8]) -> Result<(), StateError> {
        let bytes = self.read_bytes()?;
        ensure(bytes.len() == out.len(), "memory size mismatch")?;
        out.copy_from_slice(bytes);
        Ok(())
    }

    pub fn read_u8(&mut self) -> Result<u8, StateError> {
        Ok(self.take(1)?[0])
    }

    pub fn read_u16(&mut self) -> Result<u16, StateError> {
        Ok(u16::from_le_bytes(self.read_array()?))
    }

    pub fn read_u32(&mut self) -> Result<u32, StateError> {
        Ok(u32::from_le_bytes(self.read_array()?))
    }

    pub fn read_u64(&mut self) -> Result<u64, StateError> {
        Ok(u64::from_le_bytes(self.read_array()?))
    }

    pub fn read_i8(&mut self) -> Result<i8, StateError> {
        Ok(self.read_u8()? as i8)
    }

    pub fn read_i16(&mut self) -> Result<i16, StateError> {
        Ok(self.read_u16()? as i16)
    }

    pub fn read_i32(&mut self) -> Result<i32, StateError> {
        Ok(self.read_u32()? as i32)
    }

    pub fn read_i64(&mut self) -> Result<i64, StateError> {
        Ok(self.read_u64()? as i64)
    }

    /// A byte that must be 0 or 1.
    pub fn read_bool(&mut self) -> Result<bool, StateError> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(StateError::Invalid("bool is not 0 or 1")),
        }
    }

    pub fn read_f32(&mut self) -> Result<f32, StateError> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    pub fn read_f64(&mut self) -> Result<f64, StateError> {
        Ok(f64::from_bits(self.read_u64()?))
    }
}

/// CRC-32 lookup table (IEEE 802.3, reflected polynomial `$EDB88320`).
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

/// Incremental CRC-32 (the zlib / PNG / No-Intro checksum), for ROM
/// fingerprints spread over several buffers.
#[derive(Debug, Clone, Copy)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub fn new() -> Self {
        Crc32(0xFFFF_FFFF)
    }

    pub fn update(&mut self, data: &[u8]) {
        for &b in data {
            self.0 = CRC_TABLE[usize::from((self.0 as u8) ^ b)] ^ (self.0 >> 8);
        }
    }

    pub fn finish(&self) -> u32 {
        !self.0
    }
}

/// CRC-32 of `data`.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = Crc32::new();
    crc.update(data);
    crc.finish()
}
