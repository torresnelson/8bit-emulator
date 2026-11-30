//! Sound register storage (`$FF10-$FF3F`) until the APU is implemented.
//!
//! Registers keep what was written and read back with the hardware's
//! read masks (write-only bits and unused bits read 1), so games that
//! read-modify-write them behave. No sound is produced and the NR52
//! channel status bits read 0.
//!
//! Reference: Pan Docs, "Audio Registers"; blargg's `dmg_sound` register
//! read-back table.

/// OR masks for `$FF10-$FF2F` reads.
const READ_MASK: [u8; 0x20] = [
    0x80, 0x3F, 0x00, 0xFF, 0xBF, // NR10-NR14
    0xFF, 0x3F, 0x00, 0xFF, 0xBF, // unused, NR21-NR24
    0x7F, 0xFF, 0x9F, 0xFF, 0xBF, // NR30-NR34
    0xFF, 0xFF, 0x00, 0x00, 0xBF, // unused, NR41-NR44
    0x00, 0x00, 0x70, // NR50-NR52
    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, // $FF27-$FF2F
];

/// NR registers and wave RAM.
#[derive(Debug, Clone)]
pub struct ApuRegs {
    regs: [u8; 0x20],
    wave: [u8; 0x10],
}

impl Default for ApuRegs {
    fn default() -> Self {
        Self::new()
    }
}

impl ApuRegs {
    /// Post-boot values (sound on, NR50 = `$77`, NR51 = `$F3`).
    pub fn new() -> Self {
        let mut regs = [0u8; 0x20];
        regs[0x00] = 0x80;
        regs[0x01] = 0xBF;
        regs[0x02] = 0xF3;
        regs[0x04] = 0xBF;
        regs[0x06] = 0x3F;
        regs[0x09] = 0xBF;
        regs[0x0A] = 0x7F;
        regs[0x0B] = 0xFF;
        regs[0x0C] = 0x9F;
        regs[0x0E] = 0xBF;
        regs[0x10] = 0xFF;
        regs[0x13] = 0xBF;
        regs[0x14] = 0x77;
        regs[0x15] = 0xF3;
        regs[0x16] = 0x80;
        ApuRegs {
            regs,
            wave: [0; 0x10],
        }
    }

    fn powered(&self) -> bool {
        self.regs[0x16] & 0x80 != 0
    }

    /// Reads `$FF10-$FF3F`.
    pub fn read(&self, addr: u16) -> u8 {
        match addr {
            0xFF10..=0xFF2F => {
                let i = usize::from(addr - 0xFF10);
                self.regs[i] | READ_MASK[i]
            }
            0xFF30..=0xFF3F => self.wave[usize::from(addr - 0xFF30)],
            _ => 0xFF,
        }
    }

    /// Writes `$FF10-$FF3F`. While NR52 bit 7 is clear, only NR52 and wave
    /// RAM accept writes; turning power off clears NR10-NR51.
    pub fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0xFF26 => {
                if value & 0x80 == 0 {
                    self.regs[..0x16].fill(0);
                }
                self.regs[0x16] = value & 0x80;
            }
            0xFF10..=0xFF25 if self.powered() => self.regs[usize::from(addr - 0xFF10)] = value,
            0xFF30..=0xFF3F => self.wave[usize::from(addr - 0xFF30)] = value,
            _ => {}
        }
    }
}
