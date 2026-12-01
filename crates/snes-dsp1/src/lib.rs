//! Nintendo DSP-1 (NEC uPD77C25 math coprocessor), high-level emulation.
//!
//! The DSP-1 is a fixed-function math chip on some SNES cartridges
//! (Super Mario Kart, Pilotwings, ...). Games talk to it through two
//! ports: the data register (DR) and the status register (SR). This
//! crate implements the chip's command set directly instead of running
//! its program ROM, so no Nintendo firmware is needed. It performs no
//! I/O and never panics on any byte sequence. [`Dsp1`] implements
//! `retro_state::Snapshot` for save states.
//!
//! References: fullsnes ("SNES Cart DSP-n/ST010/ST011", ports, status
//! bits and the command list), and the reverse-engineered DSP-1 routines
//! ("dsp1emu" by Andreas Naive, Ivar, _Demo_, Pharos and others, the HLE
//! in snes9x and bsnes) for the fixed-point arithmetic. The command
//! protocol follows the bsnes HLE state machine.
//!
//! # Protocol
//!
//! - The game writes a command byte to DR. Bytes with bit 6 or 7 set
//!   are not commands and are ignored (`$80` is used to resynchronize).
//! - Then it writes each 16-bit parameter, low byte first.
//! - When the last parameter arrives the command runs, and the game
//!   reads each 16-bit result, low byte first. After the last result the
//!   chip waits for a command again and DR reads `$80`.
//! - [`Dsp1::read_status`] returns the high byte of SR: RQM (bit 7) is
//!   set while the chip is ready for a DR access (always, in this HLE,
//!   except after the freeze commands `$1A`/`$2A`/`$3A`), DRS (bit 4)
//!   while the low byte of a 16-bit word has been transferred and the
//!   high byte is pending, DRC (bit 2) while DR is in 8-bit mode (waiting
//!   for a command).
//! - Raster (`$0A`) is continuous: after each four-word group it
//!   computes the next line. It stops when the last word of a group is
//!   `$8000`, which the game arranges by writing `$8000` in place of
//!   reading the fourth word (a write moves DR like a read does).
//!
//! # Commands
//!
//! | Cmd | Name | In | Out |
//! |-----|------|----|-----|
//! | `$00` | multiply `a*b>>15` | 2 | 1 |
//! | `$20` | multiply `(a*b>>15)+1` | 2 | 1 |
//! | `$10`, `$30` | inverse | 2 | 2 |
//! | `$04`, `$24` | triangle (sin, cos times radius) | 2 | 2 |
//! | `$08` | radius (32-bit squared length) | 3 | 2 |
//! | `$18` | range | 4 | 1 |
//! | `$38` | range plus one | 4 | 1 |
//! | `$28` | distance (vector length) | 3 | 1 |
//! | `$0C`, `$2C` | 2D rotate | 3 | 2 |
//! | `$1C`, `$3C` | polar (3D rotate) | 6 | 3 |
//! | `$02`, `$12`, `$22`, `$32` | projection parameter | 7 | 4 |
//! | `$0A` | raster (mode 7 matrix, continuous) | 1 | 4 |
//! | `$06`, `$16`, `$26`, `$36` | project | 3 | 3 |
//! | `$0E`, `$1E`, `$2E`, `$3E` | target | 2 | 2 |
//! | `$01`, `$05`, `$31`, `$35` | attitude A | 4 | 0 |
//! | `$11`, `$15` | attitude B | 4 | 0 |
//! | `$21`, `$25` | attitude C | 4 | 0 |
//! | `$0D`, `$09`, `$39`, `$3D` | objective A | 3 | 3 |
//! | `$1D`, `$19` | objective B | 3 | 3 |
//! | `$2D`, `$29` | objective C | 3 | 3 |
//! | `$03`, `$33` | subjective A | 3 | 3 |
//! | `$13` | subjective B | 3 | 3 |
//! | `$23` | subjective C | 3 | 3 |
//! | `$0B`, `$3B` | scalar A | 3 | 1 |
//! | `$1B` | scalar B | 3 | 1 |
//! | `$2B` | scalar C | 3 | 1 |
//! | `$14`, `$34` | gyrate | 6 | 3 |
//! | `$0F`, `$07` | memory test (returns 0) | 1 | 1 |
//! | `$1F`, `$17`, `$37`, `$3F` | data ROM dump | 1 | 1024 |
//! | `$2F`, `$27` | ROM version ([`ROM_VERSION`]) | 1 | 1 |
//! | `$1A`, `$2A`, `$3A` | freeze (RQM stays clear until reset) | - | - |
//!
//! # Accuracy
//!
//! The arithmetic follows the documented fixed-point routines bit for
//! bit, with the data ROM words they use rebuilt from formulas
//! ([`DATA_ROM`]). Not modeled: the command execution time (results are
//! ready at once), the DSP-1/1A bug of command `$28` (this is the DSP-1B
//! routine), and the data ROM words no command uses (they dump as zero).

#![no_std]

mod math;
mod ops;
mod state;

pub use math::DATA_ROM;
pub use ops::ROM_VERSION;

use ops::State;

/// SR bit: request for master (ready for a DR access).
pub const SR_RQM: u8 = 0x80;
/// SR bit: DR status, the high byte of a 16-bit transfer is pending.
pub const SR_DRS: u8 = 0x10;
/// SR bit: DR control, set in 8-bit mode (waiting for a command).
pub const SR_DRC: u8 = 0x04;

const RQM: u16 = (SR_RQM as u16) << 8;
const DRS: u16 = (SR_DRS as u16) << 8;
const DRC: u16 = (SR_DRC as u16) << 8;

/// Words in the largest parameter list (`Parameter`).
const MAX_READS: usize = 7;
/// Words in the largest result list held in the buffer (`Parameter`,
/// raster); the ROM dump reads [`DATA_ROM`] directly.
const MAX_WRITES: usize = 4;

/// Which DSP-1 register a cartridge address selects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dsp1Port {
    /// Data register (DR).
    Data,
    /// Status register (SR), read-only.
    Status,
}

/// Cartridge layout, as far as the DSP-1 decoding is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dsp1Map {
    /// LoROM (mode 20) boards.
    LoRom,
    /// HiROM (mode 21) boards.
    HiRom,
}

/// LoROM images up to this size use the 1M board layout.
pub const LOROM_SMALL_MAX: usize = 0x10_0000;

/// Decodes a 24-bit SNES address to a DSP-1 port for the board the
/// cartridge uses; `None` when the DSP-1 does not answer there. Banks
/// `$80-$FF` mirror `$00-$7F`.
///
/// - LoROM up to 1M ([`LOROM_SMALL_MAX`], `SHVC-1B0N`): banks
///   `$30-$3F`, DR at `$8000-$BFFF`, SR at `$C000-$FFFF`.
/// - LoROM above 1M (`SHVC-2B3B`): banks `$60-$6F`, DR at
///   `$0000-$3FFF`, SR at `$4000-$7FFF`.
/// - HiROM (`SHVC-1K0N`, `SHVC-1K1B`, ...): banks `$00-$1F`, DR at
///   `$6000-$6FFF`, SR at `$7000-$7FFF`.
///
/// `rom_size` is the ROM image size in bytes (without a copier header).
pub fn decode(map: Dsp1Map, rom_size: usize, addr: u32) -> Option<Dsp1Port> {
    let bank = (addr >> 16) & 0x7F;
    let off = addr & 0xFFFF;
    let port = |data: bool| {
        if data {
            Dsp1Port::Data
        } else {
            Dsp1Port::Status
        }
    };
    match map {
        Dsp1Map::LoRom if rom_size <= LOROM_SMALL_MAX => {
            ((0x30..=0x3F).contains(&bank) && off >= 0x8000).then(|| port(off < 0xC000))
        }
        Dsp1Map::LoRom => {
            ((0x60..=0x6F).contains(&bank) && off < 0x8000).then(|| port(off < 0x4000))
        }
        Dsp1Map::HiRom => {
            (bank <= 0x1F && (0x6000..0x8000).contains(&off)).then(|| port(off < 0x7000))
        }
    }
}

/// A DSP-1 command: what it does and how many words it moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Multiply,
    Multiply2,
    Inverse,
    Triangle,
    Radius,
    Range,
    Range2,
    Distance,
    Rotate,
    Polar,
    Parameter,
    Raster,
    Project,
    Target,
    Attitude(usize),
    Objective(usize),
    Subjective(usize),
    Scalar(usize),
    Gyrate,
    MemoryTest,
    MemoryDump,
    MemorySize,
    Freeze,
}

impl Op {
    /// Decodes a command byte (`$00-$3F`).
    fn decode(cmd: u8) -> Option<Op> {
        Some(match cmd {
            0x00 => Op::Multiply,
            0x20 => Op::Multiply2,
            0x10 | 0x30 => Op::Inverse,
            0x04 | 0x24 => Op::Triangle,
            0x08 => Op::Radius,
            0x18 => Op::Range,
            0x38 => Op::Range2,
            0x28 => Op::Distance,
            0x0C | 0x2C => Op::Rotate,
            0x1C | 0x3C => Op::Polar,
            0x02 | 0x12 | 0x22 | 0x32 => Op::Parameter,
            0x0A => Op::Raster,
            0x06 | 0x16 | 0x26 | 0x36 => Op::Project,
            0x0E | 0x1E | 0x2E | 0x3E => Op::Target,
            0x01 | 0x05 | 0x31 | 0x35 => Op::Attitude(0),
            0x11 | 0x15 => Op::Attitude(1),
            0x21 | 0x25 => Op::Attitude(2),
            0x0D | 0x09 | 0x39 | 0x3D => Op::Objective(0),
            0x1D | 0x19 => Op::Objective(1),
            0x2D | 0x29 => Op::Objective(2),
            0x03 | 0x33 => Op::Subjective(0),
            0x13 => Op::Subjective(1),
            0x23 => Op::Subjective(2),
            0x0B | 0x3B => Op::Scalar(0),
            0x1B => Op::Scalar(1),
            0x2B => Op::Scalar(2),
            0x14 | 0x34 => Op::Gyrate,
            0x0F | 0x07 => Op::MemoryTest,
            0x1F | 0x17 | 0x37 | 0x3F => Op::MemoryDump,
            0x2F | 0x27 => Op::MemorySize,
            0x1A | 0x2A | 0x3A => Op::Freeze,
            _ => return None,
        })
    }

    /// Parameter words read.
    fn reads(self) -> usize {
        match self {
            Op::Raster | Op::MemoryTest | Op::MemoryDump | Op::MemorySize | Op::Freeze => 1,
            Op::Multiply | Op::Multiply2 | Op::Inverse | Op::Triangle | Op::Target => 2,
            Op::Radius
            | Op::Distance
            | Op::Rotate
            | Op::Project
            | Op::Objective(_)
            | Op::Subjective(_)
            | Op::Scalar(_) => 3,
            Op::Range | Op::Range2 | Op::Attitude(_) => 4,
            Op::Polar | Op::Gyrate => 6,
            Op::Parameter => 7,
        }
    }

    /// Result words written.
    fn writes(self) -> usize {
        match self {
            Op::Attitude(_) | Op::Freeze => 0,
            Op::Multiply
            | Op::Multiply2
            | Op::Range
            | Op::Range2
            | Op::Distance
            | Op::Scalar(_)
            | Op::MemoryTest
            | Op::MemorySize => 1,
            Op::Inverse | Op::Triangle | Op::Radius | Op::Rotate | Op::Target => 2,
            Op::Polar | Op::Project | Op::Objective(_) | Op::Subjective(_) | Op::Gyrate => 3,
            Op::Parameter | Op::Raster => 4,
            Op::MemoryDump => DATA_ROM.len(),
        }
    }
}

/// Major state of the command state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    WaitCommand,
    ReadData,
    WriteData,
}

/// The DSP-1 chip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dsp1 {
    /// Status register (16-bit; the SNES sees the high byte).
    sr: u16,
    /// Data register.
    dr: u16,
    phase: Phase,
    op: Op,
    /// Words moved so far in the current read or write phase.
    counter: usize,
    input: [i16; MAX_READS],
    output: [i16; MAX_WRITES],
    /// Set by the freeze commands; RQM stays clear until reset.
    frozen: bool,
    state: State,
}

impl Default for Dsp1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Dsp1 {
    /// A chip just out of reset.
    pub fn new() -> Dsp1 {
        Dsp1 {
            sr: RQM | DRC,
            dr: 0x0080,
            phase: Phase::WaitCommand,
            op: Op::Multiply,
            counter: 0,
            input: [0; MAX_READS],
            output: [0; MAX_WRITES],
            frozen: false,
            state: State::default(),
        }
    }

    /// Resets the chip: waiting for a command, matrices and projection
    /// state cleared.
    pub fn reset(&mut self) {
        *self = Dsp1::new();
    }

    /// Reads the status register (its high byte: [`SR_RQM`],
    /// [`SR_DRS`], [`SR_DRC`]). No side effects.
    pub fn read_status(&self) -> u8 {
        (self.sr >> 8) as u8
    }

    /// Reads a byte from the data register, advancing the protocol.
    pub fn read_data(&mut self) -> u8 {
        if self.sr & RQM == 0 {
            return self.dr as u8;
        }
        let value = if self.sr & DRS != 0 {
            (self.dr >> 8) as u8
        } else {
            self.dr as u8
        };
        // Reading while waiting for a command does nothing.
        if self.phase != Phase::WaitCommand {
            self.step();
        }
        value
    }

    /// Writes a byte to the data register, advancing the protocol.
    pub fn write_data(&mut self, value: u8) {
        if self.sr & RQM == 0 {
            return;
        }
        if self.sr & DRS != 0 {
            self.dr = (self.dr & 0x00FF) | (u16::from(value) << 8);
        } else {
            self.dr = (self.dr & 0xFF00) | u16::from(value);
        }
        self.step();
    }

    /// One DR byte transfer in the current phase.
    fn step(&mut self) {
        match self.phase {
            Phase::WaitCommand => self.latch_command(self.dr as u8),
            Phase::ReadData => {
                self.sr ^= DRS;
                if self.sr & DRS == 0 {
                    // A whole parameter word arrived.
                    if let Some(slot) = self.input.get_mut(self.counter) {
                        *slot = self.dr as i16;
                    }
                    self.counter += 1;
                    if self.counter >= self.op.reads() {
                        self.execute();
                    }
                }
            }
            Phase::WriteData => {
                self.sr ^= DRS;
                if self.sr & DRS == 0 {
                    // A whole result word was transferred.
                    self.counter += 1;
                    if self.counter < self.op.writes() {
                        self.dr = self.output_word(self.counter);
                    } else if self.op == Op::Raster && self.dr != 0x8000 {
                        // Continuous mode: the next raster line.
                        self.input[0] = self.input[0].wrapping_add(1);
                        self.state.raster(self.input[0], &mut self.output);
                        self.counter = 0;
                        self.dr = self.output_word(0);
                    } else {
                        self.finish();
                    }
                }
            }
        }
        if self.frozen {
            self.sr &= !RQM;
        }
    }

    fn latch_command(&mut self, cmd: u8) {
        if cmd & 0xC0 != 0 {
            return;
        }
        let Some(op) = Op::decode(cmd) else {
            return;
        };
        if op == Op::Freeze {
            self.frozen = true;
            return;
        }
        self.op = op;
        self.counter = 0;
        self.phase = Phase::ReadData;
        self.sr &= !(DRC | DRS);
    }

    /// Back to waiting for a command, DR = `$80`, 8-bit mode.
    fn finish(&mut self) {
        self.dr = 0x0080;
        self.phase = Phase::WaitCommand;
        self.sr = (self.sr & !DRS) | DRC;
    }

    fn output_word(&self, index: usize) -> u16 {
        match self.op {
            Op::MemoryDump => DATA_ROM.get(index).copied().unwrap_or(0),
            _ => self.output.get(index).map_or(0, |&w| w as u16),
        }
    }

    /// Runs the latched command on the received parameters.
    fn execute(&mut self) {
        let i = &self.input;
        let o = &mut self.output;
        let s = &mut self.state;
        match self.op {
            Op::Multiply => ops::multiply(i, o),
            Op::Multiply2 => ops::multiply2(i, o),
            Op::Inverse => ops::inverse_cmd(i, o),
            Op::Triangle => ops::triangle(i, o),
            Op::Radius => ops::radius(i, o),
            Op::Range => ops::range(i, o, false),
            Op::Range2 => ops::range(i, o, true),
            Op::Distance => ops::distance(i, o),
            Op::Rotate => ops::rotate(i, o),
            Op::Polar => ops::polar(i, o),
            Op::Parameter => s.parameter(i, o),
            Op::Raster => s.raster(i[0], o),
            Op::Project => s.project(i, o),
            Op::Target => s.target(i, o),
            Op::Attitude(n) => s.attitude(n, i),
            Op::Objective(n) => s.objective(n, i, o),
            Op::Subjective(n) => s.subjective(n, i, o),
            Op::Scalar(n) => s.scalar(n, i, o),
            Op::Gyrate => ops::gyrate(i, o),
            Op::MemoryTest => o[0] = 0,
            Op::MemorySize => o[0] = ROM_VERSION,
            Op::MemoryDump | Op::Freeze => {}
        }
        if self.op.writes() == 0 {
            self.finish();
        } else {
            self.counter = 0;
            self.dr = self.output_word(0);
            self.phase = Phase::WriteData;
        }
    }
}

#[cfg(test)]
mod tests;
