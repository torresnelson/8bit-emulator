//! Save-state support: [`Snapshot`] for [`Gsu`].
//!
//! Layout: R0-R15, SFR, the prefix registers, the bank, cache base and
//! I/O registers, `COLR`/`POR`, the pipeline byte, the `SBK` address,
//! the ROM and RAM buffers, the code cache and its line flags, both
//! pixel caches, then the catch-up budget. The Game Pak RAM is not part
//! of the chip; the cartridge saves it.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use crate::{Gsu, PixelCache};

/// Largest overshoot one instruction can leave in the budget (an 8 bpp
/// `RPIX` flushing two partial rows plus a cache line fill is about
/// 400 master cycles).
const MAX_OVERSHOOT: i64 = 4096;

impl Snapshot for Gsu {
    fn save(&self, w: &mut StateWriter) {
        for &r in &self.r {
            w.write_u16(r);
        }
        w.write_u16(self.sfr());
        w.write_u8(self.sreg);
        w.write_u8(self.dreg);
        for v in [
            self.pbr,
            self.rombr,
            self.rambr,
            self.bramr,
            self.cfgr,
            self.scbr,
            self.clsr,
            self.scmr,
            self.vcr,
            self.colr,
            self.por,
            self.pipeline,
        ] {
            w.write_u8(v);
        }
        w.write_u16(self.cbr);
        w.write_u16(self.ramaddr);
        w.write_u32(self.rom_wait);
        w.write_u8(self.romdr);
        w.write_u32(self.ram_wait);
        w.write_u16(self.ram_wait_addr);
        w.write_u8(self.ramdr);
        w.write_array(&self.cache);
        w.write_u32(self.cache_valid);
        for p in &self.pixel {
            w.write_u16(p.offset);
            w.write_u8(p.bitpend);
            w.write_array(&p.data);
        }
        w.write_i64(self.budget);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        for v in &mut self.r {
            *v = r.read_u16()?;
        }
        let sfr = r.read_u16()?;
        self.set_sfr(sfr);
        self.sreg = r.read_u8()?;
        self.dreg = r.read_u8()?;
        ensure(self.sreg < 16 && self.dreg < 16, "GSU prefix register")?;
        for v in [
            &mut self.pbr,
            &mut self.rombr,
            &mut self.rambr,
            &mut self.bramr,
            &mut self.cfgr,
            &mut self.scbr,
            &mut self.clsr,
            &mut self.scmr,
            &mut self.vcr,
            &mut self.colr,
            &mut self.por,
            &mut self.pipeline,
        ] {
            *v = r.read_u8()?;
        }
        ensure(
            self.pbr < 0x80 && self.rombr < 0x80 && self.rambr < 2,
            "GSU bank register",
        )?;
        ensure(
            self.bramr < 2 && self.clsr < 2 && self.por < 0x20,
            "GSU I/O register",
        )?;
        self.cbr = r.read_u16()?;
        ensure(self.cbr & 0x0F == 0, "GSU cache base")?;
        self.ramaddr = r.read_u16()?;
        self.rom_wait = r.read_u32()?;
        self.romdr = r.read_u8()?;
        self.ram_wait = r.read_u32()?;
        self.ram_wait_addr = r.read_u16()?;
        self.ramdr = r.read_u8()?;
        ensure(self.rom_wait <= 6 && self.ram_wait <= 6, "GSU buffer delay")?;
        r.read_array_into(&mut self.cache)?;
        self.cache_valid = r.read_u32()?;
        for p in &mut self.pixel {
            let offset = r.read_u16()?;
            ensure(offset < 0x2000, "GSU pixel cache row")?;
            let bitpend = r.read_u8()?;
            let mut data = [0; 8];
            r.read_array_into(&mut data)?;
            *p = PixelCache {
                offset,
                bitpend,
                data,
            };
        }
        self.budget = r.read_i64()?;
        ensure(
            (-MAX_OVERSHOOT..=0).contains(&self.budget),
            "GSU cycle budget",
        )?;
        self.r14_modified = false;
        self.r15_modified = false;
        self.elapsed = 0;
        Ok(())
    }
}
