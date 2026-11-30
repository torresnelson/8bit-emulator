//! Blargg's `cpu_instrs` individual ROMs (from the gb-test-roms
//! collection) on a minimal Game Boy bus: 32 KB ROM, flat RAM, `LY`
//! stuck at 144 (so waits for VBlank end at once), a DIV/TIMA timer
//! with its interrupt (needed by `02-interrupts`) and a serial port
//! that only captures the bytes the ROM sends. Each ROM prints its
//! result over serial and ends with `Passed` or `Failed`.
//!
//! Data (not committed, see README "SM83 CPU"):
//! `scripts/fetch-sm83-testdata.sh cpu_instrs` downloads the ROMs into
//! `testdata/cpu_instrs/`. When the folder is missing the runner prints
//! a skip message and passes. `CPU_INSTRS_DIR` overrides the folder.

use std::env;
use std::fs;
use std::path::PathBuf;

use sm83::{Bus, Cpu, interrupts};

/// Upper bound per ROM; the slowest (`11-op a,(hl)`) needs about 18.4
/// million.
const MAX_MCYCLES: u64 = 50_000_000;

struct GbBus {
    mem: Box<[u8; 0x10000]>,
    /// Internal 16-bit divider; `DIV` is the high byte.
    div: u16,
    serial: Vec<u8>,
}

impl GbBus {
    fn new(rom: &[u8]) -> Self {
        let mut mem = Box::new([0; 0x10000]);
        let len = rom.len().min(0x8000);
        mem[..len].copy_from_slice(&rom[..len]);
        GbBus {
            mem,
            div: 0,
            serial: Vec::new(),
        }
    }
}

impl Bus for GbBus {
    fn read(&mut self, addr: u16) -> u8 {
        match addr {
            0xFF00 => 0xFF,
            0xFF04 => (self.div >> 8) as u8,
            0xFF0F => self.mem[0xFF0F] | 0xE0,
            0xFF44 => 0x90,
            _ => self.mem[usize::from(addr)],
        }
    }

    fn write(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x7FFF => {}
            0xFF02 if value & 0x80 != 0 => {
                // Transfer "completes" at once; nobody listens.
                self.serial.push(self.mem[0xFF01]);
                self.mem[0xFF02] = value & 0x7F;
            }
            0xFF04 => self.div = 0,
            _ => self.mem[usize::from(addr)] = value,
        }
    }

    fn tick(&mut self) {
        let old = self.div;
        self.div = self.div.wrapping_add(4);
        let tac = self.mem[0xFF07];
        if tac & 0x04 != 0 {
            let bit = [9, 3, 5, 7][usize::from(tac & 3)];
            let fell = (old >> bit) & 1 == 1 && (self.div >> bit) & 1 == 0;
            if fell {
                let (tima, overflow) = self.mem[0xFF05].overflowing_add(1);
                if overflow {
                    self.mem[0xFF05] = self.mem[0xFF06];
                    self.mem[0xFF0F] |= interrupts::TIMER;
                } else {
                    self.mem[0xFF05] = tima;
                }
            }
        }
    }

    fn pending_interrupts(&mut self) -> u8 {
        self.mem[0xFFFF] & self.mem[0xFF0F] & interrupts::ALL
    }

    fn acknowledge_interrupt(&mut self, mask: u8) {
        self.mem[0xFF0F] &= !mask;
    }
}

/// Runs one ROM and returns its serial output and the M-cycles run.
fn run_rom(rom: &[u8]) -> Result<(String, u64), String> {
    let mut bus = GbBus::new(rom);
    let mut cpu = Cpu::post_boot_dmg(rom.get(0x14D).copied().unwrap_or(0));
    while cpu.mcycles < MAX_MCYCLES {
        cpu.step(&mut bus).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bus.serial);
        if text.contains("Passed") || text.contains("Failed") {
            break;
        }
    }
    let text = String::from_utf8_lossy(&bus.serial).into_owned();
    Ok((text, cpu.mcycles))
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
fn blargg_cpu_instrs() {
    let dir = env::var_os("CPU_INSTRS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/cpu_instrs")
        });
    let mut roms: Vec<PathBuf> = match fs::read_dir(&dir) {
        Ok(entries) => entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "gb"))
            .collect(),
        Err(_) => Vec::new(),
    };
    if roms.is_empty() {
        skip(&format!(
            "skipping cpu_instrs: no ROMs in {} \
             (run scripts/fetch-sm83-testdata.sh cpu_instrs)",
            dir.display()
        ));
        return;
    }
    roms.sort();

    let mut failures = Vec::new();
    for path in &roms {
        let name = path.file_stem().unwrap().to_string_lossy().into_owned();
        let rom = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        match run_rom(&rom) {
            Ok((out, mcycles)) if out.contains("Passed") => {
                eprintln!("cpu_instrs {name}: Passed after {mcycles} M-cycles");
            }
            Ok((out, _)) => failures.push(format!("{name}: {:?}", out.trim())),
            Err(e) => failures.push(format!("{name}: {e}")),
        }
    }
    assert!(
        failures.is_empty(),
        "cpu_instrs failures:\n{}",
        failures.join("\n")
    );
}
