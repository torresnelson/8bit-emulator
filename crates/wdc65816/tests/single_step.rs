//! Tom Harte's SingleStepTests for the 65816, from
//! <https://github.com/SingleStepTests/65816>: two JSON files per opcode,
//! `v1/<op>.n.json` (native mode) and `v1/<op>.e.json` (emulation mode),
//! 10000 cases each (`MVN`/`MVP`: fewer). A case gives the initial and
//! final registers and RAM (24-bit addresses, flat 16 MB memory) and the
//! list of bus cycles `[address, value, pins]`, where `pins` is
//! `VDA VPA VPB RWB E M X MLB` (letters when active).
//!
//! Data (not committed, about 3.1 GB, see README "65816 test suite"):
//!
//! ```sh
//! git clone --depth 1 https://github.com/SingleStepTests/65816 testdata/65816
//! ```
//!
//! A missing folder prints a skip message and passes.
//!
//! Each case runs [`Cpu::step`] once (`MVN`/`MVP`: until `PC` leaves the
//! instruction, since each step moves one byte) and checks:
//!
//! - every register, including `E`, `DBR`, `PBR` and `D`;
//! - every RAM byte listed in the final state;
//! - the cycle count returned by `step` against the number of cycles;
//! - every bus cycle in order: cycles with `VDA` or `VPA` must be a
//!   [`Bus::read`]/[`Bus::write`] of the same address and value, the
//!   others a [`Bus::idle`] at the same address (their value, and
//!   whether the pins say read or write, is not a memory access and is
//!   not compared). The trailing address-less cycle the suite records
//!   after `WAI` and `STP` (the CPU has halted) is not counted.
//!
//! Environment variables:
//!
//! - `SST65816_DIR`: data folder (default `testdata/65816/v1`).
//! - `SST_OPCODE`: comma-separated hex opcodes, optionally with a mode
//!   (`a9,54.e`; default: all).
//! - `SST_LIMIT`: cases per file (default 1000; `0` runs all).

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use serde::Deserialize;
use serde::de::{DeserializeSeed, IgnoredAny, SeqAccess, Visitor};
use wdc65816::{Bus, Cpu};

const DEFAULT_LIMIT: usize = 1000;

/// Step cap for one `MVN`/`MVP` case (the suite moves at most 1000 bytes).
const MAX_STEPS: usize = 70_000;

#[derive(Deserialize)]
struct State {
    pc: u16,
    s: u16,
    p: u8,
    a: u16,
    x: u16,
    y: u16,
    dbr: u8,
    d: u16,
    pbr: u8,
    e: u8,
    ram: Vec<(u32, u8)>,
}

#[derive(Deserialize)]
struct Case<'a> {
    name: &'a str,
    initial: State,
    #[serde(rename = "final")]
    expected: State,
    #[serde(borrow)]
    cycles: Vec<(Option<u32>, Option<u8>, &'a str)>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Read(u8),
    Write(u8),
    Idle,
}

/// Flat 16 MB memory that logs every cycle.
struct TestBus {
    mem: Vec<u8>,
    log: Vec<(u32, Access)>,
}

impl Bus for TestBus {
    fn read(&mut self, addr: u32) -> u8 {
        let value = self.mem[addr as usize];
        self.log.push((addr, Access::Read(value)));
        value
    }

    fn write(&mut self, addr: u32, value: u8) {
        self.mem[addr as usize] = value;
        self.log.push((addr, Access::Write(value)));
    }

    fn idle(&mut self, addr: u32) {
        self.log.push((addr, Access::Idle));
    }
}

struct FileResult {
    name: String,
    run: usize,
    failed: usize,
    first_failure: Option<String>,
}

fn data_dir() -> PathBuf {
    env::var_os("SST65816_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/65816/v1")
        })
}

/// File stems (`a9.n`) to run.
fn selected_files() -> Vec<String> {
    let all = || (0..=255u8).flat_map(|op| [format!("{op:02x}.n"), format!("{op:02x}.e")]);
    let Ok(raw) = env::var("SST_OPCODE") else {
        return all().collect();
    };
    let mut files = Vec::new();
    for item in raw.split(',').map(|s| s.trim().to_ascii_lowercase()) {
        let item = item.trim_start_matches("0x").trim_start_matches('$');
        let (op, mode) = item.split_once('.').unwrap_or((item, ""));
        if op.is_empty() {
            continue;
        }
        let op = u8::from_str_radix(op, 16).unwrap_or_else(|_| panic!("bad SST_OPCODE: {item}"));
        match mode {
            "" => files.extend([format!("{op:02x}.n"), format!("{op:02x}.e")]),
            "n" | "e" => files.push(format!("{op:02x}.{mode}")),
            _ => panic!("bad SST_OPCODE mode: {item}"),
        }
    }
    files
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
        "PC:{:02X}:{:04X} S:{:04X} P:{:02X} A:{:04X} X:{:04X} Y:{:04X} DBR:{:02X} D:{:04X} E:{}",
        s.pbr, s.pc, s.s, s.p, s.a, s.x, s.y, s.dbr, s.d, s.e
    )
}

fn describe_cpu(c: &Cpu) -> String {
    format!(
        "PC:{:02X}:{:04X} S:{:04X} P:{:02X} A:{:04X} X:{:04X} Y:{:04X} DBR:{:02X} D:{:04X} E:{}",
        c.pbr,
        c.pc,
        c.s,
        c.p,
        c.a,
        c.x,
        c.y,
        c.dbr,
        c.d,
        u8::from(c.e)
    )
}

fn describe_bus<'a>(accesses: impl Iterator<Item = &'a (u32, Access)>) -> String {
    accesses
        .map(|(addr, access)| match access {
            Access::Read(v) => format!("R{addr:06X}={v:02X}"),
            Access::Write(v) => format!("W{addr:06X}={v:02X}"),
            Access::Idle => format!("I{addr:06X}"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Converts the suite's cycle list to the expected bus calls.
fn expected_bus(case: &Case) -> Vec<(u32, Access)> {
    case.cycles
        .iter()
        .filter_map(|&(addr, value, pins)| {
            let addr = addr?;
            let pins = pins.as_bytes();
            let valid = pins.first() == Some(&b'd') || pins.get(1) == Some(&b'p');
            let access = match (valid, pins.get(3)) {
                (false, _) => Access::Idle,
                (true, Some(b'w')) => Access::Write(value.unwrap_or(0)),
                (true, _) => Access::Read(value.unwrap_or(0)),
            };
            Some((addr, access))
        })
        .collect()
}

/// Runs one case and returns a report of every mismatch, if any.
fn run_case(case: &Case, bus: &mut TestBus) -> Option<String> {
    for &(addr, value) in &case.initial.ram {
        bus.mem[addr as usize] = value;
    }
    bus.log.clear();

    let init = &case.initial;
    let mut cpu = Cpu::new();
    cpu.pc = init.pc;
    cpu.s = init.s;
    cpu.p = init.p;
    cpu.a = init.a;
    cpu.x = init.x;
    cpu.y = init.y;
    cpu.dbr = init.dbr;
    cpu.d = init.d;
    cpu.pbr = init.pbr;
    cpu.e = init.e != 0;
    cpu.normalize();

    let opcode = init
        .ram
        .iter()
        .find(|&&(addr, _)| addr == (u32::from(init.pbr) << 16 | u32::from(init.pc)))
        .map(|&(_, v)| v);
    let block_move = matches!(opcode, Some(0x44 | 0x54));
    let mut cycles = 0;
    let mut steps = 0;
    loop {
        cycles += cpu.step(bus) as usize;
        steps += 1;
        let repeat = block_move && cpu.pc == init.pc && cpu.pbr == init.pbr;
        if !repeat || steps >= MAX_STEPS {
            break;
        }
    }

    let exp = &case.expected;
    let mut report = String::new();
    let expected_bus = expected_bus(case);
    if cycles != expected_bus.len() {
        writeln!(
            report,
            "  cycles: expected {} got {cycles}",
            expected_bus.len()
        )
        .unwrap();
    }
    let regs_match = cpu.pc == exp.pc
        && cpu.s == exp.s
        && cpu.p == exp.p
        && cpu.a == exp.a
        && cpu.x == exp.x
        && cpu.y == exp.y
        && cpu.dbr == exp.dbr
        && cpu.d == exp.d
        && cpu.pbr == exp.pbr
        && u8::from(cpu.e) == exp.e;
    if !regs_match {
        writeln!(report, "  registers: expected {}", describe_state(exp)).unwrap();
        writeln!(report, "             actual   {}", describe_cpu(&cpu)).unwrap();
    }
    for &(addr, value) in &exp.ram {
        let actual = bus.mem[addr as usize];
        if actual != value {
            writeln!(
                report,
                "  ram ${addr:06X}: expected {value:02X} got {actual:02X}"
            )
            .unwrap();
        }
    }
    if expected_bus != bus.log {
        writeln!(
            report,
            "  bus expected: {}",
            describe_bus(expected_bus.iter())
        )
        .unwrap();
        writeln!(report, "  bus actual:   {}", describe_bus(bus.log.iter())).unwrap();
    }

    // Clear everything this case touched for the next one.
    for &(addr, _) in &case.initial.ram {
        bus.mem[addr as usize] = 0;
    }
    for &(addr, _) in &bus.log {
        bus.mem[addr as usize] = 0;
    }

    (!report.is_empty()).then(|| {
        format!(
            "case \"{}\"\n  initial:  {}\n{report}",
            case.name,
            describe_state(init)
        )
    })
}

fn run_file(name: &str, bytes: &[u8], limit: usize) -> FileResult {
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let cases = FirstCases(limit)
        .deserialize(&mut de)
        .unwrap_or_else(|e| panic!("{name}.json: {e}"));
    let mut bus = TestBus {
        mem: vec![0; 1 << 24],
        log: Vec::with_capacity(16),
    };
    let mut result = FileResult {
        name: name.to_string(),
        run: 0,
        failed: 0,
        first_failure: None,
    };
    for case in &cases {
        result.run += 1;
        if let Some(report) = run_case(case, &mut bus) {
            result.failed += 1;
            result.first_failure.get_or_insert(report);
        }
    }
    result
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
fn single_step_tests_65816() {
    let dir = data_dir();
    if !dir.is_dir() {
        skip(&format!(
            "skipping SingleStepTests 65816: {} not found (see README, or set SST65816_DIR)",
            dir.display()
        ));
        return;
    }
    let limit = limit();
    let mut missing = Vec::new();
    let mut jobs = Vec::new();
    for name in selected_files() {
        let path = dir.join(format!("{name}.json"));
        if path.is_file() {
            jobs.push((name, path));
        } else {
            missing.push(name);
        }
    }
    if jobs.is_empty() {
        skip(&format!(
            "skipping SingleStepTests 65816: no files to run in {}",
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
                while let Some((name, path)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let bytes =
                        fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    let result = run_file(name, &bytes, limit);
                    results.lock().unwrap().push(result);
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.name.cmp(&b.name));

    let total: usize = results.iter().map(|r| r.run).sum();
    let failed: Vec<&FileResult> = results.iter().filter(|r| r.failed > 0).collect();
    let failed_cases: usize = failed.iter().map(|r| r.failed).sum();
    let limit_text = if limit == usize::MAX {
        "all".to_string()
    } else {
        limit.to_string()
    };
    eprintln!(
        "SingleStepTests 65816: {} files, {}/{total} cases passed in {:.2?} \
         ({limit_text} per file); missing files {missing:?}",
        results.len(),
        total - failed_cases,
        started.elapsed(),
    );

    if !failed.is_empty() {
        let mut msg = format!("{failed_cases} cases failed in {} files:\n", failed.len());
        for r in &failed {
            writeln!(msg, "  {}: {}/{} failed", r.name, r.failed, r.run).unwrap();
        }
        for r in &failed {
            let first = r.first_failure.as_deref().unwrap_or("");
            writeln!(msg, "first failure for {}: {first}", r.name).unwrap();
        }
        panic!("{msg}");
    }
}
