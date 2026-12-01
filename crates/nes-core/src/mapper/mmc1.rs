//! Mapper 1: MMC1 (SxROM; NESdev wiki, "MMC1").
//!
//! Registers are written through a 5-bit serial shift register. The
//! fifth write to `$8000-$FFFF` commits the value to the register chosen
//! by address bits 14-13: `$8000` control, `$A000` CHR bank 0, `$C000`
//! CHR bank 1, `$E000` PRG bank. A write with bit 7 set clears the shift
//! register and ORs `$0C` into the control register (PRG mode 3).
//!
//! The chip ignores a write on the CPU cycle right after another write,
//! which makes read-modify-write instructions act as one write. The core
//! is instruction-stepped, so [`Mapper::begin_instruction`] stamps each
//! instruction and a second write carrying the same stamp (the second
//! write of an RMW) is dropped. Distinct instructions never write on
//! adjacent cycles, so this matches the hardware rule.
//!
//! SUROM (more than 256K of PRG): CHR bank 0 bit 4 selects the 256K
//! half. SOROM/SXROM PRG RAM banking is not implemented; the 8K of PRG
//! RAM is enabled by bit 4 of the PRG register (set = disabled).

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use super::{CartMemory, Mapper, PRG_BANK_16K};
use crate::Error;
use crate::cartridge::{Header, Mirroring};

const CHR_BANK_4K: usize = 4 * 1024;
const PRG_256K: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub struct Mmc1 {
    shift: u8,
    shift_count: u8,
    control: u8,
    chr0: u8,
    chr1: u8,
    prg: u8,
    /// Stamp of the current instruction (see [`Mapper::begin_instruction`]).
    stamp: u64,
    /// Stamp of the last write to `$8000-$FFFF`.
    last_write: Option<u64>,
}

impl Mmc1 {
    pub fn new(header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        if mem.prg_rom.is_empty() || !header.prg_rom_size.is_multiple_of(PRG_BANK_16K) {
            return Err(Error::UnsupportedPrgSize {
                size: header.prg_rom_size,
            });
        }
        Ok(Mmc1 {
            shift: 0,
            shift_count: 0,
            control: 0x0C,
            chr0: 0,
            chr1: 0,
            prg: 0,
            stamp: 0,
            last_write: None,
        })
    }

    fn ram_enabled(&self) -> bool {
        self.prg & 0x10 == 0
    }

    /// 16K PRG bank mapped at `$8000` (`high == false`) or `$C000`;
    /// the caller wraps it at the ROM size.
    fn prg_bank(&self, mem: &CartMemory, high: bool) -> usize {
        let big = mem.prg_rom.len() > PRG_256K;
        let outer = if big {
            usize::from(self.chr0 & 0x10)
        } else {
            0
        };
        let last = if big {
            outer | 0x0F
        } else {
            mem.prg_banks(PRG_BANK_16K) - 1
        };
        let sel = usize::from(self.prg & 0x0F);
        match (self.control >> 2) & 3 {
            // 32K mode: the low bit is ignored.
            0 | 1 => outer | (sel & 0x0E) | usize::from(high),
            2 if high => outer | sel,
            2 => outer,
            _ if high => last,
            _ => outer | sel,
        }
    }

    fn chr_bank(&self, addr: u16) -> usize {
        if self.control & 0x10 == 0 {
            // 8K mode: the low bit of CHR bank 0 is ignored.
            usize::from(self.chr0 & 0x1E) | usize::from(addr >= 0x1000)
        } else if addr < 0x1000 {
            usize::from(self.chr0)
        } else {
            usize::from(self.chr1)
        }
    }

    fn serial_write(&mut self, addr: u16, value: u8) {
        if value & 0x80 != 0 {
            self.shift = 0;
            self.shift_count = 0;
            self.control |= 0x0C;
            return;
        }
        self.shift = (self.shift >> 1) | ((value & 1) << 4);
        self.shift_count += 1;
        if self.shift_count == 5 {
            let v = self.shift;
            match (addr >> 13) & 3 {
                0 => self.control = v,
                1 => self.chr0 = v,
                2 => self.chr1 = v,
                _ => self.prg = v,
            }
            self.shift = 0;
            self.shift_count = 0;
        }
    }
}

impl Mapper for Mmc1 {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x6000..=0x7FFF if self.ram_enabled() => mem.prg_ram_read(addr),
            0x8000..=0xFFFF => mem.prg_read(PRG_BANK_16K, self.prg_bank(mem, addr >= 0xC000), addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        match addr {
            0x6000..=0x7FFF if self.ram_enabled() => mem.prg_ram_write(addr, value),
            0x8000..=0xFFFF => {
                let ignored = self.last_write == Some(self.stamp);
                self.last_write = Some(self.stamp);
                if !ignored {
                    self.serial_write(addr, value);
                }
            }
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
        match self.control & 3 {
            0 => Mirroring::SingleScreenLower,
            1 => Mirroring::SingleScreenUpper,
            2 => Mirroring::Vertical,
            _ => Mirroring::Horizontal,
        }
    }

    fn begin_instruction(&mut self, cpu_cycle: u64) {
        self.stamp = cpu_cycle;
    }
}

impl Snapshot for Mmc1 {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.shift);
        w.write_u8(self.shift_count);
        w.write_u8(self.control);
        w.write_u8(self.chr0);
        w.write_u8(self.chr1);
        w.write_u8(self.prg);
        w.write_u64(self.stamp);
        w.write_bool(self.last_write.is_some());
        w.write_u64(self.last_write.unwrap_or(0));
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.shift = r.read_u8()?;
        self.shift_count = r.read_u8()?;
        ensure(self.shift_count < 5, "MMC1 shift count")?;
        self.control = r.read_u8()?;
        self.chr0 = r.read_u8()?;
        self.chr1 = r.read_u8()?;
        self.prg = r.read_u8()?;
        self.stamp = r.read_u64()?;
        let has_last = r.read_bool()?;
        let last = r.read_u64()?;
        self.last_write = has_last.then_some(last);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Format;
    use alloc::vec;
    use alloc::vec::Vec;

    fn prg(banks: usize) -> Vec<u8> {
        (0..banks)
            .flat_map(|b| vec![b as u8; PRG_BANK_16K])
            .collect()
    }

    fn chr(banks: usize) -> Vec<u8> {
        (0..banks)
            .flat_map(|b| vec![b as u8; CHR_BANK_4K])
            .collect()
    }

    fn header(prg_rom_size: usize, chr_rom_size: usize) -> Header {
        Header {
            format: Format::INes,
            mapper: 1,
            submapper: 0,
            prg_rom_size,
            chr_rom_size,
            mirroring: Mirroring::Horizontal,
            battery: false,
            trainer: false,
        }
    }

    fn build(prg_banks: usize, chr: Vec<u8>) -> (Mmc1, CartMemory, u64) {
        let h = header(prg_banks * PRG_BANK_16K, chr.len());
        let mem = CartMemory {
            prg_rom: prg(prg_banks),
            chr_is_ram: chr.is_empty(),
            chr: if chr.is_empty() { vec![0; 8192] } else { chr },
            prg_ram: vec![0; 8192],
            mirroring: Mirroring::Horizontal,
        };
        (Mmc1::new(&h, &mem).unwrap(), mem, 0)
    }

    fn rom(prg_banks: usize) -> (Mmc1, CartMemory, u64) {
        build(prg_banks, chr(8))
    }

    /// Writes a 5-bit value serially, one write per instruction.
    fn load(m: &mut Mmc1, mem: &mut CartMemory, t: &mut u64, addr: u16, value: u8) {
        for i in 0..5 {
            *t += 4;
            m.begin_instruction(*t);
            m.cpu_write(mem, addr, (value >> i) & 1);
        }
    }

    #[test]
    fn rejects_bad_prg_size() {
        let (_, mem, _) = rom(2);
        assert!(Mmc1::new(&header(PRG_BANK_16K + 1, 0), &mem).is_err());
    }

    #[test]
    fn power_on_state() {
        let (m, mem, _) = rom(8);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(0));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(7));
        assert_eq!(m.mirroring(&mem), Mirroring::SingleScreenLower);
        assert_eq!(m.cpu_read(&mem, 0x5000), None);
    }

    #[test]
    fn shift_register_commits_on_fifth_write() {
        let (mut m, mut mem, mut t) = rom(8);
        for i in 0..4 {
            t += 4;
            m.begin_instruction(t);
            m.cpu_write(&mut mem, 0xE000, (3 >> i) & 1);
        }
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(0));
        t += 4;
        m.begin_instruction(t);
        m.cpu_write(&mut mem, 0xE000, 0);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(3));
    }

    #[test]
    fn reset_clears_shift_and_sets_prg_mode3() {
        let (mut m, mut mem, mut t) = rom(8);
        load(&mut m, &mut mem, &mut t, 0x8000, 0b00000); // PRG mode 0
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(1));
        for v in [1, 1, 0x80] {
            t += 4;
            m.begin_instruction(t);
            m.cpu_write(&mut mem, 0xA000, v);
        }
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(7));
        // The partial shift was cleared: five fresh writes are needed.
        load(&mut m, &mut mem, &mut t, 0xE000, 2);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(2));
    }

    #[test]
    fn prg_modes() {
        let (mut m, mut mem, mut t) = rom(8);
        load(&mut m, &mut mem, &mut t, 0x8000, 0b00000);
        load(&mut m, &mut mem, &mut t, 0xE000, 3);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(2));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(3));
        load(&mut m, &mut mem, &mut t, 0x8000, 0b00100);
        load(&mut m, &mut mem, &mut t, 0xE000, 4);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(4));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(5));
        load(&mut m, &mut mem, &mut t, 0x8000, 0b01000);
        load(&mut m, &mut mem, &mut t, 0xE000, 5);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(0));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(5));
        load(&mut m, &mut mem, &mut t, 0x8000, 0b01100);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(5));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(7));
    }

    #[test]
    fn mirroring_modes() {
        let (mut m, mut mem, mut t) = rom(2);
        for (v, want) in [
            (0, Mirroring::SingleScreenLower),
            (1, Mirroring::SingleScreenUpper),
            (2, Mirroring::Vertical),
            (3, Mirroring::Horizontal),
        ] {
            load(&mut m, &mut mem, &mut t, 0x8000, 0x0C | v);
            assert_eq!(m.mirroring(&mem), want);
        }
    }

    #[test]
    fn chr_4k_mode() {
        let (mut m, mut mem, mut t) = rom(2);
        load(&mut m, &mut mem, &mut t, 0x8000, 0b10000);
        load(&mut m, &mut mem, &mut t, 0xA000, 3);
        load(&mut m, &mut mem, &mut t, 0xC000, 6);
        assert_eq!(m.chr_read(&mem, 0x0000), 3);
        assert_eq!(m.chr_read(&mem, 0x0FFF), 3);
        assert_eq!(m.chr_read(&mem, 0x1000), 6);
        assert_eq!(m.chr_read(&mem, 0x1FFF), 6);
    }

    #[test]
    fn chr_8k_mode_ignores_low_bit_and_bank1() {
        let (mut m, mut mem, mut t) = rom(2);
        load(&mut m, &mut mem, &mut t, 0x8000, 0b00000);
        load(&mut m, &mut mem, &mut t, 0xA000, 5);
        load(&mut m, &mut mem, &mut t, 0xC000, 1);
        assert_eq!(m.chr_read(&mem, 0x0000), 4);
        assert_eq!(m.chr_read(&mem, 0x1000), 5);
    }

    #[test]
    fn chr_rom_read_only_chr_ram_writable() {
        let (mut m, mut mem, _) = rom(2);
        m.chr_write(&mut mem, 0x0010, 0xAA);
        assert_eq!(m.chr_read(&mem, 0x0010), 0);
        let (mut m, mut mem, mut t) = build(2, Vec::new());
        m.chr_write(&mut mem, 0x0010, 0xAA);
        m.chr_write(&mut mem, 0x1010, 0xBB);
        assert_eq!(m.chr_read(&mem, 0x0010), 0xAA);
        assert_eq!(m.chr_read(&mem, 0x1010), 0xBB);
        // 4K mode: CHR bank 0 = 1 maps the second 4K of RAM at $0000.
        load(&mut m, &mut mem, &mut t, 0x8000, 0b10000);
        load(&mut m, &mut mem, &mut t, 0xA000, 1);
        assert_eq!(m.chr_read(&mem, 0x0010), 0xBB);
    }

    #[test]
    fn prg_ram_enable_bit() {
        let (mut m, mut mem, mut t) = rom(2);
        m.cpu_write(&mut mem, 0x6000, 0x42);
        assert_eq!(m.cpu_read(&mem, 0x6000), Some(0x42));
        load(&mut m, &mut mem, &mut t, 0xE000, 0x10);
        assert_eq!(m.cpu_read(&mem, 0x6000), None);
        m.cpu_write(&mut mem, 0x6000, 0x99);
        load(&mut m, &mut mem, &mut t, 0xE000, 0x00);
        assert_eq!(m.cpu_read(&mem, 0x6000), Some(0x42));
    }

    #[test]
    fn writes_in_the_same_instruction_are_ignored() {
        let (mut m, mut mem, _) = rom(8);
        // RMW: two writes in one instruction count once.
        m.begin_instruction(10);
        m.cpu_write(&mut mem, 0xE000, 1);
        m.cpu_write(&mut mem, 0xE000, 1);
        for t in [20, 22, 24] {
            m.begin_instruction(t);
            m.cpu_write(&mut mem, 0xE000, 0);
        }
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(0), "only 4 writes counted");
        m.begin_instruction(26);
        m.cpu_write(&mut mem, 0xE000, 0);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(1));
    }

    #[test]
    fn ignored_reset_write_does_not_reset() {
        let (mut m, mut mem, _) = rom(8);
        m.begin_instruction(10);
        m.cpu_write(&mut mem, 0xE000, 0);
        m.cpu_write(&mut mem, 0x8000, 0x80);
        assert_eq!(m.shift_count, 1);
    }

    #[test]
    fn surom_outer_bank_selects_256k_half() {
        let (mut m, mut mem, mut t) = build(32, Vec::new());
        load(&mut m, &mut mem, &mut t, 0xE000, 2);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(2));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(15));
        load(&mut m, &mut mem, &mut t, 0xA000, 0x10);
        assert_eq!(m.cpu_read(&mem, 0x8000), Some(18));
        assert_eq!(m.cpu_read(&mem, 0xC000), Some(31));
    }
}
