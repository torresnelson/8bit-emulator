//! Klaus Dormann's 6502 functional test and Bruce Clark's decimal mode
//! test (as packaged in Klaus2m5/6502_65C02_functional_tests).
//!
//! Data (not committed, see README "6502 test suites"): fetch with
//! `scripts/fetch-6502-testdata.sh klaus decimal` into `testdata/klaus/`
//! at the workspace root. When a file is missing the test prints a skip
//! message and passes.
//!
//! - `6502_functional_test.bin`: a 64K image loaded at `$0000`, started at
//!   `$0400`. Every check traps in a `JMP *` / `Bxx *` loop; reaching the
//!   success trap (read from the `.lst` listing when present, `$3469` for
//!   the stock binary) means all tests passed.
//! - `6502_decimal_test.bin`: assembled from source by the fetch script
//!   (needs `dasm`), loaded and started at `$0200`, with the N, V and Z
//!   checks enabled. It ends in a `JMP DONE` self-trap; `ERROR` at `$000B`
//!   is 0 on success.

use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use mos6502::{Bus, Config, Cpu};

/// Success trap address of the stock `6502_functional_test.bin`.
const FUNCTIONAL_SUCCESS: u16 = 0x3469;
const FUNCTIONAL_START: u16 = 0x0400;
/// The functional test runs about 30 million instructions.
const FUNCTIONAL_MAX_INSTRUCTIONS: u64 = 100_000_000;

const DECIMAL_START: u16 = 0x0200;
const DECIMAL_ERROR: u16 = 0x000B;
const DECIMAL_MAX_INSTRUCTIONS: u64 = 100_000_000;

struct Ram(Box<[u8; 0x10000]>);

impl Ram {
    fn with_image(origin: u16, image: &[u8]) -> Ram {
        let mut mem = Box::new([0u8; 0x10000]);
        let start = usize::from(origin);
        let len = image.len().min(mem.len() - start);
        mem[start..start + len].copy_from_slice(&image[..len]);
        Ram(mem)
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u16) -> u8 {
        self.0[usize::from(addr)]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.0[usize::from(addr)] = value;
    }
}

/// Steps until an instruction jumps or branches to itself (the trap these
/// tests use for both success and failure) and returns the number of
/// instructions executed. Panics on a CPU error or after `max`.
fn run_until_trap(cpu: &mut Cpu, bus: &mut Ram, max: u64, name: &str) -> u64 {
    for instructions in 1..=max {
        let pc = cpu.pc;
        if let Err(e) = cpu.step(bus) {
            panic!("klaus {name} test: {e} ({:?})", cpu.registers());
        }
        if cpu.pc == pc {
            return instructions;
        }
    }
    panic!(
        "klaus {name} test did not trap within {max} instructions ({:?})",
        cpu.registers()
    );
}

fn data_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/klaus")
}

/// Finds the address of the `success` macro expansion in the listing,
/// a line like `3469 : 4c6934          >        jmp *  ;test passed, no errors`.
fn success_address_from_listing(listing: &str) -> Option<u16> {
    listing
        .lines()
        .filter(|line| line.contains("test passed, no errors"))
        .find_map(|line| {
            let (addr, rest) = line.split_once(" : ")?;
            rest.trim_start()
                .starts_with("4c")
                .then(|| u16::from_str_radix(addr.trim(), 16).ok())
                .flatten()
        })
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
fn listing_parser_finds_success_trap() {
    let listing = "        success macro\n\
                   \x20               jmp *           ;test passed, no errors\n\
                   3469 : 4c6934          >        jmp *           ;test passed, no errors\n";
    assert_eq!(success_address_from_listing(listing), Some(0x3469));
}

#[test]
fn klaus_functional_test() {
    let dir = data_dir();
    let path = dir.join("6502_functional_test.bin");
    let Ok(image) = fs::read(&path) else {
        skip(&format!(
            "skipping klaus functional test: {} not found \
             (run scripts/fetch-6502-testdata.sh klaus)",
            path.display()
        ));
        return;
    };
    let success = fs::read_to_string(dir.join("6502_functional_test.lst"))
        .ok()
        .and_then(|lst| success_address_from_listing(&lst))
        .unwrap_or(FUNCTIONAL_SUCCESS);

    let mut bus = Ram::with_image(0x0000, &image);
    let mut cpu = Cpu::with_config(Config::NMOS);
    cpu.pc = FUNCTIONAL_START;
    cpu.sp = 0xFD;

    let started = Instant::now();
    let instructions = run_until_trap(
        &mut cpu,
        &mut bus,
        FUNCTIONAL_MAX_INSTRUCTIONS,
        "functional",
    );

    assert_eq!(
        cpu.pc,
        success,
        "klaus functional test trapped at ${:04X} (success is ${success:04X}); \
         test case ${:02X}; look the trap address up in 6502_functional_test.lst; {:?}",
        cpu.pc,
        bus.0[0x0200],
        cpu.registers()
    );
    eprintln!(
        "klaus functional test: success trap ${success:04X} reached after \
         {instructions} instructions, {} cycles, {:.2?}",
        cpu.cycles,
        started.elapsed()
    );
}

#[test]
fn klaus_decimal_test() {
    let path = data_dir().join("6502_decimal_test.bin");
    let Ok(image) = fs::read(&path) else {
        skip(&format!(
            "skipping klaus decimal test: {} not found \
             (run scripts/fetch-6502-testdata.sh decimal, needs dasm)",
            path.display()
        ));
        return;
    };

    let mut bus = Ram::with_image(DECIMAL_START, &image);
    let mut cpu = Cpu::with_config(Config::NMOS);
    cpu.pc = DECIMAL_START;
    cpu.sp = 0xFD;

    let started = Instant::now();
    let instructions = run_until_trap(&mut cpu, &mut bus, DECIMAL_MAX_INSTRUCTIONS, "decimal");

    let error = bus.0[usize::from(DECIMAL_ERROR)];
    // On failure N1 ($00), N2 ($01) and Y (carry in) identify the case.
    assert_eq!(
        error, 0,
        "klaus decimal test failed: N1=${:02X} N2=${:02X} carry={} \
         actual A=${:02X} P=${:02X}, predicted A=${:02X}",
        bus.0[0x00], bus.0[0x01], cpu.y, bus.0[0x04], bus.0[0x05], bus.0[0x06]
    );
    eprintln!(
        "klaus decimal test: passed (trap at ${:04X}) after {instructions} \
         instructions, {:.2?}",
        cpu.pc,
        started.elapsed()
    );
}
