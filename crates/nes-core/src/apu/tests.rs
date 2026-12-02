use alloc::vec;
use alloc::vec::Vec;

use super::*;
use crate::{HEADER_SIZE, Nes, PRG_UNIT};
use mos6502::Bus;

/// A silent APU (no sample generation), so tests run fast.
fn apu() -> Apu {
    let mut apu = Apu::new();
    apu.set_sample_rate(0.0);
    apu
}

fn clock(apu: &mut Apu, cycles: u32) {
    for _ in 0..cycles {
        apu.clock();
    }
}

// ---- Envelope ----

#[test]
fn envelope_constant_volume() {
    let mut env = Envelope::default();
    env.write(0x1A);
    env.start = true;
    for _ in 0..40 {
        env.clock();
        assert_eq!(env.output(), 0x0A);
    }
}

#[test]
fn envelope_decays_once_per_period_and_stops_at_zero() {
    let mut env = Envelope::default();
    env.write(0x02); // decay, period 2 + 1 quarter frames
    env.start = true;
    env.clock(); // start: decay = 15, divider = 2
    assert_eq!(env.output(), 15);
    let mut levels = Vec::new();
    for _ in 0..3 * 16 {
        env.clock();
        levels.push(env.output());
    }
    assert_eq!(&levels[..6], &[15, 15, 14, 14, 14, 13]);
    assert_eq!(levels[44], 0);
    assert_eq!(*levels.last().unwrap(), 0);
}

#[test]
fn envelope_loops_back_to_15() {
    let mut env = Envelope::default();
    env.write(0x20); // loop, period 1
    env.start = true;
    env.clock();
    for expected in (0..15).rev() {
        env.clock();
        assert_eq!(env.output(), expected);
    }
    env.clock();
    assert_eq!(env.output(), 15);
}

// ---- Length counter ----

#[test]
fn length_counter_loads_only_when_enabled() {
    let mut apu = apu();
    apu.write_register(0x4003, 0x08); // index 1 -> 254
    assert_eq!(apu.peek_status() & 0x01, 0);
    apu.write_register(0x4015, 0x0F);
    apu.write_register(0x4003, 0x08);
    apu.write_register(0x4007, 0x00); // index 0 -> 10
    apu.write_register(0x400B, 0xF8); // index 31 -> 30
    apu.write_register(0x400F, 0x18); // index 3 -> 2
    assert_eq!(apu.pulse[0].length.value, 254);
    assert_eq!(apu.pulse[1].length.value, 10);
    assert_eq!(apu.triangle.length.value, 30);
    assert_eq!(apu.noise.length.value, 2);
    assert_eq!(apu.peek_status() & 0x0F, 0x0F);
    // Disabling clears the counter at once.
    apu.write_register(0x4015, 0x0E);
    assert_eq!(apu.peek_status() & 0x0F, 0x0E);
}

#[test]
fn length_counter_counts_half_frames_unless_halted() {
    let mut apu = apu();
    apu.write_register(0x4015, 0x03);
    apu.write_register(0x4000, 0x00);
    apu.write_register(0x4003, 0x18); // 2
    apu.write_register(0x4004, 0x20); // halt
    apu.write_register(0x4007, 0x18);
    apu.half_frame();
    assert_eq!(apu.pulse[0].length.value, 1);
    apu.half_frame();
    apu.half_frame();
    assert_eq!(apu.pulse[0].length.value, 0);
    assert_eq!(apu.pulse[1].length.value, 2);
    assert_eq!(apu.peek_status() & 0x03, 0x02);
}

#[test]
fn length_counter_table() {
    assert_eq!(LENGTH_TABLE[0], 10);
    assert_eq!(LENGTH_TABLE[1], 254);
    assert_eq!(LENGTH_TABLE[0x18], 192);
    assert_eq!(LENGTH_TABLE[0x1F], 30);
}

// ---- Pulse and sweep ----

#[test]
fn sweep_negate_differs_between_pulse_channels() {
    let mut apu = apu();
    for base in [0x4000, 0x4004] {
        apu.write_register(base + 1, 0x89); // enabled, period 0, negate, shift 1
        apu.write_register(base + 2, 0x00);
        apu.write_register(base + 3, 0x01); // period $100
    }
    assert_eq!(apu.pulse[0].target_period(), 0x100 - 0x80 - 1);
    assert_eq!(apu.pulse[1].target_period(), 0x100 - 0x80);
    apu.half_frame();
    assert_eq!(apu.pulse[0].period, 0x7F);
    assert_eq!(apu.pulse[1].period, 0x80);
}

#[test]
fn sweep_adds_and_respects_divider_period() {
    let mut pulse = Pulse::new(false);
    pulse.write(1, 0xA2); // enabled, divider period 2, shift 2
    pulse.write(2, 0x00);
    pulse.write(3, 0x02); // period $200
    pulse.clock_sweep(); // divider 0 => update to $280, reload to 2
    assert_eq!(pulse.period, 0x280);
    pulse.clock_sweep();
    pulse.clock_sweep();
    assert_eq!(pulse.period, 0x280);
    pulse.clock_sweep();
    assert_eq!(pulse.period, 0x320);
}

#[test]
fn sweep_muting_rules() {
    let mut pulse = Pulse::new(true);
    pulse.length.set_enabled(true);
    pulse.write(0, 0xBF); // duty 2, halt, constant volume 15
    pulse.write(3, 0x08); // length, period high 0
    // Period below 8 mutes.
    pulse.write(2, 0x07);
    assert!(pulse.muted());
    pulse.write(2, 0x08);
    assert!(!pulse.muted());
    // A target above $7FF mutes even with the sweep disabled, and the
    // period does not change.
    pulse.write(2, 0x00);
    pulse.write(3, 0x0C); // period $400
    pulse.write(1, 0x00); // disabled, shift 0: target = $800
    assert!(pulse.muted());
    pulse.clock_sweep();
    assert_eq!(pulse.period, 0x400);
    // Negate never overflows.
    pulse.write(1, 0x08);
    assert!(!pulse.muted());
}

#[test]
fn pulse_duty_waveform_and_timer() {
    let mut pulse = Pulse::new(false);
    pulse.length.set_enabled(true);
    pulse.write(0, 0x3F); // duty 0 (12.5%), constant volume 15
    pulse.write(2, 0x10);
    pulse.write(3, 0x08); // restarts the sequencer at step 0
    let mut wave = Vec::new();
    for _ in 0..8 {
        wave.push(pulse.output());
        for _ in 0..=0x10 {
            pulse.clock_timer();
        }
    }
    assert_eq!(wave, [0, 15, 0, 0, 0, 0, 0, 0]);
}

// ---- Triangle ----

#[test]
fn linear_counter_reload_and_control() {
    let mut tri = Triangle::default();
    tri.write(0, 0x03); // control clear, reload 3
    tri.write(3, 0x00);
    tri.clock_linear(); // reload, then clear the reload flag
    assert_eq!((tri.linear, tri.linear_reload), (3, false));
    tri.clock_linear();
    tri.clock_linear();
    tri.clock_linear();
    tri.clock_linear();
    assert_eq!(tri.linear, 0);
    // With control set the reload flag stays, so it keeps reloading.
    tri.write(0, 0x85);
    tri.write(3, 0x00);
    for _ in 0..4 {
        tri.clock_linear();
        assert_eq!(tri.linear, 5);
    }
}

#[test]
fn triangle_steps_only_with_both_counters_nonzero() {
    let mut tri = Triangle::default();
    tri.length.set_enabled(true);
    tri.write(0, 0x10);
    tri.write(2, 0x02);
    tri.write(3, 0x08);
    for _ in 0..9 {
        tri.clock_timer();
    }
    assert_eq!(tri.step, 0, "linear counter is 0 until a quarter frame");
    tri.clock_linear();
    for _ in 0..9 {
        tri.clock_timer();
    }
    assert_eq!(tri.step, 3);
    assert_eq!(tri.output(), 12);
}

// ---- Noise ----

fn lfsr_period(short_mode: bool) -> u32 {
    let mut noise = Noise::new();
    noise.short_mode = short_mode;
    noise.period = 1;
    let start = noise.lfsr;
    for n in 1..=40_000 {
        noise.clock_timer();
        if noise.lfsr == start {
            return n;
        }
    }
    0
}

#[test]
fn noise_lfsr_sequence_lengths() {
    assert_eq!(lfsr_period(false), 32767);
    assert_eq!(lfsr_period(true), 93);
}

#[test]
fn noise_period_table_and_output() {
    let mut apu = apu();
    apu.write_register(0x4015, 0x08);
    apu.write_register(0x400C, 0x1F);
    apu.write_register(0x400E, 0x8F);
    apu.write_register(0x400F, 0x08);
    assert!(apu.noise.short_mode);
    assert_eq!(apu.noise.period, 4068);
    // The shift register starts at 1: bit 0 set mutes.
    assert_eq!(apu.noise.output(), 0);
    apu.noise.clock_timer();
    assert_eq!(apu.noise.lfsr, 0x4000);
    assert_eq!(apu.noise.output(), 15);
}

// ---- Frame counter ----

#[test]
fn four_step_mode_sets_frame_irq() {
    let mut apu = apu();
    clock(&mut apu, FRAME_STEP_4 - 1);
    assert!(!apu.irq());
    apu.clock();
    assert!(apu.irq());
    assert_eq!(apu.read_status() & 0x40, 0x40);
    assert!(!apu.irq(), "reading $4015 drops the IRQ output");
    // Set again on the next two cycles.
    apu.clock();
    assert!(apu.irq());
    apu.read_status();
    apu.clock();
    assert!(apu.irq());
    apu.read_status();
    // The sequence restarts: next IRQ one period later.
    clock(&mut apu, FRAME_STEP_4 - 1);
    assert!(!apu.irq());
    apu.clock();
    assert!(apu.irq());
}

/// The frame IRQ flag seen by a `$4015` read one cycle after another
/// read, the first on a get cycle (an odd count) or a put cycle.
fn frame_irq_after_read(first_on_get: bool) -> bool {
    let mut apu = apu();
    clock(&mut apu, FRAME_4_STEP_END + 10 + u32::from(first_on_get));
    assert_eq!(apu.cycles() & 1 == 1, first_on_get);
    assert_eq!(apu.read_status() & 0x40, 0x40);
    assert!(!apu.irq(), "the IRQ output drops at once");
    apu.clock();
    let flag = apu.read_status() & 0x40 != 0;
    apu.clock();
    assert_eq!(apu.read_status() & 0x40, 0, "cleared by the next get cycle");
    assert!(!apu.irq());
    flag
}

#[test]
fn frame_irq_flag_clears_when_the_next_get_cycle_starts() {
    // AccuracyCoin's "Frame Counter IRQ" tests 6 and 7 and the
    // `SLO $4015,X` parity sync of its "DMA + $2002 Read".
    assert!(!frame_irq_after_read(false), "put -> get clears it");
    assert!(frame_irq_after_read(true), "get -> put keeps it");
}

#[test]
fn frame_irq_setting_again_cancels_a_pending_clear() {
    let mut apu = apu();
    clock(&mut apu, FRAME_STEP_4 + 1);
    assert_eq!(apu.cycles() & 1, 1);
    apu.read_status();
    apu.clock(); // put cycle: the flag sets again
    apu.clock(); // get cycle: no clear left to apply
    assert!(apu.irq());
    assert_eq!(apu.peek_status() & 0x40, 0x40);
}

#[test]
fn irq_inhibit_clears_and_blocks_frame_irq() {
    let mut apu = apu();
    clock(&mut apu, FRAME_STEP_4);
    assert!(apu.irq());
    apu.write_register(0x4017, 0x40);
    assert!(!apu.irq());
    clock(&mut apu, 3 * FRAME_4_STEP_END);
    assert!(!apu.irq());
}

#[test]
fn inhibited_frame_irq_flag_shows_for_two_cycles() {
    // AccuracyCoin's "Frame Counter IRQ" tests I to M: with IRQs
    // inhibited, `$4015` bit 6 reads set on cycles 29828 and 29829
    // and clear from 29830, and no IRQ is raised.
    let mut apu = apu();
    apu.write_register(0x4017, 0x40);
    clock(&mut apu, 3); // the reset takes effect (written on an even cycle)
    assert_eq!(apu.frame_cycle, 0);
    clock(&mut apu, FRAME_STEP_4 - 1);
    assert_eq!(apu.peek_status() & 0x40, 0);
    let mut flags = Vec::new();
    for _ in FRAME_STEP_4..=FRAME_4_STEP_END + 1 {
        apu.clock();
        flags.push(apu.peek_status() & 0x40 != 0);
        assert!(!apu.irq(), "an inhibited flag raises no IRQ");
    }
    assert_eq!(flags, [true, true, false, false]);
}

#[test]
fn five_step_mode_has_no_irq() {
    let mut apu = apu();
    apu.write_register(0x4017, 0x80);
    clock(&mut apu, 3 * FRAME_5_STEP_END);
    assert!(!apu.irq());
}

/// Cycles from a `$4017` write until the half-frame clock that 5-step
/// mode generates when the reset takes effect.
fn write_delay(odd: bool) -> u32 {
    let mut apu = apu();
    clock(&mut apu, 100 + u32::from(odd));
    apu.write_register(0x4015, 0x01);
    apu.write_register(0x4003, 0x18);
    apu.write_register(0x4017, 0x80);
    let mut n = 0;
    while apu.pulse[0].length.value == 2 {
        apu.clock();
        n += 1;
    }
    n
}

#[test]
fn frame_counter_write_delay_depends_on_cycle_parity() {
    assert_eq!(write_delay(false), 3);
    assert_eq!(write_delay(true), 4);
}

#[test]
fn quarter_and_half_frame_positions_4_step() {
    let mut apu = apu();
    apu.write_register(0x4015, 0x01);
    apu.write_register(0x4000, 0x00); // envelope period 0
    apu.write_register(0x4003, 0x18); // length 2
    let mut halves = Vec::new();
    for cycle in 1..=FRAME_4_STEP_END {
        let before = apu.pulse[0].length.value;
        apu.clock();
        if apu.pulse[0].length.value != before {
            halves.push(cycle);
        }
    }
    assert_eq!(halves, [FRAME_STEP_2, FRAME_STEP_4 + 1]);
}

#[test]
fn five_step_half_frame_positions() {
    let mut apu = apu();
    apu.write_register(0x4017, 0x80);
    clock(&mut apu, 3); // reset with immediate quarter + half frame
    apu.write_register(0x4015, 0x01);
    apu.write_register(0x4003, 0x08); // 254
    let mut halves = Vec::new();
    for cycle in 1..=FRAME_5_STEP_END {
        let before = apu.pulse[0].length.value;
        apu.clock();
        if apu.pulse[0].length.value != before {
            halves.push(cycle);
        }
    }
    assert_eq!(halves, [FRAME_STEP_2, FRAME_STEP_5]);
}

// ---- $4015 ----

#[test]
fn status_write_clears_dmc_irq_and_read_keeps_it() {
    let mut apu = apu();
    apu.dmc.irq = true;
    apu.frame_irq = true;
    assert_eq!(apu.read_status() & 0xC0, 0xC0);
    clock(&mut apu, 1); // the next get cycle clears the frame flag
    assert_eq!(apu.read_status() & 0xC0, 0x80);
    apu.write_register(0x4015, 0x00);
    assert!(!apu.irq());
}

// ---- DMC ----

#[test]
fn dmc_registers_and_enable() {
    let mut apu = apu();
    apu.write_register(0x4010, 0x0F);
    apu.write_register(0x4012, 0xFF);
    apu.write_register(0x4013, 0x01);
    assert_eq!(apu.dmc.rate, 54);
    assert_eq!(apu.dmc.sample_addr, 0xFFC0);
    assert_eq!(apu.dmc.sample_len, 17);
    assert_eq!(apu.dmc_fetch_address(), None);
    apu.write_register(0x4015, 0x10);
    assert_eq!(apu.peek_status() & 0x10, 0x10);
    // The first byte is requested in the second APU cycle after the
    // write: 2 CPU cycles after one on an even APU count, else 3.
    assert_eq!(apu.dmc_fetch_address(), None);
    apu.clock();
    assert_eq!(apu.dmc_fetch_address(), None);
    apu.clock();
    assert_eq!(apu.dmc_fetch_address(), Some(0xFFC0));
    apu.dmc_fill(0x55);
    assert_eq!(apu.dmc_fetch_address(), None, "buffer is full");
    // Disabling stops the sample (the buffered byte still plays) at
    // the start of the second APU cycle after the write: 2 CPU cycles
    // after one on an even APU count.
    apu.write_register(0x4015, 0x00);
    assert_eq!(apu.peek_status() & 0x10, 0x10);
    apu.clock();
    assert_eq!(apu.peek_status() & 0x10, 0x10);
    assert!(!apu.take_dmc_dma_stop());
    apu.clock();
    assert_eq!(apu.peek_status() & 0x10, 0);
    assert!(apu.take_dmc_dma_stop(), "the bus stops a DMC DMA");
    assert!(!apu.take_dmc_dma_stop());
}

#[test]
fn dmc_disable_waits_3_cycles_after_an_odd_count_and_is_not_restarted() {
    let mut apu = apu();
    apu.write_register(0x4015, 0x10);
    clock(&mut apu, 3);
    assert_eq!(apu.cycles() & 1, 1);
    apu.write_register(0x4015, 0x00);
    clock(&mut apu, 2);
    assert_eq!(apu.peek_status() & 0x10, 0x10);
    // A second disable and an enable while the first waits change
    // nothing: the delay is not restarted, and bytes still remain, so
    // the sample is not restarted either.
    apu.write_register(0x4015, 0x00);
    apu.write_register(0x4015, 0x10);
    clock(&mut apu, 1);
    assert_eq!(apu.peek_status() & 0x10, 0);
}

#[test]
fn dmc_address_wraps_to_8000_and_irq_at_end() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0x80); // IRQ enabled
    dmc.write(2, 0xFF);
    dmc.write(3, 0x04); // 65 bytes from $FFC0
    dmc.set_enabled(true, 0);
    for _ in 0..64 {
        dmc.fill(0);
        dmc.buffer = None;
    }
    assert_eq!(dmc.addr, 0x8000);
    assert!(!dmc.irq);
    dmc.fill(0);
    assert_eq!((dmc.bytes_remaining, dmc.irq), (0, true));
    // $4010 with the IRQ disabled clears the flag.
    dmc.write(0, 0x00);
    assert!(!dmc.irq);
}

#[test]
fn dmc_loop_restarts_without_irq() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0xC0); // IRQ + loop
    dmc.write(2, 0x00);
    dmc.write(3, 0x00); // 1 byte from $C000
    dmc.set_enabled(true, 0);
    dmc.fill(0xAA);
    assert!(!dmc.irq);
    assert_eq!((dmc.addr, dmc.bytes_remaining), (0xC000, 1));
}

#[test]
fn dmc_output_unit_moves_level_by_two_and_clamps() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0x0F); // rate 54
    dmc.write(1, 0x7E); // level 126
    dmc.write(3, 0x00);
    dmc.set_enabled(true, 0);
    dmc.fill(0b0000_0011);
    // Finish the current (silent) output cycle so the byte is loaded.
    while dmc.silence {
        dmc.clock_timer();
    }
    let mut levels = Vec::new();
    for _ in 0..8 {
        for _ in 0..54 {
            dmc.clock_timer();
        }
        levels.push(dmc.level);
    }
    // +2 is refused above 125, -2 applies.
    assert_eq!(levels, [126, 126, 124, 122, 120, 118, 116, 114]);
    // Empty buffer: the next output cycle is silent.
    assert!(dmc.silence);
}

#[test]
fn dmc_rate_sets_bit_period() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0x00); // rate 428
    dmc.timer = 0;
    dmc.bits_remaining = 8;
    let mut cycles = 0;
    while dmc.bits_remaining == 8 {
        dmc.clock_timer();
        cycles += 1;
    }
    assert_eq!(cycles, 1);
    while dmc.bits_remaining == 7 {
        dmc.clock_timer();
        cycles += 1;
    }
    assert_eq!(cycles, 1 + 428);
}

#[test]
fn dmc_rate_write_on_the_reload_cycle_reloads_with_the_new_rate() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0x00); // rate 428
    dmc.timer = 0;
    dmc.clock_timer();
    assert_eq!(dmc.timer, 427);
    // Same CPU cycle as the reload: the new period is loaded.
    dmc.write(0, 0x0F); // rate 54
    assert_eq!(dmc.timer, 53);
}

#[test]
fn dmc_rate_write_between_reloads_keeps_the_count() {
    let mut dmc = Dmc::new();
    dmc.write(0, 0x00); // rate 428
    dmc.timer = 0;
    dmc.clock_timer();
    dmc.clock_timer();
    dmc.write(0, 0x0F); // rate 54
    assert_eq!(dmc.timer, 426);
    // The next reload uses the new rate.
    for _ in 0..427 {
        dmc.clock_timer();
    }
    assert_eq!(dmc.timer, 53);
}

// ---- Mixer and samples ----

#[test]
fn mixer_tables() {
    assert_eq!(mix(0, 0, 0, 0, 0), 0.0);
    let full = mix(15, 15, 15, 15, 127);
    assert!((full - 1.0).abs() < 0.02, "{full}");
    // Pulse 1 + pulse 2 at 15: 95.52 / (8128 / 30 + 100).
    assert!((mix(15, 15, 0, 0, 0) - 0.2575).abs() < 0.001);
    // The mix is nonlinear: two channels are less than twice one.
    assert!(mix(15, 15, 0, 0, 0) < 2.0 * mix(15, 0, 0, 0, 0));
}

#[test]
fn resampler_produces_the_requested_rate() {
    let mut apu = Apu::new();
    apu.set_sample_rate(48_000.0);
    clock(&mut apu, 1_789_773 / 10);
    let n = apu.buffered_samples();
    assert!((4799..=4801).contains(&n), "{n}");
    let mut out = vec![1.0];
    apu.take_samples(&mut out);
    assert_eq!(out.len(), n + 1);
    assert_eq!(apu.buffered_samples(), 0);
    // At power-on the triangle outputs 15 (a DC offset); the high-pass
    // filters remove it.
    assert!(out[n - 1000..].iter().all(|s| s.abs() < 1e-4));
}

#[test]
fn disabled_sample_rate_generates_nothing() {
    let mut apu = apu();
    clock(&mut apu, 100_000);
    assert_eq!(apu.buffered_samples(), 0);
}

#[test]
fn sample_buffer_is_capped() {
    let mut apu = Apu::new();
    apu.set_sample_rate(CPU_CLOCK_NTSC / 2.0);
    clock(&mut apu, 2 * MAX_BUFFERED_SAMPLES as u32 + 100);
    assert_eq!(apu.buffered_samples(), MAX_BUFFERED_SAMPLES);
}

#[test]
fn square_wave_is_audible_and_centered() {
    let mut apu = Apu::new();
    apu.write_register(0x4015, 0x01);
    apu.write_register(0x4000, 0xBF); // 50%, constant volume 15
    apu.write_register(0x4002, 0xFD);
    apu.write_register(0x4003, 0x08); // period $0FD: about 440 Hz
    clock(&mut apu, 1_789_773 / 2);
    let mut out = Vec::new();
    apu.take_samples(&mut out);
    let tail = &out[out.len() / 2..];
    let max = tail.iter().copied().fold(f32::MIN, f32::max);
    let min = tail.iter().copied().fold(f32::MAX, f32::min);
    let mean = tail.iter().sum::<f32>() / tail.len() as f32;
    assert!(max > 0.05 && min < -0.05, "{min} {max}");
    assert!(mean.abs() < 0.01, "{mean}");
}

// ---- Wired into the NES ----

/// NROM-128 image: `program` at `$C000` (reset vector), `irq` handler at
/// `$C100`, the rest of PRG filled with `fill`.
fn nes_with(program: &[u8], irq: &[u8], fill: u8) -> Nes {
    let mut data = vec![0u8; HEADER_SIZE];
    data[0..4].copy_from_slice(b"NES\x1A");
    data[4] = 1;
    data[5] = 1;
    let mut prg = vec![fill; PRG_UNIT];
    prg[..program.len()].copy_from_slice(program);
    prg[0x100..0x100 + irq.len()].copy_from_slice(irq);
    prg[PRG_UNIT - 4..PRG_UNIT - 2].copy_from_slice(&0xC000u16.to_le_bytes());
    prg[PRG_UNIT - 2..].copy_from_slice(&0xC100u16.to_le_bytes());
    data.extend_from_slice(&prg);
    data.extend(core::iter::repeat_n(0, 8192));
    let mut nes = Nes::from_ines(&data).unwrap();
    nes.set_audio_sample_rate(0.0);
    nes
}

#[test]
fn frame_irq_reaches_the_cpu() {
    // CLI; loop: JMP loop. IRQ: INC $10; LDA $4015 (acknowledge); RTI.
    let mut nes = nes_with(
        &[0x58, 0x4C, 0x01, 0xC0],
        &[0xE6, 0x10, 0xAD, 0x15, 0x40, 0x40],
        0xEA,
    );
    while nes.cpu.cycles < 7 + u64::from(FRAME_4_STEP_END) * 2 + 100 {
        nes.step().unwrap();
    }
    assert_eq!(nes.bus.ram[0x10], 2);
    assert!(!nes.bus.apu.irq());
}

#[test]
fn apu_runs_in_step_with_the_cpu() {
    let mut nes = nes_with(&[0xEA, 0xEA, 0xAD, 0x15, 0x40], &[], 0xEA);
    assert_eq!(nes.bus.apu.cycles(), nes.cpu.cycles);
    for _ in 0..3 {
        nes.step().unwrap();
        assert_eq!(nes.bus.apu.cycles(), nes.cpu.cycles);
    }
    nes.bus.write(0x4015, 0x01);
    nes.bus.write(0x4003, 0x08);
    assert_eq!(nes.bus.read(0x4015) & 0x01, 0x01);
}

#[test]
fn dmc_fetch_reads_rom_and_stalls_the_cpu() {
    // The DMC plays one byte from $C000 (the first program byte).
    let program = [
        0xA9, 0x00, // LDA #$00
        0x8D, 0x12, 0x40, // STA $4012: address $C000
        0x8D, 0x13, 0x40, // STA $4013: 1 byte
        0xA9, 0x10, // LDA #$10
        0x8D, 0x15, 0x40, // STA $4015: start
        0xEA, // NOP
    ];
    let mut nes = nes_with(&program, &[], 0xEA);
    let mut taken = 0;
    for _ in 0..7 {
        taken += nes.step().unwrap();
    }
    // The byte is in the buffer, or already in the output shift register.
    let dmc = &nes.bus.apu.dmc;
    assert!(dmc.buffer == Some(0xA9) || dmc.shift == 0xA9);
    assert_eq!(nes.bus.apu.peek_status() & 0x10, 0);
    // The $4015 write lands on cycle 22 (even), so the request comes 3
    // cycles later (25), after the NOP, and halts the next NOP's opcode
    // fetch on 26 (a get cycle): halt, dummy (27), fetch (28).
    assert_eq!(taken, 2 + 4 + 4 + 2 + 4 + 2 + 2 + 3);
    assert_eq!(nes.cpu.cycles, 7 + u64::from(taken));
    assert_eq!(nes.bus.apu.cycles(), nes.cpu.cycles);
}
