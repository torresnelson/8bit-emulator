//! [`GameBoy`] behavior on small generated ROMs (no third-party data),
//! plus a smoke run of every downloaded test ROM.

mod common;

use std::fs;

use gb_core::{Error, FRAME_RATE, GameBoy, Model, buttons};

/// A 32 KiB ROM whose entry point jumps to `program` at `$0150`.
fn rom(cart_type: u8, ram_code: u8, cgb_flag: u8, program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    rom[0x100..0x104].copy_from_slice(&[0x00, 0xC3, 0x50, 0x01]);
    rom[0x0143] = cgb_flag;
    rom[0x0147] = cart_type;
    rom[0x0149] = ram_code;
    rom[0x150..0x150 + program.len()].copy_from_slice(program);
    rom
}

fn dmg(program: &[u8]) -> GameBoy {
    GameBoy::new(&rom(0x00, 0, 0x00, program)).expect("valid ROM")
}

/// `JR -2`: spin forever.
const SPIN: [u8; 2] = [0x18, 0xFE];

#[test]
fn post_boot_state_and_constants() {
    let gb = dmg(&SPIN);
    assert_eq!(gb.model(), Model::Dmg);
    assert_eq!((gb.cpu.a, gb.cpu.pc, gb.cpu.sp), (0x01, 0x0100, 0xFFFE));
    let gbc = GameBoy::new(&rom(0x00, 0, 0x80, &SPIN)).unwrap();
    assert_eq!(gbc.model(), Model::Cgb);
    assert_eq!(gbc.cpu.a, 0x11);
    assert_eq!((GameBoy::WIDTH, GameBoy::HEIGHT), (160, 144));
    assert_eq!(gb.framebuffer().len(), 160 * 144);
    assert!((gb.frame_rate() - 59.7275).abs() < 1e-4);
    assert!((FRAME_RATE - 59.7275).abs() < 1e-4);
}

#[test]
fn post_boot_registers_per_model() {
    // Pan Docs "Power Up Sequence": A F B C D E H L. The test ROM's
    // header checksum byte is not 0, so DMG and MGB set H and C.
    let mut rom = rom(0x00, 0, 0x00, &SPIN);
    rom[0x014D] = 0x2A;
    for (model, regs) in [
        (Model::Dmg, [0x01, 0xB0, 0x00, 0x13, 0x00, 0xD8, 0x01, 0x4D]),
        (
            Model::Dmg0,
            [0x01, 0x00, 0xFF, 0x13, 0x00, 0xC1, 0x84, 0x03],
        ),
        (Model::Mgb, [0xFF, 0xB0, 0x00, 0x13, 0x00, 0xD8, 0x01, 0x4D]),
        (Model::Sgb, [0x01, 0x00, 0x00, 0x14, 0x00, 0x00, 0xC0, 0x60]),
        (
            Model::Sgb2,
            [0xFF, 0x00, 0x00, 0x14, 0x00, 0x00, 0xC0, 0x60],
        ),
        // DMG cartridge, compatibility mode (Mooneye `boot_regs-cgb`).
        (Model::Cgb, [0x11, 0x80, 0x00, 0x00, 0x00, 0x08, 0x00, 0x7C]),
        (
            Model::Cgb0,
            [0x11, 0x80, 0x00, 0x00, 0x00, 0x08, 0x00, 0x7C],
        ),
        // DMG cartridge: compatibility mode, B and F from the final
        // `INC B` (Mooneye `boot_regs-A`).
        (Model::Agb, [0x11, 0x00, 0x01, 0x00, 0x00, 0x08, 0x00, 0x7C]),
    ] {
        let mut gb = GameBoy::with_model(&rom, model).unwrap();
        let c = &gb.cpu;
        assert_eq!([c.a, c.f, c.b, c.c, c.d, c.e, c.h, c.l], regs, "{model:?}");
        assert_eq!((c.pc, c.sp), (0x0100, 0xFFFE), "{model:?}");
        assert_eq!(gb.model(), model);
        gb.reset();
        assert_eq!(gb.model(), model, "reset keeps the model");
        assert_eq!(gb.cpu.a, regs[0]);
    }
}

#[test]
fn cgb_compatibility_b_is_the_nintendo_title_sum() {
    // Pan Docs: B = sum of the title bytes for a Nintendo licensee,
    // and HL = `$991A` when that sum is `$43` or `$58`.
    let regs_on = |model, licensee: u8, new: &[u8; 2], title: &[u8]| {
        let mut rom = rom(0x00, 0, 0x00, &SPIN);
        rom[0x014B] = licensee;
        rom[0x0144..0x0146].copy_from_slice(new);
        rom[0x0134..0x0134 + title.len()].copy_from_slice(title);
        let c = GameBoy::with_model(&rom, model).unwrap().cpu;
        (c.b, c.h, c.l)
    };
    let regs = |licensee, new, title| regs_on(Model::Cgb0, licensee, new, title);
    assert_eq!(regs(0x01, b"00", &[0x40, 0x03]), (0x43, 0x99, 0x1A));
    assert_eq!(regs(0x33, b"01", &[0xFF, 0x59]), (0x58, 0x99, 0x1A));
    assert_eq!(regs(0x33, b"01", &[0x10]), (0x10, 0x00, 0x7C));
    assert_eq!(regs(0x33, b"ZZ", &[0x40, 0x03]), (0x00, 0x00, 0x7C));
    assert_eq!(regs(0x08, b"01", &[0x40, 0x03]), (0x00, 0x00, 0x7C));
    // The AGB adds one (Pan Docs).
    assert_eq!(
        regs_on(Model::Agb, 0x01, b"00", &[0x40, 0x03]),
        (0x44, 0x99, 0x1A)
    );
}

#[test]
fn agb_post_boot_registers_in_cgb_mode() {
    // Pan Docs "Power Up Sequence", AGB (CGB mode): the CGB values with
    // B = 1 and the flags of `INC B` (all clear).
    let gb = GameBoy::with_model(&rom(0x00, 0, 0x80, &SPIN), Model::Agb).unwrap();
    assert!(gb.bus.cgb_mode());
    let c = &gb.cpu;
    assert_eq!(
        [c.a, c.f, c.b, c.c, c.d, c.e, c.h, c.l],
        [0x11, 0x00, 0x01, 0x00, 0xFF, 0x56, 0x00, 0x0D]
    );
}

#[test]
fn audio_comes_out_at_the_sample_rate() {
    let mut gb = dmg(&SPIN);
    gb.set_audio_sample_rate(48_000.0);
    gb.run_frame().unwrap();
    let mut out = Vec::new();
    gb.take_audio(&mut out);
    out.clear();
    gb.run_frame().unwrap();
    gb.take_audio(&mut out);
    // 48000 / 59.7275 = 803.6 samples per frame.
    assert!((802..=805).contains(&out.len()), "{}", out.len());
    let mut stereo = Vec::new();
    gb.run_frame().unwrap();
    gb.take_stereo_audio(&mut stereo);
    assert!((1604..=1610).contains(&stereo.len()), "{}", stereo.len());
}

#[test]
fn post_boot_sound_registers() {
    let gb = dmg(&SPIN);
    assert_eq!(gb.bus.peek(0xFF24), 0x77);
    assert_eq!(gb.bus.peek(0xFF25), 0xF3);
    assert_eq!(gb.bus.peek(0xFF26), 0xF1, "the chime left channel 1 on");
    assert_eq!(gb.bus.peek(0xFF12), 0xF3);
    assert_eq!(gb.bus.peek(0xFF11), 0xBF);
    assert_eq!(gb.bus.peek(0xFF76), 0xFF, "no PCM12 on DMG");
    let gbc = GameBoy::new(&rom(0x00, 0, 0x80, &SPIN)).unwrap();
    assert_eq!(gbc.bus.peek(0xFF76), 0x00, "PCM12 on CGB");
    assert_eq!(gbc.bus.peek(0xFF26), 0xF1, "the CGB chime too");
    // Channel 1 is on but silent: the same audio as an SGB, where the
    // boot ROM leaves it off.
    let audio = |model| {
        let mut gb = GameBoy::with_model(&rom(0x00, 0, 0x00, &SPIN), model).unwrap();
        gb.set_audio_sample_rate(48_000.0);
        while gb.bus.mcycles() < 30 * 17556 {
            gb.step().unwrap();
        }
        let mut out = Vec::new();
        gb.take_audio(&mut out);
        out
    };
    assert_eq!(audio(Model::Dmg), audio(Model::Sgb));
    // On a CGB channel 1 is on as well, and its digital output (PCM12
    // bits 0-3) stays 0.
    let mut gb = GameBoy::with_model(&rom(0x00, 0, 0x00, &SPIN), Model::Cgb).unwrap();
    assert_eq!(gb.bus.peek(0xFF26), 0xF1);
    while gb.bus.mcycles() < 30 * 17556 {
        gb.step().unwrap();
        assert_eq!(gb.bus.peek(0xFF76) & 0x0F, 0);
    }
    assert_eq!(gb.bus.peek(0xFF26), 0xF1);
}

/// The frame sequencer runs off DIV: a length-2 square note stops
/// within two length clocks (256 Hz, 16384 T-cycles apart), in both
/// speeds. (Length 1 would depend on the frame sequencer phase: the
/// extra clock on enabling length can zero it and the trigger then
/// reloads 63.)
#[test]
fn div_clocks_the_apu_length_counter() {
    for double in [false, true] {
        // LD A,1; LDH ($4D),A; STOP; JR -2
        let program = if double {
            vec![0x3E, 0x01, 0xE0, 0x4D, 0x10, 0x00, 0x18, 0xFE]
        } else {
            SPIN.to_vec()
        };
        let mut gb = GameBoy::new(&rom(0x00, 0, 0x80, &program)).unwrap();
        gb.run_frame().unwrap();
        assert_eq!(gb.bus.double_speed(), double);
        let bus = &mut gb.bus;
        bus.write(0xFF17, 0xF0);
        bus.write(0xFF16, 0x3E);
        bus.write(0xFF19, 0xC0);
        assert!(bus.apu.channel_active(2));
        let per_mcycle = if double { 2 } else { 4 };
        let mut t = 0;
        while bus.apu.channel_active(2) && t <= 2 * 16384 {
            bus.tick(1);
            t += per_mcycle;
        }
        assert!(!bus.apu.channel_active(2), "double speed {double}");
        assert!(t > 0);
    }
}

#[test]
fn bad_rom_is_an_error() {
    assert!(matches!(
        GameBoy::new(&[0; 0x100]),
        Err(Error::Truncated { .. })
    ));
    assert!(matches!(
        GameBoy::new(&rom(0xEE, 0, 0, &SPIN)),
        Err(Error::UnsupportedCartType { code: 0xEE })
    ));
}

#[test]
fn run_frame_takes_one_frame_with_lcd_on() {
    let mut gb = dmg(&SPIN);
    gb.run_frame().unwrap();
    let first = gb.bus.mcycles();
    gb.run_frame().unwrap();
    // 70224 dots = 17556 M-cycles, give or take one instruction.
    let frame = gb.bus.mcycles() - first;
    assert!((17556..17560).contains(&frame), "{frame}");
}

#[test]
fn run_frame_returns_with_lcd_off() {
    // LD A,0; LDH ($40),A; JR -2
    let mut gb = dmg(&[0x3E, 0x00, 0xE0, 0x40, 0x18, 0xFE]);
    gb.run_frame().unwrap();
    gb.run_frame().unwrap();
    assert!(!gb.bus.ppu.lcd_on());
    let before = gb.bus.mcycles();
    gb.run_frame().unwrap();
    let frame = gb.bus.mcycles() - before;
    assert!((17556..17560).contains(&frame), "{frame}");
}

#[test]
fn illegal_opcode_is_reported_every_time() {
    let mut gb = dmg(&[0x00, 0xD3]);
    let want = Error::Cpu(sm83::Error::IllegalOpcode {
        opcode: 0xD3,
        addr: 0x0151,
    });
    assert_eq!(gb.run_frame(), Err(want));
    assert_eq!(gb.run_frame(), Err(want));
    assert_eq!(gb.cpu.pc, 0x0151);
    assert!(want.to_string().contains("illegal opcode D3 at 0151"));
}

#[test]
fn stop_waits_for_a_button_press() {
    // LD A,$20; LDH ($00),A (select the d-pad); STOP; LD A,$42;
    // LD ($C000),A; JR -2
    let mut gb = dmg(&[
        0x3E, 0x20, 0xE0, 0x00, 0x10, 0x00, 0x3E, 0x42, 0xEA, 0x00, 0xC0, 0x18, 0xFE,
    ]);
    gb.run_frame().unwrap();
    gb.run_frame().unwrap();
    assert!(gb.cpu.stopped);
    assert_eq!(gb.bus.peek(0xC000), 0x00);
    // A button on the unselected line does not wake it.
    gb.set_buttons(buttons::A);
    gb.run_frame().unwrap();
    assert!(gb.cpu.stopped);
    gb.set_buttons(buttons::RIGHT);
    gb.run_frame().unwrap();
    assert!(!gb.cpu.stopped);
    assert_eq!(gb.bus.peek(0xC000), 0x42);
}

#[test]
fn cgb_speed_switch_doubles_cpu_cycles_per_frame() {
    // LD A,1; LDH ($4D),A; STOP; JR -2
    let mut gb = GameBoy::new(&rom(
        0x00,
        0,
        0x80,
        &[0x3E, 0x01, 0xE0, 0x4D, 0x10, 0x00, 0x18, 0xFE],
    ))
    .unwrap();
    gb.run_frame().unwrap();
    gb.run_frame().unwrap();
    assert!(gb.bus.double_speed());
    assert!(!gb.cpu.stopped);
    assert_eq!(gb.bus.peek(0xFF4D) & 0x81, 0x80);
    let before = gb.bus.mcycles();
    gb.run_frame().unwrap();
    let frame = gb.bus.mcycles() - before;
    assert!((35112..35116).contains(&frame), "{frame}");
}

#[test]
fn battery_ram_survives_reset() {
    // MBC1+RAM+BATTERY, 8 KiB. LD A,$0A; LD ($0000),A; LD A,$5A;
    // LD ($A000),A; JR -2
    let image = rom(
        0x03,
        0x02,
        0x00,
        &[
            0x3E, 0x0A, 0xEA, 0x00, 0x00, 0x3E, 0x5A, 0xEA, 0x00, 0xA0, 0x18, 0xFE,
        ],
    );
    let mut gb = GameBoy::new(&image).unwrap();
    gb.run_frame().unwrap();
    assert_eq!(gb.battery_ram().map(|r| r[0]), Some(0x5A));
    gb.reset();
    assert_eq!(gb.cpu.pc, 0x0100);
    assert_eq!(gb.bus.mcycles(), 0);
    assert_eq!(gb.battery_ram().map(|r| r[0]), Some(0x5A));

    let mut save = vec![0; 0x2000];
    save[1] = 0x77;
    gb.load_battery_ram(&save).unwrap();
    assert_eq!(gb.battery_ram().map(|r| r[1]), Some(0x77));
    assert_eq!(
        gb.load_battery_ram(&[0; 3]),
        Err(Error::SaveSize {
            expected: 0x2000,
            actual: 3
        })
    );
    assert_eq!(dmg(&SPIN).battery_ram(), None);
}

/// Every downloaded test ROM runs a second of emulated time without a
/// CPU error.
#[test]
fn smoke_all_test_roms() {
    let mut roms = Vec::new();
    for dir in ["gb-blargg", "cpu_instrs", "mooneye", "acid2", "gb-sound"] {
        roms.extend(common::roms_in(&common::testdata(dir)));
    }
    if roms.is_empty() {
        common::skip("skipping smoke run: no ROMs (run scripts/fetch-gb-testdata.sh)");
        return;
    }
    let mut failures = Vec::new();
    for path in &roms {
        let data = fs::read(path).unwrap();
        let result = GameBoy::new(&data).and_then(|mut gb| {
            for _ in 0..60 {
                gb.run_frame()?;
            }
            Ok(())
        });
        if let Err(e) = result {
            failures.push(format!("{}: {e}", path.display()));
        }
    }
    eprintln!("smoke: {} ROMs, {} errors", roms.len(), failures.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// OAM DMA timing as Mooneye `oam_dma_start` / `oam_dma_timing` /
/// `oam_dma_restart` see it: the bus ticks before the CPU access of each
/// M-cycle, so after the `$FF46` write OAM is still readable in the
/// start-up cycle, reads `$FF` for the 160 transfer cycles, and is free
/// again one cycle later. A restart keeps it blocked.
#[test]
fn oam_dma_blocks_oam_for_the_transfer_cycles() {
    let mut gb = dmg(&SPIN);
    let bus = &mut gb.bus;
    // LCD off, so only the DMA blocks OAM.
    bus.write(0xFF40, 0x00);
    bus.write(0xFE00, 0x12);
    bus.write(0xC000, 0x34);
    bus.write(0xFF46, 0xC0);
    bus.tick(1);
    assert_eq!(bus.read(0xFE00), 0x12, "start-up cycle");
    for cycle in 0..160 {
        bus.tick(1);
        assert_eq!(bus.read(0xFE00), 0xFF, "transfer cycle {cycle}");
    }
    bus.tick(1);
    assert_eq!(bus.read(0xFE00), 0x34, "after the transfer");

    bus.write(0xFF46, 0xC0);
    bus.tick(2);
    bus.write(0xFF46, 0xC0);
    bus.tick(1);
    assert_eq!(bus.read(0xFE00), 0xFF, "restart start-up cycle");
}
