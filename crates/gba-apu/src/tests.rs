use alloc::vec::Vec;

use super::*;

/// A GBA APU with the master enable on and sample generation off.
fn apu() -> Apu {
    let mut apu = Apu::new();
    apu.set_sample_rate(0);
    apu.write_io(reg::SOUNDCNT_X, 0x0080);
    apu
}

// ---- Registers ----

#[test]
fn register_read_masks() {
    let mut apu = apu();
    for offset in (0x60..0x90).step_by(2) {
        // Bit 15 of the NRx4 halves is the trigger; leave it off.
        let value = if matches!(offset, 0x64 | 0x6C | 0x74 | 0x7C) {
            0x7FFF
        } else {
            0xFFFF
        };
        apu.write_io(offset, value);
    }
    let expected = [
        (reg::SOUND1CNT_L, 0x007F),
        (reg::SOUND1CNT_H, 0xFFC0),
        (reg::SOUND1CNT_X, 0x4000),
        (0x66, 0),
        (reg::SOUND2CNT_L, 0xFFC0),
        (0x6A, 0),
        (reg::SOUND2CNT_H, 0x4000),
        (0x6E, 0),
        (reg::SOUND3CNT_L, 0x00E0),
        (reg::SOUND3CNT_H, 0xE000),
        (reg::SOUND3CNT_X, 0x4000),
        (0x76, 0),
        (reg::SOUND4CNT_L, 0xFF00),
        (0x7A, 0),
        (reg::SOUND4CNT_H, 0x40FF),
        (0x7E, 0),
        (reg::SOUNDCNT_L, 0xFF77),
        (reg::SOUNDCNT_H, 0x770F),
        (reg::SOUNDCNT_X, 0x0080),
        (0x86, 0),
        (reg::SOUNDBIAS, 0xC3FE),
        (0x8A, 0),
        (0x8C, 0),
        (0x8E, 0),
        (reg::FIFO_A, 0),
        (reg::FIFO_B + 2, 0),
    ];
    for (offset, mask) in expected {
        assert_eq!(apu.read_io(offset), mask, "offset {offset:#04X}");
    }
}

#[test]
fn reset_values_and_byte_access() {
    let mut apu = Apu::new();
    assert_eq!(apu.read_io(reg::SOUNDBIAS), 0x0200);
    assert_eq!(apu.read_io(reg::SOUNDCNT_X), 0);
    assert!(!apu.master_enabled());
    apu.write_io8(0x84, 0x80);
    assert!(apu.master_enabled());
    apu.write_io8(0x81, 0xA5);
    assert_eq!(apu.read_io(reg::SOUNDCNT_L), 0xA500);
    assert_eq!(apu.read_io8(0x81), 0xA5);
    // Absolute addresses work as well.
    apu.write_io(0x0400_0082, 0x0302);
    assert_eq!(apu.read_io(0x82), 0x0302);
    assert_eq!(apu.read_io(0x0400_0083), 0x0302);
}

#[test]
fn soundcnt_x_reports_channel_status() {
    let mut apu = apu();
    apu.write_io(reg::SOUND2CNT_L, 0xF000); // envelope 15, DAC on
    apu.write_io(reg::SOUND2CNT_H, 0x8000); // trigger
    assert_eq!(apu.read_io(reg::SOUNDCNT_X), 0x0082);
}

#[test]
fn master_off_resets_psg_and_ignores_its_writes() {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_L, 0xFF77);
    apu.write_io(reg::SOUNDCNT_X, 0);
    assert_eq!(apu.read_io(reg::SOUNDCNT_L), 0);
    apu.write_io(reg::SOUNDCNT_L, 0xFF77);
    apu.write_io(reg::SOUND1CNT_H, 0xF000);
    assert_eq!(apu.read_io(reg::SOUNDCNT_L), 0);
    assert_eq!(apu.read_io(reg::SOUND1CNT_H), 0);
    // SOUNDCNT_H and SOUNDBIAS stay writable.
    apu.write_io(reg::SOUNDCNT_H, 0x0302);
    assert_eq!(apu.read_io(reg::SOUNDCNT_H), 0x0302);
    apu.write_io(reg::SOUNDBIAS, 0x4100);
    assert_eq!(apu.read_io(reg::SOUNDBIAS), 0x4100);
}

#[test]
fn wave_ram_banking_through_io() {
    let mut apu = apu();
    apu.write_io(reg::SOUND3CNT_L, 0x0040); // bank 1 plays, CPU sees 0
    apu.write_io(reg::WAVE_RAM, 0x1234);
    apu.write_io(reg::SOUND3CNT_L, 0x0000); // CPU sees bank 1
    assert_eq!(apu.read_io(reg::WAVE_RAM), 0);
    apu.write_io(reg::WAVE_RAM + 14, 0xBEEF);
    assert_eq!(apu.read_io8(reg::WAVE_RAM + 15), 0xBE);
    apu.write_io(reg::SOUND3CNT_L, 0x0040);
    assert_eq!(apu.read_io(reg::WAVE_RAM), 0x1234);
    assert_eq!(apu.read_io(reg::SOUND3CNT_L), 0x0040);
}

// ---- FIFOs and DMA requests ----

#[test]
fn fifo_holds_eight_words_and_plays_low_byte_first() {
    let mut apu = apu();
    for i in 0..9u32 {
        apu.fifo_write(FifoChannel::A, 0x0302_0100 + i * 0x0404_0404);
    }
    assert_eq!(
        apu.fifo_len(FifoChannel::A),
        FIFO_BYTES,
        "ninth word dropped"
    );
    for expected in 0..32 {
        apu.timer_overflow(0);
        assert_eq!(apu.fifo_sample(FifoChannel::A), expected);
    }
    assert_eq!(apu.fifo_len(FifoChannel::A), 0);
    // An empty FIFO keeps playing the last sample.
    apu.timer_overflow(0);
    assert_eq!(apu.fifo_sample(FifoChannel::A), 31);
}

#[test]
fn dma_requested_at_four_words_or_fewer() {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_H, 0x4000); // B on timer 1
    for _ in 0..8 {
        apu.fifo_write(FifoChannel::A, 0);
    }
    for _ in 0..15 {
        assert_eq!(apu.timer_overflow(0), FifoRequest::default());
    }
    assert_eq!(apu.fifo_len(FifoChannel::A), 17);
    let req = apu.timer_overflow(0);
    assert!(req.a && !req.b && req.any());
    // The DMA refill (4 words) brings it back to 8 words.
    for _ in 0..4 {
        apu.fifo_write(FifoChannel::A, 0);
    }
    assert_eq!(apu.fifo_len(FifoChannel::A), FIFO_BYTES);
}

#[test]
fn timer_select_routes_overflows() {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_H, 0x4000); // A on timer 0, B on timer 1
    apu.fifo_write(FifoChannel::A, 0x0000_0011);
    apu.fifo_write(FifoChannel::B, 0x0000_0022);
    let req = apu.timer_overflow(1);
    assert_eq!(req, FifoRequest { a: false, b: true });
    assert_eq!(apu.fifo_sample(FifoChannel::A), 0);
    assert_eq!(apu.fifo_sample(FifoChannel::B), 0x22);
    assert_eq!(apu.timer_overflow(2), FifoRequest::default());
    assert_eq!(apu.timer_overflow(3), FifoRequest::default());
    assert_eq!(apu.timer_overflow(0), FifoRequest { a: true, b: false });
    assert_eq!(apu.fifo_sample(FifoChannel::A), 0x11);
    // A on timer 1 as well: both play.
    apu.write_io(reg::SOUNDCNT_H, 0x4400);
    assert_eq!(apu.timer_overflow(1), FifoRequest { a: true, b: true });
}

#[test]
fn fifo_reset_bits_empty_the_fifo_and_read_zero() {
    let mut apu = apu();
    apu.fifo_write(FifoChannel::A, 0x0102_0304);
    apu.fifo_write(FifoChannel::B, 0x0102_0304);
    apu.timer_overflow(0);
    apu.write_io(reg::SOUNDCNT_H, 0x0800);
    assert_eq!(apu.fifo_len(FifoChannel::A), 0);
    assert_eq!(apu.fifo_len(FifoChannel::B), 3);
    assert_eq!(apu.fifo_sample(FifoChannel::A), 4, "latch keeps playing");
    assert_eq!(apu.read_io(reg::SOUNDCNT_H), 0);
    apu.write_io(reg::SOUNDCNT_H, 0x8000);
    assert_eq!(apu.fifo_len(FifoChannel::B), 0);
}

#[test]
fn narrow_fifo_writes_push_on_the_last_byte() {
    let mut apu = apu();
    apu.write_io(reg::FIFO_A, 0x0201);
    assert_eq!(apu.fifo_len(FifoChannel::A), 0);
    apu.write_io(reg::FIFO_A + 2, 0x0403);
    assert_eq!(apu.fifo_len(FifoChannel::A), 4);
    for b in [5, 6, 7, 8] {
        apu.write_io8(reg::FIFO_B + b - 5, b as u8);
    }
    assert_eq!(apu.fifo_len(FifoChannel::B), 4);
    apu.timer_overflow(0);
    assert_eq!(apu.fifo_sample(FifoChannel::A), 1);
    assert_eq!(apu.fifo_sample(FifoChannel::B), 5);
}

#[test]
fn master_off_ignores_timer_overflows() {
    let mut apu = Apu::new();
    apu.fifo_write(FifoChannel::A, 0x7F7F_7F7F);
    assert_eq!(apu.timer_overflow(0), FifoRequest::default());
    assert_eq!(apu.fifo_len(FifoChannel::A), 4);
    assert_eq!(apu.fifo_sample(FifoChannel::A), 0);
}

// ---- Mixing ----

/// Level after the next sampling point with FIFO A playing `a` and B
/// playing `b`, for SOUNDCNT_H `h`.
fn fifo_level(h: u16, a: i8, b: i8) -> (i16, i16) {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_H, h);
    apu.fifo_write(FifoChannel::A, a as u8 as u32);
    apu.fifo_write(FifoChannel::B, b as u8 as u32);
    apu.timer_overflow(0);
    apu.tick(apu.sample_period());
    apu.output_level()
}

#[test]
fn direct_sound_volume_and_panning() {
    // A 100% both sides: 0x40 * 4 = 256 above the bias.
    assert_eq!(fifo_level(0x0304, 0x40, 0), (256 * 64, 256 * 64));
    // A 50%.
    assert_eq!(fifo_level(0x0300, 0x40, 0), (128 * 64, 128 * 64));
    // B 100% left only, A right only.
    assert_eq!(fifo_level(0x2108, 0x10, -0x20), (-128 * 64, 32 * 64));
    // Not enabled anywhere: silence.
    assert_eq!(fifo_level(0x000C, 0x40, 0x40), (0, 0));
}

#[test]
fn mixer_clips_to_ten_bits() {
    assert_eq!(fifo_level(0x330C, 127, 127), (510 * 64, 510 * 64));
    assert_eq!(fifo_level(0x330C, -128, -128), (-512 * 64, -512 * 64));
}

#[test]
fn bias_level_and_resolution() {
    let mut apu = apu();
    apu.write_io(reg::SOUNDBIAS, 0x0100);
    apu.tick(512);
    assert_eq!(apu.output_level(), (-256 * 64, -256 * 64));
    // 6-bit resolution: 64-cycle sampling, the low 4 bits drop.
    apu.write_io(reg::SOUNDBIAS, 0xC20E);
    assert_eq!(apu.sample_period(), 64);
    apu.tick(64);
    assert_eq!(apu.output_level(), (0, 0));
    apu.write_io(reg::SOUNDBIAS, 0xC21E);
    apu.tick(64);
    assert_eq!(apu.output_level(), (16 * 64, 16 * 64));
}

#[test]
fn master_off_outputs_bias_only() {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_H, 0x0304);
    apu.fifo_write(FifoChannel::A, 0x7F);
    apu.timer_overflow(0);
    apu.write_io(reg::SOUNDCNT_X, 0);
    apu.tick(512);
    assert_eq!(apu.output_level(), (0, 0));
}

/// Channel 2 square at a high pitch, panned per `nr51`, with PSG
/// volume `psg_volume` (SOUNDCNT_H bits 0-1) and master volumes 8/4.
fn square_apu(nr51: u16, psg_volume: u16) -> Apu {
    let mut apu = apu();
    apu.write_io(reg::SOUNDCNT_L, (nr51 << 8) | 0x73);
    apu.write_io(reg::SOUNDCNT_H, psg_volume);
    apu.write_io(reg::SOUND2CNT_L, 0xF080); // 50% duty, volume 15
    apu.write_io(reg::SOUND2CNT_H, 0x8700); // trigger, freq 1792
    apu
}

#[test]
fn psg_mixing_levels() {
    for (psg_volume, scale) in [(0, 1), (1, 2), (2, 4), (3, 0)] {
        let mut apu = square_apu(0x22, psg_volume);
        let mut seen_high = false;
        for _ in 0..200 {
            apu.tick(apu.sample_period());
            let out = i32::from(apu.psg_outputs()[1]);
            seen_high |= out == 15;
            let left = out * 8 * scale / 4;
            let right = out * 4 * scale / 4;
            let level = |v: i32| (((v + 0x200) & !1) - 0x200) as i16 * 64;
            assert_eq!(apu.output_level(), (level(left), level(right)));
        }
        assert!(seen_high);
    }
    // Panned left only.
    let mut apu = square_apu(0x20, 2);
    for _ in 0..200 {
        apu.tick(512);
        assert_eq!(apu.output_level().1, 0);
    }
}

// ---- Legacy channels match gb-apu ----

#[test]
fn legacy_channels_match_gb_apu() {
    let mut gb = gb_apu::Apu::new(gb_apu::Model::Cgb);
    gb.set_sample_rate(0.0);
    gb.write(0xFF26, 0x80);
    let mut gba = apu();
    // (GB address, value) pairs and the same writes on the GBA.
    let writes: [(u16, u8); 19] = [
        (0xFF10, 0x23), // sweep
        (0xFF11, 0x9C),
        (0xFF12, 0xF3),
        (0xFF13, 0x40),
        (0xFF14, 0xC6),
        (0xFF16, 0x50),
        (0xFF17, 0x8B),
        (0xFF18, 0x10),
        (0xFF19, 0x87),
        (0xFF1A, 0x80),
        (0xFF1B, 0x00),
        (0xFF1C, 0x40),
        (0xFF1D, 0xA0),
        (0xFF1E, 0xC7),
        (0xFF20, 0x20),
        (0xFF21, 0xA6),
        (0xFF22, 0x35),
        (0xFF23, 0xC0),
        (0xFF25, 0xFF),
    ];
    // Wave RAM: the GBA CPU writes the bank not selected, so select
    // bank 1 while filling bank 0.
    gba.write_io(reg::SOUND3CNT_L, 0x0040);
    for i in 0..16u32 {
        let byte = (i as u8).wrapping_mul(0x37);
        gb.write(0xFF30 + i as u16, byte);
        gba.write_io8(reg::WAVE_RAM + i, byte);
    }
    for (addr, value) in writes {
        gb.write(addr, value);
        let offset = (0x60..0x86)
            .find(|&o| psg_addr(o) == Some(addr))
            .unwrap_or(0);
        gba.write_io8(offset, value);
    }
    let pcm = |gb: &gb_apu::Apu| {
        let (p12, p34) = (gb.pcm12(), gb.pcm34());
        [p12 & 0x0F, p12 >> 4, p34 & 0x0F, p34 >> 4]
    };
    let mut nonzero = [false; 4];
    // About 0.15 s: length, sweep and envelope all run.
    for _ in 0..600_000 {
        gb.tick(1);
        gba.tick(1);
        gba.tick(3);
        let outputs = gba.psg_outputs();
        assert_eq!(outputs, pcm(&gb));
        for (seen, out) in nonzero.iter_mut().zip(outputs) {
            *seen |= out != 0;
        }
    }
    assert_eq!(nonzero, [true; 4]);
    assert_eq!(
        gba.read_io(reg::SOUNDCNT_X) & 0x0F,
        u16::from(gb.read(0xFF26) & 0x0F)
    );
}

// ---- Output ----

#[test]
fn resampler_emits_host_rate_frames() {
    let mut apu = Apu::new();
    assert_eq!(apu.sample_rate(), DEFAULT_SAMPLE_RATE);
    apu.write_io(reg::SOUNDBIAS, 0x0280);
    apu.tick(CLOCK_HZ / 60);
    let frames = apu.buffered_frames();
    assert!((734..=736).contains(&frames), "{frames}");
    let mut out = [0i16; 5];
    assert_eq!(apu.take_samples_i16(&mut out), 4);
    // The mixer picks up the new bias at its first sampling point
    // (512 cycles), inside the second frame.
    assert_eq!(out[..2], [0, 0]);
    assert!(out[2] == out[3] && out[2] > 0 && out[2] < 0x80 * 64);
    assert_eq!(apu.buffered_frames(), frames - 2);
    let mut f = Vec::new();
    apu.take_stereo_samples(&mut f);
    assert_eq!(f.len(), (frames - 2) * 2);
    assert_eq!(f[0], 0.25);
    apu.tick(CLOCK_HZ / 60);
    let mut mono = Vec::new();
    apu.take_samples(&mut mono);
    assert!((734..=736).contains(&mono.len()));
    assert_eq!(mono[1], 0.25);
    assert_eq!(apu.buffered_frames(), 0);
}

#[test]
fn sample_rate_zero_stops_output_and_buffer_is_capped() {
    let mut apu = Apu::new();
    apu.set_sample_rate(0);
    apu.tick(CLOCK_HZ);
    assert_eq!(apu.buffered_frames(), 0);
    apu.set_sample_rate(u32::MAX);
    assert_eq!(apu.sample_rate(), CLOCK_HZ);
    apu.tick(MAX_BUFFERED_FRAMES as u32 + 100);
    assert_eq!(apu.buffered_frames(), MAX_BUFFERED_FRAMES);
}

// ---- Save states ----

#[test]
fn snapshot_round_trip_continues_identically() {
    use retro_state::{Snapshot, StateError, StateReader, StateWriter};

    let mut apu = apu();
    apu.set_sample_rate(32768);
    apu.write_io(reg::SOUNDCNT_L, 0xFF77);
    apu.write_io(reg::SOUND1CNT_H, 0xF080);
    apu.write_io(reg::SOUND1CNT_X, 0x8400);
    apu.write_io(reg::SOUNDCNT_H, 0x0B0E);
    for i in 0..5u32 {
        apu.fifo_write(FifoChannel::A, 0x1020_3040u32.wrapping_mul(i + 1));
    }
    apu.tick(10_000);
    apu.timer_overflow(0);
    let mut w = StateWriter::new();
    apu.save(&mut w);
    let state = w.finish();

    let mut copy = Apu::new();
    copy.set_sample_rate(32768);
    let mut r = StateReader::new(&state);
    copy.load(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(copy.buffered_frames(), 0, "buffered audio is dropped");
    apu.take_samples_i16(&mut [0; 4096]);
    for _ in 0..3 {
        apu.timer_overflow(0);
        copy.timer_overflow(0);
        apu.tick(5_000);
        copy.tick(5_000);
    }
    assert_eq!(copy.fifo_len(FifoChannel::A), apu.fifo_len(FifoChannel::A));
    let (mut a, mut b) = ([0i16; 1024], [0i16; 1024]);
    let n = apu.take_samples_i16(&mut a);
    assert_eq!(copy.take_samples_i16(&mut b), n);
    assert_eq!(a[..n], b[..n]);

    // A FIFO position past the ring buffer is rejected.
    let mut bad = state.clone();
    let mut w = StateWriter::new();
    Apu::new().psg.save(&mut w);
    let fifo_read = w.len() + 4 + 2 + 2 + FIFO_BYTES;
    bad[fifo_read] = FIFO_BYTES as u8;
    let mut r = StateReader::new(&bad);
    assert_eq!(
        Apu::new().load(&mut r),
        Err(StateError::Invalid("sound FIFO position out of range"))
    );
}
