//! The whole machine: the ARM7TDMI wired to [`Bus`], the scheduler
//! that keeps the PPU, timers, DMA and APU in step with it, the BIOS
//! (an image, or the HLE stub of [`crate::bios`]) and the frame buffer.
//!
//! # Scheduling
//!
//! The CPU runs one instruction at a time ([`Gba::step`]); the cycles
//! it took (waitstates included, charged per access by the CPU-side bus
//! adapter) then advance the timers, the APU and the PPU, in chunks no
//! longer than the PPU's next event so every visible line is rendered
//! at its HBlank. PPU events raise the VBlank, HBlank and VCount
//! interrupts and trigger VBlank/HBlank DMA; timer 0/1 overflows feed
//! the sound FIFOs, which trigger FIFO DMA. Pending DMA runs after the
//! instruction, stalling the CPU for its cycles. A halted CPU skips
//! ahead to the next PPU event or timer overflow.
//!
//! # Timing model
//!
//! Waitstates follow WAITCNT per access; an access is sequential when
//! it follows the previous one in address. The Game Pak prefetch
//! buffer is approximated: with WAITCNT bit 14 set, sequential code
//! fetches from ROM cost one cycle per halfword.

use alloc::vec;
use alloc::vec::Vec;

use arm7tdmi::{Cpu, Mode, psr};
use gba_ppu::{CYCLES_PER_FRAME, Events, SCREEN_HEIGHT, SCREEN_WIDTH};

use crate::bios::{self, Action, BIOS_IF, LATCH_AFTER_SWI};
use crate::bus::Bus;
use crate::cartridge::{Cartridge, SaveType};
use crate::waitstate::Width;
use crate::{Error, irq};

/// CPU clock in Hz (2^24).
pub const CLOCK_HZ: u32 = 16_777_216;
/// Frames per second: 16777216 Hz / 280896 cycles, about 59.7275.
pub const FRAME_RATE: f64 = CLOCK_HZ as f64 / CYCLES_PER_FRAME as f64;

/// The CPU's view of the bus: forwards every access to [`Bus`] and adds
/// up the cycles each one costs under WAITCNT.
struct CpuBus<'a> {
    bus: &'a mut Bus,
    cycles: u32,
    /// Address that would make the next access sequential.
    next_seq: u32,
    /// WAITCNT bit 14 (Game Pak prefetch buffer).
    prefetch: bool,
}

impl CpuBus<'_> {
    fn charge(&mut self, addr: u32, width: Width, size: u32) {
        let seq = addr == self.next_seq;
        self.next_seq = addr.wrapping_add(size);
        self.cycles += self.bus.access_cycles(addr, width, seq);
    }

    fn charge_fetch(&mut self, addr: u32, width: Width, size: u32) {
        let rom = (0x0800_0000..0x0E00_0000).contains(&addr);
        if self.prefetch && rom && addr == self.next_seq && addr & 0x1_FFFF != 0 {
            self.next_seq = addr.wrapping_add(size);
            self.cycles += size / 2;
        } else {
            self.charge(addr, width, size);
        }
    }
}

impl arm7tdmi::Bus for CpuBus<'_> {
    fn read8(&mut self, addr: u32) -> u8 {
        self.charge(addr, Width::Byte, 1);
        self.bus.read8(addr)
    }

    fn read16(&mut self, addr: u32) -> u16 {
        self.charge(addr, Width::Half, 2);
        self.bus.read16(addr)
    }

    fn read32(&mut self, addr: u32) -> u32 {
        self.charge(addr, Width::Word, 4);
        self.bus.read32(addr)
    }

    fn write8(&mut self, addr: u32, v: u8) {
        self.charge(addr, Width::Byte, 1);
        self.bus.write8(addr, v);
    }

    fn write16(&mut self, addr: u32, v: u16) {
        self.charge(addr, Width::Half, 2);
        self.bus.write16(addr, v);
    }

    fn write32(&mut self, addr: u32, v: u32) {
        self.charge(addr, Width::Word, 4);
        self.bus.write32(addr, v);
    }

    fn store16(&mut self, addr: u32, v: u16) {
        // The 8-bit save bus stores the byte lane of the unaligned
        // address; `Bus::write16` picks it from the address.
        let addr = if addr >> 25 == 7 { addr } else { addr & !1 };
        self.write16(addr, v);
    }

    fn store32(&mut self, addr: u32, v: u32) {
        let addr = if addr >> 25 == 7 { addr } else { addr & !3 };
        self.write32(addr, v);
    }

    fn fetch16(&mut self, addr: u32) -> u16 {
        self.charge_fetch(addr, Width::Half, 2);
        self.bus.set_pc(addr);
        let v = self.bus.read16(addr);
        self.bus.set_open_bus(u32::from(v) * 0x1_0001);
        v
    }

    fn fetch32(&mut self, addr: u32) -> u32 {
        self.charge_fetch(addr, Width::Word, 4);
        self.bus.set_pc(addr);
        let v = self.bus.read32(addr);
        self.bus.set_open_bus(v);
        v
    }

    fn idle(&mut self, cycles: u32) {
        self.cycles += cycles;
    }
}

/// A Game Boy Advance.
#[derive(Debug, Clone)]
pub struct Gba {
    pub(crate) cpu: Cpu,
    pub(crate) bus: Bus,
    /// 240x160 `0x00RRGGBB` pixels.
    pub(crate) frame: Vec<u32>,
    /// BIOS calls are emulated (no BIOS image).
    pub(crate) hle: bool,
    /// `IntrWait` in progress: the return address and the flags awaited.
    pub(crate) intr_wait: Option<(u32, u16)>,
    /// The system moved the PC since the last CPU step, so the CPU
    /// pipeline is empty (needed to save the pipeline faithfully).
    pub(crate) cpu_flush_pending: bool,
    frame_ready: bool,
    pub(crate) cycles: u64,
    pub(crate) frames: u64,
    pub(crate) keys: u16,
    fingerprint: u32,
}

impl Gba {
    /// Frame width in pixels.
    pub const WIDTH: usize = SCREEN_WIDTH;
    /// Frame height in pixels.
    pub const HEIGHT: usize = SCREEN_HEIGHT;

    /// Loads a cartridge image (`.gba`) and powers on without a BIOS
    /// image, in the state the BIOS leaves when it starts the cartridge;
    /// BIOS calls are emulated. A wrong header checksum is accepted (the
    /// BIOS check is skipped anyway).
    pub fn new(rom: &[u8]) -> Result<Gba, Error> {
        Ok(Gba::from_cartridge(Cartridge::from_bytes_lenient(rom)?))
    }

    /// Loads a cartridge and a 16 KiB BIOS image and powers on at the
    /// BIOS reset vector (boot logo, then the cartridge). BIOS calls run
    /// the real BIOS code.
    pub fn with_bios(rom: &[u8], bios: &[u8]) -> Result<Gba, Error> {
        let mut bus = Bus::new(Cartridge::from_bytes_lenient(rom)?);
        bus.load_bios(bios)?;
        Ok(Gba::from_bus(bus))
    }

    /// Powers on with `cart` inserted and no BIOS image.
    pub fn from_cartridge(cart: Cartridge) -> Gba {
        Gba::from_bus(Bus::new(cart))
    }

    fn from_bus(mut bus: Bus) -> Gba {
        let mut cpu = Cpu::new();
        let hle = !bus.has_bios();
        if hle {
            // The image is our stub, so it cannot be the wrong size.
            let _ = bus.load_bios(&bios::stub_image());
            post_bios_io(&mut bus);
            cpu.skip_bios();
        } else {
            cpu.reset();
        }
        let fingerprint = retro_state::crc32(bus.cartridge().rom());
        Gba {
            cpu,
            bus,
            frame: vec![0; SCREEN_WIDTH * SCREEN_HEIGHT],
            hle,
            intr_wait: None,
            cpu_flush_pending: true,
            frame_ready: false,
            cycles: 0,
            frames: 0,
            keys: 0,
            fingerprint,
        }
    }

    /// Power cycle with the same cartridge (and BIOS image). The save
    /// chip contents and the audio sample rate are kept.
    pub fn reset(&mut self) {
        let mut bus = Bus::new(self.bus.cartridge().clone());
        if !self.hle {
            let _ = bus.load_bios(self.bus.bios());
        }
        *bus.save_mut() = self.bus.save().clone();
        let rate = self.bus.apu().sample_rate();
        bus.apu_mut().set_sample_rate(rate);
        let keys = self.keys;
        *self = Gba::from_bus(bus);
        self.set_buttons(keys);
    }

    /// The CPU.
    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }

    /// The bus with the memories and devices.
    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    /// Mutable bus (debugging and tests).
    pub fn bus_mut(&mut self) -> &mut Bus {
        &mut self.bus
    }

    /// Whether BIOS calls are emulated (no BIOS image was given).
    pub fn bios_hle(&self) -> bool {
        self.hle
    }

    /// CPU cycles since power-on.
    pub fn cycles(&self) -> u64 {
        self.cycles
    }

    /// Frames (VBlanks) since power-on.
    pub fn frame_count(&self) -> u64 {
        self.frames
    }

    /// Runs one CPU instruction (or BIOS call, or a halted stretch up to
    /// the next event) plus any DMA it triggered, and the devices for the
    /// same time. Returns the cycles that passed.
    pub fn step(&mut self) -> u32 {
        if self.cpu.is_halted() && self.bus.halt_wakeup() {
            self.cpu.wake();
        }
        self.cpu.set_irq_line(self.bus.irq_pending());
        let cycles = if self.cpu.is_halted() {
            self.halted_cycles()
        } else if let Some(c) = self.hle_hook() {
            c
        } else {
            let prefetch = self.bus.waitcnt() & 0x4000 != 0;
            let mut cb = CpuBus {
                bus: &mut self.bus,
                cycles: 0,
                next_seq: u32::MAX,
                prefetch,
            };
            self.cpu.step(&mut cb);
            let c = cb.cycles.max(1);
            self.cpu_flush_pending = false;
            if self.bus.take_halt().is_some() {
                self.cpu.halt();
            }
            c
        };
        self.advance(cycles)
    }

    /// Cycles a halted CPU sleeps: up to the next PPU event or timer
    /// overflow, whichever comes first.
    fn halted_cycles(&self) -> u32 {
        let ppu = self.bus.ppu().cycles_to_next_event();
        let timer = self.bus.cycles_to_timer_overflow().unwrap_or(u32::MAX);
        ppu.min(timer).max(1)
    }

    /// BIOS HLE before an instruction: SWI calls and `IntrWait`.
    /// Returns the cycles taken when it handled the step.
    fn hle_hook(&mut self) -> Option<u32> {
        if !self.hle {
            return None;
        }
        let pc = self.cpu.next_pc();
        if pc == 0x08 && self.cpu.mode() == Some(Mode::Supervisor) {
            return Some(self.hle_swi());
        }
        let (ret, mask) = self.intr_wait?;
        if pc != ret {
            return None;
        }
        if self.bus.irq_pending() && self.cpu.cpsr() & psr::I == 0 {
            // Let the CPU take the interrupt first.
            return None;
        }
        let flags = self.bus.read16(BIOS_IF);
        if flags & mask != 0 {
            self.bus.write16(BIOS_IF, flags & !mask);
            self.intr_wait = None;
            return None;
        }
        self.cpu.halt();
        Some(4)
    }

    /// Emulates the SWI the CPU just took: returns to the caller and
    /// runs the BIOS function.
    fn hle_swi(&mut self) -> u32 {
        let lr = self.cpu.reg(14);
        let spsr = self
            .cpu
            .spsr(Mode::Supervisor)
            .unwrap_or(Mode::System as u32);
        let number = if spsr & psr::T != 0 {
            self.bus.read16(lr.wrapping_sub(2)) as u8
        } else {
            (self.bus.read32(lr.wrapping_sub(4)) >> 16) as u8
        };
        self.cpu.set_cpsr(spsr);
        self.cpu.set_pc(lr);
        self.cpu_flush_pending = true;
        let (action, cycles) = bios::call(&mut self.cpu, &mut self.bus, number);
        self.bus.set_bios_latch(LATCH_AFTER_SWI);
        match action {
            Action::Done => {}
            Action::Halt => self.cpu.halt(),
            Action::IntrWait { mask } => self.intr_wait = Some((self.cpu.next_pc(), mask)),
            Action::SoftReset { ewram } => self.soft_reset(ewram),
        }
        cycles
    }

    /// `SoftReset`: clears the top of IWRAM and restarts at the
    /// cartridge or EWRAM with the post-BIOS registers.
    fn soft_reset(&mut self, ewram: bool) {
        for a in (0x0300_7E00..0x0300_8000).step_by(4) {
            self.bus.write32(a, 0);
        }
        self.cpu.skip_bios();
        if ewram {
            self.cpu.set_pc(0x0200_0000);
        }
        self.cpu_flush_pending = true;
        self.intr_wait = None;
    }

    /// Runs the devices for `cycles` (and for any DMA their events
    /// start). Returns all the cycles that passed.
    fn advance(&mut self, cycles: u32) -> u32 {
        let mut total = 0u32;
        let mut pending = cycles;
        if self.bus.dma_pending() {
            pending += self.bus.run_pending_dma();
        }
        while pending > 0 {
            total = total.saturating_add(pending);
            self.cycles += u64::from(pending);
            self.bus.add_apu_cycles(pending);
            self.bus.step_timers(pending);
            let mut left = pending;
            while left > 0 {
                let step = left.min(self.bus.ppu().cycles_to_next_event());
                left -= step;
                let ev = self.bus.ppu_mut().tick(step);
                if ev != Events::default() {
                    self.ppu_events(ev);
                }
            }
            pending = if self.bus.dma_pending() {
                self.bus.run_pending_dma()
            } else {
                0
            };
        }
        total
    }

    fn ppu_events(&mut self, ev: Events) {
        if ev.vblank_irq {
            self.bus.request_irq(irq::VBLANK);
        }
        if ev.hblank_irq {
            self.bus.request_irq(irq::HBLANK);
        }
        if ev.vcount_irq {
            self.bus.request_irq(irq::VCOUNT);
        }
        if ev.vblank {
            self.bus.dma_trigger(crate::DmaTrigger::VBlank);
            self.frame_ready = true;
            self.frames += 1;
        }
        if ev.hblank_dma {
            self.bus.dma_trigger(crate::DmaTrigger::HBlank);
        }
        if let Some(line) = ev.render_line {
            let mut buf = [0u16; SCREEN_WIDTH];
            self.bus.render_line(line, &mut buf);
            let start = usize::from(line) * SCREEN_WIDTH;
            if let Some(row) = self.frame.get_mut(start..start + SCREEN_WIDTH) {
                for (dst, &c) in row.iter_mut().zip(buf.iter()) {
                    *dst = bgr555_to_rgb(c);
                }
            }
        }
    }

    /// Runs until the next VBlank starts, so [`Gba::framebuffer`] holds
    /// a whole picture (capped at two frame times).
    pub fn run_frame(&mut self) {
        self.frame_ready = false;
        let mut cycles = 0u32;
        while !self.frame_ready && cycles < 2 * CYCLES_PER_FRAME {
            cycles = cycles.saturating_add(self.step());
        }
        self.bus.sync_apu();
    }

    /// The last frame: 240x160 `0x00RRGGBB` pixels, row-major.
    pub fn framebuffer(&self) -> &[u32] {
        &self.frame
    }

    /// Sets the held buttons, 1 = pressed, as a mask of
    /// [`crate::keypad`] bits: A, B, Select, Start, Right, Left, Up,
    /// Down, R, L from bit 0.
    pub fn set_buttons(&mut self, pressed: u16) {
        self.keys = pressed & crate::keypad::ALL;
        self.bus.set_keys(self.keys);
    }

    /// Frames per second ([`FRAME_RATE`]).
    pub fn frame_rate(&self) -> f64 {
        FRAME_RATE
    }

    /// Sets the audio output rate in Hz (default
    /// [`gba_apu::DEFAULT_SAMPLE_RATE`]); `0` turns sample generation off.
    pub fn set_audio_sample_rate(&mut self, hz: f64) {
        let hz = if hz.is_finite() && hz > 0.0 {
            (hz + 0.5) as u32
        } else {
            0
        };
        self.bus.apu_mut().set_sample_rate(hz);
    }

    /// Moves the audio samples generated so far (mono, about
    /// `-1.0..=1.0`) to the end of `out`.
    pub fn take_audio(&mut self, out: &mut Vec<f32>) {
        self.bus.apu_mut().take_samples(out);
    }

    /// Like [`Gba::take_audio`] but stereo: interleaved left/right pairs.
    pub fn take_stereo_audio(&mut self, out: &mut Vec<f32>) {
        self.bus.apu_mut().take_stereo_samples(out);
    }

    /// Save chip type (the EEPROM size settles after the game's first
    /// access).
    pub fn save_type(&self) -> SaveType {
        self.bus.save_type()
    }

    /// The battery save (`.sav` contents); empty without save memory.
    pub fn save_data(&self) -> &[u8] {
        self.bus.save().data()
    }

    /// Restores the battery save from a `.sav` file of the chip's size
    /// (512 or 8192 bytes for an EEPROM of unknown size).
    pub fn load_save_data(&mut self, data: &[u8]) -> Result<(), gba_save::Error> {
        self.bus.save_mut().load(data)
    }

    /// Whether the save changed since [`Gba::clear_save_dirty`].
    pub fn save_dirty(&self) -> bool {
        self.bus.save().dirty()
    }

    /// Marks the save as written to disk.
    pub fn clear_save_dirty(&mut self) {
        self.bus.save_mut().clear_dirty();
    }

    /// CRC-32 of the ROM, the save-state fingerprint.
    pub fn rom_fingerprint(&self) -> u32 {
        self.fingerprint
    }
}

/// I/O state the BIOS leaves when it starts a cartridge (beyond the
/// device defaults): POSTFLG set, serial in general-purpose mode.
fn post_bios_io(bus: &mut Bus) {
    bus.write8(0x0400_0300, 1);
    bus.set_io_reg(0x134, 0x8000);
}

/// Expands a BGR555 color to `0x00RRGGBB`.
pub fn bgr555_to_rgb(c: u16) -> u32 {
    let ch = |v: u16| {
        let v = u32::from(v & 0x1F);
        (v << 3) | (v >> 2)
    };
    (ch(c) << 16) | (ch(c >> 5) << 8) | ch(c >> 10)
}
