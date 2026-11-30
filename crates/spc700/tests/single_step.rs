//! Tom Harte's SingleStepTests for the SPC700, from
//! <https://github.com/SingleStepTests/spc700> (`v1/`): one JSON file per
//! opcode (`9e.json`), 1000 cases each. A case gives the initial and
//! final registers and RAM, and one entry per CPU cycle: `read` or
//! `write` with address and value, or `wait` for an internal cycle.
//!
//! Data (not committed, about 80 MB, see README "SPC700 test suite"):
//! extract the repository's `v1/` into `testdata/spc700/v1/` at the
//! workspace root. A missing folder prints a skip message and passes.
//!
//! Each case runs [`Cpu::step`] and checks:
//!
//! - `PC`, `SP`, `A`, `X`, `Y` and `PSW`;
//! - every RAM byte listed in the final state;
//! - the cycle count returned by `step` against the number of cycles;
//! - every bus cycle in order: reads and writes by address, read/write
//!   and value, and `wait` cycles against [`Bus::idle`]. Reads whose value
//!   the suite leaves `null` (dummy reads of bytes outside the listed RAM)
//!   are checked by address only.
//!
//! `SLEEP` (`ef`) and `STOP` (`ff`) never finish: their cases record the
//! first 7 cycles, so the runner keeps stepping the halted CPU until it
//! has run that many.
//!
//! Environment variables:
//!
//! - `SST_SPC700_DIR`: data folder (default `testdata/spc700/v1`).
//! - `SST_OPCODE`: comma-separated hex opcodes to run (default: all).
//! - `SST_LIMIT`: cases per file (default: all 1000).

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use serde::Deserialize;
use spc700::{Bus, Cpu, RunState, mnemonic};

#[derive(Deserialize)]
struct State {
    pc: u16,
    sp: u8,
    a: u8,
    x: u8,
    y: u8,
    psw: u8,
    ram: Vec<(u16, u8)>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    initial: State,
    #[serde(rename = "final")]
    expected: State,
    cycles: Vec<(Option<u16>, Option<u8>, String)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read(u16, u8),
    Write(u16, u8),
    Idle,
}

/// Flat 64K memory that logs every cycle.
struct TestBus {
    mem: Box<[u8; 0x10000]>,
    log: Vec<Access>,
}

impl Bus for TestBus {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.mem[usize::from(addr)];
        self.log.push(Access::Read(addr, value));
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.mem[usize::from(addr)] = value;
        self.log.push(Access::Write(addr, value));
    }

    fn idle(&mut self) {
        self.log.push(Access::Idle);
    }
}

fn data_dir() -> PathBuf {
    env::var_os("SST_SPC700_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/spc700/v1")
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
        Err(_) => usize::MAX,
    }
}

fn describe_state(s: &State) -> String {
    format!(
        "PC:{:04X} SP:{:02X} A:{:02X} X:{:02X} Y:{:02X} PSW:{:02X}",
        s.pc, s.sp, s.a, s.x, s.y, s.psw
    )
}

fn describe_cpu(cpu: &Cpu) -> String {
    format!(
        "PC:{:04X} SP:{:02X} A:{:02X} X:{:02X} Y:{:02X} PSW:{:02X}",
        cpu.pc, cpu.sp, cpu.a, cpu.x, cpu.y, cpu.psw
    )
}

fn describe_expected(cycles: &[(Option<u16>, Option<u8>, String)]) -> String {
    cycles
        .iter()
        .map(|(addr, value, kind)| match (kind.as_str(), addr, value) {
            ("wait", _, _) => "I".to_string(),
            (kind, Some(addr), value) => {
                let k = if kind == "write" { 'W' } else { 'R' };
                let v = value.map_or("??".to_string(), |v| format!("{v:02X}"));
                format!("{k}{addr:04X}={v}")
            }
            (kind, None, _) => format!("{kind}?"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn describe_log(log: &[Access]) -> String {
    log.iter()
        .map(|a| match *a {
            Access::Read(addr, v) => format!("R{addr:04X}={v:02X}"),
            Access::Write(addr, v) => format!("W{addr:04X}={v:02X}"),
            Access::Idle => "I".to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn cycle_matches(expected: &(Option<u16>, Option<u8>, String), actual: Access) -> bool {
    match (expected.0, expected.1, expected.2.as_str(), actual) {
        (_, _, "wait", Access::Idle) => true,
        (Some(e), v, "read", Access::Read(a, av)) => e == a && v.is_none_or(|v| v == av),
        (Some(e), v, "write", Access::Write(a, av)) => e == a && v.is_none_or(|v| v == av),
        _ => false,
    }
}

/// Runs one case and returns a report of every mismatch, if any.
fn run_case(case: &Case, bus: &mut TestBus) -> Option<String> {
    for &(addr, value) in &case.initial.ram {
        bus.mem[usize::from(addr)] = value;
    }
    bus.log.clear();

    let init = &case.initial;
    let mut cpu = Cpu::new();
    cpu.pc = init.pc;
    cpu.sp = init.sp;
    cpu.a = init.a;
    cpu.x = init.x;
    cpu.y = init.y;
    cpu.psw = init.psw;

    let mut cycles = cpu.step(bus) as usize;
    // SLEEP/STOP: keep running the halted loop to the recorded length.
    while cpu.state != RunState::Running && cycles < case.cycles.len() {
        cycles += cpu.step(bus) as usize;
    }

    let exp = &case.expected;
    let mut report = String::new();
    if cycles != case.cycles.len() {
        writeln!(
            report,
            "  cycles: expected {} got {cycles}",
            case.cycles.len()
        )
        .unwrap();
    }
    let regs_match = cpu.pc == exp.pc
        && cpu.sp == exp.sp
        && cpu.a == exp.a
        && cpu.x == exp.x
        && cpu.y == exp.y
        && cpu.psw == exp.psw;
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
    let bus_ok = case.cycles.len() == bus.log.len()
        && case
            .cycles
            .iter()
            .zip(&bus.log)
            .all(|(e, &a)| cycle_matches(e, a));
    if !bus_ok {
        writeln!(
            report,
            "  bus expected: {}",
            describe_expected(&case.cycles)
        )
        .unwrap();
        writeln!(report, "  bus actual:   {}", describe_log(&bus.log)).unwrap();
    }

    // Clear everything this case touched for the next one.
    for &(addr, _) in &case.initial.ram {
        bus.mem[usize::from(addr)] = 0;
    }
    for access in &bus.log {
        if let Access::Write(addr, _) = *access {
            bus.mem[usize::from(addr)] = 0;
        }
    }

    (!report.is_empty()).then(|| {
        format!(
            "case \"{}\"\n  initial:  {}\n{report}",
            case.name,
            describe_state(init)
        )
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
fn single_step_tests_spc700() {
    let dir = data_dir();
    if !dir.is_dir() {
        skip(&format!(
            "skipping SingleStepTests spc700: {} not found \
             (see README \"SPC700 test suite\", or set SST_SPC700_DIR)",
            dir.display()
        ));
        return;
    }
    let limit = limit();
    let opcodes: Vec<u8> = opcode_filter().unwrap_or_else(|| (0..=255).collect());

    let started = Instant::now();
    let mut bus = TestBus {
        mem: Box::new([0; 0x10000]),
        log: Vec::with_capacity(16),
    };
    let mut total = 0;
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    let mut first_failures = String::new();
    for op in opcodes {
        let path = dir.join(format!("{op:02x}.json"));
        let Ok(bytes) = fs::read(&path) else {
            missing.push(op);
            continue;
        };
        let cases: Vec<Case> =
            serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut fails = 0;
        let mut first = None;
        for case in cases.iter().take(limit) {
            total += 1;
            if let Some(report) = run_case(case, &mut bus) {
                fails += 1;
                first.get_or_insert(report);
            }
        }
        if let Some(first) = first {
            failed.push((op, fails));
            writeln!(first_failures, "first failure for {op:02x}: {first}").unwrap();
        }
    }
    let failed_cases: usize = failed.iter().map(|&(_, n)| n).sum();
    eprintln!(
        "SingleStepTests spc700: {}/{total} cases passed in {:.2?}; missing files {missing:02x?}",
        total - failed_cases,
        started.elapsed(),
    );
    if !failed.is_empty() {
        let mut msg = format!("{failed_cases} cases failed in {} opcodes:\n", failed.len());
        for &(op, n) in &failed {
            writeln!(msg, "  {op:02x} {}: {n} failed", mnemonic(op)).unwrap();
        }
        msg.push_str(&first_failures);
        panic!("{msg}");
    }
}
