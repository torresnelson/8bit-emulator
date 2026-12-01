//! Mapper 9: MMC2 (PxROM; NESdev wiki, "MMC2"). Used by Mike Tyson's
//! Punch-Out!! and Punch-Out!!.
//!
//! Registers (decoded by `addr & $F000`, `$A000-$FFFF`):
//!
//! | Address | Function                                        |
//! |---------|-------------------------------------------------|
//! | `$A000` | 8K PRG bank at `$8000` (bits 0-3)               |
//! | `$B000` | 4K CHR bank at `$0000` when latch 0 is `$FD`    |
//! | `$C000` | 4K CHR bank at `$0000` when latch 0 is `$FE`    |
//! | `$D000` | 4K CHR bank at `$1000` when latch 1 is `$FD`    |
//! | `$E000` | 4K CHR bank at `$1000` when latch 1 is `$FE`    |
//! | `$F000` | mirroring (bit 0: 0 = vertical, 1 = horizontal) |
//!
//! PRG: `$A000-$FFFF` is fixed to the last three 8K banks. 8K PRG RAM at
//! `$6000-$7FFF` exists only on the PlayChoice-10 board; it is mapped
//! here anyway, since no PxROM game touches that range.
//!
//! CHR latches: the PPU reading `$0FD8` or `$0FE8` sets latch 0 to `$FD`
//! or `$FE`; reading anywhere in `$1FD8-$1FDF` or `$1FE8-$1FEF` sets
//! latch 1. Latch 0 thus only reacts to row 0 of tiles `$FD`/`$FE` (high
//! plane), latch 1 to every row. The latch changes after the triggering
//! byte is fetched, so the trigger tile itself still comes from the old
//! bank. The PPU announces each address through
//! [`Mapper::notify_ppu_a12`] just before reading it, so the board
//! remembers the last address and applies its trigger when the next
//! address appears.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use super::{CartMemory, Mapper, PRG_BANK_8K};
use crate::Error;
use crate::cartridge::{Header, Mirroring};

/// 4K CHR bank.
const CHR_BANK_4K: usize = 4 * 1024;

#[derive(Debug, Clone)]
pub struct Mmc2 {
    /// `$A000`: 8K PRG bank at `$8000` (4 bits).
    prg_bank: u8,
    /// `$B000`, `$C000`, `$D000`, `$E000`: 4K CHR banks (5 bits each),
    /// indexed by `window * 2 + latch_is_fe`.
    chr_banks: [u8; 4],
    /// Latch per 4K window: `true` = `$FE`, `false` = `$FD`.
    latch_fe: [bool; 2],
    /// `$F000` bit 0.
    horizontal: bool,
    /// Last PPU address seen; its latch trigger (if any) applies once the
    /// next address appears, i.e. after its byte was read.
    last_ppu_addr: u16,
}

impl Mmc2 {
    /// Power-on register contents are unspecified on hardware; this starts
    /// with every bank 0, both latches at `$FE` and vertical mirroring.
    pub fn new(_header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        let size = mem.prg_rom.len();
        if size == 0 || !size.is_multiple_of(PRG_BANK_8K) {
            return Err(Error::UnsupportedPrgSize { size });
        }
        Ok(Mmc2 {
            prg_bank: 0,
            chr_banks: [0; 4],
            latch_fe: [true; 2],
            horizontal: false,
            last_ppu_addr: 0,
        })
    }

    /// 8K PRG bank mapped at `addr` (`$8000-$FFFF`).
    fn prg_bank(&self, mem: &CartMemory, addr: u16) -> usize {
        let banks = mem.prg_banks(PRG_BANK_8K);
        match (addr >> 13) & 0x03 {
            0 => usize::from(self.prg_bank),
            n => (banks + usize::from(n)).saturating_sub(4),
        }
    }

    /// 4K CHR bank mapped at `addr` (`$0000-$1FFF`).
    fn chr_bank(&self, addr: u16) -> usize {
        let window = usize::from(addr >> 12) & 1;
        usize::from(self.chr_banks[window * 2 + usize::from(self.latch_fe[window])])
    }

    /// Latch update caused by the PPU reading `addr`, if any.
    fn trigger(addr: u16) -> Option<(usize, bool)> {
        match addr & 0x3FFF {
            0x0FD8 => Some((0, false)),
            0x0FE8 => Some((0, true)),
            0x1FD8..=0x1FDF => Some((1, false)),
            0x1FE8..=0x1FEF => Some((1, true)),
            _ => None,
        }
    }

    /// Latch values, `$FD` or `$FE` (for tests and debuggers).
    pub fn latches(&self) -> [u8; 2] {
        self.latch_fe.map(|fe| if fe { 0xFE } else { 0xFD })
    }
}

impl Mapper for Mmc2 {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x6000..=0x7FFF => mem.prg_ram_read(addr),
            0x8000..=0xFFFF => mem.prg_read(PRG_BANK_8K, self.prg_bank(mem, addr), addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        match addr {
            0x6000..=0x7FFF => mem.prg_ram_write(addr, value),
            0xA000..=0xAFFF => self.prg_bank = value & 0x0F,
            0xB000..=0xEFFF => {
                self.chr_banks[usize::from((addr >> 12) - 0xB)] = value & 0x1F;
            }
            0xF000..=0xFFFF => self.horizontal = value & 0x01 != 0,
            _ => {}
        }
    }

    fn chr_read(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.chr_read(CHR_BANK_4K, self.chr_bank(addr), addr)
    }

    fn chr_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        mem.chr_write(CHR_BANK_4K, self.chr_bank(addr), addr, value);
    }

    fn mirroring(&self, _mem: &CartMemory) -> Mirroring {
        if self.horizontal {
            Mirroring::Horizontal
        } else {
            Mirroring::Vertical
        }
    }

    fn notify_ppu_a12(&mut self, addr: u16, _ppu_cycle: u64) {
        if let Some((window, fe)) = Self::trigger(self.last_ppu_addr) {
            self.latch_fe[window] = fe;
        }
        self.last_ppu_addr = addr & 0x3FFF;
    }
}

impl Snapshot for Mmc2 {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.prg_bank);
        for &bank in &self.chr_banks {
            w.write_u8(bank);
        }
        for &fe in &self.latch_fe {
            w.write_bool(fe);
        }
        w.write_bool(self.horizontal);
        w.write_u16(self.last_ppu_addr);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.prg_bank = r.read_u8()?;
        ensure(self.prg_bank <= 0x0F, "MMC2 PRG bank")?;
        for bank in &mut self.chr_banks {
            *bank = r.read_u8()?;
            ensure(*bank <= 0x1F, "MMC2 CHR bank")?;
        }
        for fe in &mut self.latch_fe {
            *fe = r.read_bool()?;
        }
        self.horizontal = r.read_bool()?;
        self.last_ppu_addr = r.read_u16()?;
        ensure(self.last_ppu_addr <= 0x3FFF, "MMC2 PPU address")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Format;
    use alloc::vec::Vec;

    const PRG_BANKS: usize = 8;
    const CHR_BANKS: usize = 32;

    /// PRG bank `b` is filled with `b`, CHR 4K bank `b` with `0x40 + b`.
    fn build() -> (Mmc2, CartMemory) {
        let header = Header {
            format: Format::INes,
            mapper: 9,
            submapper: 0,
            prg_rom_size: PRG_BANKS * PRG_BANK_8K,
            chr_rom_size: CHR_BANKS * CHR_BANK_4K,
            mirroring: Mirroring::Horizontal,
            battery: false,
            trainer: false,
        };
        let mem = CartMemory {
            prg_rom: (0..PRG_BANKS)
                .flat_map(|b| core::iter::repeat_n(b as u8, PRG_BANK_8K))
                .collect(),
            chr: (0..CHR_BANKS)
                .flat_map(|b| core::iter::repeat_n(0x40 + b as u8, CHR_BANK_4K))
                .collect::<Vec<u8>>(),
            chr_is_ram: false,
            prg_ram: alloc::vec![0; 8192],
            mirroring: Mirroring::Horizontal,
        };
        (Mmc2::new(&header, &mem).unwrap(), mem)
    }

    /// Selects 4K CHR banks 1-4 for `$B000-$E000`.
    fn set_chr(m: &mut Mmc2, mem: &mut CartMemory) {
        for (i, addr) in [0xB000, 0xC000, 0xD000, 0xE000].into_iter().enumerate() {
            m.cpu_write(mem, addr, i as u8 + 1);
        }
    }

    /// What the PPU does for one fetch: announce, then read.
    fn fetch(m: &mut Mmc2, mem: &CartMemory, addr: u16) -> u8 {
        m.notify_ppu_a12(addr, 0);
        m.chr_read(mem, addr)
    }

    #[test]
    fn mmc2_rejects_bad_prg_size() {
        let (_, mut mem) = build();
        mem.prg_rom.truncate(PRG_BANK_8K + 1);
        let header = Header {
            format: Format::INes,
            mapper: 9,
            submapper: 0,
            prg_rom_size: PRG_BANK_8K + 1,
            chr_rom_size: 0,
            mirroring: Mirroring::Vertical,
            battery: false,
            trainer: false,
        };
        assert!(Mmc2::new(&header, &mem).is_err());
    }

    #[test]
    fn mmc2_switches_8000_and_fixes_last_three_banks() {
        let (mut m, mut mem) = build();
        let banks = |m: &Mmc2, mem: &CartMemory| {
            [0x8000, 0x9FFF, 0xA000, 0xC000, 0xFFFF].map(|a| m.cpu_read(mem, a).unwrap())
        };
        assert_eq!(banks(&m, &mem), [0, 0, 5, 6, 7]);
        m.cpu_write(&mut mem, 0xA000, 3);
        assert_eq!(banks(&m, &mem), [3, 3, 5, 6, 7]);
        // Any address in $A000-$AFFF; upper bits ignored; wraps at the ROM.
        m.cpu_write(&mut mem, 0xAFFF, 0xF9);
        assert_eq!(banks(&m, &mem), [1, 1, 5, 6, 7]);
        // $8000-$9FFF writes do nothing.
        m.cpu_write(&mut mem, 0x8000, 2);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(1));
    }

    #[test]
    fn mmc2_prg_ram_and_mirroring() {
        let (mut m, mut mem) = build();
        m.cpu_write(&mut mem, 0x6123, 0x5A);
        assert_eq!(m.cpu_read(&mem, 0x6123), Some(0x5A));
        assert_eq!(m.cpu_read(&mem, 0x5000), None);
        assert_eq!(m.mirroring(&mem), Mirroring::Vertical);
        m.cpu_write(&mut mem, 0xF000, 0x01);
        assert_eq!(m.mirroring(&mem), Mirroring::Horizontal);
        m.cpu_write(&mut mem, 0xFFFF, 0xFE);
        assert_eq!(m.mirroring(&mem), Mirroring::Vertical);
    }

    #[test]
    fn mmc2_chr_registers_follow_latches() {
        let (mut m, mut mem) = build();
        set_chr(&mut m, &mut mem);
        // Power-on latches are $FE: $C000 (2) and $E000 (4).
        assert_eq!(m.latches(), [0xFE, 0xFE]);
        assert_eq!(m.chr_read(&mem, 0x0000), 0x42);
        assert_eq!(m.chr_read(&mem, 0x1000), 0x44);
        fetch(&mut m, &mem, 0x0FD8);
        fetch(&mut m, &mem, 0x1FD8);
        m.notify_ppu_a12(0x2000, 0);
        assert_eq!(m.latches(), [0xFD, 0xFD]);
        assert_eq!(m.chr_read(&mem, 0x0FFF), 0x41);
        assert_eq!(m.chr_read(&mem, 0x1FFF), 0x43);
        // Bank numbers use 5 bits and wrap at the CHR size.
        m.cpu_write(&mut mem, 0xB000, 0xFF);
        assert_eq!(m.chr_read(&mem, 0x0000), 0x40 + 31);
        // CHR ROM ignores writes.
        m.chr_write(&mut mem, 0x0000, 0);
        assert_eq!(m.chr_read(&mem, 0x0000), 0x40 + 31);
    }

    #[test]
    fn mmc2_latch_changes_after_the_triggering_fetch() {
        let (mut m, mut mem) = build();
        set_chr(&mut m, &mut mem);
        // The trigger byte itself still comes from the $FE bank.
        assert_eq!(fetch(&mut m, &mem, 0x1FD8), 0x44);
        assert_eq!(m.latches(), [0xFE, 0xFE]);
        // The next fetch (here a nametable byte) sees the new latch.
        m.notify_ppu_a12(0x2000, 0);
        assert_eq!(m.latches(), [0xFE, 0xFD]);
        assert_eq!(m.chr_read(&mem, 0x1000), 0x43);
        assert_eq!(fetch(&mut m, &mem, 0x0FD8), 0x42);
        assert_eq!(fetch(&mut m, &mem, 0x0000), 0x41);
        // And back: $0FE8 / $1FE8.
        fetch(&mut m, &mem, 0x0FE8);
        assert_eq!(fetch(&mut m, &mem, 0x1FE8), 0x43);
        assert_eq!(fetch(&mut m, &mem, 0x1000), 0x44);
        assert_eq!(m.latches(), [0xFE, 0xFE]);
    }

    #[test]
    fn mmc2_latch_0_exact_address_latch_1_range() {
        let (mut m, _) = build();
        let after = |m: &mut Mmc2, addr: u16| {
            m.notify_ppu_a12(addr, 0);
            m.notify_ppu_a12(0x2000, 0);
            m.latches()
        };
        // Latch 0: only $0FD8 and $0FE8 (row 0 of the high plane).
        for addr in [0x0FD0, 0x0FD7, 0x0FD9, 0x0FDF, 0x0FE0, 0x0FE9] {
            assert_eq!(after(&mut m, addr), [0xFE, 0xFE], "{addr:04X}");
        }
        assert_eq!(after(&mut m, 0x0FD8), [0xFD, 0xFE]);
        for addr in [0x0FE7, 0x0FE9, 0x0FEF, 0x1FE8] {
            assert_eq!(after(&mut m, addr)[0], 0xFD, "{addr:04X}");
        }
        assert_eq!(after(&mut m, 0x0FE8), [0xFE, 0xFE]);
        // Latch 1: every row of the high plane, $1FD8-$1FDF / $1FE8-$1FEF.
        for addr in [0x1FD0, 0x1FD7, 0x1FE0, 0x1FE7, 0x1FF0, 0x0FD9] {
            assert_eq!(after(&mut m, addr), [0xFE, 0xFE], "{addr:04X}");
        }
        for row in 0..8 {
            assert_eq!(after(&mut m, 0x1FD8 + row), [0xFE, 0xFD], "row {row}");
            assert_eq!(after(&mut m, 0x1FE8 + row), [0xFE, 0xFE], "row {row}");
        }
    }

    #[test]
    fn mmc2_state_rejects_out_of_range_values() {
        let (mut m, mut mem) = build();
        set_chr(&mut m, &mut mem);
        let mut w = StateWriter::new();
        m.save(&mut w);
        let state = w.finish();
        let mut copy = build().0;
        let mut r = StateReader::new(&state);
        copy.load(&mut r).unwrap();
        r.finish().unwrap();
        assert_eq!(copy.chr_banks, m.chr_banks);
        for (pos, value) in [(0, 0x10), (1, 0x20), (4, 0x20)] {
            let mut bad = state.clone();
            bad[pos] = value;
            let mut r = StateReader::new(&bad);
            assert!(build().0.load(&mut r).is_err(), "byte {pos}");
        }
    }
}
