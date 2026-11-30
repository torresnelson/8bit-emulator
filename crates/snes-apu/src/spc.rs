//! `.spc` snapshot files (format v0.30): a complete S-SMP state with the
//! SPC700 registers, the 64K ARAM, the 128 DSP registers and the 64
//! bytes of RAM hidden under the IPL ROM.
//!
//! Layout (fullsnes "SNES APU SPC File Format", the SPC file format
//! v0.30 document by the SNESmusic.org community):
//!
//! | Offset     | Size  | Contents                                        |
//! |------------|-------|-------------------------------------------------|
//! | `$00000`   | 33    | `"SNES-SPC700 Sound File Data v0.30"`           |
//! | `$00021`   | 2     | `$1A $1A`                                       |
//! | `$00023`   | 1     | `$1A` with an ID666 tag, `$1B` without          |
//! | `$00024`   | 1     | minor version (30)                              |
//! | `$00025`   | 2     | PC (little endian)                              |
//! | `$00027`   | 5     | A, X, Y, PSW, SP                                |
//! | `$0002E`   | 210   | ID666 tag (ignored here)                        |
//! | `$00100`   | 65536 | ARAM, including the I/O state at `$F0-$FF`      |
//! | `$10100`   | 128   | DSP registers                                   |
//! | `$10180`   | 64    | unused                                          |
//! | `$101C0`   | 64    | RAM under the IPL ROM (`$FFC0-$FFFF`)           |
//!
//! Anything after `$10200` (the extended ID666 chunk) is ignored.

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::ARAM_SIZE;
use crate::dsp::REGISTER_COUNT;

/// Signature at the start of every SPC file (the version suffix that
/// follows it is not checked).
pub const SPC_SIGNATURE: &[u8; 27] = b"SNES-SPC700 Sound File Data";
/// Smallest valid SPC file: header, ARAM, DSP registers and extra RAM.
pub const SPC_MIN_SIZE: usize = 0x10200;

const PC_OFFSET: usize = 0x25;
const RAM_OFFSET: usize = 0x100;
const DSP_OFFSET: usize = 0x10100;
const EXTRA_RAM_OFFSET: usize = 0x101C0;

/// Errors from [`SpcFile::parse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpcError {
    /// The file is shorter than [`SPC_MIN_SIZE`].
    TooShort(usize),
    /// The file does not start with [`SPC_SIGNATURE`].
    BadSignature,
}

impl fmt::Display for SpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpcError::TooShort(len) => {
                write!(f, "SPC file too short: {len} bytes, need {SPC_MIN_SIZE}")
            }
            SpcError::BadSignature => write!(f, "not an SPC file (bad signature)"),
        }
    }
}

impl core::error::Error for SpcError {}

/// A parsed SPC snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpcFile {
    pub pc: u16,
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub psw: u8,
    /// Stack pointer (low byte; the stack lives in page 1).
    pub sp: u8,
    /// The 64K ARAM; `$F0-$FF` hold the I/O register state.
    pub ram: Box<[u8; ARAM_SIZE]>,
    /// DSP registers `$00-$7F`.
    pub dsp: [u8; REGISTER_COUNT],
    /// RAM under the IPL ROM, used when the snapshot has the ROM mapped.
    pub extra_ram: [u8; 64],
}

impl SpcFile {
    /// Parses an SPC file. Never panics; bad input gives an error.
    pub fn parse(data: &[u8]) -> Result<SpcFile, SpcError> {
        if data.len() < SPC_MIN_SIZE {
            return Err(SpcError::TooShort(data.len()));
        }
        if !data.starts_with(SPC_SIGNATURE) {
            return Err(SpcError::BadSignature);
        }
        let mut ram = Box::new([0u8; ARAM_SIZE]);
        ram.copy_from_slice(&data[RAM_OFFSET..RAM_OFFSET + ARAM_SIZE]);
        let mut dsp = [0u8; REGISTER_COUNT];
        dsp.copy_from_slice(&data[DSP_OFFSET..DSP_OFFSET + REGISTER_COUNT]);
        let mut extra_ram = [0u8; 64];
        extra_ram.copy_from_slice(&data[EXTRA_RAM_OFFSET..EXTRA_RAM_OFFSET + 64]);
        let r = &data[PC_OFFSET..];
        Ok(SpcFile {
            pc: u16::from_le_bytes([r[0], r[1]]),
            a: r[2],
            x: r[3],
            y: r[4],
            psw: r[5],
            sp: r[6],
            ram,
            dsp,
            extra_ram,
        })
    }

    /// Serializes to a v0.30 SPC file without an ID666 tag
    /// ([`SPC_MIN_SIZE`] bytes).
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = vec![0u8; SPC_MIN_SIZE];
        out[..33].copy_from_slice(b"SNES-SPC700 Sound File Data v0.30");
        out[0x21..0x25].copy_from_slice(&[0x1A, 0x1A, 0x1B, 30]);
        out[PC_OFFSET..PC_OFFSET + 2].copy_from_slice(&self.pc.to_le_bytes());
        out[PC_OFFSET + 2..PC_OFFSET + 7]
            .copy_from_slice(&[self.a, self.x, self.y, self.psw, self.sp]);
        out[RAM_OFFSET..RAM_OFFSET + ARAM_SIZE].copy_from_slice(&self.ram[..]);
        out[DSP_OFFSET..DSP_OFFSET + REGISTER_COUNT].copy_from_slice(&self.dsp);
        out[EXTRA_RAM_OFFSET..EXTRA_RAM_OFFSET + 64].copy_from_slice(&self.extra_ram);
        out
    }
}
