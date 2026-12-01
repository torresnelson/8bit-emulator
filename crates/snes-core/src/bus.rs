//! The 24-bit A-bus, the B-bus, the CPU I/O registers and the master
//! clock timing (H/V counters, NMI, IRQ, auto-joypad, HDMA triggers).
//!
//! References: fullsnes ("SNES Memory Map", "SNES I/O Map", "SNES Timings"),
//! anomie's timing doc, SNESdev wiki ("Timing", "MMIO registers").
//!
//! Timing model: the caller (the 65816 in wave 2) advances the bus with
//! [`SnesBus::step`] by the master cycles each access costs
//! ([`SnesBus::memory_speed`]). [`SnesBus::read`] and [`SnesBus::write`]
//! do not move the clock. Events inside a line, at master cycle `hm`
//! (0-1363):
//!
//! | `hm`  | Event                                                     |
//! |-------|-----------------------------------------------------------|
//! | 2     | VBlank start line: VBlank and `RDNMI` flags, NMI          |
//! | 10    | V IRQ (`NMITIMEN` bits 5-4 = `10`)                        |
//! | 12    | line 0: HDMA init                                         |
//! | 130   | VBlank start line: auto-joypad read (busy 4224 cycles)    |
//! | `HTIME * 4 + 14` | H IRQ (`01`, or `11` on line `VTIME`)          |
//! | 1096  | HBlank start (`HVBJOY` bit 6 until `hm` 4)                |
//! | 1104  | visible line: render; lines before VBlank: HDMA transfer  |
//!
//! A line is 1364 master cycles (340 dots, dots 323 and 327 are 6
//! cycles long), except line 240 of odd NTSC non-interlaced frames (1360).
//! A frame is 262 lines (NTSC) or 312 (PAL); VBlank starts at line 225
//! (240 with overscan) and ends at line 0.

use alloc::vec;
use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter, ensure};
use snes_dsp1::{Dsp1, Dsp1Map, Dsp1Port};
use snes_superfx::{GamePak, Gsu, ROM_VECTORS};

use crate::apu_port::{ApuLatches, ApuPort};
use crate::cartridge::{CartAddr, Cartridge, Region};
use crate::dma::DmaChannel;
use crate::joypad::Joypad;
use crate::ppu::{Ppu, inidisp};

/// Size of the work RAM.
pub const WRAM_SIZE: usize = 128 * 1024;
/// Master cycles per scanline.
pub const MASTER_CYCLES_PER_LINE: u32 = 1364;
/// Dots (H counter values) per scanline.
pub const DOTS_PER_LINE: u16 = 340;
/// Scanlines per NTSC frame.
pub const LINES_NTSC: u16 = 262;
/// Scanlines per PAL frame.
pub const LINES_PAL: u16 = 312;
/// NTSC master clock in Hz.
pub const MASTER_CLOCK_NTSC: u32 = 21_477_272;
/// PAL master clock in Hz.
pub const MASTER_CLOCK_PAL: u32 = 21_281_370;
/// Master cycles the auto-joypad read keeps `HVBJOY` bit 0 set.
pub const AUTO_JOYPAD_CYCLES: u64 = 4224;

const HM_VBLANK: u32 = 2;
const HM_VIRQ: u32 = 10;
const HM_HDMA_INIT: u32 = 12;
const HM_AUTO_JOYPAD: u32 = 130;
const HM_HBLANK: u32 = 1096;
const HM_HDMA: u32 = 1104;

/// `NMITIMEN` ($4200) bits.
pub mod nmitimen {
    pub const AUTO_JOYPAD: u8 = 0x01;
    pub const H_IRQ: u8 = 0x10;
    pub const V_IRQ: u8 = 0x20;
    pub const NMI: u8 = 0x80;
}

/// H counter (dot) at master cycle `hm` of a line.
pub fn dot_at(hm: u32) -> u16 {
    let d = match hm {
        0..1292 => hm / 4,
        1292..1298 => 323,
        1298..1310 => 324 + (hm - 1298) / 4,
        1310..1316 => 327,
        _ => 328 + (hm.min(1363) - 1316) / 4,
    };
    d as u16
}

/// A DSP-1 on the cartridge board and the layout it is decoded with.
#[derive(Debug, Clone)]
pub struct Dsp1Board {
    pub chip: Dsp1,
    pub map: Dsp1Map,
    /// ROM image size, which selects the LoROM layout.
    pub rom_size: usize,
}

impl Dsp1Board {
    /// The DSP-1 port at `addr`, if the chip answers there.
    pub fn port(&self, addr: u32) -> Option<Dsp1Port> {
        snes_dsp1::decode(self.map, self.rom_size, addr)
    }
}

/// A Super FX (GSU) on the cartridge board. Its Game Pak RAM is the
/// cartridge SRAM ([`Cartridge::sram`]).
///
/// The GSU runs behind the master clock and is caught up
/// ([`SnesBus::sync_gsu`]) before every SNES access to its registers or
/// to the Game Pak ROM/RAM, and before every CPU instruction so its IRQ
/// reaches the CPU in time. The GSU runs from the cartridge's own
/// 21.477 MHz crystal, so on PAL consoles the elapsed master cycles are
/// rescaled to that clock; the clock speed (`CLSR`) is applied by the
/// GSU core.
#[derive(Debug, Clone)]
pub struct SuperFxBoard {
    pub gsu: Gsu,
    /// Master clock the GSU has been run up to.
    pub(crate) last_clock: u64,
    /// PAL only: remainder of the PAL master -> GSU clock conversion,
    /// in units of `1 / MASTER_CLOCK_PAL` GSU cycles.
    pub(crate) pal_frac: u64,
}

/// The system bus. `A` is the sound side of `$2140-$2143` (default:
/// plain latches).
#[derive(Debug, Clone)]
pub struct SnesBus<A: ApuPort = ApuLatches> {
    pub wram: Vec<u8>,
    pub cart: Cartridge,
    /// DSP-1 coprocessor on DSP boards ([`Cartridge::dsp1_map`]).
    pub dsp1: Option<Dsp1Board>,
    /// Super FX on GSU boards ([`Cartridge::has_superfx`]).
    pub superfx: Option<SuperFxBoard>,
    pub ppu: Ppu,
    pub joypads: [Joypad; 2],
    pub apu: A,
    pub dma: [DmaChannel; 8],
    pub region: Region,

    /// Last value on the CPU data bus (open bus).
    pub(crate) mdr: u8,
    wmadd: u32,
    nmitimen: u8,
    wrio: u8,
    wrmpya: u8,
    wrdiv: u16,
    rddiv: u16,
    rdmpy: u16,
    htime: u16,
    vtime: u16,
    /// `MDMAEN` channels waiting for [`SnesBus::run_pending_dma`].
    pub(crate) mdmaen: u8,
    pub(crate) hdmaen: u8,
    memsel: u8,
    rdnmi: bool,
    timeup: bool,
    nmi_pending: bool,
    in_vblank: bool,
    joy_auto: [u16; 4],
    auto_joy_busy_until: u64,

    master: u64,
    hm: u32,
    v: u16,
    /// Master cycles taken by HDMA that the CPU has not yet paid for.
    pub(crate) stall: u32,
}

impl SnesBus<ApuLatches> {
    /// A bus with the default APU port latches.
    pub fn new(cart: Cartridge) -> Self {
        Self::with_apu(cart, ApuLatches::new())
    }
}

impl<A: ApuPort> SnesBus<A> {
    /// A bus with a custom sound side. The region comes from the
    /// cartridge header.
    pub fn with_apu(cart: Cartridge, apu: A) -> Self {
        let region = cart.header.region;
        let mut ppu = Ppu::new();
        ppu.pal = region == Region::Pal;
        let dsp1 = cart.dsp1_map().map(|map| Dsp1Board {
            chip: Dsp1::new(),
            map,
            rom_size: cart.rom().len(),
        });
        let superfx = cart.has_superfx().then(|| SuperFxBoard {
            gsu: Gsu::new(),
            last_clock: 0,
            pal_frac: 0,
        });
        SnesBus {
            wram: vec![0; WRAM_SIZE],
            cart,
            dsp1,
            superfx,
            ppu,
            joypads: [Joypad::new(); 2],
            apu,
            dma: [DmaChannel::new(); 8],
            region,
            mdr: 0,
            wmadd: 0,
            nmitimen: 0,
            wrio: 0xFF,
            wrmpya: 0xFF,
            wrdiv: 0xFFFF,
            rddiv: 0,
            rdmpy: 0,
            htime: 0x1FF,
            vtime: 0x1FF,
            mdmaen: 0,
            hdmaen: 0,
            memsel: 0,
            rdnmi: false,
            timeup: false,
            nmi_pending: false,
            in_vblank: false,
            joy_auto: [0; 4],
            auto_joy_busy_until: 0,
            master: 0,
            hm: 0,
            v: 0,
            stall: 0,
        }
    }

    // ---- Timing --------------------------------------------------------

    /// Master cycles since power on.
    pub fn master_clock(&self) -> u64 {
        self.master
    }

    /// V counter (scanline).
    pub fn v_counter(&self) -> u16 {
        self.v
    }

    /// H counter (dot, 0-339).
    pub fn h_counter(&self) -> u16 {
        dot_at(self.hm)
    }

    /// Master cycle within the current line (0-1363).
    pub fn h_master(&self) -> u32 {
        self.hm
    }

    pub fn lines_per_frame(&self) -> u16 {
        match self.region {
            Region::Ntsc => LINES_NTSC,
            Region::Pal => LINES_PAL,
        }
    }

    /// First VBlank line: 225, or 240 with overscan.
    pub fn vblank_line(&self) -> u16 {
        if self.ppu.overscan() { 240 } else { 225 }
    }

    pub fn in_vblank(&self) -> bool {
        self.in_vblank
    }

    fn line_length(&self) -> u32 {
        if self.region == Region::Ntsc && !self.ppu.interlace() && self.ppu.field && self.v == 240 {
            MASTER_CYCLES_PER_LINE - 4
        } else {
            MASTER_CYCLES_PER_LINE
        }
    }

    fn h_irq_pos(&self) -> Option<u32> {
        let pos = u32::from(self.htime) * 4 + 14;
        (self.htime < DOTS_PER_LINE && pos < self.line_length()).then_some(pos)
    }

    /// Advances the clock by `cycles` master cycles, firing every line
    /// event on the way (rendering, HDMA, NMI, IRQ, auto-joypad).
    pub fn step(&mut self, cycles: u32) {
        let mut left = cycles;
        while left > 0 {
            let len = self.line_length();
            if self.hm >= len {
                self.hm = 0;
                self.next_line();
                continue;
            }
            let chunk = left.min(len - self.hm);
            let (old, new) = (self.hm, self.hm + chunk);
            self.master += u64::from(chunk);
            self.hm = new;
            left -= chunk;
            self.line_events(old, new);
            if self.hm >= len {
                self.hm = 0;
                self.next_line();
            }
        }
    }

    /// Fires events with positions in `(old, new]`.
    fn line_events(&mut self, old: u32, new: u32) {
        let hit = |pos: u32| old < pos && pos <= new;
        let vblank = self.vblank_line();
        if self.v == vblank && hit(HM_VBLANK) {
            self.in_vblank = true;
            self.rdnmi = true;
            if self.nmitimen & nmitimen::NMI != 0 {
                self.nmi_pending = true;
            }
            self.ppu.vblank_start();
        }
        let irq_mode = (self.nmitimen >> 4) & 3;
        if irq_mode == 2 && self.v == self.vtime && hit(HM_VIRQ) {
            self.timeup = true;
        }
        let h_line = irq_mode == 1 || (irq_mode == 3 && self.v == self.vtime);
        if h_line && self.h_irq_pos().is_some_and(hit) {
            self.timeup = true;
        }
        if self.v == 0 && hit(HM_HDMA_INIT) {
            self.hdma_init();
        }
        if self.v == vblank && hit(HM_AUTO_JOYPAD) && self.nmitimen & nmitimen::AUTO_JOYPAD != 0 {
            self.auto_joypad_read();
        }
        if self.v < vblank && hit(HM_HDMA) {
            if self.v >= 1 {
                self.ppu.render_line(self.v);
            }
            self.hdma_run_line();
        }
    }

    fn next_line(&mut self) {
        self.v += 1;
        if self.v >= self.lines_per_frame() {
            self.v = 0;
            self.in_vblank = false;
            self.rdnmi = false;
            self.ppu.frame_start();
        }
    }

    /// Latches both pads and fills `$4218-$421F`.
    fn auto_joypad_read(&mut self) {
        for (i, pad) in self.joypads.iter_mut().enumerate() {
            pad.set_latch(true);
            pad.set_latch(false);
            let mut bits = 0u16;
            for _ in 0..16 {
                bits = (bits << 1) | u16::from(pad.read_bit());
            }
            self.joy_auto[i] = bits;
        }
        self.joy_auto[2] = 0;
        self.joy_auto[3] = 0;
        self.auto_joy_busy_until = self.master + AUTO_JOYPAD_CYCLES;
    }

    /// Takes a pending NMI (edge: VBlank start with `NMITIMEN` bit 7, or
    /// bit 7 set while the `RDNMI` flag is up).
    pub fn take_nmi(&mut self) -> bool {
        core::mem::take(&mut self.nmi_pending)
    }

    pub fn nmi_pending(&self) -> bool {
        self.nmi_pending
    }

    /// IRQ line level: the H/V timer flag (`TIMEUP`), held until `$4211`
    /// is read or the timer IRQs are disabled, or'ed with the Super FX
    /// IRQ (raised by `STOP` unless `CFGR` masks it, cleared by reading
    /// `SFR` at `$3031`). Call [`SnesBus::sync_gsu`] first for an
    /// up-to-date GSU line.
    pub fn irq_line(&self) -> bool {
        self.timeup || self.superfx.as_ref().is_some_and(|fx| fx.gsu.irq_line())
    }

    /// Runs the Super FX (if any) up to the current master clock.
    pub fn sync_gsu(&mut self) {
        let Some(fx) = &mut self.superfx else {
            return;
        };
        let delta = self.master.saturating_sub(fx.last_clock);
        if delta == 0 {
            return;
        }
        fx.last_clock = self.master;
        let cycles = match self.region {
            Region::Ntsc => delta,
            Region::Pal => {
                let acc = fx.pal_frac + delta * u64::from(MASTER_CLOCK_NTSC);
                fx.pal_frac = acc % u64::from(MASTER_CLOCK_PAL);
                acc / u64::from(MASTER_CLOCK_PAL)
            }
        };
        let (rom, ram) = self.cart.rom_and_sram_mut();
        fx.gsu.run(&mut GamePak { rom, ram }, cycles);
    }

    /// `$3000-$34FF` in banks `$00-$3F`/`$80-$BF` on a Super FX board.
    fn is_gsu_io(&self, addr: u32) -> bool {
        self.superfx.is_some() && addr & 0x40_0000 == 0 && (0x3000..0x3500).contains(&(addr as u16))
    }

    /// Cartridge read; on Super FX boards after catching the GSU up,
    /// with its bus arbitration: while the GSU owns the ROM (`SCMR`
    /// `RON`) every ROM read returns [`ROM_VECTORS`], so the 65816
    /// vectors point into WRAM; while it owns the RAM (`RAN`) RAM reads
    /// are open bus (fullsnes "SNES Cart GSU-n").
    fn cart_read(&mut self, addr: u32) -> Option<u8> {
        if self.superfx.is_none() {
            return self.cart.read(addr);
        }
        self.sync_gsu();
        self.superfx_cart_read(addr)
    }

    /// Super FX cartridge read without catching the GSU up.
    fn superfx_cart_read(&self, addr: u32) -> Option<u8> {
        let gsu = self.superfx.as_ref().map(|fx| &fx.gsu);
        match self.cart.decode(addr) {
            CartAddr::Rom(_) if gsu.is_some_and(Gsu::rom_owned) => {
                Some(ROM_VECTORS[(addr & 0xF) as usize])
            }
            CartAddr::Sram(_) if gsu.is_some_and(Gsu::ram_owned) => None,
            _ => self.cart.read(addr),
        }
    }

    /// Cartridge write; Super FX boards drop RAM writes while the GSU
    /// owns the RAM.
    fn cart_write(&mut self, addr: u32, value: u8) {
        if self.superfx.is_some() {
            self.sync_gsu();
            if self.superfx.as_ref().is_some_and(|fx| fx.gsu.ram_owned()) {
                return;
            }
        }
        self.cart.write(addr, value);
    }

    /// Master cycles HDMA took since the last call; the CPU should be
    /// stalled (and [`SnesBus::step`]ped) by this much.
    pub fn take_stall_cycles(&mut self) -> u32 {
        core::mem::take(&mut self.stall)
    }

    /// Master cycles a CPU access to `addr` takes: 6 (fast), 8 (slow) or
    /// 12 (`$4000-$41FF` joypad serial ports). Banks `$80-$FF` ROM is
    /// fast when `MEMSEL` bit 0 is set.
    pub fn memory_speed(&self, addr: u32) -> u32 {
        let bank = (addr >> 16) as u8;
        let off = addr as u16;
        let fast_rom = self.memsel & 1 != 0;
        if bank & 0x40 != 0 {
            return if bank & 0x80 != 0 && fast_rom { 6 } else { 8 };
        }
        match off {
            0x0000..=0x1FFF => 8,
            0x2000..=0x3FFF => 6,
            0x4000..=0x41FF => 12,
            0x4200..=0x5FFF => 6,
            0x6000..=0x7FFF => 8,
            _ => {
                if bank & 0x80 != 0 && fast_rom {
                    6
                } else {
                    8
                }
            }
        }
    }

    /// Current `HVBJOY` value without open bus bits.
    fn hvbjoy(&self) -> u8 {
        let hblank = self.hm >= HM_HBLANK || self.hm < 4;
        (u8::from(self.in_vblank) << 7)
            | (u8::from(hblank) << 6)
            | u8::from(self.master < self.auto_joy_busy_until)
    }

    // ---- A-bus ----------------------------------------------------------

    /// CPU read of a 24-bit address. Does not advance the clock.
    pub fn read(&mut self, addr: u32) -> u8 {
        let v = self.read_inner(addr & 0xFF_FFFF).unwrap_or(self.mdr);
        self.mdr = v;
        v
    }

    fn read_inner(&mut self, addr: u32) -> Option<u8> {
        let bank = (addr >> 16) as u8;
        let off = addr as u16;
        if bank & 0xFE == 0x7E {
            return Some(self.wram[(addr & 0x1FFFF) as usize]);
        }
        if self.is_gsu_io(addr) {
            self.sync_gsu();
            return self.superfx.as_mut().map(|fx| fx.gsu.read_io(off));
        }
        if let Some(dsp) = &mut self.dsp1
            && let Some(port) = dsp.port(addr)
        {
            return Some(match port {
                Dsp1Port::Data => dsp.chip.read_data(),
                Dsp1Port::Status => dsp.chip.read_status(),
            });
        }
        if bank & 0x40 != 0 {
            return self.cart_read(addr);
        }
        match off {
            0x0000..=0x1FFF => Some(self.wram[usize::from(off)]),
            0x2100..=0x21FF => self.read_b(off as u8),
            0x4016 => Some((self.mdr & 0xFC) | self.joypads[0].read_bit()),
            0x4017 => Some((self.mdr & 0xE0) | 0x1C | self.joypads[1].read_bit()),
            0x4200..=0x421F => self.read_cpu_reg(off),
            0x4300..=0x437F => self.read_dma_reg(off),
            0x2000..=0x5FFF => None,
            _ => self.cart_read(addr),
        }
    }

    /// CPU write of a 24-bit address. Does not advance the clock; a write
    /// to `MDMAEN` only arms the DMA ([`SnesBus::run_pending_dma`]).
    pub fn write(&mut self, addr: u32, value: u8) {
        let addr = addr & 0xFF_FFFF;
        self.mdr = value;
        let bank = (addr >> 16) as u8;
        let off = addr as u16;
        if bank & 0xFE == 0x7E {
            self.wram[(addr & 0x1FFFF) as usize] = value;
            return;
        }
        if self.is_gsu_io(addr) {
            self.sync_gsu();
            if let Some(fx) = &mut self.superfx {
                fx.gsu.write_io(off, value);
            }
            return;
        }
        if let Some(dsp) = &mut self.dsp1
            && let Some(port) = dsp.port(addr)
        {
            if port == Dsp1Port::Data {
                dsp.chip.write_data(value);
            }
            return;
        }
        if bank & 0x40 != 0 {
            self.cart_write(addr, value);
            return;
        }
        match off {
            0x0000..=0x1FFF => self.wram[usize::from(off)] = value,
            0x2100..=0x21FF => self.write_b(off as u8, value),
            0x4016 => {
                for pad in &mut self.joypads {
                    pad.set_latch(value & 1 != 0);
                }
            }
            0x4200..=0x421F => self.write_cpu_reg(off, value),
            0x4300..=0x437F => self.write_dma_reg(off, value),
            0x2000..=0x5FFF => {}
            _ => self.cart_write(addr, value),
        }
    }

    /// Reads without side effects where possible (debuggers, traces):
    /// WRAM, cartridge and the Super FX registers (as last synced), other
    /// I/O reads as open bus.
    pub fn peek(&self, addr: u32) -> u8 {
        let addr = addr & 0xFF_FFFF;
        let bank = (addr >> 16) as u8;
        let off = addr as u16;
        if bank & 0xFE == 0x7E {
            return self.wram[(addr & 0x1FFFF) as usize];
        }
        if let Some(fx) = &self.superfx {
            if self.is_gsu_io(addr) {
                return fx.gsu.peek_io(off);
            }
            if bank & 0x40 != 0 || off >= 0x6000 {
                return self.superfx_cart_read(addr).unwrap_or(self.mdr);
            }
        }
        if let Some(dsp) = &self.dsp1 {
            match dsp.port(addr) {
                Some(Dsp1Port::Status) => return dsp.chip.read_status(),
                // DR reads advance the chip; show open bus instead.
                Some(Dsp1Port::Data) => return self.mdr,
                None => {}
            }
        }
        if bank & 0x40 == 0 {
            match off {
                0x0000..=0x1FFF => return self.wram[usize::from(off)],
                0x2000..=0x5FFF => return self.mdr,
                _ => {}
            }
        }
        self.cart.read(addr).unwrap_or(self.mdr)
    }

    // ---- B-bus ----------------------------------------------------------

    /// B-bus read of `$21rr`; `None` for open bus.
    pub fn read_b(&mut self, reg: u8) -> Option<u8> {
        match reg {
            0x37 => {
                if self.wrio & 0x80 != 0 {
                    let (h, v) = (self.h_counter(), self.v);
                    self.ppu.latch_counters(h, v);
                }
                None
            }
            0x00..=0x3F => Some(self.ppu.read(reg)),
            0x40..=0x7F => Some(self.apu.cpu_read(reg & 3, self.master)),
            0x80 => {
                let v = self.wram[self.wmadd as usize];
                self.wmadd = (self.wmadd + 1) & 0x1FFFF;
                Some(v)
            }
            _ => None,
        }
    }

    /// B-bus write of `$21rr`.
    pub fn write_b(&mut self, reg: u8, value: u8) {
        match reg {
            0x00..=0x3F => self.ppu.write(reg, value),
            0x40..=0x7F => self.apu.cpu_write(reg & 3, value, self.master),
            0x80 => {
                self.wram[self.wmadd as usize] = value;
                self.wmadd = (self.wmadd + 1) & 0x1FFFF;
            }
            0x81 => self.wmadd = (self.wmadd & 0x1FF00) | u32::from(value),
            0x82 => self.wmadd = (self.wmadd & 0x100FF) | (u32::from(value) << 8),
            0x83 => self.wmadd = (self.wmadd & 0x0FFFF) | (u32::from(value & 1) << 16),
            _ => {}
        }
    }

    // ---- CPU registers $4200-$421F ---------------------------------------

    fn read_cpu_reg(&mut self, off: u16) -> Option<u8> {
        Some(match off {
            0x4210 => {
                let v = (u8::from(self.rdnmi) << 7) | (self.mdr & 0x70) | 0x02;
                self.rdnmi = false;
                v
            }
            0x4211 => {
                let v = (u8::from(self.timeup) << 7) | (self.mdr & 0x7F);
                self.timeup = false;
                v
            }
            0x4212 => self.hvbjoy() | (self.mdr & 0x3E),
            0x4213 => self.wrio,
            0x4214 => self.rddiv as u8,
            0x4215 => (self.rddiv >> 8) as u8,
            0x4216 => self.rdmpy as u8,
            0x4217 => (self.rdmpy >> 8) as u8,
            0x4218..=0x421F => {
                let i = usize::from((off - 0x4218) / 2);
                if off & 1 == 0 {
                    self.joy_auto[i] as u8
                } else {
                    (self.joy_auto[i] >> 8) as u8
                }
            }
            _ => return None,
        })
    }

    fn write_cpu_reg(&mut self, off: u16, value: u8) {
        match off {
            0x4200 => {
                let old = self.nmitimen;
                self.nmitimen = value;
                if old & nmitimen::NMI == 0 && value & nmitimen::NMI != 0 && self.rdnmi {
                    self.nmi_pending = true;
                }
                if value & (nmitimen::H_IRQ | nmitimen::V_IRQ) == 0 {
                    self.timeup = false;
                }
            }
            0x4201 => {
                if self.wrio & 0x80 != 0 && value & 0x80 == 0 {
                    let (h, v) = (self.h_counter(), self.v);
                    self.ppu.latch_counters(h, v);
                }
                self.wrio = value;
            }
            0x4202 => self.wrmpya = value,
            0x4203 => {
                self.rdmpy = u16::from(self.wrmpya) * u16::from(value);
                self.rddiv = u16::from(value);
            }
            0x4204 => self.wrdiv = (self.wrdiv & 0xFF00) | u16::from(value),
            0x4205 => self.wrdiv = (self.wrdiv & 0x00FF) | (u16::from(value) << 8),
            0x4206 => {
                if value == 0 {
                    self.rddiv = 0xFFFF;
                    self.rdmpy = self.wrdiv;
                } else {
                    self.rddiv = self.wrdiv / u16::from(value);
                    self.rdmpy = self.wrdiv % u16::from(value);
                }
            }
            0x4207 => self.htime = (self.htime & 0x100) | u16::from(value),
            0x4208 => self.htime = (self.htime & 0xFF) | (u16::from(value & 1) << 8),
            0x4209 => self.vtime = (self.vtime & 0x100) | u16::from(value),
            0x420A => self.vtime = (self.vtime & 0xFF) | (u16::from(value & 1) << 8),
            0x420B => self.mdmaen = value,
            0x420C => self.hdmaen = value,
            0x420D => self.memsel = value,
            _ => {}
        }
    }

    // ---- Reset ----------------------------------------------------------

    /// Reset button, bus side: the CPU I/O registers (`$4200-$420D`)
    /// return to their power-on values, pending NMI/IRQ and DMA are
    /// dropped and the PPU enters forced blank. WRAM, VRAM, the DMA
    /// channel registers, the cartridge and the clock are kept, as on
    /// hardware; a DSP-1 or Super FX resets (its RESET pin follows the
    /// console's; the Game Pak RAM keeps its contents). The sound side
    /// is reset by the caller.
    pub fn reset_io(&mut self) {
        if let Some(dsp) = &mut self.dsp1 {
            dsp.chip.reset();
        }
        if let Some(fx) = &mut self.superfx {
            fx.gsu.reset();
            fx.last_clock = self.master;
        }
        self.nmitimen = 0;
        self.wrio = 0xFF;
        self.htime = 0x1FF;
        self.vtime = 0x1FF;
        self.mdmaen = 0;
        self.hdmaen = 0;
        self.memsel = 0;
        self.rdnmi = false;
        self.timeup = false;
        self.nmi_pending = false;
        self.wmadd = 0;
        self.stall = 0;
        self.ppu.write(0x00, inidisp::FORCE_BLANK);
    }

    // ---- Front-end helpers ----------------------------------------------

    /// Sets the buttons of pad `port` (0 or 1), [`crate::buttons`] masks.
    pub fn set_buttons(&mut self, port: usize, mask: u16) {
        if let Some(pad) = self.joypads.get_mut(port) {
            pad.set_buttons(mask);
        }
    }
}

/// Save states. Layout: WRAM, cartridge SRAM (the Game Pak RAM on Super
/// FX boards), the DSP-1 (when the board has one), the GSU and its
/// catch-up clock and PAL remainder (Super FX boards only, no presence flag, so other
/// boards keep the layout of version 1), the PPU, both pads, the sound side, the DMA channels, the
/// CPU I/O registers in declaration order, then the clock (master
/// cycle, position in the line, line, unpaid HDMA time). The cartridge
/// ROM and the region are not stored: they come from the loaded ROM.
impl<A: ApuPort + Snapshot> Snapshot for SnesBus<A> {
    fn save(&self, w: &mut StateWriter) {
        w.write_array(&self.wram);
        w.write_bytes(self.cart.sram());
        w.write_bool(self.dsp1.is_some());
        if let Some(dsp) = &self.dsp1 {
            dsp.chip.save(w);
        }
        if let Some(fx) = &self.superfx {
            fx.gsu.save(w);
            w.write_u64(fx.last_clock);
            w.write_u64(fx.pal_frac);
        }
        self.ppu.save(w);
        for pad in &self.joypads {
            pad.save(w);
        }
        self.apu.save(w);
        for ch in &self.dma {
            ch.save(w);
        }

        w.write_u8(self.mdr);
        w.write_u32(self.wmadd);
        w.write_u8(self.nmitimen);
        w.write_u8(self.wrio);
        w.write_u8(self.wrmpya);
        w.write_u16(self.wrdiv);
        w.write_u16(self.rddiv);
        w.write_u16(self.rdmpy);
        w.write_u16(self.htime);
        w.write_u16(self.vtime);
        w.write_u8(self.mdmaen);
        w.write_u8(self.hdmaen);
        w.write_u8(self.memsel);
        w.write_bool(self.rdnmi);
        w.write_bool(self.timeup);
        w.write_bool(self.nmi_pending);
        w.write_bool(self.in_vblank);
        for &j in &self.joy_auto {
            w.write_u16(j);
        }
        w.write_u64(self.auto_joy_busy_until);

        w.write_u64(self.master);
        w.write_u32(self.hm);
        w.write_u16(self.v);
        w.write_u32(self.stall);
    }

    fn load(&mut self, r: &mut StateReader<'_>) -> Result<(), StateError> {
        r.read_array_into(&mut self.wram[..WRAM_SIZE])?;
        let sram = r.read_bytes()?;
        ensure(sram.len() == self.cart.sram().len(), "SRAM size")?;
        self.cart.load_sram(sram);
        ensure(r.read_bool()? == self.dsp1.is_some(), "DSP-1 presence")?;
        if let Some(dsp) = &mut self.dsp1 {
            dsp.chip.load(r)?;
        }
        if let Some(fx) = &mut self.superfx {
            fx.gsu.load(r)?;
            fx.last_clock = r.read_u64()?;
            fx.pal_frac = r.read_u64()?;
            ensure(
                fx.pal_frac < u64::from(MASTER_CLOCK_PAL),
                "PAL GSU clock remainder",
            )?;
        }
        self.ppu.load(r)?;
        for pad in &mut self.joypads {
            pad.load(r)?;
        }
        self.apu.load(r)?;
        for ch in &mut self.dma {
            ch.load(r)?;
        }

        self.mdr = r.read_u8()?;
        self.wmadd = r.read_u32()?;
        ensure(self.wmadd < WRAM_SIZE as u32, "WRAM port address")?;
        self.nmitimen = r.read_u8()?;
        self.wrio = r.read_u8()?;
        self.wrmpya = r.read_u8()?;
        self.wrdiv = r.read_u16()?;
        self.rddiv = r.read_u16()?;
        self.rdmpy = r.read_u16()?;
        self.htime = r.read_u16()?;
        self.vtime = r.read_u16()?;
        ensure(
            self.htime <= 0x1FF && self.vtime <= 0x1FF,
            "IRQ timer position",
        )?;
        self.mdmaen = r.read_u8()?;
        self.hdmaen = r.read_u8()?;
        self.memsel = r.read_u8()?;
        self.rdnmi = r.read_bool()?;
        self.timeup = r.read_bool()?;
        self.nmi_pending = r.read_bool()?;
        self.in_vblank = r.read_bool()?;
        for j in &mut self.joy_auto {
            *j = r.read_u16()?;
        }
        self.auto_joy_busy_until = r.read_u64()?;

        self.master = r.read_u64()?;
        self.hm = r.read_u32()?;
        self.v = r.read_u16()?;
        ensure(
            self.hm <= MASTER_CYCLES_PER_LINE && self.v < self.lines_per_frame(),
            "H/V position",
        )?;
        self.stall = r.read_u32()?;
        // HDMA takes a few hundred cycles per line; anything near a
        // frame is corrupt and would stall the CPU for that long.
        ensure(
            self.stall < MASTER_CYCLES_PER_LINE * u32::from(LINES_PAL),
            "HDMA stall",
        )
    }
}
