//! nestest.nes automation-mode runner.
//!
//! Data (not committed, see README): `testdata/nestest/nestest.nes` and
//! `testdata/nestest/nestest.log` at the workspace root, from
//! <https://www.qmtpro.com/~nes/misc/nestest.log> and
//! <https://www.nickmass.com/images/nestest.nes> (mirror:
//! christopherpow/nes-test-roms, `other/`). When the files are missing the
//! test prints a skip message and passes.
//!
//! Automation mode starts at `$C000` with `SP = $FD`, `P = $24` and the
//! cycle counter at 7. Each log line is compared on PC, A, X, Y, P, SP and
//! CYC, and on the PPU position (`PPU: scanline, dot`), which checks that
//! the PPU runs 3 dots per CPU cycle; the disassembly is ignored. At the
//! end, `$02` and `$03` hold the official and unofficial opcode result
//! codes (0 = all passed).

use std::fs;
use std::path::PathBuf;

use nes_core::mos6502::Registers;
use nes_core::{NESTEST_START, Nes};

const EXPECTED_LINES: usize = 8991;

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/nestest")
}

/// Parses `PC` and the `A: X: Y: P: SP: CYC:` fields of a nestest line.
fn parse_line(line: &str) -> Option<Registers> {
    let pc = u16::from_str_radix(line.get(0..4)?, 16).ok()?;
    let regs = &line[line.rfind(" A:")?..];
    let hex = |key: &str| -> Option<u8> {
        let start = regs.find(key)? + key.len();
        u8::from_str_radix(regs.get(start..start + 2)?, 16).ok()
    };
    let cyc_start = regs.find(" CYC:")? + 5;
    let cycles = regs[cyc_start..].trim().parse().ok()?;
    Some(Registers {
        pc,
        a: hex(" A:")?,
        x: hex(" X:")?,
        y: hex(" Y:")?,
        p: hex(" P:")?,
        sp: hex(" SP:")?,
        cycles,
    })
}

/// Parses the `PPU:sss,ddd` field (scanline, dot) of a nestest line.
fn parse_ppu(line: &str) -> Option<(u16, u16)> {
    let start = line.find("PPU:")? + 4;
    let end = start + line[start..].find(" CYC:")?;
    let (scanline, dot) = line[start..end].split_once(',')?;
    Some((scanline.trim().parse().ok()?, dot.trim().parse().ok()?))
}

fn format(r: &Registers) -> String {
    format!(
        "{:04X}  A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}",
        r.pc, r.a, r.x, r.y, r.p, r.sp, r.cycles
    )
}

/// Reports missing test data: prints `msg` and lets the caller skip, or
/// fails the test when `REQUIRE_TESTDATA=1` (set by the CI suite job,
/// which fetches the data first).
fn skip(msg: &str) {
    let required = std::env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
}

#[test]
fn parse_line_reads_register_columns() {
    let line = "C72E  E8        INX                             \
                A:40 X:FF Y:00 P:A5 SP:FB PPU:  1, 20 CYC:112\r";
    let r = parse_line(line).unwrap();
    assert_eq!(
        r,
        Registers {
            pc: 0xC72E,
            a: 0x40,
            x: 0xFF,
            y: 0x00,
            p: 0xA5,
            sp: 0xFB,
            cycles: 112
        }
    );
    assert_eq!(parse_ppu(line), Some((1, 20)));
    assert_eq!(parse_ppu("A:00 PPU:241,330 CYC:1"), Some((241, 330)));
}

#[test]
fn nestest_matches_golden_log() {
    let dir = data_dir();
    let (rom_path, log_path) = (dir.join("nestest.nes"), dir.join("nestest.log"));
    let (Ok(rom), Ok(log)) = (fs::read(&rom_path), fs::read_to_string(&log_path)) else {
        skip(&format!(
            "skipping nestest: {} or {} not found (see README to download)",
            rom_path.display(),
            log_path.display()
        ));
        return;
    };

    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), EXPECTED_LINES, "unexpected nestest.log length");

    let mut nes = Nes::from_ines(&rom).expect("nestest.nes should load");
    nes.cpu.pc = NESTEST_START;
    nes.cpu.sp = 0xFD;
    nes.cpu.p = 0x24;
    nes.cpu.cycles = 7;

    for (idx, line) in lines.iter().enumerate() {
        let number = idx + 1;
        let expected = parse_line(line)
            .unwrap_or_else(|| panic!("cannot parse nestest.log line {number}: {line}"));
        let actual = nes.cpu.registers();
        assert_eq!(
            actual,
            expected,
            "nestest.log line {number} mismatch\n  expected: {}\n  actual:   {}\n  log line: {}",
            format(&expected),
            format(&actual),
            line.trim_end()
        );
        let expected_ppu = parse_ppu(line)
            .unwrap_or_else(|| panic!("cannot parse PPU column of line {number}: {line}"));
        let actual_ppu = (nes.bus.ppu.scanline(), nes.bus.ppu.dot());
        assert_eq!(
            actual_ppu,
            expected_ppu,
            "nestest.log line {number} PPU (scanline, dot) mismatch\n  log line: {}",
            line.trim_end()
        );
        if let Err(e) = nes.step() {
            panic!("CPU error after line {number}: {e}\n  log line: {line}");
        }
    }

    let (official, unofficial) = (nes.bus.peek(0x0002), nes.bus.peek(0x0003));
    assert_eq!(official, 0x00, "nestest official opcode result code $02");
    assert_eq!(
        unofficial, 0x00,
        "nestest unofficial opcode result code $03"
    );
    eprintln!("nestest: all {EXPECTED_LINES} lines matched, $02=$00 $03=$00");
}
