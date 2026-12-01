//! The bitmap unit: `PLOT`, `RPIX` and the two pixel write caches
//! (fullsnes "GSU-n Bitmap I/O Ports" and "Pixel-Cache").
//!
//! The screen is SNES character data at `SCBR * $400` in Game Pak RAM.
//! Tiles are numbered in columns for the 128/160/192 pixel heights
//! (`(x / 8) * height / 8 + y / 8`) or in the 16x16 OBJ arrangement
//! (`POR.OBJ` or `SCMR` height 3). Each tile row is stored as SNES
//! bitplanes: planes 0/1 at `+0/+1`, 2/3 at `+$10/+$11`, 4/5 at
//! `+$20/+$21`, 6/7 at `+$30/+$31`.
//!
//! `PLOT` writes into the primary cache, one 8-pixel row with a flag
//! per plotted pixel. Moving to another row, or filling all eight
//! pixels, hands the row to the secondary cache, whose previous row is
//! written to RAM first (merged with the RAM contents when not every
//! pixel was plotted). `RPIX` flushes both caches and reads a pixel
//! back from RAM.

use crate::{Gsu, GsuBus, por, scmr};

impl Gsu {
    /// Bits per pixel from `SCMR.MD`: 2, 4, 4 (reserved mode) or 8.
    fn bpp(&self) -> u32 {
        match self.scmr & scmr::MD {
            0 => 2,
            1 | 2 => 4,
            _ => 8,
        }
    }

    /// RAM offset of the tile row holding pixel (`x`, `y`): character
    /// number times the tile size, plus `SCBR * $400`, plus 2 per row.
    fn tile_row(&self, x: u8, y: u8) -> u32 {
        let (x, y) = (u32::from(x), u32::from(y));
        let height = if self.por & por::OBJ != 0 {
            3
        } else {
            ((self.scmr & scmr::HT0) >> 2) | ((self.scmr & scmr::HT1) >> 4)
        };
        let cn = match height {
            0 => ((x & 0xF8) << 1) + ((y & 0xF8) >> 3),
            1 => ((x & 0xF8) << 1) + ((x & 0xF8) >> 1) + ((y & 0xF8) >> 3),
            2 => ((x & 0xF8) << 1) + (x & 0xF8) + ((y & 0xF8) >> 3),
            _ => ((y & 0x80) << 2) + ((x & 0x80) << 1) + ((y & 0x78) << 1) + ((x & 0x78) >> 3),
        };
        cn * self.bpp() * 8 + u32::from(self.scbr) * 0x400 + (y & 7) * 2
    }

    /// Offset of bitplane byte `n` of a tile row.
    fn plane(n: u32) -> u32 {
        ((n >> 1) << 4) + (n & 1)
    }

    /// `PLOT` at (`x`, `y`) with `COLR`, through the pixel cache.
    pub(crate) fn plot<M: GsuBus>(&mut self, mem: &mut M, x: u8, y: u8) {
        let md = self.scmr & scmr::MD;
        if self.por & por::TRANSPARENT == 0 {
            let visible = if md == 3 && self.por & por::FREEZE_HIGH == 0 {
                self.colr != 0
            } else {
                self.colr & 0x0F != 0
            };
            if !visible {
                return;
            }
        }
        let mut color = self.colr;
        if self.por & por::DITHER != 0 && md != 3 {
            if (x ^ y) & 1 != 0 {
                color >>= 4;
            }
            color &= 0x0F;
        }

        let offset = (u16::from(y) << 5) + u16::from(x >> 3);
        if self.pixel[0].offset != offset {
            self.move_primary(mem);
            self.pixel[0].offset = offset;
        }
        let bit = (x & 7) ^ 7;
        self.pixel[0].data[usize::from(bit)] = color;
        self.pixel[0].bitpend |= 1 << bit;
        if self.pixel[0].bitpend == 0xFF {
            self.move_primary(mem);
        }
    }

    /// Hands the primary cache row to the secondary cache, writing the
    /// secondary row to RAM first.
    fn move_primary<M: GsuBus>(&mut self, mem: &mut M) {
        self.flush_pixel_cache(mem, 1);
        self.pixel[1] = self.pixel[0];
        self.pixel[0].bitpend = 0;
    }

    /// Writes pixel cache `i` to RAM (nothing when no pixel is pending).
    pub(crate) fn flush_pixel_cache<M: GsuBus>(&mut self, mem: &mut M, i: usize) {
        let cache = self.pixel[i & 1];
        if cache.bitpend == 0 {
            return;
        }
        self.sync_ram_buffer(mem);
        let x = (cache.offset << 3) as u8;
        let y = (cache.offset >> 5) as u8;
        let row = self.tile_row(x, y);
        let cost = self.mem_cost();
        for n in 0..self.bpp() {
            let addr = (row + Self::plane(n)) & 0x1_FFFF;
            let mut data = 0u8;
            for (bit, &c) in cache.data.iter().enumerate() {
                data |= ((c >> n) & 1) << bit;
            }
            if cache.bitpend != 0xFF {
                self.tick(mem, cost);
                data &= cache.bitpend;
                data |= mem.ram_read(addr) & !cache.bitpend;
            }
            self.tick(mem, cost);
            mem.ram_write(addr, data);
        }
        self.pixel[i & 1].bitpend = 0;
    }

    /// `RPIX`: flushes both pixel caches, then reads pixel (`x`, `y`)
    /// from RAM.
    pub(crate) fn rpix<M: GsuBus>(&mut self, mem: &mut M, x: u8, y: u8) -> u8 {
        self.flush_pixel_cache(mem, 1);
        self.flush_pixel_cache(mem, 0);
        let row = self.tile_row(x, y);
        let bit = (x & 7) ^ 7;
        let cost = self.mem_cost();
        let mut v = 0u8;
        for n in 0..self.bpp() {
            self.tick(mem, cost);
            let byte = mem.ram_read((row + Self::plane(n)) & 0x1_FFFF);
            v |= ((byte >> bit) & 1) << n;
        }
        v
    }
}
