use alloc::vec;
use alloc::vec::Vec;

use super::*;

const TAG: [u8; 4] = system::NES;

fn sample() -> Vec<u8> {
    let mut w = StateWriter::with_header(TAG, 3, 0xDEAD_BEEF);
    w.write_u8(0x12);
    w.write_u16(0x3456);
    w.write_u32(0x789A_BCDE);
    w.write_u64(0x0123_4567_89AB_CDEF);
    w.write_i8(-2);
    w.write_i16(-300);
    w.write_i32(-70_000);
    w.write_i64(-5_000_000_000);
    w.write_bool(true);
    w.write_bool(false);
    w.write_f32(-0.25);
    w.write_f64(f64::from_bits(0x7FF8_0000_0000_0001)); // NaN payload
    w.write_bytes(&[1, 2, 3]);
    w.write_array(&[9, 8]);
    w.finish()
}

#[test]
fn round_trips_every_type() {
    let data = sample();
    let (mut r, header) = StateReader::open(&data, TAG, 3, 0xDEAD_BEEF).unwrap();
    assert_eq!(
        header,
        StateHeader {
            system: TAG,
            version: 3,
            rom_fingerprint: 0xDEAD_BEEF
        }
    );
    assert_eq!(r.read_u8().unwrap(), 0x12);
    assert_eq!(r.read_u16().unwrap(), 0x3456);
    assert_eq!(r.read_u32().unwrap(), 0x789A_BCDE);
    assert_eq!(r.read_u64().unwrap(), 0x0123_4567_89AB_CDEF);
    assert_eq!(r.read_i8().unwrap(), -2);
    assert_eq!(r.read_i16().unwrap(), -300);
    assert_eq!(r.read_i32().unwrap(), -70_000);
    assert_eq!(r.read_i64().unwrap(), -5_000_000_000);
    assert!(r.read_bool().unwrap());
    assert!(!r.read_bool().unwrap());
    assert_eq!(r.read_f32().unwrap(), -0.25);
    assert_eq!(r.read_f64().unwrap().to_bits(), 0x7FF8_0000_0000_0001);
    assert_eq!(r.read_bytes().unwrap(), &[1, 2, 3]);
    assert_eq!(r.read_array::<2>().unwrap(), [9, 8]);
    r.finish().unwrap();
}

#[test]
fn header_layout_is_little_endian() {
    let data = StateWriter::with_header(system::SNES, 0x0102, 0x0A0B_0C0D).finish();
    assert_eq!(data.len(), HEADER_SIZE);
    assert_eq!(
        data,
        b"RBXSSNES\x02\x01\x0D\x0C\x0B\x0A".as_slice(),
        "magic, tag, version, fingerprint"
    );
    assert_eq!(StateHeader::parse(&data).unwrap().version, 0x0102);
}

#[test]
fn header_checks_magic_system_version_and_rom() {
    let data = sample();
    let open = |system, max, rom| StateReader::open(&data, system, max, rom).map(|_| ());
    assert_eq!(
        open(system::GB, 3, 0xDEAD_BEEF),
        Err(StateError::WrongSystem {
            expected: system::GB,
            found: TAG
        })
    );
    assert_eq!(
        open(TAG, 2, 0xDEAD_BEEF),
        Err(StateError::UnsupportedVersion {
            found: 3,
            supported: 2
        })
    );
    assert!(
        open(TAG, 4, 0xDEAD_BEEF).is_ok(),
        "older versions are accepted"
    );
    assert_eq!(
        open(TAG, 3, 1),
        Err(StateError::RomMismatch {
            expected: 1,
            found: 0xDEAD_BEEF
        })
    );
    let zero = StateWriter::with_header(TAG, 0, 0).finish();
    assert!(matches!(
        StateReader::open(&zero, TAG, 1, 0),
        Err(StateError::UnsupportedVersion { found: 0, .. })
    ));
    let mut bad = data.clone();
    bad[0] = b'X';
    assert_eq!(
        StateReader::open(&bad, TAG, 3, 0xDEAD_BEEF).unwrap_err(),
        StateError::BadMagic
    );
}

#[test]
fn every_truncation_fails_cleanly() {
    let data = sample();
    for len in 0..data.len() {
        let result = (|| {
            let (mut r, _) = StateReader::open(&data[..len], TAG, 3, 0xDEAD_BEEF)?;
            r.read_u8()?;
            r.read_u16()?;
            r.read_u32()?;
            r.read_u64()?;
            r.read_i8()?;
            r.read_i16()?;
            r.read_i32()?;
            r.read_i64()?;
            r.read_bool()?;
            r.read_bool()?;
            r.read_f32()?;
            r.read_f64()?;
            r.read_bytes()?;
            r.read_array::<2>()?;
            r.finish()
        })();
        assert_eq!(result, Err(StateError::Truncated), "length {len}");
    }
}

#[test]
fn rejects_bad_bool_huge_length_and_trailing_bytes() {
    assert!(matches!(
        StateReader::new(&[2]).read_bool(),
        Err(StateError::Invalid(_))
    ));
    // A length prefix far past the end of the data.
    assert_eq!(
        StateReader::new(&[0xFF, 0xFF, 0xFF, 0xFF, 1]).read_bytes(),
        Err(StateError::Truncated)
    );
    let mut out = [0u8; 2];
    assert!(matches!(
        StateReader::new(&[3, 0, 0, 0, 1, 2, 3]).read_bytes_into(&mut out),
        Err(StateError::Invalid(_))
    ));
    assert!(matches!(
        StateReader::new(&[0]).finish(),
        Err(StateError::Invalid(_))
    ));
}

#[test]
fn garbage_never_panics() {
    // xorshift bytes, read as a mix of every type.
    let mut x = 0x1234_5678u32;
    for len in [0usize, 1, 5, 14, 20, 64, 300] {
        let data: Vec<u8> = (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect();
        let _ = StateHeader::parse(&data);
        let mut r = StateReader::new(&data);
        let mut buf = vec![0u8; 7];
        for _ in 0..50 {
            let _ = r.read_bytes();
            let _ = r.read_bool();
            let _ = r.read_u64();
            let _ = r.read_bytes_into(&mut buf);
            let _ = r.read_array_into(&mut buf);
        }
    }
}

#[test]
fn crc32_matches_reference_values() {
    assert_eq!(crc32(b""), 0);
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    let mut crc = Crc32::new();
    crc.update(b"1234");
    crc.update(b"56789");
    assert_eq!(crc.finish(), 0xCBF4_3926);
}

#[test]
fn errors_display() {
    let e = StateError::WrongSystem {
        expected: system::NES,
        found: system::GB,
    };
    assert_eq!(alloc::format!("{e}"), "save state is for GB, not NES");
    let e = StateError::RomMismatch {
        expected: 1,
        found: 0xABCD,
    };
    assert_eq!(
        alloc::format!("{e}"),
        "save state is for another ROM (CRC32 0000ABCD, loaded ROM 00000001)"
    );
}
