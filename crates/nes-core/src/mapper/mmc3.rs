//! Mapper 4: MMC3 (TxROM boards; NESdev wiki, "MMC3").
//!
//! Registers (decoded by `addr & $E001`):
//!
//! | Address | Even                         | Odd                          |
//! |---------|------------------------------|------------------------------|
//! | `$8000` | bank select                  | bank data (R0-R7)            |
//! | `$A000` | mirroring (0 = V, 1 = H)     | PRG RAM enable / protect     |
//! | `$C000` | IRQ latch                    | IRQ reload                   |
//! | `$E000` | IRQ disable + acknowledge    | IRQ enable                   |
//!
//! PRG: four 8K windows. `$E000` is fixed to the last bank; bank select
//! bit 6 picks whether R6 sits at `$8000` (second-last bank at `$C000`)
//! or at `$C000` (second-last bank at `$8000`); R7 is always at `$A000`.
//!
//! CHR: two 2K windows (R0, R1, low bit ignored) and four 1K windows
//! (R2-R5). Bank select bit 7 swaps the `$0000` and `$1000` halves.
//!
//! IRQ: the scanline counter is clocked by rising edges of PPU A12 that
//! follow a period of A12 low (the real chip counts M2 falling edges
//! while A12 is low, so short low pulses between sprite fetches are
//! filtered out). On a clock the counter is reloaded from the latch when
//! it is 0 or a reload was requested, otherwise decremented. With the
//! default "new" (Sharp, MMC3B/C) behavior an IRQ is raised whenever the
//! counter is 0 after the clock; the "old" (NEC, MMC3A) behavior only
//! raises it when the counter became 0 by decrementing or by an explicit
//! reload, so a latch of 0 fires once instead of on every scanline. NES
//! 2.0 submapper 4 selects the old behavior.

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::{CHR_BANK_1K, CartMemory, Mapper, PRG_BANK_8K};
use crate::Error;
use crate::cartridge::{Header, Mirroring};

/// Minimum number of PPU dots A12 must stay low before a rising edge
/// clocks the IRQ counter. The chip needs about three M2 falling edges
/// (three CPU cycles, nine dots); the BG fetch pattern keeps A12 low for
/// only 4 dots between pattern fetches, and the PPU reports a line's
/// sprite fetches as one burst with no low time at all.
pub const A12_LOW_FILTER_DOTS: u64 = 10;

/// When the MMC3 scanline counter raises its IRQ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrqBehavior {
    /// Sharp MMC3B/MMC3C: IRQ whenever the counter is 0 after a clock.
    New,
    /// NEC MMC3A: IRQ only when the counter changes to 0 (by decrement or
    /// by a reload requested through `$C001`).
    Old,
}

#[derive(Debug, Clone)]
pub struct Mmc3 {
    /// `$8000`: bits 0-2 register index, bit 6 PRG mode, bit 7 CHR A12
    /// inversion.
    bank_select: u8,
    /// R0-R7.
    banks: [u8; 8],
    /// Mirroring set through `$A000`; ignored on four-screen boards.
    mirroring: Mirroring,
    four_screen: bool,
    prg_ram_enabled: bool,
    prg_ram_write_protect: bool,
    irq_latch: u8,
    irq_counter: u8,
    irq_reload: bool,
    irq_enabled: bool,
    irq_pending: bool,
    irq_behavior: IrqBehavior,
    /// Whether the last PPU address seen had A12 set.
    a12_high: bool,
    /// PPU dot at which A12 was first seen low after being high.
    a12_low_since: u64,
}

impl Mmc3 {
    /// Builds the board with the Sharp ("new") IRQ behavior, or the NEC
    /// ("old") one for NES 2.0 submapper 4 (MMC3A). Power-on
    /// register contents are unspecified on hardware; like most emulators
    /// this starts with PRG mode 0, R6 = 0, R7 = 1 (so the reset vector in
    /// the fixed last bank sees a sane layout), PRG RAM enabled and the
    /// header's mirroring until the game writes `$A000`.
    pub fn new(header: &Header, mem: &CartMemory) -> Result<Self, Error> {
        let size = mem.prg_rom.len();
        if size == 0 || !size.is_multiple_of(PRG_BANK_8K) {
            return Err(Error::UnsupportedPrgSize { size });
        }
        Ok(Mmc3 {
            bank_select: 0,
            banks: [0, 2, 4, 5, 6, 7, 0, 1],
            mirroring: header.mirroring,
            four_screen: header.mirroring == Mirroring::FourScreen,
            prg_ram_enabled: true,
            prg_ram_write_protect: false,
            irq_latch: 0,
            irq_counter: 0,
            irq_reload: false,
            irq_enabled: false,
            irq_pending: false,
            irq_behavior: if header.submapper == 4 {
                IrqBehavior::Old
            } else {
                IrqBehavior::New
            },
            a12_high: false,
            a12_low_since: 0,
        })
    }

    /// Selects the IRQ revision (see [`IrqBehavior`]).
    pub fn with_irq_behavior(mut self, behavior: IrqBehavior) -> Self {
        self.irq_behavior = behavior;
        self
    }

    /// Current value of the scanline counter (for tests and debuggers).
    pub fn irq_counter(&self) -> u8 {
        self.irq_counter
    }

    /// 8K PRG bank mapped at `addr` (`$8000-$FFFF`).
    fn prg_bank(&self, mem: &CartMemory, addr: u16) -> usize {
        let last = mem.prg_banks(PRG_BANK_8K) - 1;
        let second_last = last.saturating_sub(1);
        let swap = self.bank_select & 0x40 != 0;
        match (addr >> 13) & 0x03 {
            0 if swap => second_last,
            0 => usize::from(self.banks[6]),
            1 => usize::from(self.banks[7]),
            2 if swap => usize::from(self.banks[6]),
            2 => second_last,
            _ => last,
        }
    }

    /// 1K CHR bank mapped at `addr` (`$0000-$1FFF`).
    fn chr_bank(&self, addr: u16) -> usize {
        let addr = if self.bank_select & 0x80 != 0 {
            addr ^ 0x1000
        } else {
            addr
        };
        let slot = usize::from((addr >> 10) & 0x07);
        let bank = match slot {
            0 => self.banks[0] & 0xFE,
            1 => self.banks[0] | 0x01,
            2 => self.banks[1] & 0xFE,
            3 => self.banks[1] | 0x01,
            _ => self.banks[slot - 2],
        };
        usize::from(bank)
    }

    /// One scanline counter clock (a filtered A12 rising edge).
    fn clock_counter(&mut self) {
        let before = self.irq_counter;
        let reloaded = self.irq_reload;
        if self.irq_counter == 0 || self.irq_reload {
            self.irq_counter = self.irq_latch;
        } else {
            self.irq_counter -= 1;
        }
        self.irq_reload = false;
        let fire = match self.irq_behavior {
            IrqBehavior::New => self.irq_counter == 0,
            IrqBehavior::Old => self.irq_counter == 0 && (before != 0 || reloaded),
        };
        if fire && self.irq_enabled {
            self.irq_pending = true;
        }
    }
}

impl Mapper for Mmc3 {
    fn cpu_read(&self, mem: &CartMemory, addr: u16) -> Option<u8> {
        match addr {
            0x6000..=0x7FFF if self.prg_ram_enabled => mem.prg_ram_read(addr),
            0x8000..=0xFFFF => mem.prg_read(PRG_BANK_8K, self.prg_bank(mem, addr), addr),
            _ => None,
        }
    }

    fn cpu_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        match (addr & 0xE001, addr) {
            (_, 0x6000..=0x7FFF) => {
                if self.prg_ram_enabled && !self.prg_ram_write_protect {
                    mem.prg_ram_write(addr, value);
                }
            }
            (_, 0x0000..=0x7FFF) => {}
            (0x8000, _) => self.bank_select = value,
            (0x8001, _) => self.banks[usize::from(self.bank_select & 0x07)] = value,
            (0xA000, _) => {
                if !self.four_screen {
                    self.mirroring = if value & 0x01 != 0 {
                        Mirroring::Horizontal
                    } else {
                        Mirroring::Vertical
                    };
                }
            }
            (0xA001, _) => {
                self.prg_ram_enabled = value & 0x80 != 0;
                self.prg_ram_write_protect = value & 0x40 != 0;
            }
            (0xC000, _) => self.irq_latch = value,
            (0xC001, _) => {
                self.irq_counter = 0;
                self.irq_reload = true;
            }
            (0xE000, _) => {
                self.irq_enabled = false;
                self.irq_pending = false;
            }
            _ => self.irq_enabled = true, // $E001
        }
    }

    fn chr_read(&self, mem: &CartMemory, addr: u16) -> u8 {
        mem.chr_read(CHR_BANK_1K, self.chr_bank(addr), addr)
    }

    fn chr_write(&mut self, mem: &mut CartMemory, addr: u16, value: u8) {
        mem.chr_write(CHR_BANK_1K, self.chr_bank(addr), addr, value);
    }

    fn mirroring(&self, _mem: &CartMemory) -> Mirroring {
        self.mirroring
    }

    fn irq_pending(&self) -> bool {
        self.irq_pending
    }

    fn notify_ppu_a12(&mut self, addr: u16, ppu_cycle: u64) {
        let high = addr & 0x1000 != 0;
        if high && !self.a12_high {
            // A PPU reset may restart the dot counter; treat a backwards
            // jump as no low time rather than wrapping.
            if ppu_cycle.saturating_sub(self.a12_low_since) >= A12_LOW_FILTER_DOTS {
                self.clock_counter();
            }
        } else if !high && self.a12_high {
            self.a12_low_since = ppu_cycle;
        }
        self.a12_high = high;
    }
}

/// The IRQ revision and the four-screen wiring come from the header and
/// are not saved. `a12_low_since` is a PPU dot count, which the PPU
/// saves too, so the A12 filter carries over a load.
impl Snapshot for Mmc3 {
    fn save(&self, w: &mut StateWriter) {
        w.write_u8(self.bank_select);
        w.write_array(&self.banks);
        w.write_u8(self.mirroring.to_u8());
        w.write_bool(self.prg_ram_enabled);
        w.write_bool(self.prg_ram_write_protect);
        w.write_u8(self.irq_latch);
        w.write_u8(self.irq_counter);
        w.write_bool(self.irq_reload);
        w.write_bool(self.irq_enabled);
        w.write_bool(self.irq_pending);
        w.write_bool(self.a12_high);
        w.write_u64(self.a12_low_since);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        self.bank_select = r.read_u8()?;
        self.banks = r.read_array()?;
        self.mirroring = Mirroring::from_u8(r.read_u8()?)?;
        self.prg_ram_enabled = r.read_bool()?;
        self.prg_ram_write_protect = r.read_bool()?;
        self.irq_latch = r.read_u8()?;
        self.irq_counter = r.read_u8()?;
        self.irq_reload = r.read_bool()?;
        self.irq_enabled = r.read_bool()?;
        self.irq_pending = r.read_bool()?;
        self.a12_high = r.read_bool()?;
        self.a12_low_since = r.read_u64()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::cartridge::{Cartridge, HEADER_SIZE};

    const PRG_8K_BANKS: usize = 16;
    const CHR_1K_BANKS: usize = 128;

    /// MMC3 image: 128K PRG (8K bank `n` filled with `n`) and 128K CHR
    /// (1K bank `n` filled with `n`), or 8K CHR RAM when `chr_ram`.
    fn image(flags6: u8, chr_ram: bool) -> Vec<u8> {
        let chr_8k = if chr_ram { 0 } else { CHR_1K_BANKS / 8 };
        let mut data = vec![0u8; HEADER_SIZE];
        data[0..4].copy_from_slice(b"NES\x1A");
        data[4] = (PRG_8K_BANKS / 2) as u8;
        data[5] = chr_8k as u8;
        data[6] = 0x40 | flags6;
        for bank in 0..PRG_8K_BANKS {
            data.extend(core::iter::repeat_n(bank as u8, PRG_BANK_8K));
        }
        for bank in 0..chr_8k * 8 {
            data.extend(core::iter::repeat_n(bank as u8, CHR_BANK_1K));
        }
        data
    }

    fn cart(flags6: u8) -> Cartridge {
        Cartridge::from_ines(&image(flags6, false)).unwrap()
    }

    /// A bare board plus its memory, for inspecting the counter.
    fn board(behavior: IrqBehavior) -> (Mmc3, CartMemory) {
        let data = image(0, false);
        let header = Header::parse(&data).unwrap();
        let mem = Cartridge::from_ines(&data).unwrap().mem;
        let mmc3 = Mmc3::new(&header, &mem)
            .unwrap()
            .with_irq_behavior(behavior);
        (mmc3, mem)
    }

    fn set_bank(cart: &mut Cartridge, select: u8, register: u8, value: u8) {
        cart.cpu_write(0x8000, select | register);
        cart.cpu_write(0x8001, value);
    }

    fn prg_layout(cart: &Cartridge) -> [u8; 4] {
        [0x8000, 0xA000, 0xC000, 0xE000].map(|a| cart.cpu_read(a + 0x123).unwrap())
    }

    fn chr_layout(cart: &Cartridge) -> [u8; 8] {
        core::array::from_fn(|i| cart.chr_read(i as u16 * 0x400 + 0x3FF))
    }

    /// One counter clock: A12 low at `cycle`, high 20 dots later.
    fn clock(mmc3: &mut Mmc3, cycle: &mut u64) {
        mmc3.notify_ppu_a12(0x0000, *cycle);
        mmc3.notify_ppu_a12(0x1000, *cycle + 20);
        *cycle += 341;
    }

    #[test]
    fn registered_as_mapper_4() {
        let cart = cart(0);
        assert_eq!(cart.header.mapper, 4);
        assert!(!cart.irq_pending());
    }

    #[test]
    fn submapper_4_selects_old_irq_behavior() {
        let mut data = image(0, false);
        data[7] = 0x08; // NES 2.0
        data[8] = 0x40; // submapper 4
        let header = Header::parse(&data).unwrap();
        let mem = Cartridge::from_ines(&data).unwrap().mem;
        let mmc3 = Mmc3::new(&header, &mem).unwrap();
        assert_eq!(mmc3.irq_behavior, IrqBehavior::Old);
        let (mmc3, _) = board(IrqBehavior::New);
        assert_eq!(mmc3.irq_behavior, IrqBehavior::New);
    }

    #[test]
    fn rejects_empty_prg() {
        let mut data = image(0, false);
        data[4] = 0;
        assert_eq!(
            Cartridge::from_ines(&data).unwrap_err(),
            Error::UnsupportedPrgSize { size: 0 }
        );
    }

    #[test]
    fn prg_mode_0_and_1() {
        let mut cart = cart(0);
        // Power-on: R6 = 0, R7 = 1.
        assert_eq!(prg_layout(&cart), [0, 1, 14, 15]);
        set_bank(&mut cart, 0x00, 6, 3);
        set_bank(&mut cart, 0x00, 7, 9);
        assert_eq!(prg_layout(&cart), [3, 9, 14, 15]);
        // Mode 1: R6 moves to $C000, second-last bank to $8000.
        cart.cpu_write(0x8000, 0x40);
        assert_eq!(prg_layout(&cart), [14, 9, 3, 15]);
        // Bank numbers wrap at the ROM size (16 banks).
        set_bank(&mut cart, 0x40, 6, 0x3F);
        set_bank(&mut cart, 0x40, 7, 0x12);
        assert_eq!(prg_layout(&cart), [14, 2, 15, 15]);
    }

    #[test]
    fn registers_are_decoded_by_addr_and_e001() {
        let mut cart = cart(0);
        // $9FFE is bank select, $9FFF bank data.
        cart.cpu_write(0x9FFE, 6);
        cart.cpu_write(0x9FFF, 5);
        assert_eq!(prg_layout(&cart), [5, 1, 14, 15]);
    }

    #[test]
    fn chr_banks_and_a12_inversion() {
        let mut cart = cart(0);
        for (r, v) in [0x11, 0x20, 40, 41, 42, 43].into_iter().enumerate() {
            set_bank(&mut cart, 0, r as u8, v);
        }
        // R0/R1 are 2K banks: the low bit is ignored.
        assert_eq!(chr_layout(&cart), [0x10, 0x11, 0x20, 0x21, 40, 41, 42, 43]);
        cart.cpu_write(0x8000, 0x80);
        assert_eq!(chr_layout(&cart), [40, 41, 42, 43, 0x10, 0x11, 0x20, 0x21]);
        // Bank numbers wrap at the CHR size (128 banks).
        set_bank(&mut cart, 0x80, 2, 0x80 | 7);
        assert_eq!(cart.chr_read(0x0000), 7);
    }

    #[test]
    fn chr_ram_is_banked_and_writable() {
        let mut cart = Cartridge::from_ines(&image(0, true)).unwrap();
        // 8K RAM = 8 banks; map bank 3 at $1000 and write through it.
        set_bank(&mut cart, 0, 2, 3);
        cart.chr_write(0x1005, 0xAB);
        // Inverted, R2 shows at $0000.
        cart.cpu_write(0x8000, 0x80);
        assert_eq!(cart.chr_read(0x0005), 0xAB);
        // R0 (banks 0/1, now at $1000) never saw the write.
        assert_eq!(cart.chr_read(0x1005), 0);
    }

    #[test]
    fn chr_rom_ignores_writes() {
        let mut cart = cart(0);
        cart.chr_write(0x0000, 0xFF);
        assert_eq!(cart.chr_read(0x0000), 0);
    }

    #[test]
    fn mirroring_register() {
        let mut cart = cart(0);
        cart.cpu_write(0xA000, 1);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        cart.cpu_write(0xA000, 0);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        cart.cpu_write(0xBFFE, 1);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    }

    #[test]
    fn four_screen_ignores_mirroring_register() {
        let mut cart = cart(0x08);
        assert_eq!(cart.mirroring(), Mirroring::FourScreen);
        cart.cpu_write(0xA000, 1);
        assert_eq!(cart.mirroring(), Mirroring::FourScreen);
    }

    #[test]
    fn prg_ram_enable_and_write_protect() {
        let mut cart = cart(0);
        cart.cpu_write(0x6000, 0x12);
        assert_eq!(cart.cpu_read(0x6000), Some(0x12));
        // Enabled and write protected: reads work, writes are dropped.
        cart.cpu_write(0xA001, 0xC0);
        cart.cpu_write(0x6000, 0x34);
        assert_eq!(cart.cpu_read(0x6000), Some(0x12));
        // Disabled: open bus, writes dropped.
        cart.cpu_write(0xA001, 0x00);
        assert_eq!(cart.cpu_read(0x7FFF), None);
        cart.cpu_write(0x6000, 0x56);
        cart.cpu_write(0xA001, 0x80);
        assert_eq!(cart.cpu_read(0x6000), Some(0x12));
        cart.cpu_write(0x7FFF, 0x78);
        assert_eq!(cart.cpu_read(0x7FFF), Some(0x78));
        // Nothing below $6000.
        assert_eq!(cart.cpu_read(0x5000), None);
    }

    #[test]
    fn counter_reloads_decrements_and_fires() {
        let (mut mmc3, mut mem) = board(IrqBehavior::New);
        let mut cycle = 100;
        mmc3.cpu_write(&mut mem, 0xC000, 2);
        mmc3.cpu_write(&mut mem, 0xC001, 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        let mut seen = Vec::new();
        for _ in 0..4 {
            clock(&mut mmc3, &mut cycle);
            seen.push((mmc3.irq_counter(), mmc3.irq_pending()));
        }
        // Reload, decrement, decrement to 0 => IRQ; the level stays
        // asserted through the next reload until acknowledged.
        assert_eq!(seen, [(2, false), (1, false), (0, true), (2, true)]);
        mmc3.cpu_write(&mut mem, 0xE000, 0);
        assert!(!mmc3.irq_pending());
        // Disabled: the counter still runs but raises nothing.
        clock(&mut mmc3, &mut cycle);
        clock(&mut mmc3, &mut cycle);
        assert_eq!(mmc3.irq_counter(), 0);
        assert!(!mmc3.irq_pending());
        // $E001 does not raise a pending IRQ by itself.
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        assert!(!mmc3.irq_pending());
        for _ in 0..3 {
            clock(&mut mmc3, &mut cycle);
        }
        assert!(mmc3.irq_pending());
    }

    #[test]
    fn latch_change_applies_on_next_reload() {
        let (mut mmc3, mut mem) = board(IrqBehavior::New);
        let mut cycle = 100;
        mmc3.cpu_write(&mut mem, 0xC000, 5);
        mmc3.cpu_write(&mut mem, 0xC001, 0);
        clock(&mut mmc3, &mut cycle);
        mmc3.cpu_write(&mut mem, 0xC000, 1);
        clock(&mut mmc3, &mut cycle);
        assert_eq!(mmc3.irq_counter(), 4);
        // $C001 clears the counter and forces a reload on the next clock.
        mmc3.cpu_write(&mut mem, 0xC001, 0);
        assert_eq!(mmc3.irq_counter(), 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        clock(&mut mmc3, &mut cycle);
        assert_eq!(mmc3.irq_counter(), 1);
        assert!(!mmc3.irq_pending());
        clock(&mut mmc3, &mut cycle);
        assert!(mmc3.irq_pending());
    }

    #[test]
    fn latch_zero_new_fires_every_clock_old_fires_once() {
        for (behavior, expected) in [
            (IrqBehavior::New, [true, true, true]),
            (IrqBehavior::Old, [true, false, false]),
        ] {
            let (mut mmc3, mut mem) = board(behavior);
            mmc3.cpu_write(&mut mem, 0xC000, 0);
            mmc3.cpu_write(&mut mem, 0xC001, 0);
            mmc3.cpu_write(&mut mem, 0xE001, 0);
            let mut cycle = 100;
            for (i, want) in expected.into_iter().enumerate() {
                clock(&mut mmc3, &mut cycle);
                assert_eq!(mmc3.irq_pending(), want, "{behavior:?} clock {i}");
                assert_eq!(mmc3.irq_counter(), 0);
                mmc3.cpu_write(&mut mem, 0xE000, 0);
                mmc3.cpu_write(&mut mem, 0xE001, 0);
            }
        }
    }

    #[test]
    fn old_behavior_fires_on_decrement_to_zero() {
        let (mut mmc3, mut mem) = board(IrqBehavior::Old);
        let mut cycle = 100;
        mmc3.cpu_write(&mut mem, 0xC000, 1);
        mmc3.cpu_write(&mut mem, 0xC001, 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        clock(&mut mmc3, &mut cycle);
        assert!(!mmc3.irq_pending());
        clock(&mut mmc3, &mut cycle);
        assert!(mmc3.irq_pending());
    }

    #[test]
    fn a12_filter_ignores_short_low_pulses() {
        let (mut mmc3, mut mem) = board(IrqBehavior::New);
        // Latch 0 with the new behavior: every counted edge raises an IRQ.
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        // First rise after power-on (low since dot 0) counts.
        mmc3.notify_ppu_a12(0x1000, 300);
        assert!(mmc3.irq_pending());
        mmc3.cpu_write(&mut mem, 0xE000, 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        // A sprite burst reported at one dot, alternating tables.
        for _ in 0..8 {
            mmc3.notify_ppu_a12(0x0FF0, 400);
            mmc3.notify_ppu_a12(0x1FF0, 400);
        }
        // BG at $1000: nametable and attribute fetches keep A12 low for 4
        // dots before each pattern fetch.
        for tile in 0..34u64 {
            mmc3.notify_ppu_a12(0x2000, 500 + tile * 8);
            mmc3.notify_ppu_a12(0x23C0, 502 + tile * 8);
            mmc3.notify_ppu_a12(0x1000, 504 + tile * 8);
            mmc3.notify_ppu_a12(0x1008, 506 + tile * 8);
        }
        assert!(!mmc3.irq_pending());
        // One dot short of the filter: ignored; at the filter: counted.
        mmc3.notify_ppu_a12(0x0000, 1000);
        mmc3.notify_ppu_a12(0x1000, 1000 + A12_LOW_FILTER_DOTS - 1);
        assert!(!mmc3.irq_pending());
        mmc3.notify_ppu_a12(0x0000, 2000);
        mmc3.notify_ppu_a12(0x1000, 2000 + A12_LOW_FILTER_DOTS);
        assert!(mmc3.irq_pending());
    }

    #[test]
    fn a12_low_time_counts_from_first_low_access() {
        let (mut mmc3, mut mem) = board(IrqBehavior::New);
        mmc3.notify_ppu_a12(0x1000, 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        // Repeated low accesses do not restart the low timer.
        mmc3.notify_ppu_a12(0x0000, 100);
        mmc3.notify_ppu_a12(0x0000, 105);
        mmc3.notify_ppu_a12(0x0000, 108);
        mmc3.notify_ppu_a12(0x1000, 110);
        assert!(mmc3.irq_pending());
        // A high-to-high access is not an edge.
        mmc3.cpu_write(&mut mem, 0xE000, 0);
        mmc3.cpu_write(&mut mem, 0xE001, 0);
        mmc3.notify_ppu_a12(0x1FFF, 500);
        assert!(!mmc3.irq_pending());
    }
}
