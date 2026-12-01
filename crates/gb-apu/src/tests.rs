use alloc::vec::Vec;

use super::*;

/// A powered-on, silent APU (no sample generation) driven by
/// `div_event`, so tests run fast and step the sequencer by hand.
fn apu(model: Model) -> Apu {
    let mut apu = Apu::new(model);
    apu.set_sample_rate(0.0);
    apu.write(0xFF26, 0x80);
    apu.set_internal_sequencer(false);
    apu
}

fn div(apu: &mut Apu, n: u32) {
    for _ in 0..n {
        apu.div_event();
    }
}

// ---- Register reads ----

#[test]
fn read_masks_after_power_on() {
    let apu = apu(Model::Dmg);
    for (i, &mask) in READ_MASKS.iter().enumerate().take(0x16) {
        assert_eq!(apu.read(0xFF10 + i as u16), mask, "reg {:#06X}", 0xFF10 + i);
    }
    assert_eq!(apu.read(0xFF26), 0xF0);
    for addr in 0xFF27..=0xFF2F {
        assert_eq!(apu.read(addr), 0xFF);
    }
}

#[test]
fn registers_read_back_written_bits() {
    let mut apu = apu(Model::Dmg);
    for addr in 0xFF10..=0xFF25u16 {
        // Leave triggers off so no channel starts.
        apu.write(addr, if (addr - 0xFF10) % 5 == 4 { 0x7F } else { 0xFF });
    }
    for addr in 0xFF10..=0xFF25u16 {
        assert_eq!(apu.read(addr), 0xFF, "reg {addr:#06X}");
    }
    apu.write(0xFF12, 0xA5);
    assert_eq!(apu.read(0xFF12), 0xA5);
    apu.write(0xFF24, 0x37);
    assert_eq!(apu.read(0xFF24), 0x37);
}

#[test]
fn nr52_reports_power_and_channel_status() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF17, 0xF0); // ch2 DAC on
    apu.write(0xFF19, 0x80); // trigger
    apu.write(0xFF1A, 0x80); // ch3 DAC on
    apu.write(0xFF1E, 0x80);
    assert_eq!(apu.read(0xFF26), 0xF6);
    apu.write(0xFF26, 0x00);
    assert_eq!(apu.read(0xFF26), 0x70);
}

#[test]
fn pcm_registers_are_cgb_only() {
    let mut dmg = apu(Model::Dmg);
    let mut cgb = apu(Model::Cgb);
    for a in [&mut dmg, &mut cgb] {
        a.write(0xFF22, 0x00);
        a.write(0xFF21, 0xA0); // volume 10
        a.write(0xFF23, 0x80);
    }
    // LFSR starts at $7FFF: bit 0 set, output low.
    assert_eq!(cgb.read(0xFF77), 0x00);
    cgb.tick(8); // one LFSR step: $3FFF, still low bit set
    cgb.ch4.lfsr = 0x7FFE;
    assert_eq!(cgb.read(0xFF77), 0xA0);
    assert_eq!(cgb.pcm34(), 0xA0);
    assert_eq!(dmg.read(0xFF76), 0xFF);
    assert_eq!(dmg.read(0xFF77), 0xFF);
}

// ---- Power ----

#[test]
fn power_off_clears_registers_and_ignores_writes() {
    let mut apu = apu(Model::Cgb);
    apu.write(0xFF12, 0xF3);
    apu.write(0xFF24, 0x77);
    apu.write(0xFF25, 0xFF);
    apu.write(0xFF26, 0x00);
    assert!(!apu.powered());
    assert_eq!(apu.read(0xFF12), 0x00);
    assert_eq!(apu.read(0xFF24), 0x00);
    assert_eq!(apu.read(0xFF25), 0x00);
    apu.write(0xFF24, 0x55);
    apu.write(0xFF11, 0xC0);
    assert_eq!(apu.read(0xFF24), 0x00);
    assert_eq!(apu.read(0xFF11), 0x3F);
    apu.write(0xFF26, 0x80);
    assert_eq!(apu.read(0xFF24), 0x00);
    assert_eq!(apu.read(0xFF26), 0xF0);
}

#[test]
fn wave_ram_survives_power_off_and_is_writable() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF30, 0x12);
    apu.write(0xFF26, 0x00);
    assert_eq!(apu.read(0xFF30), 0x12);
    apu.write(0xFF3F, 0x34);
    assert_eq!(apu.read(0xFF3F), 0x34);
}

#[test]
fn dmg_length_writable_and_kept_while_off() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF26, 0x00);
    apu.write(0xFF16, 0xFE); // length 2, duty bits dropped
    apu.write(0xFF26, 0x80);
    assert_eq!(apu.read(0xFF16), 0x3F);
    assert_eq!(apu.ch2.length.counter, 2);
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF19, 0xC0); // trigger with length enabled
    assert!(apu.channel_active(2));
    div(&mut apu, 1); // step 0 clocks length: 1
    assert!(apu.channel_active(2));
    div(&mut apu, 2); // step 2 clocks length: 0
    assert!(!apu.channel_active(2));
}

#[test]
fn cgb_power_off_clears_length_and_ignores_length_writes() {
    let mut apu = apu(Model::Cgb);
    apu.write(0xFF1B, 0x10);
    apu.write(0xFF26, 0x00);
    assert_eq!(apu.ch3.length.counter, 0);
    apu.write(0xFF11, 0x3E);
    assert_eq!(apu.ch1.length.counter, 0);
}

#[test]
fn power_on_resets_frame_sequencer_and_duty() {
    let mut apu = apu(Model::Dmg);
    div(&mut apu, 3);
    apu.ch1.duty_pos = 5;
    apu.write(0xFF26, 0x00);
    apu.write(0xFF26, 0x80);
    assert_eq!(apu.fs_step, 0);
    assert_eq!(apu.ch1.duty_pos, 0);
    // Powered-off APU ignores DIV events.
    apu.write(0xFF26, 0x00);
    div(&mut apu, 3);
    assert_eq!(apu.fs_step, 0);
}

// ---- Length ----

#[test]
fn square_length_expires_after_n_clocks() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF11, 64 - 4); // length 4
    apu.write(0xFF14, 0xC0);
    // Length clocks on steps 0, 2, 4, 6.
    div(&mut apu, 6); // steps 0..5: three clocks
    assert!(apu.channel_active(1));
    div(&mut apu, 1); // step 6: fourth clock
    assert!(!apu.channel_active(1));
}

#[test]
fn length_disabled_does_not_expire() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF21, 0xF0);
    apu.write(0xFF20, 0x3F); // length 1
    apu.write(0xFF23, 0x80);
    div(&mut apu, 64);
    assert!(apu.channel_active(4));
}

#[test]
fn wave_length_is_256() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1B, 0x00); // length 256
    apu.write(0xFF1E, 0xC0);
    // 255 length clocks = 255 * 2 steps minus one (step 0 is first).
    div(&mut apu, 255 * 2 - 1);
    assert!(apu.channel_active(3));
    div(&mut apu, 2);
    assert!(!apu.channel_active(3));
}

#[test]
fn trigger_reloads_zero_length() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF19, 0x80);
    assert_eq!(apu.ch2.length.counter, 64);
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1E, 0x80);
    assert_eq!(apu.ch3.length.counter, 256);
}

#[test]
fn enabling_length_on_odd_step_clocks_extra() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF16, 64 - 1); // length 1
    apu.write(0xFF19, 0x80); // trigger, length disabled
    div(&mut apu, 1); // next step is 1: skips length
    apu.write(0xFF19, 0x40); // enable length: extra clock to 0
    assert!(!apu.channel_active(2));

    // Trigger with zero length and length enabled on an odd step: 63.
    apu.write(0xFF19, 0xC0);
    assert_eq!(apu.ch2.length.counter, 63);
    assert!(apu.channel_active(2));
}

// ---- Envelope ----

#[test]
fn envelope_steps_at_64hz() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF1); // volume 15, decrease, period 1
    apu.write(0xFF14, 0x80);
    assert_eq!(apu.ch1.env.volume, 15);
    div(&mut apu, 7);
    assert_eq!(apu.ch1.env.volume, 15);
    div(&mut apu, 1); // step 7
    assert_eq!(apu.ch1.env.volume, 14);
    div(&mut apu, 8 * 20);
    assert_eq!(apu.ch1.env.volume, 0);
}

#[test]
fn envelope_increase_with_period_and_saturation() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF21, 0xDA); // volume 13, increase, period 2
    apu.write(0xFF23, 0x80);
    div(&mut apu, 8);
    assert_eq!(apu.ch4.env.volume, 13);
    div(&mut apu, 8);
    assert_eq!(apu.ch4.env.volume, 14);
    div(&mut apu, 8 * 10);
    assert_eq!(apu.ch4.env.volume, 15);
}

#[test]
fn envelope_period_zero_holds_volume() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF17, 0x98);
    apu.write(0xFF19, 0x80);
    div(&mut apu, 8 * 4);
    assert_eq!(apu.ch2.env.volume, 9);
}

// ---- DAC ----

#[test]
fn dac_off_disables_and_blocks_trigger() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF14, 0x80);
    assert!(apu.channel_active(1));
    apu.write(0xFF12, 0x07); // volume 0, decrease: DAC off
    assert!(!apu.channel_active(1));
    apu.write(0xFF14, 0x80);
    assert!(!apu.channel_active(1));
    apu.write(0xFF12, 0x08); // volume 0, increase: DAC on
    apu.write(0xFF14, 0x80);
    assert!(apu.channel_active(1));
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1E, 0x80);
    assert!(apu.channel_active(3));
    apu.write(0xFF1A, 0x00);
    assert!(!apu.channel_active(3));
}

// ---- Sweep ----

#[test]
fn sweep_overflow_on_trigger_disables() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF10, 0x01); // period 0, add, shift 1
    apu.write(0xFF13, 0xFF);
    apu.write(0xFF14, 0x87); // freq 2047: 2047 + 1023 overflows
    assert!(!apu.channel_active(1));
}

#[test]
fn sweep_updates_frequency_then_overflows() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF10, 0x11); // period 1, add, shift 1
    apu.write(0xFF13, 0x00);
    apu.write(0xFF14, 0x85); // freq 1280 -> 1920 is fine at trigger
    assert!(apu.channel_active(1));
    div(&mut apu, 3); // step 2 clocks sweep: freq 1920, next 2880
    assert_eq!(apu.ch1.freq, 1920);
    assert!(!apu.channel_active(1));
}

#[test]
fn sweep_negate_subtracts() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF10, 0x1A); // period 1, negate, shift 2
    apu.write(0xFF13, 0x00);
    apu.write(0xFF14, 0x84); // freq 1024
    div(&mut apu, 3);
    assert_eq!(apu.ch1.freq, 768);
    assert!(apu.channel_active(1));
}

#[test]
fn leaving_negate_after_negate_calc_disables() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF12, 0xF0);
    apu.write(0xFF10, 0x19); // period 1, negate, shift 1
    apu.write(0xFF14, 0x84);
    assert!(apu.channel_active(1));
    apu.write(0xFF10, 0x11);
    assert!(!apu.channel_active(1));

    // Without a negate calculation, clearing negate is harmless.
    apu.write(0xFF10, 0x08); // negate, shift 0: no calc on trigger
    apu.write(0xFF14, 0x84);
    apu.write(0xFF10, 0x00);
    assert!(apu.channel_active(1));
}

// ---- Noise ----

#[test]
fn lfsr_first_steps_and_periods() {
    let mut n = Noise::default();
    let mut seq = Vec::new();
    for _ in 0..4 {
        n.step_lfsr();
        seq.push(n.lfsr);
    }
    // $7FFF: bits 0 and 1 equal, so zeros shift in until they differ.
    assert_eq!(seq, [0x3FFF, 0x1FFF, 0x0FFF, 0x07FF]);

    let mut n = Noise::default();
    let mut period = 0;
    loop {
        n.step_lfsr();
        period += 1;
        if n.lfsr == 0x7FFF {
            break;
        }
        assert!(period < 40_000);
    }
    assert_eq!(period, 32767);

    let mut n = Noise {
        width7: true,
        ..Noise::default()
    };
    for _ in 0..200 {
        n.step_lfsr();
    }
    let start = n.lfsr & 0x7F;
    let mut period = 0;
    loop {
        n.step_lfsr();
        period += 1;
        if n.lfsr & 0x7F == start {
            break;
        }
    }
    assert_eq!(period, 127);
}

#[test]
fn noise_timer_and_shift_14_stops_clocks() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF21, 0xF0);
    apu.write(0xFF22, 0x00); // divisor 8, shift 0
    apu.write(0xFF23, 0x80);
    apu.tick(8);
    assert_eq!(apu.ch4.lfsr, 0x3FFF);
    apu.tick(16);
    assert_eq!(apu.ch4.lfsr, 0x0FFF);
    apu.write(0xFF22, 0xE0); // shift 14
    apu.write(0xFF23, 0x80);
    apu.tick(8 << 15);
    assert_eq!(apu.ch4.lfsr, 0x7FFF);
}

// ---- Square and wave ----

#[test]
fn square_duty_output() {
    let mut apu = apu(Model::Cgb);
    apu.write(0xFF16, 0x80); // 50%: 10000111
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF18, 0xFF);
    apu.write(0xFF19, 0x87); // freq 2047: period 4 T-cycles
    let mut bits = Vec::new();
    for _ in 0..8 {
        apu.tick(4);
        bits.push(apu.read(0xFF76) >> 4);
    }
    // Starting at step 0, the first tick period moves to step 1.
    assert_eq!(bits, [0, 0, 0, 0, 15, 15, 15, 15]);
}

#[test]
fn wave_plays_ram_nibbles_with_volume_shift() {
    let mut apu = apu(Model::Cgb);
    for i in 0..16u16 {
        apu.write(0xFF30 + i, ((i as u8) << 4) | 0x0F);
    }
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1C, 0x20); // 100%
    apu.write(0xFF1D, 0xFF);
    apu.write(0xFF1E, 0x87); // period 2 T-cycles
    // The first read comes a period plus 6 T-cycles after the trigger.
    apu.tick(7);
    assert_eq!(apu.pcm34() & 0x0F, 0, "old sample buffer");
    apu.tick(1); // position 1: low nibble of byte 0
    assert_eq!(apu.pcm34() & 0x0F, 0x0F);
    apu.tick(2); // position 2: high nibble of byte 1
    assert_eq!(apu.pcm34() & 0x0F, 1);
    // While playing, wave RAM reads hit the current byte.
    assert_eq!(apu.read(0xFF30), 0x1F);
    apu.write(0xFF1C, 0x60); // 25%
    apu.tick(2);
    assert_eq!(apu.pcm34() & 0x0F, 0x0F >> 2);
}

/// An APU with wave RAM bytes `$00, $11, .., $FF`, channel 3 on at
/// frequency `freq` (period `2 * (2048 - freq)` T-cycles), triggered.
fn wave_playing(model: Model, freq: u16) -> Apu {
    let mut apu = apu(model);
    for i in 0..16u16 {
        apu.write(0xFF30 + i, i as u8 * 0x11);
    }
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1C, 0x20);
    apu.write(0xFF1D, freq as u8);
    apu.write(0xFF1E, 0x80 | (freq >> 8) as u8);
    apu
}

#[test]
fn dmg_wave_ram_only_reachable_on_the_read_cycle() {
    // Period 4: reads at T = 10 (byte 0), 14 (byte 1), 18 (byte 1).
    let mut apu = wave_playing(Model::Dmg, 0x7FE);
    apu.tick(9);
    assert_eq!(apu.read(0xFF3A), 0xFF);
    apu.tick(1);
    assert_eq!(apu.read(0xFF3A), 0x00, "current byte, any address");
    apu.tick(1);
    assert_eq!(apu.read(0xFF30), 0xFF);
    apu.write(0xFF30, 0xAB);
    apu.tick(3);
    apu.write(0xFF3F, 0xCD);
    apu.write(0xFF1A, 0x00); // DAC off stops the channel
    assert_eq!(apu.read(0xFF30), 0x00, "write outside the window lost");
    assert_eq!(apu.read(0xFF31), 0xCD, "write in the window hit byte 1");
}

#[test]
fn cgb_wave_ram_reads_current_byte_any_time() {
    let mut apu = wave_playing(Model::Cgb, 0x7FE);
    apu.tick(11);
    assert_eq!(apu.read(0xFF3A), 0x00);
    apu.tick(4);
    assert_eq!(apu.read(0xFF30), 0x11);
}

#[test]
fn dmg_retrigger_before_a_read_corrupts_wave_ram() {
    // Period 2: position k is read at T = 8 + 2 (k - 1), and right
    // after each read the next one is one 2 MHz tick away.
    let mut apu = wave_playing(Model::Dmg, 0x7FF);
    apu.tick(8); // position 1; next read: byte 1
    apu.write(0xFF1E, 0x87);
    apu.write(0xFF1A, 0x00);
    assert_eq!(apu.read(0xFF30), 0x11, "byte 0 <- byte 1");
    assert_eq!(apu.read(0xFF31), 0x11);

    let mut apu = wave_playing(Model::Dmg, 0x7FF);
    apu.tick(20); // position 7; next read: byte 4
    apu.write(0xFF1E, 0x87);
    apu.write(0xFF1A, 0x00);
    let ram: Vec<u8> = (0xFF30..=0xFF37).map(|a| apu.read(a)).collect();
    assert_eq!(ram, [0x44, 0x55, 0x66, 0x77, 0x44, 0x55, 0x66, 0x77]);

    // Not just before a read, or on CGB: no corruption.
    let mut apu = wave_playing(Model::Dmg, 0x7FE);
    apu.tick(11);
    apu.write(0xFF1E, 0x87);
    apu.write(0xFF1A, 0x00);
    assert_eq!(apu.read(0xFF30), 0x00);
    let mut apu = wave_playing(Model::Cgb, 0x7FF);
    apu.tick(20);
    apu.write(0xFF1E, 0x87);
    apu.write(0xFF1A, 0x00);
    assert_eq!(apu.read(0xFF30), 0x00);
}

// ---- Frame sequencer and output ----

#[test]
fn internal_sequencer_runs_until_div_event() {
    let mut apu = Apu::new(Model::Dmg);
    apu.set_sample_rate(0.0);
    apu.write(0xFF26, 0x80);
    apu.tick(FRAME_SEQUENCER_PERIOD * 3);
    assert_eq!(apu.fs_step, 3);
    apu.div_event();
    assert_eq!(apu.fs_step, 4);
    apu.tick(FRAME_SEQUENCER_PERIOD * 3);
    assert_eq!(apu.fs_step, 4);
}

#[test]
fn produces_stereo_samples_at_host_rate() {
    let mut apu = Apu::new(Model::Dmg);
    apu.write(0xFF26, 0x80);
    apu.write(0xFF24, 0x77);
    apu.write(0xFF25, 0x22); // ch2 both sides
    apu.write(0xFF16, 0x80);
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF18, 0x00);
    apu.write(0xFF19, 0x87); // 512 Hz, 50% duty
    apu.tick((CLOCK_HZ / 10.0) as u32);
    let frames = apu.buffered_samples();
    assert!((4400..=4420).contains(&frames), "{frames}");
    let mut stereo = Vec::new();
    apu.take_stereo_samples(&mut stereo);
    assert_eq!(stereo.len(), frames * 2);
    assert!(stereo.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
    assert!(stereo.iter().any(|s| s.abs() > 0.05));
    assert_eq!(apu.buffered_samples(), 0);

    apu.tick(1000);
    let mut mono = Vec::new();
    apu.take_samples(&mut mono);
    assert!(!mono.is_empty());

    apu.set_sample_rate(0.0);
    apu.tick(10_000);
    assert_eq!(apu.buffered_samples(), 0);
}

#[test]
fn panning_routes_channels() {
    let mut apu = apu(Model::Dmg);
    apu.write(0xFF24, 0x70); // left 8/8, right 1/8
    apu.write(0xFF25, 0x02); // ch2 right only
    apu.write(0xFF17, 0xF0);
    apu.write(0xFF19, 0x80);
    let (l, r) = apu.mix();
    assert_eq!(l, 0.0);
    assert!(r != 0.0);
    apu.write(0xFF25, 0x20);
    let (l, r) = apu.mix();
    assert!(l != 0.0);
    assert_eq!(r, 0.0);
}

#[test]
fn unmapped_addresses_are_ignored() {
    let mut apu = apu(Model::Dmg);
    apu.write(0x1234, 0xFF);
    apu.write(0xFF27, 0x00);
    assert_eq!(apu.read(0xFF27), 0xFF);
    assert_eq!(apu.read(0x0000), 0xFF);
}

// ---- Save states ----

/// An APU playing all four channels with samples on.
fn playing() -> Apu {
    let mut apu = Apu::new(Model::Cgb);
    apu.write(0xFF26, 0x80);
    apu.write(0xFF24, 0x77);
    apu.write(0xFF25, 0xFF);
    apu.write(0xFF10, 0x15); // sweep
    for (base, trigger) in [(0xFF11, 0x86), (0xFF16, 0xC5), (0xFF20, 0xC0)] {
        apu.write(base, 0x90);
        apu.write(base + 1, 0xF3);
        apu.write(base + 2, 0x5A);
        apu.write(base + 3, trigger);
    }
    for addr in 0xFF30..=0xFF3F {
        apu.write(addr, (addr as u8).wrapping_mul(37));
    }
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1C, 0x20);
    apu.write(0xFF1E, 0x87);
    apu.tick(10_000);
    apu
}

fn render(apu: &mut Apu) -> Vec<f32> {
    let mut out = Vec::new();
    for _ in 0..40 {
        apu.tick(1000);
        apu.div_event();
    }
    apu.take_stereo_samples(&mut out);
    out
}

#[test]
fn snapshot_round_trip_continues_identically() {
    use retro_state::{Snapshot, StateReader, StateWriter};
    let mut apu = playing();
    apu.take_stereo_samples(&mut Vec::new());
    let mut w = StateWriter::new();
    apu.save(&mut w);
    let state = w.finish();
    let expected = render(&mut apu);
    assert!(expected.iter().any(|&s| s != 0.0));

    // A DMG APU takes the saved CGB model; pending samples are dropped.
    let mut other = Apu::new(Model::Dmg);
    other.tick(5000);
    let mut r = StateReader::new(&state);
    other.load(&mut r).unwrap();
    assert_eq!(r.remaining(), 0);
    assert_eq!(other.model(), Model::Cgb);
    assert_eq!(other.buffered_samples(), 0);
    assert_eq!(render(&mut other), expected);
}

#[test]
fn snapshot_rejects_out_of_range_values() {
    use retro_state::{Snapshot, StateError, StateReader, StateWriter};
    let apu = playing();
    let mut w = StateWriter::new();
    apu.save(&mut w);
    let state = w.finish();
    // Model, powered, 23 registers, then channel 1: enabled, dac, duty.
    let mut bad = state.clone();
    bad[27] = 4;
    let err = Apu::default().load(&mut StateReader::new(&bad));
    assert!(matches!(err, Err(StateError::Invalid(_))));
    let mut bad = state;
    bad[0] = 3;
    let err = Apu::default().load(&mut StateReader::new(&bad));
    assert!(matches!(err, Err(StateError::Invalid(_))));
}

// ---- GBA model ----

/// A GBA APU with bank 0 = `$00, $11, .., $FF` and bank 1 =
/// `$F0, $F1, .., $FF` (CPU writes reach the bank not selected).
fn gba_banks() -> Apu {
    let mut apu = apu(Model::Gba);
    apu.write(0xFF1A, 0x40); // select bank 1: CPU writes bank 0
    for i in 0..16u16 {
        apu.write(0xFF30 + i, i as u8 * 0x11);
    }
    apu.write(0xFF1A, 0x00); // select bank 0: CPU writes bank 1
    for i in 0..16u16 {
        apu.write(0xFF30 + i, 0xF0 | i as u8);
    }
    apu
}

#[test]
fn gba_cpu_reaches_the_bank_not_selected() {
    let mut apu = gba_banks();
    assert_eq!(apu.read(0xFF30), 0xF0);
    assert_eq!(apu.read(0xFF3F), 0xFF);
    apu.write(0xFF1A, 0x40);
    assert_eq!(apu.read(0xFF30), 0x00);
    assert_eq!(apu.read(0xFF3F), 0xFF);
    assert_eq!(apu.read(0xFF31), 0x11);
}

#[test]
fn gba_nr30_and_nr32_read_back_bank_dimension_and_force() {
    let mut apu = apu(Model::Gba);
    assert_eq!(apu.read(0xFF1A), 0x1F);
    apu.write(0xFF1A, 0xE0);
    assert_eq!(apu.read(0xFF1A), 0xFF);
    apu.write(0xFF1A, 0x20);
    assert_eq!(apu.read(0xFF1A), 0x3F);
    assert_eq!(apu.read(0xFF1C), 0x1F);
    apu.write(0xFF1C, 0xA0);
    assert_eq!(apu.read(0xFF1C), 0xBF);
    // The GBA has no PCM registers.
    assert_eq!(apu.read(0xFF76), 0xFF);
    // CGB: NR32 bit 7 is unused and does not force 75%.
    let mut cgb = apu_wave_full(Model::Cgb, 0x80);
    cgb.tick(8);
    assert_eq!(cgb.pcm34() & 0x0F, 0);
}

/// Wave RAM all `$FF`, channel 3 on with NR32 = `nr32`, period 2.
fn apu_wave_full(model: Model, nr32: u8) -> Apu {
    let mut apu = apu(model);
    // GBA: fill bank 0 (the CPU reaches the bank not selected).
    apu.write(0xFF1A, 0x40);
    for i in 0..16u16 {
        apu.write(0xFF30 + i, 0xFF);
    }
    apu.write(0xFF1A, 0x80);
    apu.write(0xFF1C, nr32);
    apu.write(0xFF1D, 0xFF);
    apu.write(0xFF1E, 0x87);
    apu
}

#[test]
fn gba_force_75_percent_volume() {
    // Volume code 0 (mute) is overridden by bit 7: 15 * 3 / 4 = 11.
    let mut apu = apu_wave_full(Model::Gba, 0x80);
    apu.tick(8);
    assert_eq!(apu.pcm34() & 0x0F, 11);
    apu.write(0xFF1C, 0x20);
    apu.tick(2);
    assert_eq!(apu.pcm34() & 0x0F, 15);
}

/// Plays `n` wave samples (period 2 T-cycles) and collects the outputs.
fn wave_samples(apu: &mut Apu, n: usize) -> Vec<u8> {
    let mut out = Vec::new();
    apu.tick(6); // trigger delay
    for _ in 0..n {
        apu.tick(2);
        out.push(apu.pcm34() & 0x0F);
    }
    out
}

fn start_wave(apu: &mut Apu, nr30: u8) {
    apu.write(0xFF1A, nr30);
    apu.write(0xFF1C, 0x20);
    apu.write(0xFF1D, 0xFF);
    apu.write(0xFF1E, 0x87);
}

#[test]
fn gba_32_sample_mode_loops_the_selected_bank() {
    let mut apu = gba_banks();
    start_wave(&mut apu, 0x80); // bank 0
    let s = wave_samples(&mut apu, 64);
    // Positions 1..: low nibble of byte 0, high of byte 1, ...
    assert_eq!(&s[..4], &[0, 1, 1, 2]);
    assert_eq!(&s[30..34], &[15, 0, 0, 1]);
    assert_eq!(apu.read(0xFF1A) & 0x40, 0);
    let mut apu = gba_banks();
    start_wave(&mut apu, 0xC0); // bank 1
    let s = wave_samples(&mut apu, 4);
    assert_eq!(s, [0, 15, 1, 15]);
}

#[test]
fn gba_64_sample_mode_plays_both_banks() {
    let mut apu = gba_banks();
    start_wave(&mut apu, 0xA0); // bank 0, two banks
    let mut s = wave_samples(&mut apu, 34);
    // Sample 31 is position 0 of the second bank: high nibble $F.
    assert_eq!(&s[29..34], &[15, 15, 15, 0, 15]);
    assert_eq!(apu.read(0xFF1A) & 0x40, 0x40, "playing bank 1");
    // The CPU now reaches bank 0.
    assert_eq!(apu.read(0xFF31), 0x11);
    for _ in 0..30 {
        apu.tick(2);
        s.push(apu.pcm34() & 0x0F);
    }
    assert_eq!(&s[61..64], &[15, 15, 0]);
    assert_eq!(apu.read(0xFF1A) & 0x40, 0x00, "back to bank 0");
}

#[test]
fn gba_power_off_keeps_both_banks_and_selects_bank_0() {
    let mut apu = gba_banks();
    apu.write(0xFF1A, 0x40);
    apu.write(0xFF26, 0x00);
    assert_eq!(apu.read(0xFF1A), 0x1F);
    // Bank 0 plays, the CPU sees bank 1.
    assert_eq!(apu.read(0xFF30), 0xF0);
    apu.write(0xFF26, 0x80);
    apu.write(0xFF1A, 0x40);
    assert_eq!(apu.read(0xFF31), 0x11);
}

#[test]
fn gba_snapshot_round_trip_keeps_banks() {
    use retro_state::{Snapshot, StateReader, StateWriter};
    let mut apu = gba_banks();
    start_wave(&mut apu, 0xA0);
    apu.write(0xFF1C, 0x80);
    apu.tick(100);
    let mut w = StateWriter::new();
    apu.save(&mut w);
    let state = w.finish();
    let mut other = Apu::new(Model::Cgb);
    let mut r = StateReader::new(&state);
    other.load(&mut r).unwrap();
    assert_eq!(r.remaining(), 0);
    assert_eq!(other.model(), Model::Gba);
    assert_eq!(wave_samples(&mut other, 80), wave_samples(&mut apu, 80));
    assert_eq!(other.read(0xFF30), apu.read(0xFF30));
}
