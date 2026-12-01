//! SingleStepTests for the ARM7TDMI, from
//! <https://github.com/SingleStepTests/ARM7TDMI> (generated from
//! NanoBoyAdvance): one binary file per encoding group in `v1/`
//! (`arm_mrs.json.bin`, `thumb_bx.json.bin`, ...), 50,000 cases each.
//! The runner reads the binary format directly (the layout is documented
//! by the suite's `transcode_json.py`), so no JSON step or parser is
//! needed.
//!
//! Data (not committed, about 900 MB):
//! `scripts/fetch-arm7tdmi-testdata.sh` downloads it into
//! `testdata/arm7tdmi/v1/` at the workspace root. When the folder is
//! missing the runner prints a skip message and passes
//! (`REQUIRE_TESTDATA=1` turns that into a failure).
//!
//! A case gives the initial and final state (`R0`-`R15` as seen from
//! User mode, the FIQ, SVC, ABT, IRQ and UND banks, `CPSR`, the five
//! `SPSR`s and the two pipeline opcodes) and the list of bus
//! transactions in order. Each case runs one [`Cpu::step`] and checks:
//!
//! - every register of every bank, `CPSR`, the `SPSR`s and the pipeline;
//! - every bus access in order: kind (instruction fetch, data read or
//!   write), size, address (the CPU aligns word and halfword addresses,
//!   the suite records the unaligned ones, so they are compared aligned)
//!   and the written value. Reads return the recorded data.
//!
//! The suite's cycle numbers are documented upstream as not reliable, so
//! the cycle count is not compared.
//!
//! Environment variables:
//!
//! - `SST_ARM7TDMI_DIR`: data folder (default `testdata/arm7tdmi/v1`).
//! - `SST_FILE`: comma-separated file stems to run, for example
//!   `arm_mrs,thumb_bx` (default: all).
//! - `SST_LIMIT`: cases per file (default and `0`: all 50,000). The full
//!   run (2,250,000 cases) takes well under a second on a few cores.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Instant;

use arm7tdmi::{Bus, Cpu, Mode};

const BANKED: [(Mode, &str, usize); 5] = [
    (Mode::Supervisor, "svc", 0),
    (Mode::Abort, "abt", 1),
    (Mode::Irq, "irq", 2),
    (Mode::Undefined, "und", 3),
    (Mode::Fiq, "fiq", 4),
];

/// One state: the 40 words of the binary format.
#[derive(Clone, Copy, PartialEq)]
struct State {
    r: [u32; 16],
    fiq: [u32; 7],
    /// R13, R14 of SVC, ABT, IRQ, UND.
    banks: [[u32; 2]; 4],
    cpsr: u32,
    /// SPSR of FIQ, SVC, ABT, IRQ, UND.
    spsr: [u32; 5],
    pipeline: [u32; 2],
}

#[derive(Clone, Copy, PartialEq)]
struct Transaction {
    /// 0 = instruction fetch, 1 = data read, 2 = write.
    kind: u32,
    size: u32,
    addr: u32,
    data: u32,
}

struct Case {
    initial: State,
    expected: State,
    transactions: Vec<Transaction>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn u32(&mut self) -> Option<u32> {
        let b = self.bytes.get(self.pos..self.pos + 4)?;
        self.pos += 4;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn state(&mut self) -> Option<State> {
        let start = self.pos;
        let size = self.u32()? as usize;
        self.u32()?;
        let mut v = [0u32; 40];
        for w in &mut v {
            *w = self.u32()?;
        }
        self.pos = start + size;
        let mut s = State {
            r: [0; 16],
            fiq: [0; 7],
            banks: [[0; 2]; 4],
            cpsr: v[31],
            spsr: [0; 5],
            pipeline: [v[37], v[38]],
        };
        s.r.copy_from_slice(&v[0..16]);
        s.fiq.copy_from_slice(&v[16..23]);
        for (i, bank) in s.banks.iter_mut().enumerate() {
            *bank = [v[23 + 2 * i], v[24 + 2 * i]];
        }
        s.spsr.copy_from_slice(&v[32..37]);
        Some(s)
    }

    fn case(&mut self) -> Option<Case> {
        let start = self.pos;
        let size = self.u32()? as usize;
        let initial = self.state()?;
        let expected = self.state()?;
        let t_start = self.pos;
        let t_size = self.u32()? as usize;
        self.u32()?;
        let count = self.u32()?;
        let mut transactions = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let kind = self.u32()?;
            let size = self.u32()?;
            let addr = self.u32()?;
            let data = self.u32()?;
            self.u32()?;
            self.u32()?;
            transactions.push(Transaction {
                kind,
                size,
                addr,
                data,
            });
        }
        self.pos = t_start + t_size;
        self.pos = start + size;
        Some(Case {
            initial,
            expected,
            transactions,
        })
    }
}

fn parse(bytes: &[u8]) -> Vec<Case> {
    let mut r = Reader { bytes, pos: 0 };
    assert_eq!(r.u32(), Some(0xD33D_BAE0), "bad magic");
    let count = r.u32().unwrap_or(0);
    (0..count).map_while(|_| r.case()).collect()
}

/// Replays the recorded transactions and logs every access.
struct TestBus<'a> {
    expected: &'a [Transaction],
    log: Vec<Transaction>,
}

impl TestBus<'_> {
    fn access(&mut self, kind: u32, size: u32, addr: u32, data: u32) -> u32 {
        let i = self.log.len();
        self.log.push(Transaction {
            kind,
            size,
            addr,
            data,
        });
        match self.expected.get(i) {
            Some(t) if t.kind == kind && t.size == size && t.addr & !(size - 1) == addr => {
                if kind == 2 { data } else { t.data }
            }
            _ => addr,
        }
    }
}

impl Bus for TestBus<'_> {
    fn read8(&mut self, addr: u32) -> u8 {
        self.access(1, 1, addr, 0) as u8
    }
    fn read16(&mut self, addr: u32) -> u16 {
        self.access(1, 2, addr, 0) as u16
    }
    fn read32(&mut self, addr: u32) -> u32 {
        self.access(1, 4, addr, 0)
    }
    fn write8(&mut self, addr: u32, v: u8) {
        self.access(2, 1, addr, u32::from(v));
    }
    fn write16(&mut self, addr: u32, v: u16) {
        self.access(2, 2, addr, u32::from(v));
    }
    fn write32(&mut self, addr: u32, v: u32) {
        self.access(2, 4, addr, v);
    }
    fn fetch16(&mut self, addr: u32) -> u16 {
        self.access(0, 2, addr, 0) as u16
    }
    fn fetch32(&mut self, addr: u32) -> u32 {
        self.access(0, 4, addr, 0)
    }
}

fn load(cpu: &mut Cpu, s: &State) {
    cpu.set_cpsr(s.cpsr);
    for (n, v) in s.r.iter().enumerate() {
        cpu.set_reg_in_mode(Mode::User, n, *v);
    }
    for n in 8..15 {
        cpu.set_reg_in_mode(Mode::Fiq, n, s.fiq[n - 8]);
    }
    for (mode, _, i) in BANKED.iter().take(4) {
        cpu.set_reg_in_mode(*mode, 13, s.banks[*i][0]);
        cpu.set_reg_in_mode(*mode, 14, s.banks[*i][1]);
    }
    cpu.set_spsr(Mode::Fiq, s.spsr[0]);
    for (mode, _, i) in BANKED.iter().take(4) {
        cpu.set_spsr(*mode, s.spsr[i + 1]);
    }
    cpu.set_pipeline(s.pipeline);
}

fn save(cpu: &Cpu) -> State {
    let mut s = State {
        r: [0; 16],
        fiq: [0; 7],
        banks: [[0; 2]; 4],
        cpsr: cpu.cpsr(),
        spsr: [0; 5],
        pipeline: cpu.pipeline(),
    };
    for (n, v) in s.r.iter_mut().enumerate() {
        *v = cpu.reg_in_mode(Mode::User, n);
    }
    for n in 8..15 {
        s.fiq[n - 8] = cpu.reg_in_mode(Mode::Fiq, n);
    }
    for (mode, _, i) in BANKED.iter().take(4) {
        s.banks[*i] = [cpu.reg_in_mode(*mode, 13), cpu.reg_in_mode(*mode, 14)];
    }
    s.spsr[0] = cpu.spsr(Mode::Fiq).unwrap_or(0);
    for (mode, _, i) in BANKED.iter().take(4) {
        s.spsr[i + 1] = cpu.spsr(*mode).unwrap_or(0);
    }
    s
}

fn describe(s: &State) -> String {
    let mut out = String::new();
    for (i, r) in s.r.iter().enumerate() {
        write!(out, "r{i}={r:08X} ").unwrap();
    }
    write!(out, "\n    fiq r8-r14=").unwrap();
    for r in s.fiq {
        write!(out, "{r:08X} ").unwrap();
    }
    for (_, name, i) in BANKED.iter().take(4) {
        write!(out, "{name}={:08X},{:08X} ", s.banks[*i][0], s.banks[*i][1]).unwrap();
    }
    write!(
        out,
        "\n    cpsr={:08X} spsr fiq,svc,abt,irq,und={:08X?} pipeline={:08X?}",
        s.cpsr, s.spsr, s.pipeline
    )
    .unwrap();
    out
}

fn describe_bus(t: &[Transaction]) -> String {
    t.iter()
        .map(|t| {
            let kind = ["F", "R", "W"].get(t.kind as usize).unwrap_or(&"?");
            if t.kind == 2 {
                format!("{kind}{}:{:08X}={:X}", t.size, t.addr, t.data)
            } else {
                format!("{kind}{}:{:08X}", t.size, t.addr)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn bus_matches(expected: &[Transaction], actual: &[Transaction]) -> bool {
    expected.len() == actual.len()
        && expected.iter().zip(actual).all(|(e, a)| {
            let mask = match e.size {
                1 => 0xFF,
                2 => 0xFFFF,
                _ => u32::MAX,
            };
            e.kind == a.kind
                && e.size == a.size
                && e.addr & !(e.size - 1) == a.addr
                && (e.kind != 2 || e.data & mask == a.data)
        })
}

/// Runs one case and returns a report of every mismatch, if any.
fn run_case(case: &Case) -> Option<String> {
    let mut cpu = Cpu::new();
    load(&mut cpu, &case.initial);
    let mut bus = TestBus {
        expected: &case.transactions,
        log: Vec::with_capacity(8),
    };
    cpu.step(&mut bus);
    let actual = save(&cpu);

    let mut report = String::new();
    if actual != case.expected {
        writeln!(report, "  expected {}", describe(&case.expected)).unwrap();
        writeln!(report, "  actual   {}", describe(&actual)).unwrap();
    }
    if !bus_matches(&case.transactions, &bus.log) {
        writeln!(
            report,
            "  bus expected: {}",
            describe_bus(&case.transactions)
        )
        .unwrap();
        writeln!(report, "  bus actual:   {}", describe_bus(&bus.log)).unwrap();
    }
    (!report.is_empty()).then(|| {
        format!(
            "opcode {:08X}\n  initial  {}\n{report}",
            case.initial.pipeline[0],
            describe(&case.initial)
        )
    })
}

struct FileResult {
    stem: String,
    run: usize,
    failed: usize,
    first_failure: Option<String>,
}

fn run_file(stem: &str, bytes: &[u8], limit: usize) -> FileResult {
    let cases = parse(bytes);
    let mut result = FileResult {
        stem: stem.to_string(),
        run: 0,
        failed: 0,
        first_failure: None,
    };
    for case in cases.iter().take(limit) {
        result.run += 1;
        if let Some(report) = run_case(case) {
            result.failed += 1;
            result.first_failure.get_or_insert(report);
        }
    }
    result
}

fn data_dir() -> PathBuf {
    env::var_os("SST_ARM7TDMI_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/arm7tdmi/v1")
        })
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

/// Reports missing test data: prints `msg` and lets the caller skip, or
/// fails the test when `REQUIRE_TESTDATA=1`.
fn skip(msg: &str) {
    let required = env::var_os("REQUIRE_TESTDATA").is_some_and(|v| v == "1");
    assert!(
        !required,
        "{msg} (REQUIRE_TESTDATA=1, so missing data is a failure)"
    );
    eprintln!("{msg}");
}

#[test]
fn single_step_tests_arm7tdmi() {
    let dir = data_dir();
    let mut jobs: Vec<(String, PathBuf)> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|e| {
                let path = e.ok()?.path();
                let stem = path.file_name()?.to_str()?.strip_suffix(".json.bin")?;
                Some((stem.to_string(), path))
            })
            .collect(),
        Err(_) => Vec::new(),
    };
    if let Ok(filter) = env::var("SST_FILE") {
        let wanted: Vec<&str> = filter.split(',').map(str::trim).collect();
        jobs.retain(|(stem, _)| wanted.contains(&stem.as_str()));
    }
    if jobs.is_empty() {
        skip(&format!(
            "skipping SingleStepTests arm7tdmi: no files in {} \
             (run scripts/fetch-arm7tdmi-testdata.sh, or set SST_ARM7TDMI_DIR)",
            dir.display()
        ));
        return;
    }
    jobs.sort();
    let limit = limit();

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

    for r in &results {
        eprintln!("  {:<36} {:>6}/{:<6}", r.stem, r.run - r.failed, r.run);
    }
    let total: usize = results.iter().map(|r| r.run).sum();
    let failed: Vec<&FileResult> = results.iter().filter(|r| r.failed > 0).collect();
    let failed_cases: usize = failed.iter().map(|r| r.failed).sum();
    eprintln!(
        "SingleStepTests arm7tdmi: {} files, {}/{total} cases passed in {:.2?}",
        results.len(),
        total - failed_cases,
        started.elapsed(),
    );
    if !failed.is_empty() {
        let mut msg = format!(
            "arm7tdmi: {failed_cases} cases failed in {} files:\n",
            failed.len()
        );
        for r in &failed {
            let first = r.first_failure.as_deref().unwrap_or("");
            writeln!(msg, "first failure for {}: {first}", r.stem).unwrap();
        }
        panic!("{msg}");
    }
}
