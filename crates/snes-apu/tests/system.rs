//! End-to-end tests of `SnesApu`: the IPL boot handshake, the S-CPU
//! upload protocol, a keyed-on BRR voice and SPC snapshots.
//!
//! Optional: every `testdata/spc/*.spc` file (not committed; use music
//! you are allowed to use) is loaded and rendered for one second.

use snes_apu::dsp::reg;
use snes_apu::{MASTER_CLOCK_NTSC, SnesApu, SpcError, SpcFile, regs};

/// Runs the SPC700 in small slices until port `port` reads `value`.
fn wait_port(sys: &mut SnesApu, port: u8, value: u8) {
    for _ in 0..10_000 {
        if sys.cpu_read_port(port) == value {
            return;
        }
        sys.run(32);
    }
    panic!(
        "timeout waiting for port {port} == {value:#04x} (got {:#04x}, PC {:#06x})",
        sys.cpu_read_port(port),
        sys.cpu().pc
    );
}

/// The IPL transfer protocol from the S-CPU side: wait for `$AA $BB`,
/// send `$CC` with the destination, send each byte with a running
/// counter on port 0, then jump to `entry` with a kick value of
/// counter + 2 (never 0) and port 1 = 0.
fn ipl_upload(sys: &mut SnesApu, dest: u16, data: &[u8], entry: u16) {
    wait_port(sys, 0, 0xAA);
    wait_port(sys, 1, 0xBB);
    let [lo, hi] = dest.to_le_bytes();
    sys.cpu_write_port(1, 0x01);
    sys.cpu_write_port(2, lo);
    sys.cpu_write_port(3, hi);
    sys.cpu_write_port(0, 0xCC);
    wait_port(sys, 0, 0xCC);
    let mut counter = 0u8;
    for (i, &byte) in data.iter().enumerate() {
        counter = i as u8;
        sys.cpu_write_port(1, byte);
        sys.cpu_write_port(0, counter);
        wait_port(sys, 0, counter);
    }
    let mut kick = counter.wrapping_add(2);
    if kick == 0 {
        kick = 1;
    }
    let [lo, hi] = entry.to_le_bytes();
    sys.cpu_write_port(1, 0x00);
    sys.cpu_write_port(2, lo);
    sys.cpu_write_port(3, hi);
    sys.cpu_write_port(0, kick);
    // The IPL echoes the kick and jumps; the program may overwrite the
    // echo at once, so wait for the PC to leave the IPL ROM instead.
    for _ in 0..10_000 {
        if sys.cpu().pc < 0xFFC0 {
            assert_eq!(sys.cpu().pc, entry);
            return;
        }
        sys.step();
    }
    panic!("the IPL did not jump to {entry:#06x}");
}

#[test]
fn ipl_boot_posts_aa_bb() {
    let mut sys = SnesApu::new();
    assert_eq!(sys.cpu().pc, 0xFFC0);
    sys.run(10_000);
    assert_eq!(sys.cpu_read_port(0), 0xAA);
    assert_eq!(sys.cpu_read_port(1), 0xBB);
    // The IPL cleared the zero page and set SP = $EF.
    assert_eq!(sys.cpu().sp, 0xEF);
    assert!(sys.apu().ram()[..0xF0].iter().all(|&b| b == 0));
}

#[test]
fn ipl_upload_runs_program_that_writes_a_port() {
    let mut sys = SnesApu::new();
    // MOV $F5, #$A5; MOV $F4, #$5A; BRA -2
    let program = [0x8F, 0xA5, 0xF5, 0x8F, 0x5A, 0xF4, 0x2F, 0xFE];
    ipl_upload(&mut sys, 0x0200, &program, 0x0200);
    assert_eq!(sys.apu().ram()[0x0200..0x0208], program);
    sys.run(100);
    assert_eq!(sys.cpu_read_port(0), 0x5A);
    assert_eq!(sys.cpu_read_port(1), 0xA5);
    assert!((0x0206..=0x0207).contains(&sys.cpu().pc));
}

/// Directory at `$0200`, a looping square-wave BRR block at `$0210` and
/// a program at `$0230` that sets up voice 0 and keys it on.
fn voice_image() -> Vec<u8> {
    let mut image = vec![0u8; 0x30];
    image[0..4].copy_from_slice(&[0x10, 0x02, 0x10, 0x02]);
    // Range 11, filter 0, loop + end; 8 samples of +7, 8 of -7.
    image[0x10..0x19].copy_from_slice(&[0xB3, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);
    let writes = [
        (reg::DIR, 0x02),
        (reg::FLG, 0x20),
        (reg::MVOLL, 0x7F),
        (reg::MVOLR, 0x7F),
        (reg::EVOLL, 0x00),
        (reg::EVOLR, 0x00),
        (reg::EDL, 0x00),
        (reg::EON, 0x00),
        (reg::NON, 0x00),
        (reg::PMON, 0x00),
        (reg::KOFF, 0x00),
        (0x00, 0x7F), // V0 VOLL
        (0x01, 0x7F), // V0 VOLR
        (0x02, 0x00), // PITCHL
        (0x03, 0x08), // PITCHH: 16 kHz
        (0x04, 0x00), // SRCN
        (0x05, 0x00), // ADSR1: use GAIN
        (0x07, 0x7F), // GAIN: direct, maximum
        (reg::KON, 0x01),
    ];
    for (addr, value) in writes {
        // MOV $F2, #addr; MOV $F3, #value
        image.extend_from_slice(&[0x8F, addr, 0xF2, 0x8F, value, 0xF3]);
    }
    image.extend_from_slice(&[0x2F, 0xFE]); // BRA -2
    image
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

#[test]
fn uploaded_program_keys_on_a_brr_voice() {
    let mut sys = SnesApu::new();
    sys.set_sample_rate(32_000.0);
    sys.apu_mut().set_raw_capture(true);
    ipl_upload(&mut sys, 0x0200, &voice_image(), 0x0230);
    let mut silence = Vec::new();
    sys.take_samples(&mut silence);
    assert_eq!(peak(&silence), 0.0, "silent before the program runs");
    let mut raw = Vec::new();
    sys.apu_mut().take_raw_samples(&mut raw);

    // About 50 ms of audio.
    sys.run(51_200);
    let mut out = Vec::new();
    sys.take_samples(&mut out);
    assert!(out.len() > 2_000, "{} samples", out.len());
    assert!(peak(&out) > 0.05, "peak {}", peak(&out));
    let mut mono = Vec::new();
    sys.run(3_200);
    sys.take_samples_mono(&mut mono);
    assert!(peak(&mono) > 0.05);

    raw.clear();
    sys.apu_mut().take_raw_samples(&mut raw);
    assert!(raw.iter().any(|f| f[0] > 1000) && raw.iter().any(|f| f[0] < -1000));
    assert!(sys.apu().dsp().envelope(0) > 0);
}

#[test]
fn catch_up_converts_master_clocks_exactly() {
    let mut a = SnesApu::new();
    let mut b = SnesApu::new();
    let start = a.cycles();
    // 118125 master clocks are exactly 5632 SPC700 clocks.
    a.catch_up(118_125);
    for _ in 0..118_125 {
        b.catch_up(1);
    }
    for sys in [&a, &b] {
        let ran = sys.cycles() - start;
        assert!((5632..5632 + 16).contains(&ran), "ran {ran}");
    }
    assert_eq!(a.cpu(), b.cpu());
    // One NTSC second is about 1.024 M SPC700 clocks.
    a.catch_up(MASTER_CLOCK_NTSC);
    let ran = a.cycles() - start;
    assert!(
        (1_023_990..1_024_000 + 5632 + 16).contains(&ran),
        "ran {ran}"
    );
}

#[test]
fn reset_reboots_the_ipl() {
    let mut sys = SnesApu::new();
    ipl_upload(&mut sys, 0x0200, &[0x2F, 0xFE], 0x0200);
    sys.reset();
    assert_eq!(sys.cpu().pc, 0xFFC0);
    assert_eq!(sys.cpu_read_port(0), 0);
    sys.run(10_000);
    assert_eq!((sys.cpu_read_port(0), sys.cpu_read_port(1)), (0xAA, 0xBB));
}

// ---- SPC snapshots ----

#[test]
fn spc_round_trip_resumes_the_program() {
    let mut sys = SnesApu::new();
    ipl_upload(&mut sys, 0x0200, &voice_image(), 0x0230);
    sys.run(2_000);
    let bytes = sys.save_spc().to_bytes();
    assert_eq!(bytes.len(), snes_apu::spc::SPC_MIN_SIZE);
    // Keep a copy for trying the `spc_play` example by hand (our own
    // test program, free to use).
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("square.spc");
    std::fs::write(&path, &bytes).unwrap();

    let mut copy = SnesApu::new();
    copy.set_sample_rate(32_000.0);
    copy.load_spc(&bytes).unwrap();
    assert_eq!(copy.cpu().pc, sys.cpu().pc);
    assert_eq!(
        copy.apu().ram()[0x200..0x300],
        sys.apu().ram()[0x200..0x300]
    );
    assert_eq!(copy.apu().dsp().registers(), sys.apu().dsp().registers());
    assert_eq!(copy.apu().ipl_enabled(), sys.apu().ipl_enabled());
    copy.run(32_000);
    let mut out = Vec::new();
    copy.take_samples(&mut out);
    assert!(peak(&out) > 0.05, "peak {}", peak(&out));
}

#[test]
fn spc_from_scratch_restores_io_state() {
    let mut ram = Box::new([0u8; 0x10000]);
    // MOV $F4, $FD (timer 0 counter -> port 0); BRA -2... (loop)
    ram[0x0400..0x0405].copy_from_slice(&[0xFA, 0xFD, 0xF4, 0x2F, 0xFB]);
    ram[usize::from(regs::CONTROL)] = 0x81; // IPL mapped, timer 0 on
    ram[usize::from(regs::T0TARGET)] = 0x02;
    ram[usize::from(regs::T0OUT)] = 0x13;
    ram[usize::from(regs::CPUIO0 + 2)] = 0x42;
    ram[usize::from(regs::DSPADDR)] = reg::FLG;
    let mut dsp = [0u8; 128];
    dsp[usize::from(reg::FLG)] = 0x60;
    dsp[usize::from(reg::ENDX)] = 0x81;
    let spc = SpcFile {
        pc: 0x0400,
        a: 1,
        x: 2,
        y: 3,
        psw: 0x02,
        sp: 0xCF,
        ram,
        dsp,
        extra_ram: [0x55; 64],
    };
    let mut sys = SnesApu::new();
    sys.load_spc(&spc.to_bytes()).unwrap();
    let cpu = sys.cpu();
    assert_eq!(
        (cpu.pc, cpu.a, cpu.x, cpu.y, cpu.psw, cpu.sp),
        (0x400, 1, 2, 3, 0x02, 0xCF)
    );
    let apu = sys.apu();
    assert!(apu.ipl_enabled());
    assert_eq!(apu.ram()[0xFFC0], 0x55, "extra RAM under the IPL ROM");
    assert_eq!(apu.peek(0xFFC0), 0xCD, "IPL ROM visible");
    let t0 = apu.timer(0);
    assert!(t0.enabled && t0.target == 2 && t0.counter == 3);
    assert!(!apu.timer(1).enabled);
    assert_eq!(apu.peek(regs::CPUIO0 + 2), 0x42);
    assert_eq!(apu.peek(regs::DSPDATA), 0x60, "DSPADDR restored");
    assert_eq!(apu.dsp().read(reg::ENDX), 0x81, "ENDX loaded verbatim");

    // The program copies the timer counter (cleared on read) to port 0.
    sys.run(4);
    assert_eq!(sys.cpu_read_port(0), 3);
}

#[test]
fn spc_errors_do_not_panic() {
    let mut sys = SnesApu::new();
    assert_eq!(sys.load_spc(&[]), Err(SpcError::TooShort(0)));
    assert_eq!(sys.load_spc(&[0u8; 100]), Err(SpcError::TooShort(100)));
    let mut bad = SnesApu::new().save_spc().to_bytes();
    bad[0] = b'X';
    assert_eq!(sys.load_spc(&bad), Err(SpcError::BadSignature));
    assert_eq!(sys.cpu().pc, 0xFFC0, "state unchanged on error");
    // Trailing ID666 extended data is ignored.
    let mut long = SnesApu::new().save_spc().to_bytes();
    long.extend_from_slice(b"xid6\0\0\0\0");
    assert!(sys.load_spc(&long).is_ok());
}

#[test]
fn spc_files_in_testdata_render() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../testdata/spc");
    let Ok(entries) = std::fs::read_dir(dir) else {
        eprintln!("skipping SPC render test: no {dir}");
        return;
    };
    let mut count = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "spc") {
            continue;
        }
        let data = std::fs::read(&path).unwrap();
        let mut sys = SnesApu::new();
        sys.set_sample_rate(32_000.0);
        if let Err(e) = sys.load_spc(&data) {
            panic!("{}: {e}", path.display());
        }
        let mut out = Vec::new();
        for _ in 0..32 {
            sys.run(32_000);
            sys.take_samples(&mut out);
        }
        eprintln!("{}: peak {:.3}", path.display(), peak(&out));
        count += 1;
    }
    eprintln!("rendered {count} SPC files");
}
