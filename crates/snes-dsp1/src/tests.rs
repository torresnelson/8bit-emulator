extern crate alloc;

use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::math::{self, MUL_TABLE, SIN_TABLE};
use super::*;

/// Writes a command byte and its word parameters, low byte first.
fn send(dsp: &mut Dsp1, cmd: u8, params: &[i16]) {
    dsp.write_data(cmd);
    for &p in params {
        let [lo, hi] = (p as u16).to_le_bytes();
        dsp.write_data(lo);
        dsp.write_data(hi);
    }
}

/// Reads `N` result words, low byte first.
fn recv<const N: usize>(dsp: &mut Dsp1) -> [i16; N] {
    let mut out = [0; N];
    for w in &mut out {
        let lo = dsp.read_data();
        let hi = dsp.read_data();
        *w = u16::from_le_bytes([lo, hi]) as i16;
    }
    out
}

fn run<const N: usize>(dsp: &mut Dsp1, cmd: u8, params: &[i16]) -> [i16; N] {
    send(dsp, cmd, params);
    let out = recv(dsp);
    assert_eq!(dsp.read_status(), SR_RQM | SR_DRC, "idle after {cmd:#04x}");
    out
}

fn idle(dsp: &Dsp1) -> bool {
    dsp.read_status() == SR_RQM | SR_DRC
}

// ---- tables ----

#[test]
fn sine_table_matches_documented_values() {
    assert_eq!(
        SIN_TABLE[..8],
        [
            0x0000, 0x0324, 0x0647, 0x096A, 0x0C8B, 0x0FAB, 0x12C8, 0x15E2
        ]
    );
    assert_eq!(SIN_TABLE[32], 0x5A82);
    assert_eq!(SIN_TABLE[64], 0x7FFF);
    assert_eq!(SIN_TABLE[128], 0);
    assert_eq!(SIN_TABLE[192], -0x7FFF);
    assert_eq!(SIN_TABLE[208], -0x7641);
    assert_eq!(SIN_TABLE[255], -0x0324);
}

#[test]
fn mul_table_is_k_times_pi() {
    assert_eq!(MUL_TABLE[..10], [0, 3, 6, 9, 12, 15, 18, 21, 25, 28]);
    // 113 * pi = 354.99997; the Q13 constant $6488 rounds it to 355.
    assert_eq!(MUL_TABLE[113], 355);
    assert_eq!(MUL_TABLE[226], 710);
}

#[test]
fn data_rom_rebuilt_words() {
    assert_eq!(DATA_ROM[0x21], 0);
    assert_eq!(DATA_ROM[0x22], 0x0001);
    assert_eq!(DATA_ROM[0x30], 0x4000);
    assert_eq!(DATA_ROM[0x31], 0x7FFF);
    assert_eq!(DATA_ROM[0x32], 0x4000);
    assert_eq!(DATA_ROM[0x3B], 0x0020);
    assert_eq!(DATA_ROM[0x3C], 0x0001, "dumped quirk");
    assert_eq!(DATA_ROM[0x40], 0x0001);
    // Reciprocal seeds.
    assert_eq!(DATA_ROM[0x65..0x68], [0x7FFF, 0x7F02, 0x7E08]);
    assert_eq!(DATA_ROM[0xE4], 0x4040);
    // Square roots, including the entry the dump rounds up.
    assert_eq!(DATA_ROM[0xE5..0xE8], [0x3FFF, 0x41F7, 0x43E1]);
    assert_eq!(DATA_ROM[0x114], 0x7EFE);
    assert_eq!(DATA_ROM[0x115], 0x7FFF);
    assert_eq!(
        DATA_ROM[0x324..0x329],
        [0x0A26, 0x277A, 0x00CE, 0x6488, 0x14AC]
    );
}

// ---- primitives ----

#[test]
fn sin_cos_primitives() {
    assert_eq!((math::sin(0), math::cos(0)), (0, 0x7FFF));
    assert_eq!((math::sin(0x4000), math::cos(0x4000)), (0x7FFF, 0));
    assert_eq!((math::sin(0x2000), math::cos(0x2000)), (0x5A82, 0x5A82));
    assert_eq!((math::sin(-0x2000), math::cos(-0x2000)), (-0x5A82, 0x5A82));
    assert_eq!((math::sin(i16::MIN), math::cos(i16::MIN)), (0, i16::MIN));
    // Interpolation: 1 unit = 3 * $7FFF >> 15; $80 units = 402 * $7FFF >> 15.
    assert_eq!(math::sin(1), 2);
    assert_eq!(math::sin(0x80), 401);
}

#[test]
fn normalize_primitives() {
    assert_eq!(math::normalize(0x0100, 0), (0x4000, -6));
    assert_eq!(math::normalize(-0x0100, 3), (-0x8000, -4));
    assert_eq!(math::normalize(0, 0), (0, -15));
    assert_eq!(math::normalize_double(0), (0, 30));
    assert_eq!(math::normalize_double(1 << 28), (0x4000, 1));
    assert_eq!(math::truncate(0x1234, 1), 0x7FFF);
    assert_eq!(math::truncate(-0x1234, 1), -0x7FFF);
    assert_eq!(math::truncate(0x4000, -2), 0x1000);
    assert_eq!(math::truncate(0x4000, -40), 0);
}

// ---- commands ----

#[test]
fn multiply() {
    let mut d = Dsp1::new();
    assert_eq!(run::<1>(&mut d, 0x00, &[0x4000, 0x4000]), [0x2000]);
    assert_eq!(run::<1>(&mut d, 0x00, &[0x7FFF, -1]), [-1]);
    assert_eq!(run::<1>(&mut d, 0x00, &[-0x4000, 0x4000]), [-0x2000]);
    // -1.0 * -1.0 overflows Q15 and wraps.
    assert_eq!(run::<1>(&mut d, 0x00, &[i16::MIN, i16::MIN]), [i16::MIN]);
    assert_eq!(run::<1>(&mut d, 0x20, &[0x4000, 0x4000]), [0x2001]);
}

#[test]
fn inverse() {
    let mut d = Dsp1::new();
    // 1/(0.5 * 2^0) = 2 = $7FFF * 2^1.
    assert_eq!(run::<2>(&mut d, 0x10, &[0x4000, 0]), [0x7FFF, 1]);
    assert_eq!(run::<2>(&mut d, 0x10, &[-0x4000, 0]), [-0x4000, 2]);
    // Division by zero.
    assert_eq!(run::<2>(&mut d, 0x10, &[0, 5]), [0x7FFF, 0x2F]);
    // 0.25 * 2^3 = 2 -> 0.5 = $7FFF * 2^-1.
    assert_eq!(run::<2>(&mut d, 0x10, &[0x2000, 3]), [0x7FFF, -1]);
    // 1/0.75: seed $5555, two Newton steps give $5556 * 2^1.
    assert_eq!(run::<2>(&mut d, 0x30, &[0x6000, 0]), [0x5556, 1]);
    assert_eq!(run::<2>(&mut d, 0x10, &[-0x6000, 0]), [-0x5556, 1]);
    // -1.0 saturates to -$7FFF first.
    assert_eq!(run::<2>(&mut d, 0x10, &[i16::MIN, 0]), [-0x4000, 1]);
}

#[test]
fn triangle() {
    let mut d = Dsp1::new();
    assert_eq!(run::<2>(&mut d, 0x04, &[0x2000, 0x7FFF]), [23169, 23169]);
    assert_eq!(run::<2>(&mut d, 0x24, &[0x4000, 0x1000]), [4095, 0]);
}

#[test]
fn radius_range_distance() {
    let mut d = Dsp1::new();
    // 2 * $4000^2 = $2000_0000.
    assert_eq!(run::<2>(&mut d, 0x08, &[0x4000, 0, 0]), [0, 0x2000]);
    assert_eq!(run::<2>(&mut d, 0x08, &[3, 4, 0]), [50, 0]);
    assert_eq!(run::<1>(&mut d, 0x18, &[0x4000, 0, 0, 0x4000]), [0]);
    assert_eq!(run::<1>(&mut d, 0x18, &[0x4000, 0x4000, 0, 0]), [0x4000]);
    assert_eq!(run::<1>(&mut d, 0x38, &[0x4000, 0x4000, 0, 0]), [0x4001]);
    // Square root by table: sqrt(0.25) and the 3-4-5 triangle.
    assert_eq!(run::<1>(&mut d, 0x28, &[0x4000, 0, 0]), [0x3FFF]);
    assert_eq!(run::<1>(&mut d, 0x28, &[0x3000, 0x4000, 0]), [0x4FFF]);
    assert_eq!(run::<1>(&mut d, 0x28, &[0x0100, 0, 0]), [0x00FF]);
    assert_eq!(run::<1>(&mut d, 0x28, &[0, 0, 0]), [0]);
    // Overflowing sums must not panic.
    let _ = run::<1>(&mut d, 0x28, &[i16::MIN, i16::MIN, i16::MIN]);
    let _ = run::<2>(&mut d, 0x08, &[i16::MIN, i16::MIN, i16::MIN]);
}

#[test]
fn rotate_and_polar() {
    let mut d = Dsp1::new();
    // 90 degrees: (x, y) -> (x cos + y sin, y cos - x sin).
    assert_eq!(run::<2>(&mut d, 0x0C, &[0x4000, 0x1000, 0]), [0, -4095]);
    assert_eq!(run::<2>(&mut d, 0x2C, &[0, 0x1000, 0x2000]), [4095, 8191]);
    // Around Z by 90 degrees, then nothing.
    assert_eq!(
        run::<3>(&mut d, 0x1C, &[0x4000, 0, 0, 0x1000, 0, 0]),
        [0, -4095, 0]
    );
    // Around X by 90 degrees: y -> z.
    assert_eq!(
        run::<3>(&mut d, 0x3C, &[0, 0, 0x4000, 0, 0x1000, 0]),
        [0, 0, -4094]
    );
}

#[test]
fn attitude_objective_subjective_scalar() {
    let mut d = Dsp1::new();
    // Identity attitude scaled by $7FFF >> 1: diagonal 16381.
    send(&mut d, 0x01, &[0x7FFF, 0, 0, 0]);
    assert!(idle(&d));
    assert_eq!(d.read_data(), 0x80);
    assert_eq!(
        run::<3>(&mut d, 0x0D, &[0x1000, 0x2000, 0x3000]),
        [2047, 4095, 6142]
    );
    assert_eq!(
        run::<3>(&mut d, 0x03, &[0x1000, 0x2000, 0x3000]),
        [2047, 4095, 6142]
    );
    assert_eq!(run::<1>(&mut d, 0x0B, &[0x1000, 0x2000, 0x3000]), [2047]);

    // Matrix B is separate: scale $4000 -> diagonal 8190.
    send(&mut d, 0x11, &[0x4000, 0, 0, 0]);
    assert_eq!(run::<1>(&mut d, 0x1B, &[0x1000, 0, 0]), [1023]);
    assert_eq!(run::<1>(&mut d, 0x0B, &[0x1000, 0, 0]), [2047]);
    assert_eq!(run::<1>(&mut d, 0x2B, &[0x1000, 0, 0]), [0]);

    // Matrix C rotated 90 degrees about Z: forward maps to left.
    send(&mut d, 0x21, &[0x7FFF, 0x4000, 0, 0]);
    assert_eq!(run::<3>(&mut d, 0x2D, &[0x1000, 0, 0]), [0, 2047, 0]);
    assert_eq!(run::<3>(&mut d, 0x23, &[0, 0x1000, 0]), [2047, 0, 0]);
    // Aliases reach the same matrices.
    assert_eq!(run::<3>(&mut d, 0x29, &[0x1000, 0, 0]), [0, 2047, 0]);
    assert_eq!(run::<3>(&mut d, 0x3D, &[0x1000, 0, 0]), [2047, 0, 0]);
}

#[test]
fn gyrate() {
    let mut d = Dsp1::new();
    // No rotation rates: angles unchanged, L adds to Yr.
    assert_eq!(
        run::<3>(&mut d, 0x14, &[0x1234, 0x0100, 0x0200, 0, 0, 0]),
        [0x1234, 0x0100, 0x0200]
    );
    assert_eq!(
        run::<3>(&mut d, 0x34, &[0x1234, 0x0100, 0x0200, 0, 0, 5]),
        [0x1234, 0x0100, 0x0205]
    );
    // Level attitude: F turns around X only.
    assert_eq!(
        run::<3>(&mut d, 0x14, &[0, 0, 0, 0, 0x1000, 0]),
        [0, 4095, 0]
    );
}

/// Projection setup with azimuth 0, zenith $3000 (67.5 degrees).
fn north_camera(d: &mut Dsp1) -> [i16; 4] {
    run::<4>(
        d,
        0x02,
        &[0x0100, 0x0200, 0x0040, 0x0080, 0x0040, 0, 0x3000],
    )
}

#[test]
fn parameter_raster_target_project() {
    let mut d = Dsp1::new();
    let [_vof, _vva, cx, cy] = north_camera(&mut d);
    // With azimuth 0 the screen centre stays on the base point's X.
    assert_eq!(cx, 0x0100);

    // Screen point (0, 0) targets the screen centre on the ground.
    assert_eq!(run::<2>(&mut d, 0x0E, &[0, 0]), [cx, cy]);

    // Mode 7 matrix without rotation: B = C = 0.
    send(&mut d, 0x0A, &[50]);
    let [a, b, c, dd] = recv::<4>(&mut d);
    assert_eq!((b, c), (0, 0));
    assert!(a > 0 && dd > 0, "a {a} d {dd}");

    // The eye sits at F + Lfe N (N leans north and up at azimuth 0) and
    // looks back along -N. A point on the view plane through x = Fx
    // projects to H = 0; points to either side land on opposite sides
    // with the same distance; points behind the eye get a negative
    // scale M.
    let mut d = Dsp1::new();
    north_camera(&mut d);
    let [h, _, m] = run::<3>(&mut d, 0x06, &[0x0100, 0x0100, 0]);
    assert_eq!(h, 0);
    assert!(m > 0, "in front: m {m}");
    let [a, _, ma] = run::<3>(&mut d, 0x06, &[0x0120, 0x0100, 0]);
    let [b, _, mb] = run::<3>(&mut d, 0x16, &[0x00E0, 0x0100, 0]);
    assert!(a.signum() == -b.signum() && a != 0, "sides {a} {b}");
    assert!((a.abs() - b.abs()).abs() <= 1, "symmetric {a} {b}");
    assert_eq!(ma, mb);
    let [_, _, m] = run::<3>(&mut d, 0x26, &[0x0100, 0x0300, 0]);
    assert!(m < 0, "behind: m {m}");
}

#[test]
fn parameter_clips_zenith() {
    let mut d = Dsp1::new();
    // Past the clip angle the horizon offset Vof becomes non-zero.
    let [vof, _, _, _] = run::<4>(
        &mut d,
        0x02,
        &[0x0100, 0x0200, 0x0040, 0x0080, 0x0040, 0, 0x3F00],
    );
    assert_ne!(vof, 0);
    let mut d = Dsp1::new();
    let [vof, _, _, _] = north_camera(&mut d);
    assert_eq!(vof, 0);
}

// ---- protocol ----

#[test]
fn reset_state() {
    let mut d = Dsp1::new();
    assert_eq!(d.read_status(), SR_RQM | SR_DRC);
    assert_eq!(d.read_data(), 0x80);
    assert_eq!(d.read_data(), 0x80, "reads while idle have no effect");
    send(&mut d, 0x00, &[0x4000]);
    d.reset();
    assert_eq!(d, Dsp1::new());
}

#[test]
fn status_flags_through_a_command() {
    let mut d = Dsp1::new();
    d.write_data(0x00);
    assert_eq!(d.read_status(), SR_RQM, "16-bit mode after the command");
    d.write_data(0x00);
    assert_eq!(d.read_status(), SR_RQM | SR_DRS, "high byte pending");
    d.write_data(0x40);
    assert_eq!(d.read_status(), SR_RQM);
    d.write_data(0x00);
    d.write_data(0x20);
    // 0x4000 * 0x2000 >> 15 = 0x1000, LSB first.
    assert_eq!(d.read_status(), SR_RQM);
    assert_eq!(d.read_data(), 0x00);
    assert_eq!(d.read_status(), SR_RQM | SR_DRS);
    assert_eq!(d.read_data(), 0x10);
    assert_eq!(d.read_status(), SR_RQM | SR_DRC);
    assert_eq!(d.read_data(), 0x80, "DR reads $80 after a command");
}

#[test]
fn non_commands_are_ignored() {
    let mut d = Dsp1::new();
    for b in [0x80, 0x40, 0xFF, 0xC0] {
        d.write_data(b);
        assert!(idle(&d));
    }
    assert_eq!(run::<1>(&mut d, 0x00, &[0x4000, 0x4000]), [0x2000]);
}

#[test]
fn command_without_output_returns_to_idle() {
    let mut d = Dsp1::new();
    d.write_data(0x01);
    for _ in 0..7 {
        d.write_data(0);
        assert!(!idle(&d));
    }
    d.write_data(0);
    assert!(idle(&d));
    assert_eq!(d.read_data(), 0x80);
}

#[test]
fn writes_during_output_advance_like_reads() {
    let mut d = Dsp1::new();
    send(&mut d, 0x04, &[0x4000, 0x1000]);
    // Skip the first result word by writing two bytes.
    d.write_data(0);
    d.write_data(0);
    assert_eq!(recv::<1>(&mut d), [0]);
    assert!(idle(&d));
}

/// Ends continuous raster output: the group's last word must be $8000,
/// so read A, B, C and write $8000 in place of D.
fn stop_raster(d: &mut Dsp1) {
    let _ = recv::<3>(d);
    d.write_data(0x00);
    d.write_data(0x80);
    assert!(idle(d));
}

#[test]
fn raster_is_continuous() {
    let mut d = Dsp1::new();
    north_camera(&mut d);
    send(&mut d, 0x0A, &[-60]);
    let first = recv::<4>(&mut d);
    let second = recv::<4>(&mut d);
    let third = recv::<4>(&mut d);
    assert!(!idle(&d), "still streaming");
    stop_raster(&mut d);

    // Each group equals a single raster call on the next line.
    let mut e = Dsp1::new();
    north_camera(&mut e);
    for (vs, want) in [(-60, first), (-59, second), (-58, third)] {
        send(&mut e, 0x0A, &[vs]);
        assert_eq!(recv::<4>(&mut e), want, "line {vs}");
        stop_raster(&mut e);
    }
    assert_ne!(first, second);
}

#[test]
fn raster_stop_then_new_command() {
    let mut d = Dsp1::new();
    north_camera(&mut d);
    send(&mut d, 0x0A, &[0]);
    let _ = recv::<4>(&mut d);
    // $8000 in a group's first word does not stop the stream.
    d.write_data(0x00);
    d.write_data(0x80);
    let _ = recv::<3>(&mut d);
    assert!(!idle(&d));
    stop_raster(&mut d);
    assert_eq!(run::<1>(&mut d, 0x00, &[0x4000, 0x4000]), [0x2000]);
}

#[test]
fn test_commands() {
    let mut d = Dsp1::new();
    assert_eq!(run::<1>(&mut d, 0x0F, &[0x1234]), [0]);
    assert_eq!(run::<1>(&mut d, 0x07, &[0]), [0]);
    assert_eq!(run::<1>(&mut d, 0x2F, &[0]), [ROM_VERSION]);
    assert_eq!(run::<1>(&mut d, 0x27, &[0]), [0x0100]);
}

#[test]
fn memory_dump_streams_the_data_rom() {
    let mut d = Dsp1::new();
    send(&mut d, 0x1F, &[0]);
    for (i, &want) in DATA_ROM.iter().enumerate() {
        assert_eq!(recv::<1>(&mut d), [want as i16], "word {i:#x}");
    }
    assert!(idle(&d));
}

#[test]
fn freeze_clears_rqm_until_reset() {
    let mut d = Dsp1::new();
    d.write_data(0x1A);
    assert_eq!(d.read_status() & SR_RQM, 0);
    // Accesses are ignored while frozen.
    d.write_data(0x00);
    let _ = d.read_data();
    assert_eq!(d.read_status() & SR_RQM, 0);
    d.reset();
    assert_eq!(run::<1>(&mut d, 0x00, &[0x4000, 0x4000]), [0x2000]);
}

#[test]
fn any_byte_sequence_is_safe() {
    // A simple xorshift stream of reads and writes must never panic.
    let mut d = Dsp1::new();
    let mut x: u32 = 0x1234_5678;
    for _ in 0..200_000 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        if x & 0x100 != 0 {
            let _ = d.read_data();
        } else {
            d.write_data((x >> 24) as u8);
        }
        if x & 0xFFFF == 0x1A1A {
            d.reset();
        }
        let _ = d.read_status();
    }
}

// ---- address decoding ----

#[test]
fn decode_lorom_small() {
    let dec = |a| decode(Dsp1Map::LoRom, 0x8_0000, a);
    assert_eq!(dec(0x30_8000), Some(Dsp1Port::Data));
    assert_eq!(dec(0x3F_BFFF), Some(Dsp1Port::Data));
    assert_eq!(dec(0x30_C000), Some(Dsp1Port::Status));
    assert_eq!(dec(0x3F_FFFF), Some(Dsp1Port::Status));
    assert_eq!(dec(0xB0_8000), Some(Dsp1Port::Data));
    assert_eq!(dec(0xBF_C000), Some(Dsp1Port::Status));
    assert_eq!(dec(0x2F_8000), None);
    assert_eq!(dec(0x40_8000), None);
    assert_eq!(dec(0x30_7FFF), None);
    assert_eq!(
        decode(Dsp1Map::LoRom, LOROM_SMALL_MAX, 0x30_8000),
        Some(Dsp1Port::Data)
    );
}

#[test]
fn decode_lorom_large() {
    let dec = |a| decode(Dsp1Map::LoRom, 0x20_0000, a);
    assert_eq!(dec(0x60_0000), Some(Dsp1Port::Data));
    assert_eq!(dec(0x6F_3FFF), Some(Dsp1Port::Data));
    assert_eq!(dec(0x60_4000), Some(Dsp1Port::Status));
    assert_eq!(dec(0xE0_7FFF), Some(Dsp1Port::Status));
    assert_eq!(dec(0x60_8000), None);
    assert_eq!(dec(0x70_0000), None);
    assert_eq!(dec(0x30_8000), None);
}

#[test]
fn decode_hirom() {
    let dec = |a| decode(Dsp1Map::HiRom, 0x40_0000, a);
    assert_eq!(dec(0x00_6000), Some(Dsp1Port::Data));
    assert_eq!(dec(0x1F_6FFF), Some(Dsp1Port::Data));
    assert_eq!(dec(0x00_7000), Some(Dsp1Port::Status));
    assert_eq!(dec(0x80_7FFF), Some(Dsp1Port::Status));
    assert_eq!(dec(0x20_6000), None);
    assert_eq!(dec(0x00_5FFF), None);
    assert_eq!(dec(0x00_8000), None);
}

// ---- Save states ----

fn save(d: &Dsp1) -> Vec<u8> {
    let mut w = StateWriter::new();
    d.save(&mut w);
    w.finish()
}

#[test]
fn state_round_trips_mid_command() {
    let mut d = Dsp1::new();
    north_camera(&mut d);
    send(&mut d, 0x11, &[0x4000, 0x1000, 0x2000, 0x3000]);
    // Mid raster: the first word read, the low byte of the second too.
    send(&mut d, 0x0A, &[40]);
    recv::<1>(&mut d);
    d.read_data();
    let state = save(&d);

    let mut copy = Dsp1::new();
    let mut r = StateReader::new(&state);
    copy.load(&mut r).unwrap();
    assert_eq!(r.remaining(), 0);
    assert_eq!(copy, d);
    for chip in [&mut d, &mut copy] {
        chip.read_data();
        recv::<1>(chip);
        chip.write_data(0x00);
        chip.write_data(0x80);
    }
    assert_eq!(copy, d);
    assert_eq!(
        run::<3>(&mut copy, 0x1D, &[0x1000, 0x2000, 0x3000]),
        run::<3>(&mut d, 0x1D, &[0x1000, 0x2000, 0x3000]),
    );
}

#[test]
fn state_rejects_bad_values() {
    let state = save(&Dsp1::new());
    let mut d = Dsp1::new();
    assert_eq!(
        d.load(&mut StateReader::new(&state[..state.len() - 1])),
        Err(StateError::Truncated)
    );
    // Byte 4 is the phase, byte 5 the command byte.
    for (at, value) in [(4, 3), (5, 0x40), (5, 0x80)] {
        let mut bad = state.clone();
        bad[at] = value;
        let err = d.load(&mut StateReader::new(&bad)).unwrap_err();
        assert!(matches!(err, StateError::Invalid(_)), "{at}: {err:?}");
    }
}
