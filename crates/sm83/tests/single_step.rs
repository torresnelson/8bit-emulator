//! SingleStepTests for the SM83, from
//! <https://github.com/SingleStepTests/sm83>: one JSON file per opcode in
//! `v1/` (`3e.json`, and `cb 11.json` for the `CB` page), 1000 cases each.
//! A case gives the initial and final registers, `IME` and RAM, and one
//! entry per M-cycle (`cycles`): `r-m` (read), `-wm` (write) or `---`
//! (internal cycle, its address and value are not meaningful).
//!
//! Data (not committed, about 160 MB, see README "SM83 CPU"):
//! `scripts/fetch-sm83-testdata.sh` downloads it into `testdata/sm83/v1/`
//! at the workspace root. When the folder is missing the runner prints a
//! skip message and passes.
//!
//! Each case runs one [`Cpu::step`] and checks:
//!
//! - `PC`, `SP`, `A F B C D E H L`, `IME`, and the pending `EI` (`ei` in
//!   the final state);
//! - every RAM byte listed in the final state;
//! - the M-cycle count returned by `step`, the number of [`Bus::tick`]
//!   calls, and per M-cycle whether it reads, writes (address and value)
//!   or is internal.
//!
//! `10` (`STOP`) and `76` (`HALT`) are skipped: the suite models both as a
//! one-byte, three-M-cycle no-op, while this core implements `STOP` as two
//! bytes entering stop mode and `HALT` as a wait for an interrupt (see the
//! unit tests). The eleven unused opcodes have no files.
//!
//! Environment variables:
//!
//! - `SST_SM83_DIR`: data folder (default `testdata/sm83/v1`).
//! - `SST_OPCODE`: comma-separated file stems to run, for example
//!   `3e,cb11` (default: all).
//! - `SST_LIMIT`: cases per file (default and maximum 1000; `0` = all).

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use serde::Deserialize;
use sm83::{Bus, Cpu};

/// `STOP` and `HALT`: modeled differently by the suite (see above).
const SKIPPED: [&str; 2] = ["10", "76"];

#[derive(Deserialize)]
struct State {
    pc: u16,
    sp: u16,
    a: u8,
    b: u8,
    c: u8,
    d: u8,
    e: u8,
    f: u8,
    h: u8,
    l: u8,
    ime: u8,
    #[serde(default)]
    ei: u8,
    ram: Vec<(u16, u8)>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    initial: State,
    #[serde(rename = "final")]
    expected: State,
    cycles: Vec<(u16, u8, String)>,
}

/// One M-cycle as seen by the bus: `None` for an internal cycle, else
/// `(addr, value, is_write)`.
type Access = Option<(u16, u8, bool)>;

/// Flat 64K memory that logs one entry per M-cycle. No interrupts.
struct TestBus {
    mem: Box<[u8; 0x10000]>,
    log: Vec<Access>,
    bad_access: bool,
}

impl TestBus {
    fn record(&mut self, access: (u16, u8, bool)) {
        match self.log.last_mut() {
            Some(slot @ None) => *slot = Some(access),
            // An access without its own tick: always a core bug.
            _ => self.bad_access = true,
        }
    }
}

impl Bus for TestBus {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.mem[usize::from(addr)];
        self.record((addr, value, false));
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.mem[usize::from(addr)] = value;
        self.record((addr, value, true));
    }

    fn tick(&mut self) {
        self.log.push(None);
    }

    fn pending_interrupts(&mut self) -> u8 {
        0
    }

    fn acknowledge_interrupt(&mut self, _mask: u8) {}
}

struct FileResult {
    stem: String,
    run: usize,
    failed: usize,
    first_failure: Option<String>,
}

fn data_dir() -> PathBuf {
    env::var_os("SST_SM83_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/sm83/v1"))
}

/// File stems (`3e`, `cb 11`) selected by `SST_OPCODE`, or every one.
fn stems() -> Vec<String> {
    match env::var("SST_OPCODE") {
        Ok(raw) => raw
            .split(',')
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| match s.strip_prefix("cb") {
                Some(rest) if !rest.is_empty() => format!("cb {}", rest.trim()),
                _ => s,
            })
            .collect(),
        Err(_) => (0..=255u8)
            .flat_map(|op| [format!("{op:02x}"), format!("cb {op:02x}")])
            .collect(),
    }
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
        "PC:{:04X} SP:{:04X} A:{:02X} F:{:02X} B:{:02X} C:{:02X} D:{:02X} E:{:02X} \
         H:{:02X} L:{:02X} IME:{} EI:{}",
        s.pc, s.sp, s.a, s.f, s.b, s.c, s.d, s.e, s.h, s.l, s.ime, s.ei
    )
}

fn describe_cpu(cpu: &Cpu) -> String {
    format!(
        "PC:{:04X} SP:{:04X} A:{:02X} F:{:02X} B:{:02X} C:{:02X} D:{:02X} E:{:02X} \
         H:{:02X} L:{:02X} IME:{} EI:{}",
        cpu.pc,
        cpu.sp,
        cpu.a,
        cpu.f,
        cpu.b,
        cpu.c,
        cpu.d,
        cpu.e,
        cpu.h,
        cpu.l,
        u8::from(cpu.ime),
        u8::from(cpu.ei_pending)
    )
}

fn describe_bus<'a>(accesses: impl Iterator<Item = &'a Access>) -> String {
    accesses
        .map(|a| match a {
            None => "--".to_string(),
            Some((addr, value, write)) => {
                let kind = if *write { 'W' } else { 'R' };
                format!("{kind}{addr:04X}={value:02X}")
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn expected_bus(case: &Case) -> Vec<Access> {
    case.cycles
        .iter()
        .map(|(addr, value, kind)| match kind.as_str() {
            "r-m" => Some((*addr, *value, false)),
            "-wm" => Some((*addr, *value, true)),
            _ => None,
        })
        .collect()
}

/// Runs one case and returns a report of every mismatch, if any.
fn run_case(case: &Case, bus: &mut TestBus) -> Option<String> {
    for &(addr, value) in &case.initial.ram {
        bus.mem[usize::from(addr)] = value;
    }
    bus.log.clear();
    bus.bad_access = false;

    let init = &case.initial;
    let mut cpu = Cpu::new();
    cpu.pc = init.pc;
    cpu.sp = init.sp;
    cpu.a = init.a;
    cpu.f = init.f;
    cpu.b = init.b;
    cpu.c = init.c;
    cpu.d = init.d;
    cpu.e = init.e;
    cpu.h = init.h;
    cpu.l = init.l;
    cpu.ime = init.ime != 0;

    let result = cpu.step(bus);

    let exp = &case.expected;
    let mut report = String::new();
    match result {
        Err(e) => writeln!(report, "  step error: {e}").unwrap(),
        Ok(n) if n as usize != case.cycles.len() || n as usize != bus.log.len() => writeln!(
            report,
            "  M-cycles: expected {} got {n} ({} ticks)",
            case.cycles.len(),
            bus.log.len()
        )
        .unwrap(),
        Ok(_) => {}
    }
    let regs_match = cpu.pc == exp.pc
        && cpu.sp == exp.sp
        && cpu.a == exp.a
        && cpu.f == exp.f
        && cpu.b == exp.b
        && cpu.c == exp.c
        && cpu.d == exp.d
        && cpu.e == exp.e
        && cpu.h == exp.h
        && cpu.l == exp.l
        && cpu.ime == (exp.ime != 0)
        && cpu.ei_pending == (exp.ei != 0);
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
    let expected = expected_bus(case);
    if bus.bad_access || expected != bus.log {
        writeln!(report, "  bus expected: {}", describe_bus(expected.iter())).unwrap();
        writeln!(report, "  bus actual:   {}", describe_bus(bus.log.iter())).unwrap();
    }

    // Clear everything this case touched for the next one.
    for &(addr, _) in &case.initial.ram {
        bus.mem[usize::from(addr)] = 0;
    }
    for (addr, _, _) in bus.log.iter().flatten() {
        bus.mem[usize::from(*addr)] = 0;
    }

    (!report.is_empty()).then(|| {
        format!(
            "case \"{}\"\n  initial:  {}\n{report}",
            case.name,
            describe_state(init)
        )
    })
}

fn run_file(stem: &str, bytes: &[u8], limit: usize) -> FileResult {
    let cases: Vec<Case> =
        serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("{stem}.json: {e}"));
    let mut bus = TestBus {
        mem: Box::new([0; 0x10000]),
        log: Vec::with_capacity(8),
        bad_access: false,
    };
    let mut result = FileResult {
        stem: stem.to_string(),
        run: 0,
        failed: 0,
        first_failure: None,
    };
    for case in cases.iter().take(limit) {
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
fn single_step_tests_sm83() {
    let dir = data_dir();
    if !dir.is_dir() {
        skip(&format!(
            "skipping SingleStepTests sm83: {} not found \
             (run scripts/fetch-sm83-testdata.sh, or set SST_SM83_DIR)",
            dir.display()
        ));
        return;
    }
    let limit = limit();

    let mut skipped = Vec::new();
    let mut jobs = Vec::new();
    for stem in stems() {
        let path = dir.join(format!("{stem}.json"));
        if SKIPPED.contains(&stem.as_str()) {
            skipped.push(stem);
        } else if path.is_file() {
            jobs.push((stem, path));
        }
    }
    if jobs.is_empty() {
        skip(&format!(
            "skipping SingleStepTests sm83: no opcode files to run in {}",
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
                while let Some((stem, path)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let bytes =
                        fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                    let result = run_file(stem, &bytes, limit);
                    results.lock().unwrap().push(result);
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by(|a, b| a.stem.cmp(&b.stem));

    let total: usize = results.iter().map(|r| r.run).sum();
    let failed: Vec<&FileResult> = results.iter().filter(|r| r.failed > 0).collect();
    let failed_cases: usize = failed.iter().map(|r| r.failed).sum();
    eprintln!(
        "SingleStepTests sm83: {} opcode files, {}/{total} cases passed in {:.2?}; \
         skipped {skipped:?}",
        results.len(),
        total - failed_cases,
        started.elapsed(),
    );

    if !failed.is_empty() {
        let mut msg = format!(
            "sm83: {failed_cases} cases failed in {} opcode files:\n",
            failed.len()
        );
        for r in &failed {
            writeln!(msg, "  {}: {}/{} failed", r.stem, r.failed, r.run).unwrap();
        }
        for r in &failed {
            let first = r.first_failure.as_deref().unwrap_or("");
            writeln!(msg, "first failure for {}: {first}", r.stem).unwrap();
        }
        panic!("{msg}");
    }
}
