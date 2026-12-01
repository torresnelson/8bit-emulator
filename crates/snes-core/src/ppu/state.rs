//! Save-state support: [`Snapshot`] for [`Ppu`].
//!
//! Layout: VRAM, CGRAM, OAM, every register and write latch in
//! declaration order, the counter latches and status flags, then the
//! frame layout and the frame buffer rows in use (interlaced frames
//! keep the other field's rows from the previous frame, so the picture
//! is part of the state). `pal` comes from the cartridge and the line
//! buffers are scratch space, so neither is stored.

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};

use super::{MAX_WIDTH, OAM_SIZE, Ppu, SCREEN_WIDTH, VRAM_WORDS};

fn write_u16s(w: &mut StateWriter, values: &[u16]) {
    for &v in values {
        w.write_u16(v);
    }
}

fn read_u16s(r: &mut StateReader<'_>, out: &mut [u16]) -> Result<(), StateError> {
    for v in out {
        *v = r.read_u16()?;
    }
    Ok(())
}

fn write_i16s(w: &mut StateWriter, values: &[i16]) {
    for &v in values {
        w.write_i16(v);
    }
}

fn read_i16s(r: &mut StateReader<'_>, out: &mut [i16]) -> Result<(), StateError> {
    for v in out {
        *v = r.read_i16()?;
    }
    Ok(())
}

impl Snapshot for Ppu {
    fn save(&self, w: &mut StateWriter) {
        write_u16s(w, &self.vram);
        write_u16s(w, &self.cgram);
        w.write_array(&self.oam);

        w.write_u8(self.inidisp);
        w.write_u8(self.obsel);
        w.write_u16(self.oam_base);
        w.write_u16(self.oam_addr);
        w.write_u8(self.oam_latch);
        w.write_u8(self.bgmode);
        w.write_u8(self.mosaic);
        w.write_array(&self.bg_sc);
        w.write_array(&self.bg_nba);
        write_u16s(w, &self.bg_hofs);
        write_u16s(w, &self.bg_vofs);
        w.write_u8(self.bgofs_latch1);
        w.write_u8(self.bgofs_latch2);
        w.write_u8(self.vmain);
        w.write_u16(self.vmadd);
        w.write_u16(self.vram_latch);
        w.write_u8(self.m7sel);
        write_i16s(w, &self.m7);
        write_i16s(w, &self.m7_center);
        write_i16s(w, &self.m7_ofs);
        w.write_u8(self.m7_latch);
        w.write_u16(self.cg_addr);
        w.write_u8(self.cg_latch);
        w.write_array(&self.wsel);
        w.write_array(&self.wh);
        for v in [
            self.wbglog,
            self.wobjlog,
            self.tm,
            self.ts,
            self.tmw,
            self.tsw,
            self.cgwsel,
            self.cgadsub,
        ] {
            w.write_u8(v);
        }
        w.write_u16(self.fixed_color);
        w.write_u8(self.setini);

        w.write_u16(self.h_latch);
        w.write_u16(self.v_latch);
        w.write_bool(self.ophct_hi);
        w.write_bool(self.opvct_hi);
        w.write_bool(self.counters_latched);
        w.write_u8(self.ppu1_mdr);
        w.write_u8(self.ppu2_mdr);
        w.write_bool(self.range_over);
        w.write_bool(self.time_over);
        w.write_bool(self.field);

        w.write_bool(self.width == MAX_WIDTH);
        w.write_bool(self.frame_interlace);
        w.write_bool(self.both_fields);
        w.write_bool(self.frame_hires);
        w.write_bool(self.frame_ready);
        w.write_u64(self.frame_count);
        for &p in &self.frame[..self.stored_rows() * self.width] {
            w.write_u32(p);
        }
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        read_u16s(r, &mut self.vram[..VRAM_WORDS])?;
        read_u16s(r, &mut self.cgram)?;
        r.read_array_into(&mut self.oam[..OAM_SIZE])?;

        self.inidisp = r.read_u8()?;
        self.obsel = r.read_u8()?;
        self.oam_base = r.read_u16()?;
        self.oam_addr = r.read_u16()?;
        ensure(self.oam_addr < 0x400, "OAM address")?;
        self.oam_latch = r.read_u8()?;
        self.bgmode = r.read_u8()?;
        self.mosaic = r.read_u8()?;
        self.bg_sc = r.read_array()?;
        self.bg_nba = r.read_array()?;
        read_u16s(r, &mut self.bg_hofs)?;
        read_u16s(r, &mut self.bg_vofs)?;
        self.bgofs_latch1 = r.read_u8()?;
        self.bgofs_latch2 = r.read_u8()?;
        self.vmain = r.read_u8()?;
        self.vmadd = r.read_u16()?;
        self.vram_latch = r.read_u16()?;
        self.m7sel = r.read_u8()?;
        read_i16s(r, &mut self.m7)?;
        read_i16s(r, &mut self.m7_center)?;
        read_i16s(r, &mut self.m7_ofs)?;
        self.m7_latch = r.read_u8()?;
        self.cg_addr = r.read_u16()?;
        ensure(self.cg_addr < 0x200, "CGRAM address")?;
        self.cg_latch = r.read_u8()?;
        self.wsel = r.read_array()?;
        self.wh = r.read_array()?;
        for v in [
            &mut self.wbglog,
            &mut self.wobjlog,
            &mut self.tm,
            &mut self.ts,
            &mut self.tmw,
            &mut self.tsw,
            &mut self.cgwsel,
            &mut self.cgadsub,
        ] {
            *v = r.read_u8()?;
        }
        self.fixed_color = r.read_u16()?;
        self.setini = r.read_u8()?;

        self.h_latch = r.read_u16()?;
        self.v_latch = r.read_u16()?;
        self.ophct_hi = r.read_bool()?;
        self.opvct_hi = r.read_bool()?;
        self.counters_latched = r.read_bool()?;
        self.ppu1_mdr = r.read_u8()?;
        self.ppu2_mdr = r.read_u8()?;
        self.range_over = r.read_bool()?;
        self.time_over = r.read_bool()?;
        self.field = r.read_bool()?;

        self.width = if r.read_bool()? {
            MAX_WIDTH
        } else {
            SCREEN_WIDTH
        };
        self.frame_interlace = r.read_bool()?;
        self.both_fields = r.read_bool()?;
        self.frame_hires = r.read_bool()?;
        self.frame_ready = r.read_bool()?;
        self.frame_count = r.read_u64()?;
        let used = self.stored_rows() * self.width;
        for p in &mut self.frame[..used] {
            *p = r.read_u32()?;
        }
        Ok(())
    }
}
