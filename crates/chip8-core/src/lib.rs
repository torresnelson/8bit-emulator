//! CHIP-8 interpreter core.
//!
//! This crate has no dependencies and performs no I/O, so it is `no_std`.
//! A frontend drives it by calling [`Chip8::step`] at the desired
//! instruction rate (around 700 Hz is typical), [`Chip8::tick_timers`] at
//! 60 Hz, feeding key state through [`Chip8::set_key`] and reading the
//! framebuffer through [`Chip8::display`].
//!
//! References: Cowgod's CHIP-8 technical reference and Tobias V. Langhoff's
//! "Guide to making a CHIP-8 emulator". Quirk defaults follow the original
//! COSMAC VIP interpreter, which is what the Timendus chip8-test-suite
//! expects when the "CHIP-8" platform is selected.

#![no_std]

mod quirks;
mod rng;

#[cfg(test)]
mod tests;

use core::fmt;

pub use quirks::Quirks;
pub use rng::XorShift32;

/// Total addressable memory in bytes.
pub const MEMORY_SIZE: usize = 4096;
/// Address where programs are loaded and where execution starts.
pub const PROGRAM_START: u16 = 0x200;
/// Largest ROM that fits between `PROGRAM_START` and the end of memory.
pub const MAX_ROM_SIZE: usize = MEMORY_SIZE - PROGRAM_START as usize;
/// Address of the built-in hexadecimal font.
pub const FONT_START: u16 = 0x050;
/// Bytes per font glyph (4x5 pixels, one row per byte).
pub const FONT_GLYPH_SIZE: u16 = 5;
/// Display width in pixels.
pub const DISPLAY_WIDTH: usize = 64;
/// Display height in pixels.
pub const DISPLAY_HEIGHT: usize = 32;
/// Number of keys on the hexadecimal keypad.
pub const KEY_COUNT: usize = 16;
/// Number of return addresses the stack can hold.
pub const STACK_SIZE: usize = 16;

const ADDR_MASK: u16 = 0x0FFF;

/// Hexadecimal font glyphs 0-F, 5 bytes each.
pub const FONTSET: [u8; 80] = [
    0xF0, 0x90, 0x90, 0x90, 0xF0, // 0
    0x20, 0x60, 0x20, 0x20, 0x70, // 1
    0xF0, 0x10, 0xF0, 0x80, 0xF0, // 2
    0xF0, 0x10, 0xF0, 0x10, 0xF0, // 3
    0x90, 0x90, 0xF0, 0x10, 0x10, // 4
    0xF0, 0x80, 0xF0, 0x10, 0xF0, // 5
    0xF0, 0x80, 0xF0, 0x90, 0xF0, // 6
    0xF0, 0x10, 0x20, 0x40, 0x40, // 7
    0xF0, 0x90, 0xF0, 0x90, 0xF0, // 8
    0xF0, 0x90, 0xF0, 0x10, 0xF0, // 9
    0xF0, 0x90, 0xF0, 0x90, 0x90, // A
    0xE0, 0x90, 0xE0, 0x90, 0xE0, // B
    0xF0, 0x80, 0x80, 0x80, 0xF0, // C
    0xE0, 0x90, 0x90, 0x90, 0xE0, // D
    0xF0, 0x80, 0xF0, 0x80, 0xF0, // E
    0xF0, 0x80, 0xF0, 0x80, 0x80, // F
];

/// Errors reported by the interpreter. The core never panics on bad ROM
/// data; it reports one of these instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The ROM does not fit in memory starting at `PROGRAM_START`.
    RomTooLarge { size: usize, max: usize },
    /// The fetched opcode is not a CHIP-8 instruction.
    UnknownOpcode { opcode: u16, addr: u16 },
    /// `2NNN` with a full stack.
    StackOverflow { addr: u16 },
    /// `00EE` with an empty stack.
    StackUnderflow { addr: u16 },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Error::RomTooLarge { size, max } => {
                write!(f, "ROM is {size} bytes, maximum is {max} bytes")
            }
            Error::UnknownOpcode { opcode, addr } => {
                write!(f, "unknown opcode {opcode:04X} at {addr:03X}")
            }
            Error::StackOverflow { addr } => write!(f, "stack overflow at {addr:03X}"),
            Error::StackUnderflow { addr } => write!(f, "stack underflow at {addr:03X}"),
        }
    }
}

impl core::error::Error for Error {}

/// Complete CHIP-8 machine state.
///
/// Fields are public so that debuggers and tests can inspect and poke the
/// state directly. Memory accesses through `i` and `pc` are masked to 12
/// bits, so arbitrary values cannot cause out-of-bounds indexing.
#[derive(Clone)]
pub struct Chip8 {
    pub memory: [u8; MEMORY_SIZE],
    /// General purpose registers V0-VF. VF doubles as the flag register.
    pub v: [u8; 16],
    /// Index register.
    pub i: u16,
    /// Program counter.
    pub pc: u16,
    pub stack: [u16; STACK_SIZE],
    /// Number of entries in `stack`.
    pub sp: usize,
    /// Delay timer, decremented at 60 Hz.
    pub dt: u8,
    /// Sound timer, decremented at 60 Hz; the buzzer sounds while non-zero.
    pub st: u8,
    /// Row-major framebuffer, `true` means the pixel is lit.
    pub display: [bool; DISPLAY_WIDTH * DISPLAY_HEIGHT],
    /// Current keypad state, indexed by key value 0x0-0xF.
    pub keys: [bool; KEY_COUNT],
    pub quirks: Quirks,
    pub rng: XorShift32,
    /// Key that `FX0A` saw pressed and is waiting to be released.
    key_wait: Option<u8>,
    /// Set after a draw when `Quirks::display_wait` is on; cleared by
    /// `tick_timers`.
    vblank_wait: bool,
}

impl Default for Chip8 {
    fn default() -> Self {
        Self::new()
    }
}

impl Chip8 {
    /// New machine with COSMAC VIP quirks.
    pub fn new() -> Self {
        Self::with_quirks(Quirks::default())
    }

    /// New machine with the given quirk configuration.
    pub fn with_quirks(quirks: Quirks) -> Self {
        let mut memory = [0; MEMORY_SIZE];
        let font = FONT_START as usize;
        memory[font..font + FONTSET.len()].copy_from_slice(&FONTSET);
        Self {
            memory,
            v: [0; 16],
            i: 0,
            pc: PROGRAM_START,
            stack: [0; STACK_SIZE],
            sp: 0,
            dt: 0,
            st: 0,
            display: [false; DISPLAY_WIDTH * DISPLAY_HEIGHT],
            keys: [false; KEY_COUNT],
            quirks,
            rng: XorShift32::default(),
            key_wait: None,
            vblank_wait: false,
        }
    }

    /// Copies `rom` into memory at `PROGRAM_START`.
    pub fn load_rom(&mut self, rom: &[u8]) -> Result<(), Error> {
        if rom.len() > MAX_ROM_SIZE {
            return Err(Error::RomTooLarge {
                size: rom.len(),
                max: MAX_ROM_SIZE,
            });
        }
        let start = PROGRAM_START as usize;
        self.memory[start..start + rom.len()].copy_from_slice(rom);
        Ok(())
    }

    /// Seeds the `CXNN` random number generator.
    pub fn seed_rng(&mut self, seed: u32) {
        self.rng = XorShift32::new(seed);
    }

    /// Updates the state of key `key` (0x0-0xF). Higher values are ignored.
    pub fn set_key(&mut self, key: u8, pressed: bool) {
        if let Some(k) = self.keys.get_mut(key as usize) {
            *k = pressed;
        }
    }

    /// Row-major framebuffer, `DISPLAY_WIDTH * DISPLAY_HEIGHT` pixels.
    pub fn display(&self) -> &[bool; DISPLAY_WIDTH * DISPLAY_HEIGHT] {
        &self.display
    }

    /// Returns whether the pixel at (`x`, `y`) is lit. Out of range
    /// coordinates read as unlit.
    pub fn pixel(&self, x: usize, y: usize) -> bool {
        x < DISPLAY_WIDTH && y < DISPLAY_HEIGHT && self.display[y * DISPLAY_WIDTH + x]
    }

    /// True while the buzzer should sound.
    pub fn sound_active(&self) -> bool {
        self.st > 0
    }

    /// Decrements DT and ST. Call at 60 Hz. Also marks the vertical blank
    /// used by the `display_wait` quirk.
    pub fn tick_timers(&mut self) {
        self.dt = self.dt.saturating_sub(1);
        self.st = self.st.saturating_sub(1);
        self.vblank_wait = false;
    }

    #[inline]
    fn read(&self, addr: u16) -> u8 {
        self.memory[(addr & ADDR_MASK) as usize]
    }

    #[inline]
    fn write(&mut self, addr: u16, value: u8) {
        self.memory[(addr & ADDR_MASK) as usize] = value;
    }

    /// Fetches, decodes and executes one instruction.
    ///
    /// While waiting on `FX0A` or on the display-wait quirk this returns
    /// `Ok(())` without making progress. On error the program counter is
    /// left pointing at the offending instruction.
    pub fn step(&mut self) -> Result<(), Error> {
        if self.vblank_wait {
            return Ok(());
        }
        let addr = self.pc & ADDR_MASK;
        let opcode = u16::from_be_bytes([self.read(addr), self.read(addr.wrapping_add(1))]);
        self.pc = addr.wrapping_add(2) & ADDR_MASK;
        let result = self.execute(opcode, addr);
        if result.is_err() {
            self.pc = addr;
        }
        result
    }

    fn skip_if(&mut self, cond: bool) {
        if cond {
            self.pc = self.pc.wrapping_add(2) & ADDR_MASK;
        }
    }

    fn execute(&mut self, opcode: u16, addr: u16) -> Result<(), Error> {
        let x = ((opcode >> 8) & 0xF) as usize;
        let y = ((opcode >> 4) & 0xF) as usize;
        let n = (opcode & 0xF) as u8;
        let nn = (opcode & 0xFF) as u8;
        let nnn = opcode & 0x0FFF;
        let unknown = Error::UnknownOpcode { opcode, addr };

        match opcode >> 12 {
            0x0 => match opcode {
                // 00E0: clear the display.
                0x00E0 => self.display.fill(false),
                // 00EE: return from subroutine.
                0x00EE => {
                    if self.sp == 0 {
                        return Err(Error::StackUnderflow { addr });
                    }
                    self.sp -= 1;
                    self.pc = self.stack[self.sp];
                }
                // 0NNN: call a machine code routine. Only meaningful on the
                // original hardware; ignored, like most interpreters do.
                _ => {}
            },
            // 1NNN: jump.
            0x1 => self.pc = nnn,
            // 2NNN: call subroutine.
            0x2 => {
                if self.sp == STACK_SIZE {
                    return Err(Error::StackOverflow { addr });
                }
                self.stack[self.sp] = self.pc;
                self.sp += 1;
                self.pc = nnn;
            }
            // 3XNN / 4XNN: skip if VX == / != NN.
            0x3 => self.skip_if(self.v[x] == nn),
            0x4 => self.skip_if(self.v[x] != nn),
            // 5XY0: skip if VX == VY.
            0x5 if n == 0 => self.skip_if(self.v[x] == self.v[y]),
            // 6XNN: VX = NN.
            0x6 => self.v[x] = nn,
            // 7XNN: VX += NN, carry flag untouched.
            0x7 => self.v[x] = self.v[x].wrapping_add(nn),
            0x8 => self.alu(x, y, n).ok_or(unknown)?,
            // 9XY0: skip if VX != VY.
            0x9 if n == 0 => self.skip_if(self.v[x] != self.v[y]),
            // ANNN: I = NNN.
            0xA => self.i = nnn,
            // BNNN: jump to NNN + V0 (BXNN: XNN + VX with the quirk).
            0xB => {
                let offset = if self.quirks.jump_uses_vx {
                    self.v[x]
                } else {
                    self.v[0]
                };
                self.pc = nnn.wrapping_add(u16::from(offset)) & ADDR_MASK;
            }
            // CXNN: VX = random & NN.
            0xC => self.v[x] = self.rng.next_u8() & nn,
            // DXYN: draw sprite.
            0xD => self.draw(x, y, n),
            0xE => match nn {
                // EX9E / EXA1: skip if key VX is / is not pressed.
                0x9E => self.skip_if(self.keys[(self.v[x] & 0xF) as usize]),
                0xA1 => self.skip_if(!self.keys[(self.v[x] & 0xF) as usize]),
                _ => return Err(unknown),
            },
            0xF => match nn {
                0x07 => self.v[x] = self.dt,
                0x0A => self.wait_key(x),
                0x15 => self.dt = self.v[x],
                0x18 => self.st = self.v[x],
                // FX1E: I += VX. VF is not affected (COSMAC VIP behavior).
                0x1E => self.i = self.i.wrapping_add(u16::from(self.v[x])),
                // FX29: I = address of the font glyph for the low nibble of VX.
                0x29 => self.i = FONT_START + u16::from(self.v[x] & 0xF) * FONT_GLYPH_SIZE,
                // FX33: BCD of VX at I, I+1, I+2.
                0x33 => {
                    let value = self.v[x];
                    self.write(self.i, value / 100);
                    self.write(self.i.wrapping_add(1), (value / 10) % 10);
                    self.write(self.i.wrapping_add(2), value % 10);
                }
                // FX55: store V0..=VX at I.
                0x55 => {
                    for r in 0..=x {
                        self.write(self.i.wrapping_add(r as u16), self.v[r]);
                    }
                    if self.quirks.memory_increment_i {
                        self.i = self.i.wrapping_add(x as u16 + 1);
                    }
                }
                // FX65: load V0..=VX from I.
                0x65 => {
                    for r in 0..=x {
                        self.v[r] = self.read(self.i.wrapping_add(r as u16));
                    }
                    if self.quirks.memory_increment_i {
                        self.i = self.i.wrapping_add(x as u16 + 1);
                    }
                }
                _ => return Err(unknown),
            },
            _ => return Err(unknown),
        }
        Ok(())
    }

    /// 8XYN arithmetic and logic group. Returns `None` for unknown N.
    /// VF is always written last, so when X is F the flag wins.
    fn alu(&mut self, x: usize, y: usize, n: u8) -> Option<()> {
        let vx = self.v[x];
        let vy = self.v[y];
        match n {
            0x0 => self.v[x] = vy,
            0x1..=0x3 => {
                self.v[x] = match n {
                    0x1 => vx | vy,
                    0x2 => vx & vy,
                    _ => vx ^ vy,
                };
                if self.quirks.vf_reset {
                    self.v[0xF] = 0;
                }
            }
            0x4 => {
                let (sum, carry) = vx.overflowing_add(vy);
                self.v[x] = sum;
                self.v[0xF] = u8::from(carry);
            }
            0x5 => {
                let (diff, borrow) = vx.overflowing_sub(vy);
                self.v[x] = diff;
                self.v[0xF] = u8::from(!borrow);
            }
            0x7 => {
                let (diff, borrow) = vy.overflowing_sub(vx);
                self.v[x] = diff;
                self.v[0xF] = u8::from(!borrow);
            }
            0x6 | 0xE => {
                let src = if self.quirks.shift_uses_vy { vy } else { vx };
                let (result, flag) = if n == 0x6 {
                    (src >> 1, src & 1)
                } else {
                    (src << 1, src >> 7)
                };
                self.v[x] = result;
                self.v[0xF] = flag;
            }
            _ => return None,
        }
        Some(())
    }

    /// DXYN: XOR an N-row sprite from memory at I onto the display at
    /// (VX, VY). VF is set to 1 if any lit pixel was turned off. The start
    /// position always wraps; pixels past the edge are clipped or wrapped
    /// depending on `Quirks::clip_sprites`.
    fn draw(&mut self, x: usize, y: usize, n: u8) {
        let x0 = self.v[x] as usize % DISPLAY_WIDTH;
        let y0 = self.v[y] as usize % DISPLAY_HEIGHT;
        let clip = self.quirks.clip_sprites;
        let mut collision = false;

        for row in 0..n as usize {
            let mut py = y0 + row;
            if py >= DISPLAY_HEIGHT {
                if clip {
                    break;
                }
                py %= DISPLAY_HEIGHT;
            }
            let bits = self.read(self.i.wrapping_add(row as u16));
            for col in 0..8 {
                if bits & (0x80 >> col) == 0 {
                    continue;
                }
                let mut px = x0 + col;
                if px >= DISPLAY_WIDTH {
                    if clip {
                        break;
                    }
                    px %= DISPLAY_WIDTH;
                }
                let pixel = &mut self.display[py * DISPLAY_WIDTH + px];
                collision |= *pixel;
                *pixel = !*pixel;
            }
        }
        self.v[0xF] = u8::from(collision);
        if self.quirks.display_wait {
            self.vblank_wait = true;
        }
    }

    /// FX0A: block until a key is pressed and then released, then store
    /// it in VX. Implemented by re-executing the instruction until done.
    fn wait_key(&mut self, x: usize) {
        match self.key_wait {
            None => {
                self.key_wait = self.keys.iter().position(|&k| k).map(|k| k as u8);
            }
            Some(key) if !self.keys[key as usize] => {
                self.v[x] = key;
                self.key_wait = None;
                return;
            }
            Some(_) => {}
        }
        // Not finished: rewind so this instruction runs again.
        self.pc = self.pc.wrapping_sub(2) & ADDR_MASK;
    }
}
