use super::reg::voice::*;
use super::*;
use alloc::boxed::Box;
use alloc::vec::Vec;

type Ram = Box<[u8; 0x10000]>;

const DIR_PAGE: u8 = 0x01;
const SAMPLE: u16 = 0x0200;

fn ram() -> Ram {
    Box::new([0; 0x10000])
}

/// A DSP out of soft reset and unmuted, echo writes disabled, with
/// voice 0 pointing at directory entry 0 (start and loop = `SAMPLE`).
fn setup(ram: &mut Ram) -> Dsp {
    let mut dsp = Dsp::new();
    dsp.write(reg::FLG, 0x20);
    dsp.write(reg::DIR, DIR_PAGE);
    let entry = usize::from(DIR_PAGE) << 8;
    ram[entry..entry + 4].copy_from_slice(&[0x00, 0x02, 0x00, 0x02]);
    // A silent looping block by default.
    ram[usize::from(SAMPLE)] = 0x03;
    dsp.write(PITCHH, 0x10);
    dsp
}

fn run(dsp: &mut Dsp, ram: &mut Ram, n: usize) -> Vec<(i16, i16)> {
    (0..n).map(|_| dsp.run_sample(ram)).collect()
}

/// Keys on voice 0 and runs until its envelope starts (KON latch plus
/// the 5-sample startup); returns the samples run.
fn key_on(dsp: &mut Dsp, ram: &mut Ram) -> usize {
    dsp.write(reg::KON, 0x01);
    let mut n = 0;
    while dsp.voices[0].kon_delay != 0 || n < 2 {
        dsp.run_sample(ram);
        n += 1;
        assert!(n < 10, "voice did not start");
    }
    n
}

// ---- BRR ----

#[test]
fn brr_filter0_scales_nibbles_by_range() {
    let block = [0x40, 0x1F, 0x78, 0, 0, 0, 0, 0, 0];
    let out = decode_brr_block(&block, &mut [0, 0]);
    assert_eq!(&out[..4], &[16, -16, 112, -128]);
    assert!(out[4..].iter().all(|&s| s == 0));
}

#[test]
fn brr_filter1_known_block() {
    // Shift 11, filter 1: s + p1 * 15/16 (in 15-bit units).
    let block = [0xB4, 0x10, 0, 0, 0, 0, 0, 0, 0];
    let mut prev = [0, 0];
    let out = decode_brr_block(&block, &mut prev);
    assert_eq!(&out[..5], &[2048, 1920, 1800, 1686, 1580]);
    assert_eq!(prev, [i32::from(out[14]), i32::from(out[15])]);
}

#[test]
fn brr_filter2_and_3_known_values() {
    let block2 = [0xB8, 0x10, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        &decode_brr_block(&block2, &mut [0, 0])[..3],
        &[2048, 3904, 5522]
    );
    let block3 = [0xBC, 0x10, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(
        &decode_brr_block(&block3, &mut [0, 0])[..3],
        &[2048, 3680, 4948]
    );
}

#[test]
fn brr_clamps_to_16_bits_then_wraps_when_doubled() {
    // No clamp, but the doubled 15-bit overflow wraps.
    assert_eq!(decode_brr_sample(7, 0xC4, 28672, 0), -9984);
    // Clamped to $7FFF, doubled to $FFFE = -2.
    assert_eq!(decode_brr_sample(7, 0xC8, 32766, -32768), -2);
}

#[test]
fn brr_invalid_ranges_give_minus_2048_or_zero() {
    for header in [0xD0, 0xE0, 0xF0] {
        assert_eq!(decode_brr_sample(-1, header, 0, 0), -4096);
        assert_eq!(decode_brr_sample(-8, header, 0, 0), -4096);
        assert_eq!(decode_brr_sample(5, header, 0, 0), 0);
    }
}

#[test]
fn brr_voice_decode_matches_block_decoder() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    let block = [0xB6, 0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC, 0xDE, 0xF0];
    let at = usize::from(SAMPLE);
    ram[at..at + 9].copy_from_slice(&block);
    ram[at + 9] = 0x03; // silent looping block after it
    let expected = decode_brr_block(&block, &mut [0, 0]);
    key_on(&mut dsp, &mut ram);
    // The startup decoded the first 12 samples into the buffer.
    let buf: Vec<i16> = dsp.voices[0].buf.iter().map(|&s| s as i16).collect();
    assert_eq!(&buf[..], &expected[..12]);
}

// ---- Gaussian interpolation ----

#[test]
fn gauss_table_endpoints_and_shape() {
    assert_eq!(GAUSS_TABLE[0], 0);
    assert_eq!(GAUSS_TABLE[255], 370);
    assert_eq!(GAUSS_TABLE[256], 374);
    assert_eq!(GAUSS_TABLE[511], 1305);
    assert!(GAUSS_TABLE.windows(2).all(|w| w[0] <= w[1]));
    for offset in 0..256 {
        let sum = [255 - offset, 511 - offset, 256 + offset, offset]
            .iter()
            .map(|&i| i32::from(GAUSS_TABLE[i]))
            .sum::<i32>();
        assert!((2047..=2049).contains(&sum), "offset {offset}: {sum}");
    }
}

#[test]
fn gaussian_interpolation_values() {
    // Impulse in the second sample at offset 0 gets the 1305 weight.
    assert_eq!(gaussian_interpolate([0, 10000, 0, 0], 0), 6372);
    // A constant is kept within the rounding error.
    for offset in [0u8, 64, 128, 255] {
        let out = gaussian_interpolate([0x4000; 4], offset);
        assert!((0x3FF0..=0x4010).contains(&out), "{offset}: {out}");
        assert_eq!(out & 1, 0);
    }
    // The first three products wrap to 16 bits before the fourth is
    // added (a hardware overflow quirk).
    assert_eq!(gaussian_interpolate([32767; 4], 0), -32756);
}

#[test]
fn pmon_scales_pitch_by_previous_output() {
    assert_eq!(modulated_pitch(0x1000, 0), 0x1000);
    assert_eq!(modulated_pitch(0x1000, 0x7FFE), 0x1000 + 4092);
    assert_eq!(modulated_pitch(0x1000, -0x8000), 0);
}

// ---- Rate counter and envelopes ----

#[test]
fn rate_counter_periods() {
    for rate in 0..32u8 {
        let fires = (0..COUNTER_RANGE)
            .filter(|&c| rate_fires_at(c, rate))
            .count();
        let expected = if rate == 0 {
            0
        } else {
            usize::from(COUNTER_RANGE / COUNTER_RATES[usize::from(rate)])
        };
        assert_eq!(fires, expected, "rate {rate}");
    }
}

#[test]
fn kon_starts_envelope_after_startup_and_clears_endx() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0x7F);
    dsp.regs[usize::from(reg::ENDX)] = 0xFF;
    dsp.write(reg::KON, 0x01);
    // First sample: KON not latched yet (every other sample).
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.voices[0].kon_delay, 0);
    // Second sample: latched, ENDX bit 0 cleared.
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.voices[0].kon_delay, 5);
    assert_eq!(dsp.read(reg::ENDX), 0xFE);
    // Five startup samples with the envelope held at 0.
    for _ in 0..4 {
        dsp.run_sample(&mut ram);
        assert_eq!(dsp.envelope(0), 0);
    }
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.voices[0].kon_delay, 0);
    assert_eq!(dsp.envelope(0), 0x7F0, "direct GAIN applied");
    // KON was consumed: the voice is not keyed on again.
    for _ in 0..100 {
        dsp.run_sample(&mut ram);
        assert_eq!(dsp.envelope(0), 0x7F0);
    }
    assert_eq!(dsp.read(ENVX), 0x7F);
}

#[test]
fn adsr_fastest_attack_then_decay_to_sustain() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    // Attack 15 (+$400 per sample), decay 7 (rate 30), sustain level 4,
    // sustain rate 0 (hold).
    dsp.write(ADSR1, 0x80 | 0x70 | 0x0F);
    dsp.write(ADSR2, 0x80);
    key_on(&mut dsp, &mut ram);
    assert_eq!(dsp.envelope(0), 0x400);
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.envelope(0), 0x7FF);
    assert_eq!(dsp.env_mode(0), EnvMode::Decay);
    run(&mut dsp, &mut ram, 400);
    assert_eq!(dsp.env_mode(0), EnvMode::Sustain);
    // The sustain check sees the computed level every sample, but decay
    // rate 30 only stores it every other sample, so the envelope stops
    // just above the boundary.
    let env = dsp.envelope(0);
    assert!((0x4F0..0x510).contains(&env), "{env:#x}");
    run(&mut dsp, &mut ram, 400);
    assert_eq!(dsp.envelope(0), env, "sustain rate 0 holds");
}

#[test]
fn adsr_attack_rate_10_takes_63_steps_of_20_samples() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(ADSR1, 0x80 | 0x0A); // rate 21: every 20 samples
    key_on(&mut dsp, &mut ram);
    let mut n = 0;
    while dsp.env_mode(0) == EnvMode::Attack {
        dsp.run_sample(&mut ram);
        n += 1;
        assert!(n < 2000);
    }
    // The attack ends as soon as the computed level overflows ($7E0 +
    // $20), even on a sample where the rate does not fire, so with a
    // slow rate the stored level stops at $7E0 (63 steps).
    assert_eq!(dsp.envelope(0), 0x7E0);
    assert!((62 * 20..=63 * 20 + 1).contains(&n), "{n} samples");
}

#[test]
fn gain_linear_and_exponential_decrease() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0x7F);
    key_on(&mut dsp, &mut ram);
    assert_eq!(dsp.envelope(0), 0x7F0);
    dsp.write(GAIN, 0xBF); // exponential decrease, every sample
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.envelope(0), 0x7EF - (0x7EF >> 8));
    dsp.write(GAIN, 0x7F);
    dsp.run_sample(&mut ram);
    dsp.write(GAIN, 0x9F); // linear decrease, -$20 per sample
    let mut n = 0;
    while dsp.envelope(0) > 0 {
        dsp.run_sample(&mut ram);
        n += 1;
    }
    assert_eq!(n, 64);
}

#[test]
fn gain_linear_and_bent_line_increase() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0xDF); // linear increase, every sample
    key_on(&mut dsp, &mut ram);
    assert_eq!(dsp.envelope(0), 0x20);
    let mut n = 1;
    while dsp.envelope(0) < 0x7FF {
        dsp.run_sample(&mut ram);
        n += 1;
    }
    assert_eq!(n, 64);

    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0xFF); // bent line
    key_on(&mut dsp, &mut ram);
    let mut levels = alloc::vec![dsp.envelope(0)];
    while dsp.envelope(0) < 0x7FF {
        dsp.run_sample(&mut ram);
        levels.push(dsp.envelope(0));
    }
    // +$20 up to $600, then +8 until clamped at $7FF.
    assert_eq!(levels[47], 0x600);
    assert_eq!(levels[48], 0x608);
    assert_eq!(levels.len(), 48 + 64);
}

#[test]
fn gain_slow_rate_waits_for_the_counter() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0xC0 | 0x13); // linear increase, rate 19: every 32
    key_on(&mut dsp, &mut ram);
    run(&mut dsp, &mut ram, 32 * 10);
    let env = dsp.envelope(0);
    assert!((9 * 0x20..=11 * 0x20).contains(&env), "{env:#x}");
}

#[test]
fn koff_releases_by_8_per_sample() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0x7F);
    key_on(&mut dsp, &mut ram);
    dsp.write(reg::KON, 0);
    dsp.write(reg::KOFF, 0x01);
    let mut n = 0;
    while dsp.env_mode(0) != EnvMode::Release {
        dsp.run_sample(&mut ram);
        n += 1;
        assert!(n <= 2, "KOFF latched within two samples");
    }
    let start = dsp.envelope(0);
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.envelope(0), start - 8);
    run(&mut dsp, &mut ram, 260);
    assert_eq!(dsp.envelope(0), 0);
}

#[test]
fn soft_reset_flag_silences_voices() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(GAIN, 0x7F);
    key_on(&mut dsp, &mut ram);
    dsp.write(reg::FLG, 0xA0);
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.envelope(0), 0);
    assert_eq!(dsp.env_mode(0), EnvMode::Release);
}

// ---- Voice playback ----

/// Two blocks of a loud square-ish wave; the second has the end flag
/// and, when `looping`, the loop flag.
fn write_sample(ram: &mut Ram, looping: bool) {
    let at = usize::from(SAMPLE);
    ram[at..at + 9].copy_from_slice(&[0xB0, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);
    let end = if looping { 0xB3 } else { 0xB1 };
    ram[at + 9..at + 18].copy_from_slice(&[end, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);
}

#[test]
fn looping_voice_plays_and_sets_endx() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    write_sample(&mut ram, true);
    dsp.write(GAIN, 0x7F);
    dsp.write(VOLL, 0x7F);
    dsp.write(VOLR, 0x40);
    dsp.write(reg::MVOLL, 0x7F);
    dsp.write(reg::MVOLR, 0x7F);
    key_on(&mut dsp, &mut ram);
    let out = run(&mut dsp, &mut ram, 64);
    assert!(out.iter().any(|&(l, _)| l > 1000));
    assert!(out.iter().any(|&(l, _)| l < -1000));
    // Right is about half of left.
    let (l, r) = out.iter().fold((0i64, 0i64), |(a, b), &(l, r)| {
        (a + i64::from(l).abs(), b + i64::from(r).abs())
    });
    assert!(r * 2 <= l + l / 20 && r * 2 >= l - l / 20, "{l} {r}");
    // 32 samples at pitch $1000 pass both blocks: ENDX set, still on.
    assert_eq!(dsp.read(reg::ENDX) & 1, 1);
    assert_ne!(dsp.envelope(0), 0);
    dsp.write(reg::ENDX, 0x55);
    assert_eq!(dsp.read(reg::ENDX), 0);
    assert_ne!(dsp.read(OUTX), 0);
}

#[test]
fn non_looping_voice_stops_at_end_block() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    write_sample(&mut ram, false);
    dsp.write(GAIN, 0x7F);
    key_on(&mut dsp, &mut ram);
    run(&mut dsp, &mut ram, 64);
    assert_eq!(dsp.read(reg::ENDX) & 1, 1);
    assert_eq!(dsp.env_mode(0), EnvMode::Release);
    assert_eq!(dsp.envelope(0), 0);
}

#[test]
fn main_volume_and_mute() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    write_sample(&mut ram, true);
    dsp.write(GAIN, 0x7F);
    dsp.write(VOLL, 0x7F);
    dsp.write(reg::MVOLL, 0x7F);
    key_on(&mut dsp, &mut ram);
    assert!(run(&mut dsp, &mut ram, 32).iter().any(|&(l, _)| l != 0));
    let normal = run(&mut dsp, &mut ram, 32);
    // A negative main volume inverts the output.
    dsp.write(reg::MVOLL, 0x81);
    let inverted = run(&mut dsp, &mut ram, 32);
    assert!(
        normal
            .iter()
            .zip(&inverted)
            .any(|(a, b)| a.0 > 1000 && b.0 < -1000)
    );
    dsp.write(reg::FLG, 0x60);
    assert!(run(&mut dsp, &mut ram, 32).iter().all(|&s| s == (0, 0)));
}

#[test]
fn pmon_modulates_next_voice_only() {
    let play = |pmon: u8| {
        let mut ram = ram();
        let mut dsp = setup(&mut ram);
        write_sample(&mut ram, true);
        for v in 0..2u8 {
            dsp.write((v << 4) | GAIN, 0x7F);
            dsp.write((v << 4) | PITCHH, 0x08);
        }
        dsp.write(reg::PMON, pmon);
        dsp.write(reg::KON, 0x03);
        run(&mut dsp, &mut ram, 20);
        (
            dsp.voices[0].interp_pos,
            dsp.voices[1].brr_addr,
            dsp.voices[1].interp_pos,
        )
    };
    let plain = play(0);
    // PMON bit 0 is ignored.
    assert_eq!(play(0x01), plain);
    let modulated = play(0x02);
    assert_eq!(modulated.0, plain.0);
    assert_ne!((modulated.1, modulated.2), (plain.1, plain.2));
}

// ---- Noise ----

#[test]
fn noise_lfsr_sequence_and_period() {
    assert_eq!(noise_step(0x4000), 0x2000);
    let mut n = 0x4000;
    let mut period = 0;
    loop {
        n = noise_step(n);
        period += 1;
        assert!((0..0x8000).contains(&n));
        if n == 0x4000 {
            break;
        }
    }
    assert_eq!(period, 0x7FFF);
}

#[test]
fn noise_clock_and_non_voice() {
    let mut ram = ram();
    let mut dsp = setup(&mut ram);
    dsp.write(reg::FLG, 0x20); // noise rate 0: never clocks
    run(&mut dsp, &mut ram, 100);
    assert_eq!(dsp.noise(), 0x4000);
    dsp.write(reg::FLG, 0x3F); // rate 31: every sample
    dsp.run_sample(&mut ram);
    assert_eq!(dsp.noise(), 0x2000);

    dsp.write(reg::NON, 0x01);
    dsp.write(GAIN, 0x7F);
    dsp.write(VOLL, 0x7F);
    dsp.write(reg::MVOLL, 0x7F);
    key_on(&mut dsp, &mut ram);
    let out = run(&mut dsp, &mut ram, 64);
    assert!(out.iter().any(|&(l, _)| l > 1000) && out.iter().any(|&(l, _)| l < -1000));
}

// ---- Echo ----

const ESA_PAGE: u8 = 0x40;

/// Echo set up at `ESA_PAGE` with `edl`, writes disabled, run until the
/// ring buffer offset wraps to 0 with the new length.
fn echo_setup(ram: &mut Ram, edl: u8) -> Dsp {
    let mut dsp = setup(ram);
    dsp.write(reg::ESA, ESA_PAGE);
    dsp.write(reg::EDL, edl);
    dsp.run_sample(ram);
    while dsp.echo_offset() != 0 {
        dsp.run_sample(ram);
    }
    dsp
}

#[test]
fn echo_ring_buffer_addressing() {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 1);
    let start = usize::from(ESA_PAGE) << 8;
    ram[start..start + 0x900].fill(0xAA);
    dsp.write(reg::FLG, 0x00); // enable echo writes
    run(&mut dsp, &mut ram, 10);
    assert!(ram[start..start + 40].iter().all(|&b| b == 0));
    assert!(ram[start + 40..start + 0x900].iter().all(|&b| b == 0xAA));
    run(&mut dsp, &mut ram, 502);
    assert_eq!(dsp.echo_offset(), 0);
    assert!(ram[start..start + 0x800].iter().all(|&b| b == 0));
    assert!(ram[start + 0x800..start + 0x900].iter().all(|&b| b == 0xAA));
    // Back at the start.
    ram[start..start + 8].fill(0x55);
    dsp.run_sample(&mut ram);
    assert_eq!(
        &ram[start..start + 8],
        &[0, 0, 0, 0, 0x55, 0x55, 0x55, 0x55]
    );
}

#[test]
fn echo_edl_zero_uses_four_bytes_and_edl_reloads_at_wrap() {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 0);
    for _ in 0..5 {
        dsp.run_sample(&mut ram);
        assert_eq!(dsp.echo_offset(), 0);
    }
    // A new EDL takes effect at the next wrap only.
    let mut dsp = echo_setup(&mut ram, 1);
    run(&mut dsp, &mut ram, 10);
    dsp.write(reg::EDL, 2);
    let mut n = 10;
    while dsp.echo_offset() != 0 {
        dsp.run_sample(&mut ram);
        n += 1;
    }
    assert_eq!(n, 0x800 / 4);
    n = 0;
    loop {
        dsp.run_sample(&mut ram);
        n += 1;
        if dsp.echo_offset() == 0 {
            break;
        }
    }
    assert_eq!(n, 0x1000 / 4);
}

#[test]
fn echo_write_disable_keeps_memory() {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 1);
    let start = usize::from(ESA_PAGE) << 8;
    ram[start..start + 0x800].fill(0xAA);
    run(&mut dsp, &mut ram, 600);
    assert!(ram[start..start + 0x800].iter().all(|&b| b == 0xAA));
}

/// Plays an impulse of `0x4000` placed in the echo buffer's first frame
/// (left only) through the FIR with tap `tap` = 127; returns the sample
/// index (relative to the frame read) and value of the first non-zero
/// left output.
fn fir_impulse(tap: u8) -> (usize, i16) {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 1);
    let start = usize::from(ESA_PAGE) << 8;
    ram[start..start + 2].copy_from_slice(&0x4000i16.to_le_bytes());
    dsp.write(reg::FIR0 + 0x10 * tap, 0x7F);
    dsp.write(reg::EVOLL, 0x7F);
    let out = run(&mut dsp, &mut ram, 16);
    out.iter()
        .enumerate()
        .find(|(_, s)| s.0 != 0)
        .map(|(i, s)| (i, s.0))
        .unwrap_or((usize::MAX, 0))
}

#[test]
fn echo_fir_tap_order_and_gain() {
    // 0x4000 >> 1 = 8192; * 127 >> 6 = 16256; * 127 >> 7 = 16129.
    assert_eq!(fir_impulse(7), (0, 16129), "tap 7 is the newest sample");
    assert_eq!(fir_impulse(0), (7, 16129), "tap 0 is the oldest sample");
    assert_eq!(fir_impulse(3).0, 4);
}

#[test]
fn echo_feedback_written_back() {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 1);
    let start = usize::from(ESA_PAGE) << 8;
    ram[start..start + 2].copy_from_slice(&0x4000i16.to_le_bytes());
    dsp.write(reg::FIR0 + 0x70, 0x7F);
    dsp.write(reg::EFB, 0x40);
    dsp.write(reg::FLG, 0x00);
    dsp.run_sample(&mut ram);
    // echo_in = 16256, feedback = 16256 * 64 >> 7 = 8128.
    let written = i16::from_le_bytes([ram[start], ram[start + 1]]);
    assert_eq!(written, 8128);
    assert_eq!(&ram[start + 2..start + 4], &[0, 0]);
}

#[test]
fn eon_voice_feeds_echo_buffer() {
    let mut ram = ram();
    let mut dsp = echo_setup(&mut ram, 1);
    write_sample(&mut ram, true);
    dsp.write(GAIN, 0x7F);
    dsp.write(VOLL, 0x7F);
    dsp.write(reg::EON, 0x01);
    dsp.write(reg::FLG, 0x00);
    key_on(&mut dsp, &mut ram);
    run(&mut dsp, &mut ram, 32);
    let start = usize::from(ESA_PAGE) << 8;
    let left_nonzero = ram[start..start + 0x100]
        .chunks(4)
        .any(|f| i16::from_le_bytes([f[0], f[1]]) != 0);
    let right_zero = ram[start..start + 0x100]
        .chunks(4)
        .all(|f| f[2] == 0 && f[3] == 0);
    assert!(left_nonzero && right_zero);
}

// ---- Registers ----

#[test]
fn register_mirror_and_ignored_high_writes() {
    let mut dsp = Dsp::new();
    assert_eq!(dsp.read(reg::FLG), 0xE0);
    dsp.write(0x05, 0x12);
    assert_eq!(dsp.read(0x85), 0x12);
    dsp.write(0x85, 0x34);
    assert_eq!(dsp.read(0x05), 0x12);
}
