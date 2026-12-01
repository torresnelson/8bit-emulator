use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::*;
use crate::dsp::reg;

// ---- IPL ROM ----

#[test]
fn ipl_rom_mapped_after_reset_with_reset_vector() {
    let mut apu = Apu::new();
    assert!(apu.ipl_enabled());
    for (i, &b) in IPL_ROM.iter().enumerate() {
        assert_eq!(apu.read(IPL_ROM_ADDR + i as u16), b);
    }
    // Reset vector -> $FFC0; the first instruction is MOV X, #$EF.
    assert_eq!(apu.read(0xFFFE), 0xC0);
    assert_eq!(apu.read(0xFFFF), 0xFF);
    assert_eq!(apu.read(0xFFC0), 0xCD);
}

#[test]
fn ipl_rom_toggle_and_writes_reach_ram_underneath() {
    let mut apu = Apu::new();
    apu.write(0xFFC0, 0x12);
    apu.write(0xFFBF, 0x34);
    assert_eq!(apu.read(0xFFC0), 0xCD, "ROM still visible");
    assert_eq!(apu.read(0xFFBF), 0x34, "below the ROM is RAM");
    apu.write(regs::CONTROL, 0x00);
    assert!(!apu.ipl_enabled());
    assert_eq!(apu.read(0xFFC0), 0x12);
    apu.write(regs::CONTROL, 0x80);
    assert_eq!(apu.read(0xFFC0), 0xCD);
}

// ---- I/O registers ----

#[test]
fn io_writes_also_land_in_ram_and_write_only_regs_read_zero() {
    let mut apu = Apu::new();
    apu.write(regs::T0TARGET, 0x40);
    assert_eq!(apu.ram()[0xFA], 0x40);
    for addr in [regs::TEST, regs::CONTROL, 0x00FA, 0x00FB, 0x00FC] {
        assert_eq!(apu.read(addr), 0, "{addr:#06x}");
    }
    apu.write(regs::AUXIO4, 0x11);
    apu.write(regs::AUXIO5, 0x22);
    assert_eq!((apu.read(0xF8), apu.read(0xF9)), (0x11, 0x22));
    assert_eq!(apu.test_register(), 0x0A);
}

#[test]
fn dsp_register_access_through_f2_f3() {
    let mut apu = Apu::new();
    apu.write(regs::DSPADDR, reg::FLG);
    assert_eq!(apu.read(regs::DSPDATA), 0xE0);
    apu.write(regs::DSPDATA, 0x20);
    assert_eq!(apu.dsp().read(reg::FLG), 0x20);
    assert_eq!(apu.read(regs::DSPADDR), reg::FLG);
    // $80-$FF: read mirror, writes ignored.
    apu.write(regs::DSPADDR, reg::FLG | 0x80);
    assert_eq!(apu.read(regs::DSPDATA), 0x20);
    apu.write(regs::DSPDATA, 0xFF);
    assert_eq!(apu.dsp().read(reg::FLG), 0x20);
}

// ---- CPU ports ----

#[test]
fn ports_are_two_separate_latches() {
    let mut apu = Apu::new();
    apu.cpu_write_port(0, 0xCC);
    apu.cpu_write_port(7, 0x01); // port 3, address bits above 1 ignored
    assert_eq!(apu.read(0xF4), 0xCC);
    assert_eq!(apu.read(0xF7), 0x01);
    // The SPC700 writing a port does not change what it reads there.
    apu.write(0xF4, 0xAA);
    apu.write(0xF5, 0xBB);
    assert_eq!(apu.read(0xF4), 0xCC);
    assert_eq!(apu.cpu_read_port(0), 0xAA);
    assert_eq!(apu.cpu_read_port(1), 0xBB);
    assert_eq!(apu.cpu_read_port(5), 0xBB);
    // The S-CPU writing does not change what it reads either.
    apu.cpu_write_port(1, 0x99);
    assert_eq!(apu.cpu_read_port(1), 0xBB);
}

#[test]
fn control_clears_input_ports_in_pairs() {
    let mut apu = Apu::new();
    for p in 0..4 {
        apu.cpu_write_port(p, 0x10 + p);
        apu.write(0xF4 + u16::from(p), 0x20 + p);
    }
    apu.write(regs::CONTROL, 0x10);
    assert_eq!(
        [0xF4, 0xF5, 0xF6, 0xF7].map(|a| apu.read(a)),
        [0, 0, 0x12, 0x13]
    );
    apu.write(regs::CONTROL, 0x20);
    assert_eq!([0xF4, 0xF5, 0xF6, 0xF7].map(|a| apu.read(a)), [0; 4]);
    // Outputs to the S-CPU are not affected.
    assert_eq!(
        [0, 1, 2, 3].map(|p| apu.cpu_read_port(p)),
        [0x20, 0x21, 0x22, 0x23]
    );
}

// ---- Timers ----

#[test]
fn timer2_counts_at_64_khz_and_timers01_at_8_khz() {
    let mut apu = Apu::new();
    for n in 0..3 {
        apu.write(regs::T0TARGET + n, 1);
    }
    apu.write(regs::CONTROL, 0x07);
    apu.tick(TIMER2_DIVIDER - 1);
    assert_eq!(apu.peek(0xFF), 0);
    apu.tick(1);
    assert_eq!(apu.peek(0xFF), 1);
    apu.tick(TIMER01_DIVIDER - TIMER2_DIVIDER);
    assert_eq!(apu.peek(0xFD), 1);
    assert_eq!(apu.peek(0xFE), 1);
    assert_eq!(apu.peek(0xFF), 8);
}

#[test]
fn timer_target_divides_and_counter_wraps_at_16() {
    let mut apu = Apu::new();
    apu.write(0xFC, 3);
    apu.write(regs::CONTROL, 0x04);
    apu.tick(TIMER2_DIVIDER * 3 * 5);
    assert_eq!(apu.peek(0xFF), 5);
    apu.tick(TIMER2_DIVIDER * 3 * 12);
    assert_eq!(apu.read(0xFF), 17 & 0x0F);
    assert_eq!(apu.read(0xFF), 0, "cleared on read");
    // peek does not clear.
    apu.tick(TIMER2_DIVIDER * 3);
    assert_eq!(apu.peek(0xFF), 1);
    assert_eq!(apu.peek(0xFF), 1);
}

#[test]
fn timer_target_zero_means_256() {
    let mut apu = Apu::new();
    apu.write(regs::CONTROL, 0x01);
    apu.tick(TIMER01_DIVIDER * 255);
    assert_eq!(apu.read(0xFD), 0);
    apu.tick(TIMER01_DIVIDER);
    assert_eq!(apu.read(0xFD), 1);
}

#[test]
fn timer_disable_stops_and_enable_restarts() {
    let mut apu = Apu::new();
    apu.write(0xFC, 4);
    apu.write(regs::CONTROL, 0x04);
    apu.tick(TIMER2_DIVIDER * 6); // counter 1, divider 2
    assert_eq!(apu.timer(2).divider, 2);
    apu.write(regs::CONTROL, 0x00);
    apu.tick(TIMER2_DIVIDER * 100);
    assert_eq!(apu.timer(2).counter, 1, "disabled timers hold");
    apu.write(regs::CONTROL, 0x04);
    assert_eq!(apu.timer(2).counter, 0, "0 -> 1 clears the stages");
    apu.tick(TIMER2_DIVIDER * 3);
    // Writing 1 to an enabled timer does not restart it.
    apu.write(regs::CONTROL, 0x04);
    assert_eq!(apu.timer(2).divider, 3);
    apu.tick(TIMER2_DIVIDER);
    assert_eq!(apu.peek(0xFF), 1);
}

// ---- DSP clocking and audio output ----

#[test]
fn one_dsp_sample_every_32_clocks() {
    let mut apu = Apu::new();
    apu.set_raw_capture(true);
    let mut raw = Vec::new();
    apu.tick(31);
    apu.take_raw_samples(&mut raw);
    assert!(raw.is_empty());
    apu.tick(1);
    apu.take_raw_samples(&mut raw);
    assert_eq!(raw.len(), 1);
    // Odd chunk sizes add up.
    for _ in 0..100 {
        apu.tick(7);
    }
    apu.take_raw_samples(&mut raw);
    assert_eq!(raw.len(), 1 + 700 / 32);
    assert_eq!(apu.cycles(), 732);
}

#[test]
fn resampler_rates() {
    let mut apu = Apu::new();
    apu.set_sample_rate(DSP_SAMPLE_RATE);
    apu.tick(CYCLES_PER_SAMPLE * 1000);
    assert_eq!(apu.buffered_frames(), 1000);
    let mut out = Vec::new();
    apu.take_samples(&mut out);
    assert_eq!(out.len(), 2000);
    assert_eq!(apu.buffered_frames(), 0);

    apu.set_sample_rate(48_000.0);
    apu.tick(CYCLES_PER_SAMPLE * 1000);
    let frames = apu.buffered_frames();
    assert!((1499..=1501).contains(&frames), "{frames}");
    let mut mono = Vec::new();
    apu.take_samples_mono(&mut mono);
    assert_eq!(mono.len(), frames);

    apu.set_sample_rate(0.0);
    assert_eq!(apu.sample_rate(), 0.0);
    apu.tick(CYCLES_PER_SAMPLE * 1000);
    assert_eq!(apu.buffered_frames(), 0);
    apu.set_sample_rate(f64::NAN);
    assert_eq!(apu.sample_rate(), 0.0);
}

#[test]
fn resampler_scales_and_interpolates() {
    let mut r = Resampler::new(DSP_SAMPLE_RATE);
    r.push(16384, -16384);
    r.push(16384, -16384);
    assert_eq!(r.frames, [[0.0, 0.0], [0.5, -0.5]]);
    let mut r = Resampler::new(DSP_SAMPLE_RATE * 2.0);
    r.push(0, 0);
    r.push(16384, 0);
    assert_eq!(r.frames[2], [0.0, 0.0]);
    assert_eq!(r.frames[3], [0.25, 0.0]);
}

/// Sets DSP register `addr` through `$F2/$F3` as an SPC700 driver would.
fn dsp_write(apu: &mut Apu, addr: u8, value: u8) {
    apu.write(regs::DSPADDR, addr);
    apu.write(regs::DSPDATA, value);
}

#[test]
fn voice_played_through_the_bus_reaches_the_f32_output() {
    let mut apu = Apu::new();
    // Directory at $0100, one looping two-block sample at $0200.
    let ram = apu.ram_mut();
    ram[0x100..0x104].copy_from_slice(&[0x00, 0x02, 0x00, 0x02]);
    ram[0x200..0x209].copy_from_slice(&[0xB0, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);
    ram[0x209..0x212].copy_from_slice(&[0xB3, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);
    for (addr, value) in [
        (reg::FLG, 0x20),
        (reg::DIR, 0x01),
        (reg::MVOLL, 0x7F),
        (reg::MVOLR, 0x7F),
        (reg::voice::VOLL, 0x7F),
        (reg::voice::VOLR, 0x7F),
        (reg::voice::PITCHH, 0x10),
        (reg::voice::GAIN, 0x7F),
        (reg::KON, 0x01),
    ] {
        dsp_write(&mut apu, addr, value);
    }
    apu.set_sample_rate(48_000.0);
    apu.tick(SPC_CLOCK / 100); // 10 ms
    let mut out = Vec::new();
    apu.take_samples(&mut out);
    assert!((958..=962).contains(&out.len()), "{}", out.len());
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    assert!(peak > 0.3 && peak <= 1.0, "{peak}");
    assert!(out.chunks(2).all(|f| f[0] == f[1]), "centered voice");
}

// ---- Save states ----

/// A sound module playing two voices (GAIN and ADSR, one on noise) with
/// echo and the FIR filter on, while the SPC700 runs the IPL.
fn busy_snes_apu() -> SnesApu {
    let mut sys = SnesApu::new();
    let apu = sys.apu_mut();
    let ram = apu.ram_mut();
    ram[0x100..0x104].copy_from_slice(&[0x00, 0x02, 0x00, 0x02]);
    ram[0x200..0x209].copy_from_slice(&[0xB0, 0x17, 0x7F, 0x27, 0x77, 0x99, 0x29, 0x93, 0x19]);
    ram[0x209..0x212].copy_from_slice(&[0xB7, 0x77, 0x17, 0x75, 0x77, 0x95, 0x99, 0x92, 0x99]);
    for (addr, value) in [
        (reg::FLG, 0x05),
        (reg::DIR, 0x01),
        (reg::MVOLL, 0x7F),
        (reg::MVOLR, 0x60),
        (reg::EVOLL, 0x40),
        (reg::EVOLR, 0x30),
        (reg::EFB, 0x50),
        (reg::ESA, 0x80),
        (reg::EDL, 0x02),
        (reg::EON, 0x03),
        (reg::NON, 0x02),
        (reg::FIR0, 0x30),
        (reg::FIR0 + 0x70, 0x40),
        (reg::voice::VOLL, 0x7F),
        (reg::voice::VOLR, 0x50),
        (reg::voice::PITCHH, 0x0C),
        (reg::voice::GAIN, 0xDF),
        (0x10 | reg::voice::VOLL, 0x30),
        (0x10 | reg::voice::VOLR, 0x70),
        (0x10 | reg::voice::PITCHH, 0x08),
        (0x10 | reg::voice::ADSR1, 0xCA),
        (0x10 | reg::voice::ADSR2, 0x6B),
        (reg::KON, 0x03),
    ] {
        dsp_write(apu, addr, value);
    }
    sys.set_sample_rate(44_100.0);
    sys
}

/// Runs `ms` milliseconds of master time and returns the f32 output.
fn run_ms(sys: &mut SnesApu, ms: u64) -> Vec<f32> {
    sys.catch_up(MASTER_CLOCK_NTSC * ms / 1000);
    let mut out = Vec::new();
    sys.take_samples(&mut out);
    out
}

fn save(sys: &SnesApu) -> Vec<u8> {
    let mut w = StateWriter::new();
    sys.save(&mut w);
    w.finish()
}

#[test]
fn snes_apu_state_round_trips_mid_note() {
    let mut sys = busy_snes_apu();
    run_ms(&mut sys, 7);
    // Stop between samples; audio made before the save is drained, a
    // load drops it.
    sys.catch_up(1234);
    sys.take_samples(&mut Vec::new());
    let state = save(&sys);
    let expected = run_ms(&mut sys, 40);
    assert!(expected.iter().any(|&s| s != 0.0), "voices are audible");

    let mut copy = SnesApu::new();
    copy.set_sample_rate(44_100.0);
    let mut r = StateReader::new(&state);
    copy.load(&mut r).unwrap();
    assert_eq!(r.remaining(), 0);
    assert_eq!(save(&copy), state, "a loaded state saves back identically");
    assert_eq!(run_ms(&mut copy, 40), expected);
    assert_eq!(copy.cycles(), sys.cycles());
    assert_eq!(copy.cpu(), sys.cpu());
    assert_eq!(copy.apu().ram()[..], sys.apu().ram()[..]);
}

#[test]
fn snes_apu_state_rejects_bad_data() {
    let state = save(&busy_snes_apu());
    let mut sys = SnesApu::new();
    for len in [0, 1, 100, state.len() - 1] {
        let mut r = StateReader::new(&state[..len]);
        assert_eq!(sys.load(&mut r), Err(StateError::Truncated), "{len} bytes");
    }
    // The SPC700 run state is the 8th byte.
    let mut bad = state.clone();
    bad[7] = 9;
    let err = sys.load(&mut StateReader::new(&bad)).unwrap_err();
    assert!(matches!(err, StateError::Invalid(_)), "{err:?}");
}
