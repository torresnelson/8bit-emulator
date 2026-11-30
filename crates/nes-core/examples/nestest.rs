//! Runs a ROM in nestest automation mode (CPU only, starting at `$C000`).
//!
//! ```sh
//! cargo run -p nes-core --example nestest -- <rom.nes> [nestest.log]
//! ```
//!
//! Prints the iNES header. Without a log, prints a nestest-style trace of
//! up to 8991 instructions. With a log, compares PC/A/X/Y/P/SP/CYC line by
//! line and prints a summary and the first mismatch. Finally reports the
//! nestest result codes at `$02` (official opcodes) and `$03` (unofficial
//! opcodes); `00` means every test passed.

use std::io::{self, BufWriter, Write};
use std::process::ExitCode;
use std::{env, fs};

use nes_core::mos6502::{Mode, Registers, decode};
use nes_core::{Error, Format, Header, NESTEST_START, Nes, NesBus};

const DEFAULT_STEPS: usize = 8991;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(rom_path) = args.first() else {
        eprintln!("usage: nestest <rom.nes> [nestest.log]");
        return ExitCode::from(2);
    };
    match run(rom_path, args.get(1).map(String::as_str)) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// Returns `Ok(true)` when the run matched the log (if any) and the result
/// codes are zero.
fn run(rom_path: &str, log_path: Option<&str>) -> Result<bool, String> {
    let rom = fs::read(rom_path).map_err(|e| format!("{rom_path}: {e}"))?;
    let header = Header::parse(&rom).map_err(|e| format!("{rom_path}: {e}"))?;
    print_header(rom_path, &header);

    let mut nes = Nes::from_ines(&rom).map_err(|e: Error| format!("{rom_path}: {e}"))?;
    nes.cpu.pc = NESTEST_START;
    nes.cpu.sp = 0xFD;
    nes.cpu.p = 0x24;
    nes.cpu.cycles = 7;

    let ok = match log_path {
        None => match trace(&mut nes) {
            Ok(ok) => ok,
            // Output piped into `head` and closed: stop quietly.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(true),
            Err(e) => return Err(format!("stdout: {e}")),
        },
        Some(path) => {
            let log = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            compare(&mut nes, &log)
        }
    };

    let (official, unofficial) = (nes.bus.peek(0x0002), nes.bus.peek(0x0003));
    println!("result: $02={official:02X} (official) $03={unofficial:02X} (unofficial)");
    if official == 0 && unofficial == 0 {
        println!("nestest reports all tests passed");
    } else {
        println!("nonzero code: see the error list in nestest.txt");
    }
    Ok(ok && official == 0 && unofficial == 0)
}

fn print_header(path: &str, h: &Header) {
    let format = match h.format {
        Format::INes => "iNES",
        Format::Nes2 => "NES 2.0",
    };
    println!("{path}: {format}");
    println!("  mapper:    {} (submapper {})", h.mapper, h.submapper);
    println!("  PRG ROM:   {} KiB", h.prg_rom_size / 1024);
    if h.chr_rom_size == 0 {
        println!("  CHR ROM:   none (CHR RAM)");
    } else {
        println!("  CHR ROM:   {} KiB", h.chr_rom_size / 1024);
    }
    println!("  mirroring: {:?}", h.mirroring);
    println!("  battery:   {}  trainer: {}", h.battery, h.trainer);
}

/// Prints one nestest-style line per instruction.
fn trace(nes: &mut Nes) -> io::Result<bool> {
    let mut out = BufWriter::new(io::stdout().lock());
    for _ in 0..DEFAULT_STEPS {
        writeln!(out, "{}", format_line(&nes.bus, &nes.cpu.registers()))?;
        if let Err(e) = nes.step() {
            writeln!(out, "stopped: {e}")?;
            out.flush()?;
            return Ok(false);
        }
    }
    out.flush()?;
    Ok(true)
}

/// Compares against a nestest log and prints a summary.
fn compare(nes: &mut Nes, log: &str) -> bool {
    let total = log.lines().count();
    for (idx, line) in log.lines().enumerate() {
        let actual = nes.cpu.registers();
        let Some(expected) = parse_line(line) else {
            println!("log line {}: cannot parse: {}", idx + 1, line.trim_end());
            return false;
        };
        if actual != expected {
            println!("mismatch at log line {} of {total}", idx + 1);
            println!("  expected: {}", line.trim_end());
            println!("  actual:   {}", format_line(&nes.bus, &actual));
            println!("{idx} lines matched before the mismatch");
            return false;
        }
        if let Err(e) = nes.step() {
            println!("CPU error after log line {}: {e}", idx + 1);
            return false;
        }
    }
    println!("all {total} log lines matched (PC, A, X, Y, P, SP, CYC)");
    true
}

/// `C000  4C F5 C5  JMP $C5F5   A:00 X:00 Y:00 P:24 SP:FD CYC:7`
fn format_line(bus: &NesBus, r: &Registers) -> String {
    let opcode = bus.peek(r.pc);
    let byte = |n: u16| bus.peek(r.pc.wrapping_add(n));
    let (bytes, text) = match decode(opcode) {
        None => (format!("{opcode:02X}"), "???".to_string()),
        Some(instr) => {
            let len = instr.mode.instruction_len();
            let bytes: Vec<String> = (0..len).map(|n| format!("{:02X}", byte(n))).collect();
            let word = u16::from_le_bytes([byte(1), byte(2)]);
            let operand = match instr.mode {
                Mode::Implied => String::new(),
                Mode::Accumulator => "A".to_string(),
                Mode::Immediate => format!("#${:02X}", byte(1)),
                Mode::ZeroPage => format!("${:02X}", byte(1)),
                Mode::ZeroPageX => format!("${:02X},X", byte(1)),
                Mode::ZeroPageY => format!("${:02X},Y", byte(1)),
                Mode::Absolute => format!("${word:04X}"),
                Mode::AbsoluteX => format!("${word:04X},X"),
                Mode::AbsoluteY => format!("${word:04X},Y"),
                Mode::Indirect => format!("(${word:04X})"),
                Mode::IndirectX => format!("(${:02X},X)", byte(1)),
                Mode::IndirectY => format!("(${:02X}),Y", byte(1)),
                Mode::Relative => {
                    let target =
                        r.pc.wrapping_add(2)
                            .wrapping_add_signed(byte(1) as i8 as i16);
                    format!("${target:04X}")
                }
            };
            let star = if instr.official { ' ' } else { '*' };
            (
                bytes.join(" "),
                format!("{star}{} {operand}", instr.op.mnemonic()),
            )
        }
    };
    format!(
        "{:04X}  {bytes:<8} {text:<14} A:{:02X} X:{:02X} Y:{:02X} P:{:02X} SP:{:02X} CYC:{}",
        r.pc, r.a, r.x, r.y, r.p, r.sp, r.cycles
    )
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
    Some(Registers {
        pc,
        a: hex(" A:")?,
        x: hex(" X:")?,
        y: hex(" Y:")?,
        p: hex(" P:")?,
        sp: hex(" SP:")?,
        cycles: regs[cyc_start..].trim().parse().ok()?,
    })
}
