//! Tom Harte's SingleStepTests for the 6502, from
//! <https://github.com/SingleStepTests/65x02>: one JSON file per opcode
//! (`a9.json`), 10000 cases each. A case gives the initial and final
//! registers and RAM, and the list of bus accesses (`cycles`), one per CPU
//! cycle. Two variants are run:
//!
//! - `nes6502/v1` with [`Config::RP2A03`] (no decimal mode), the target of
//!   this milestone;
//! - `6502/v1` with [`Config::NMOS`] (decimal mode on), which also covers
//!   BCD `ADC`/`SBC` and the unofficial opcodes built on them.
//!
//! Data (not committed, about 1.1 GB per variant, see README "6502 test
//! suites"): `scripts/fetch-6502-testdata.sh sst sst6502` downloads them
//! into `testdata/single-step/{nes6502,6502}/` at the workspace root. A
//! variant whose folder is missing prints a skip message and passes.
//!
//! Each case runs one [`Cpu::step`] and checks:
//!
//! - `PC`, `S`, `A`, `X`, `Y` and `P` (bits 4 and 5 of `P` are ignored:
//!   they are not stored flags; pushed copies are checked through RAM);
//! - every RAM byte listed in the final state;
//! - the cycle count returned by `step` against the number of bus
//!   accesses;
//! - the bus access sequence: address, value and read/write of every
//!   access, in order (the core is not cycle-stepped, but it performs the
//!   same accesses in the same order, dummy reads included).
//!
//! Environment variables:
//!
//! - `SST_DIR`: `nes6502` data folder (default
//!   `testdata/single-step/nes6502`).
//! - `SST_6502_DIR`: `6502` data folder (default
//!   `testdata/single-step/6502`).
//! - `SST_OPCODE`: comma-separated hex opcodes to run (default: all).
//! - `SST_LIMIT`: cases per file (default 1000; `0` runs all 10000).
//!
//! The `JAM` opcodes (`02 12 22 32 42 52 62 72 92 B2 D2 F2`) halt the CPU
//! and are skipped: the core reports them as `Error::IllegalOpcode`.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use mos6502::{Bus, Config, Cpu, decode};
use serde::Deserialize;
use serde::de::{DeserializeSeed, IgnoredAny, SeqAccess, Visitor};

const DEFAULT_LIMIT: usize = 1000;

/// `JAM`/`KIL`: the CPU locks up, nothing to compare.
const SKIPPED: [u8; 12] = [
    0x02, 0x12, 0x22, 0x32, 0x42, 0x52, 0x62, 0x72, 0x92, 0xB2, 0xD2, 0xF2,
];

/// Bits of `P` that are not stored flags (B and the unused bit 5).
const P_IGNORED: u8 = 0x30;

#[derive(Deserialize)]
struct State {
    pc: u16,
    s: u8,
    a: u8,
    x: u8,
    y: u8,
    p: u8,
    ram: Vec<(u16, u8)>,
}

#[derive(Deserialize)]
struct Case<'a> {
    name: &'a str,
    initial: State,
    #[serde(rename = "final")]
    expected: State,
    #[serde(borrow)]
    cycles: Vec<(u16, u8, &'a str)>,
}

/// Deserializes at most `limit` cases from the top-level array and skips
/// the rest without building them.
struct FirstCases(usize);

impl<'de> DeserializeSeed<'de> for FirstCases {
    type Value = Vec<Case<'de>>;

    fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_seq(self)
    }
}

impl<'de> Visitor<'de> for FirstCases {
    type Value = Vec<Case<'de>>;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("an array of test cases")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
        let mut cases = Vec::with_capacity(self.0.min(10_000));
        while cases.len() < self.0 {
            match seq.next_element()? {
                Some(case) => cases.push(case),
                None => return Ok(cases),
            }
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {}
        Ok(cases)
    }
}

/// Flat 64K memory that logs every access as `(addr, value, is_write)`.
struct TestBus {
    mem: Box<[u8; 0x10000]>,
    log: Vec<(u16, u8, bool)>,
}

impl Bus for TestBus {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.mem[usize::from(addr)];
        self.log.push((addr, value, false));
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.mem[usize::from(addr)] = value;
        self.log.push((addr, value, true));
    }
}

struct FileResult {
    opcode: u8,
    run: usize,
    failed: usize,
    first_failure: Option<String>,
}

fn data_dir(var: &str, variant: &str) -> PathBuf {
    env::var_os(var).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../testdata/single-step")
            .join(variant)
    })
}

fn opcode_filter() -> Option<Vec<u8>> {
    let raw = env::var("SST_OPCODE").ok()?;
    let ops = raw
        .split(',')
        .map(|s| s.trim().trim_start_matches("0x").trim_start_matches('$'))
        .filter(|s| !s.is_empty())
        .map(|s| u8::from_str_radix(s, 16).unwrap_or_else(|_| panic!("bad SST_OPCODE: {s}")))
        .collect();
    Some(ops)
}

fn limit() -> usize {
    match env::var("SST_LIMIT") {
        Ok(v) => match v.trim().parse() {
            Ok(0) => usize::MAX,
            Ok(n) => n,
            Err(_) => panic!("bad SST_LIMIT: {v}"),
        },
        Err(_) => DEFAULT_LIMIT,
    }
}

fn describe_state(s: &State) -> String {
    format!(
        "PC:{:04X} S:{:02X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X}",
        s.pc, s.s, s.a, s.x, s.y, s.p
    )
}

fn describe_cpu(cpu: &Cpu) -> String {
    format!(
        "PC:{:04X} S:{:02X} A:{:02X} X:{:02X} Y:{:02X} P:{:02X}",
        cpu.pc, cpu.sp, cpu.a, cpu.x, cpu.y, cpu.p
    )
}

fn describe_bus(accesses: impl Iterator<Item = (u16, u8, bool)>) -> String {
    accesses
        .map(|(addr, value, write)| {
            let kind = if write { 'W' } else { 'R' };
            format!("{kind}{addr:04X}={value:02X}")
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs one case and returns a report of every mismatch, if any.
fn run_case(case: &Case, bus: &mut TestBus, config: Config) -> Option<String> {
    for &(addr, value) in &case.initial.ram {
        bus.mem[usize::from(addr)] = value;
    }
    bus.log.clear();

    let init = &case.initial;
    let mut cpu = Cpu::with_config(config);
    cpu.pc = init.pc;
    cpu.sp = init.s;
    cpu.a = init.a;
    cpu.x = init.x;
    cpu.y = init.y;
    cpu.p = init.p;

    let result = cpu.step(bus);

    let exp = &case.expected;
    let mut report = String::new();
    match result {
        Err(e) => writeln!(report, "  step error: {e}").unwrap(),
        Ok(cycles) if cycles as usize != case.cycles.len() => writeln!(
            report,
            "  cycles: expected {} got {cycles}",
            case.cycles.len()
        )
        .unwrap(),
        Ok(_) => {}
    }
    let regs_match = cpu.pc == exp.pc
        && cpu.sp == exp.s
        && cpu.a == exp.a
        && cpu.x == exp.x
        && cpu.y == exp.y
        && (cpu.p | P_IGNORED) == (exp.p | P_IGNORED);
    if !regs_match {
        writeln!(report, "  registers: expected {}", describe_state(exp)).unwrap();
        writeln!(report, "             actual   {}", describe_cpu(&cpu)).unwrap();
    }
    for &(addr, value) in &exp.ram {
        let actual = bus.mem[usize::from(addr)];
        if actual != value {
            writeln!(
                report,
                "  ram ${addr:04X}: expected {value:02X} got {actual:02X}"
            )
            .unwrap();
        }
    }
    let expected_bus = case
        .cycles
        .iter()
        .map(|&(addr, value, kind)| (addr, value, kind == "write"));
    if !expected_bus.clone().eq(bus.log.iter().copied()) {
        writeln!(report, "  bus expected: {}", describe_bus(expected_bus)).unwrap();
        writeln!(
            report,
            "  bus actual:   {}",
            describe_bus(bus.log.iter().copied())
        )
        .unwrap();
    }

    // Clear everything this case touched for the next one.
    for &(addr, _) in &case.initial.ram {
        bus.mem[usize::from(addr)] = 0;
    }
    for &(addr, _, _) in &bus.log {
        bus.mem[usize::from(addr)] = 0;
    }

    (!report.is_empty()).then(|| {
        format!(
            "case \"{}\"\n  initial:  {}\n{report}",
            case.name,
            describe_state(init)
        )
    })
}

fn run_file(opcode: u8, bytes: &[u8], limit: usize, config: Config) -> FileResult {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let cases = FirstCases(limit)
        .deserialize(&mut de)
        .unwrap_or_else(|e| panic!("{opcode:02x}.json: {e}"));
    let mut bus = TestBus {
        mem: Box::new([0; 0x10000]),
        log: Vec::with_capacity(16),
    };
    let mut result = FileResult {
        opcode,
        run: 0,
        failed: 0,
        first_failure: None,
    };
    for case in &cases {
        result.run += 1;
        if let Some(report) = run_case(case, &mut bus, config) {
            result.failed += 1;
            result.first_failure.get_or_insert(report);
        }
    }
    result
}

/// Runs every opcode file of one variant in parallel and panics with a
/// per-opcode summary and the first failing case of each opcode.
fn run_variant(variant: &str, dir_var: &str, config: Config) {
    let dir = data_dir(dir_var, variant);
    if !dir.is_dir() {
        skip(&format!(
            "skipping SingleStepTests {variant}: {} not found \
             (run scripts/fetch-6502-testdata.sh, or set {dir_var})",
            dir.display()
        ));
        return;
    }
    let limit = limit();
    let opcodes: Vec<u8> = opcode_filter().unwrap_or_else(|| (0..=255).collect());

    let mut missing = Vec::new();
    let mut skipped = Vec::new();
    let mut jobs = Vec::new();
    for op in opcodes {
        let path = dir.join(format!("{op:02x}.json"));
        if SKIPPED.contains(&op) {
            skipped.push(op);
        } else if path.is_file() {
            jobs.push((op, path));
        } else {
            missing.push(op);
        }
    }
    if jobs.is_empty() {
        skip(&format!(
            "skipping SingleStepTests {variant}: no opcode files to run in {}",
            dir.display()
        ));
        return;
    }

    let started = Instant::now();
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let threads = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(jobs.len());
    thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some((op, path)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let bytes =
                        fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    let result = run_file(*op, &bytes, limit, config);
                    results.lock().unwrap().push(result);
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| r.opcode);

    let total: usize = results.iter().map(|r| r.run).sum();
    let failed: Vec<&FileResult> = results.iter().filter(|r| r.failed > 0).collect();
    let failed_cases: usize = failed.iter().map(|r| r.failed).sum();
    let limit_text = if limit == usize::MAX {
        "all".to_string()
    } else {
        limit.to_string()
    };
    eprintln!(
        "SingleStepTests {variant}: {} opcodes, {}/{total} cases passed in {:.2?} \
         ({limit_text} per file); skipped JAM {skipped:02x?}; missing files {missing:02x?}",
        results.len(),
        total - failed_cases,
        started.elapsed(),
    );

    if !failed.is_empty() {
        let mut msg = format!(
            "{variant}: {failed_cases} cases failed in {} opcodes:\n",
            failed.len()
        );
        for r in &failed {
            let name = decode(r.opcode).map_or("???", |i| i.op.mnemonic());
            writeln!(
                msg,
                "  {:02x} {name}: {}/{} failed",
                r.opcode, r.failed, r.run
            )
            .unwrap();
        }
        for r in &failed {
            let first = r.first_failure.as_deref().unwrap_or("");
            writeln!(msg, "first failure for {:02x}: {first}", r.opcode).unwrap();
        }
        panic!("{msg}");
    }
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
fn single_step_tests_nes6502() {
    run_variant("nes6502", "SST_DIR", Config::RP2A03);
}

#[test]
fn single_step_tests_6502() {
    run_variant("6502", "SST_6502_DIR", Config::NMOS);
}
