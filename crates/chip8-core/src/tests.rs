use super::*;

/// Builds a machine with `quirks` and the given program loaded at 0x200.
fn machine_with(quirks: Quirks, program: &[u16]) -> Chip8 {
    let mut rom = [0u8; MAX_ROM_SIZE];
    for (idx, word) in program.iter().enumerate() {
        rom[idx * 2..idx * 2 + 2].copy_from_slice(&word.to_be_bytes());
    }
    let mut c = Chip8::with_quirks(quirks);
    c.load_rom(&rom[..program.len() * 2]).unwrap();
    c
}

fn machine(program: &[u16]) -> Chip8 {
    machine_with(Quirks::default(), program)
}

fn run(c: &mut Chip8, steps: usize) {
    for _ in 0..steps {
        c.step().unwrap();
    }
}

/// Sets VX and VY, then runs a single 8XYN opcode.
fn alu(quirks: Quirks, opcode: u16, vx: u8, vy: u8) -> Chip8 {
    let mut c = machine_with(quirks, &[opcode]);
    let x = ((opcode >> 8) & 0xF) as usize;
    let y = ((opcode >> 4) & 0xF) as usize;
    c.v[x] = vx;
    c.v[y] = vy;
    run(&mut c, 1);
    c
}

// ---- Initial state and loading ----

#[test]
fn initial_state() {
    let c = Chip8::new();
    assert_eq!(c.pc, 0x200);
    assert_eq!(c.sp, 0);
    assert_eq!(&c.memory[0x050..0x0A0], &FONTSET[..]);
    assert_eq!(c.quirks, Quirks::cosmac_vip());
    assert!(c.display().iter().all(|&p| !p));
}

#[test]
fn load_rom_copies_to_program_start() {
    let mut c = Chip8::new();
    c.load_rom(&[0xAB, 0xCD]).unwrap();
    assert_eq!(c.memory[0x200], 0xAB);
    assert_eq!(c.memory[0x201], 0xCD);
}

#[test]
fn load_rom_accepts_max_size() {
    let mut c = Chip8::new();
    let rom = [0x11u8; MAX_ROM_SIZE];
    assert!(c.load_rom(&rom).is_ok());
    assert_eq!(c.memory[0xFFF], 0x11);
}

#[test]
fn load_rom_rejects_oversized() {
    let mut c = Chip8::new();
    let rom = [0u8; MAX_ROM_SIZE + 1];
    assert_eq!(
        c.load_rom(&rom),
        Err(Error::RomTooLarge {
            size: MAX_ROM_SIZE + 1,
            max: MAX_ROM_SIZE
        })
    );
    assert_eq!(c.memory[0x200], 0);
}

// ---- Errors ----

#[test]
fn unknown_opcodes_return_error_and_keep_pc() {
    for op in [
        0x5121u16, 0x8008, 0x800F, 0x9001, 0xE000, 0xE19F, 0xF000, 0xF0FF,
    ] {
        let mut c = machine(&[op]);
        assert_eq!(
            c.step(),
            Err(Error::UnknownOpcode {
                opcode: op,
                addr: 0x200
            }),
            "opcode {op:04X}"
        );
        assert_eq!(c.pc, 0x200);
    }
}

#[test]
fn return_with_empty_stack_is_error() {
    let mut c = machine(&[0x00EE]);
    assert_eq!(c.step(), Err(Error::StackUnderflow { addr: 0x200 }));
}

#[test]
fn stack_overflow_is_error() {
    // 2200 calls itself forever.
    let mut c = machine(&[0x2200]);
    run(&mut c, STACK_SIZE);
    assert_eq!(c.sp, STACK_SIZE);
    assert_eq!(c.step(), Err(Error::StackOverflow { addr: 0x200 }));
}

#[test]
fn pc_wraps_at_end_of_memory_without_panic() {
    let mut c = Chip8::new();
    c.pc = 0xFFF;
    c.memory[0xFFF] = 0x60; // 60NN with NN read from address 0x000
    c.memory[0x000] = 0x42;
    c.step().unwrap();
    assert_eq!(c.v[0], 0x42);
    assert_eq!(c.pc, 0x001);
}

#[test]
fn error_display() {
    extern crate std;
    use std::string::ToString;
    let e = Error::UnknownOpcode {
        opcode: 0xF0FF,
        addr: 0x204,
    };
    assert_eq!(e.to_string(), "unknown opcode F0FF at 204");
}

// ---- Flow control ----

#[test]
fn op_0nnn_is_ignored() {
    let mut c = machine(&[0x0123]);
    run(&mut c, 1);
    assert_eq!(c.pc, 0x202);
}

#[test]
fn op_00e0_clears_display() {
    let mut c = machine(&[0x00E0]);
    c.display.fill(true);
    run(&mut c, 1);
    assert!(c.display().iter().all(|&p| !p));
}

#[test]
fn op_1nnn_jumps() {
    let mut c = machine(&[0x1ABC]);
    run(&mut c, 1);
    assert_eq!(c.pc, 0xABC);
}

#[test]
fn call_and_return() {
    // 200: call 206; 202: V1 = 2; 204: jump 204; 206: V0 = 1; 208: ret
    let mut c = machine(&[0x2206, 0x6102, 0x1204, 0x6001, 0x00EE]);
    run(&mut c, 1);
    assert_eq!(c.pc, 0x206);
    assert_eq!(c.sp, 1);
    assert_eq!(c.stack[0], 0x202);
    run(&mut c, 2);
    assert_eq!(c.v[0], 1);
    assert_eq!(c.pc, 0x202);
    assert_eq!(c.sp, 0);
    run(&mut c, 1);
    assert_eq!(c.v[1], 2);
}

#[test]
fn skips() {
    // (opcode, vx, vy, should_skip) with X = 1, Y = 2
    let cases = [
        (0x3142u16, 0x42u8, 0u8, true),
        (0x3142, 0x41, 0, false),
        (0x4142, 0x41, 0, true),
        (0x4142, 0x42, 0, false),
        (0x5120, 7, 7, true),
        (0x5120, 7, 8, false),
        (0x9120, 7, 8, true),
        (0x9120, 7, 7, false),
    ];
    for (op, vx, vy, skip) in cases {
        let mut c = machine(&[op]);
        c.v[1] = vx;
        c.v[2] = vy;
        run(&mut c, 1);
        let expected = if skip { 0x204 } else { 0x202 };
        assert_eq!(c.pc, expected, "opcode {op:04X} vx={vx} vy={vy}");
    }
}

#[test]
fn op_bnnn_jumps_with_v0_offset() {
    let mut c = machine(&[0xB300]);
    c.v[0] = 0x10;
    c.v[3] = 0x20;
    run(&mut c, 1);
    assert_eq!(c.pc, 0x310);
}

#[test]
fn op_bxnn_quirk_uses_vx() {
    let quirks = Quirks {
        jump_uses_vx: true,
        ..Quirks::default()
    };
    let mut c = machine_with(quirks, &[0xB300]);
    c.v[0] = 0x10;
    c.v[3] = 0x20;
    run(&mut c, 1);
    assert_eq!(c.pc, 0x320);
}

// ---- Registers and arithmetic ----

#[test]
fn op_6xnn_and_7xnn() {
    let mut c = machine(&[0x6AFF, 0x7A02]);
    c.v[0xF] = 0x55;
    run(&mut c, 2);
    assert_eq!(c.v[0xA], 0x01);
    assert_eq!(c.v[0xF], 0x55, "7XNN must not touch VF");
}

#[test]
fn op_8xy0_copies() {
    let c = alu(Quirks::default(), 0x8120, 1, 9);
    assert_eq!(c.v[1], 9);
}

#[test]
fn logic_ops_with_vf_reset() {
    for (op, expected) in [(0x8121u16, 0b1110), (0x8122, 0b1000), (0x8123, 0b0110)] {
        let mut c = machine(&[op]);
        c.v[1] = 0b1100;
        c.v[2] = 0b1010;
        c.v[0xF] = 1;
        run(&mut c, 1);
        assert_eq!(c.v[1], expected, "opcode {op:04X}");
        assert_eq!(c.v[0xF], 0, "opcode {op:04X} must reset VF");
    }
}

#[test]
fn logic_ops_without_vf_reset() {
    let quirks = Quirks {
        vf_reset: false,
        ..Quirks::default()
    };
    let mut c = machine_with(quirks, &[0x8121]);
    c.v[0xF] = 1;
    run(&mut c, 1);
    assert_eq!(c.v[0xF], 1);
}

#[test]
fn op_8xy4_add_with_carry() {
    let c = alu(Quirks::default(), 0x8124, 0x10, 0x20);
    assert_eq!((c.v[1], c.v[0xF]), (0x30, 0));
    let c = alu(Quirks::default(), 0x8124, 0xFF, 0x02);
    assert_eq!((c.v[1], c.v[0xF]), (0x01, 1));
    let c = alu(Quirks::default(), 0x8124, 0x80, 0x80);
    assert_eq!((c.v[1], c.v[0xF]), (0x00, 1));
}

#[test]
fn op_8xy5_sub_with_borrow() {
    let c = alu(Quirks::default(), 0x8125, 0x30, 0x10);
    assert_eq!((c.v[1], c.v[0xF]), (0x20, 1));
    let c = alu(Quirks::default(), 0x8125, 0x10, 0x10);
    assert_eq!((c.v[1], c.v[0xF]), (0x00, 1), "equal operands: no borrow");
    let c = alu(Quirks::default(), 0x8125, 0x10, 0x30);
    assert_eq!((c.v[1], c.v[0xF]), (0xE0, 0));
}

#[test]
fn op_8xy7_reverse_sub_with_borrow() {
    let c = alu(Quirks::default(), 0x8127, 0x10, 0x30);
    assert_eq!((c.v[1], c.v[0xF]), (0x20, 1));
    let c = alu(Quirks::default(), 0x8127, 0x10, 0x10);
    assert_eq!((c.v[1], c.v[0xF]), (0x00, 1));
    let c = alu(Quirks::default(), 0x8127, 0x30, 0x10);
    assert_eq!((c.v[1], c.v[0xF]), (0xE0, 0));
}

#[test]
fn op_8xy6_8xye_shift_vy_quirk() {
    let c = alu(Quirks::default(), 0x8126, 0x00, 0b0000_0011);
    assert_eq!((c.v[1], c.v[0xF]), (0b0000_0001, 1));
    let c = alu(Quirks::default(), 0x812E, 0x00, 0b1000_0001);
    assert_eq!((c.v[1], c.v[0xF]), (0b0000_0010, 1));
    let c = alu(Quirks::default(), 0x812E, 0xFF, 0b0100_0000);
    assert_eq!((c.v[1], c.v[0xF]), (0b1000_0000, 0));
}

#[test]
fn op_8xy6_8xye_shift_in_place_quirk() {
    let quirks = Quirks {
        shift_uses_vy: false,
        ..Quirks::default()
    };
    let c = alu(quirks, 0x8126, 0b0000_0101, 0xFF);
    assert_eq!((c.v[1], c.v[2], c.v[0xF]), (0b0000_0010, 0xFF, 1));
    let c = alu(quirks, 0x812E, 0b0100_0000, 0xFF);
    assert_eq!((c.v[1], c.v[2], c.v[0xF]), (0b1000_0000, 0xFF, 0));
}

#[test]
fn vf_as_destination_gets_flag_not_result() {
    // X = F: the flag is written after the result, so the flag wins.
    let c = alu(Quirks::default(), 0x8F14, 0xFF, 0x02);
    assert_eq!(c.v[0xF], 1, "8F14 carry");
    let c = alu(Quirks::default(), 0x8F14, 0x01, 0x02);
    assert_eq!(c.v[0xF], 0, "8F14 no carry");
    let c = alu(Quirks::default(), 0x8F15, 0x05, 0x01);
    assert_eq!(c.v[0xF], 1, "8F15 no borrow");
    let c = alu(Quirks::default(), 0x8F17, 0x05, 0x01);
    assert_eq!(c.v[0xF], 0, "8F17 borrow");
    let c = alu(Quirks::default(), 0x8F16, 0, 0b10);
    assert_eq!(c.v[0xF], 0, "8F16 shifted-out bit");
    let c = alu(Quirks::default(), 0x8F1E, 0, 0x80);
    assert_eq!(c.v[0xF], 1, "8F1E shifted-out bit");
}

// ---- Index register and memory ----

#[test]
fn op_annn_and_fx1e() {
    let mut c = machine(&[0xA123, 0xF51E]);
    c.v[5] = 0x10;
    c.v[0xF] = 0x77;
    run(&mut c, 2);
    assert_eq!(c.i, 0x133);
    assert_eq!(c.v[0xF], 0x77, "FX1E must not touch VF");
}

#[test]
fn op_fx29_font_address() {
    let mut c = machine(&[0xF029]);
    c.v[0] = 0x3A; // only the low nibble is used
    run(&mut c, 1);
    assert_eq!(c.i, FONT_START + 0xA * 5);
}

#[test]
fn op_fx33_bcd() {
    for (value, digits) in [
        (0u8, [0, 0, 0]),
        (7, [0, 0, 7]),
        (42, [0, 4, 2]),
        (255, [2, 5, 5]),
    ] {
        let mut c = machine(&[0xA300, 0xF233]);
        c.v[2] = value;
        run(&mut c, 2);
        assert_eq!(&c.memory[0x300..0x303], &digits, "value {value}");
        assert_eq!(c.i, 0x300);
    }
}

#[test]
fn op_fx55_fx65_increment_i_quirk() {
    let mut c = machine(&[0xA300, 0xF255, 0xA300, 0xF365]);
    c.v[..4].copy_from_slice(&[1, 2, 3, 4]);
    run(&mut c, 2);
    assert_eq!(&c.memory[0x300..0x304], &[1, 2, 3, 0]);
    assert_eq!(c.i, 0x303);

    c.memory[0x303] = 9;
    c.v = [0; 16];
    run(&mut c, 2);
    assert_eq!(&c.v[..5], &[1, 2, 3, 9, 0]);
    assert_eq!(c.i, 0x304);
}

#[test]
fn op_fx55_fx65_without_increment_quirk() {
    let quirks = Quirks {
        memory_increment_i: false,
        ..Quirks::default()
    };
    let mut c = machine_with(quirks, &[0xA300, 0xF155, 0xF165]);
    run(&mut c, 2);
    assert_eq!(c.i, 0x300);
    run(&mut c, 1);
    assert_eq!(c.i, 0x300);
}

// ---- Random ----

#[test]
fn op_cxnn_is_masked_and_deterministic() {
    let program = [0xC10F, 0xC2FF, 0xC300];
    let mut a = machine(&program);
    let mut b = machine(&program);
    a.seed_rng(1234);
    b.seed_rng(1234);
    run(&mut a, 3);
    run(&mut b, 3);
    assert_eq!(a.v, b.v);
    assert_eq!(a.v[1] & 0xF0, 0);
    assert_eq!(a.v[3], 0);
}

#[test]
fn xorshift_zero_seed_does_not_stick() {
    let mut rng = XorShift32::new(0);
    assert_ne!(rng.next_u32(), 0);
    let first = rng.next_u32();
    assert_ne!(first, rng.next_u32());
}

// ---- Display ----

fn no_wait() -> Quirks {
    Quirks {
        display_wait: false,
        ..Quirks::default()
    }
}

#[test]
fn draw_font_glyph() {
    // V0 = 0 (glyph), V1 = 2 (x), V2 = 3 (y)
    let mut c = machine_with(no_wait(), &[0x6000, 0x6102, 0x6203, 0xF029, 0xD125]);
    run(&mut c, 5);
    // Glyph 0 top row is 0xF0: four lit pixels.
    for x in 2..6 {
        assert!(c.pixel(x, 3));
    }
    assert!(!c.pixel(6, 3));
    // Second row is 0x90.
    assert!(c.pixel(2, 4) && !c.pixel(3, 4) && !c.pixel(4, 4) && c.pixel(5, 4));
    assert_eq!(c.v[0xF], 0);
}

#[test]
fn draw_collision_sets_vf_and_xor_erases() {
    let mut c = machine_with(no_wait(), &[0xF029, 0xD015, 0xD015]);
    run(&mut c, 2);
    assert_eq!(c.v[0xF], 0);
    assert!(c.display().iter().any(|&p| p));
    run(&mut c, 1);
    assert_eq!(c.v[0xF], 1);
    assert!(c.display().iter().all(|&p| !p));
}

#[test]
fn draw_start_position_wraps() {
    let mut c = machine_with(no_wait(), &[0xA300, 0xD011]);
    c.memory[0x300] = 0x80;
    c.v[0] = 64 + 5;
    c.v[1] = 32 + 7;
    run(&mut c, 2);
    assert!(c.pixel(5, 7));
}

#[test]
fn draw_clips_at_edges() {
    let mut c = machine_with(no_wait(), &[0xA300, 0xD012]);
    c.memory[0x300] = 0xFF;
    c.memory[0x301] = 0xFF;
    c.v[0] = 60;
    c.v[1] = 31;
    run(&mut c, 2);
    let lit = c.display().iter().filter(|&&p| p).count();
    assert_eq!(lit, 4, "only x 60..64 on row 31");
    assert!(!c.pixel(0, 31));
    assert!(!c.pixel(60, 0));
}

#[test]
fn draw_wraps_with_quirk_off() {
    let quirks = Quirks {
        clip_sprites: false,
        ..no_wait()
    };
    let mut c = machine_with(quirks, &[0xA300, 0xD012]);
    c.memory[0x300] = 0xFF;
    c.memory[0x301] = 0xFF;
    c.v[0] = 60;
    c.v[1] = 31;
    run(&mut c, 2);
    assert_eq!(c.display().iter().filter(|&&p| p).count(), 16);
    assert!(c.pixel(0, 31) && c.pixel(3, 31));
    assert!(c.pixel(60, 0) && c.pixel(3, 0));
}

#[test]
fn display_wait_blocks_until_timer_tick() {
    let mut c = machine(&[0xD010, 0x6001]);
    run(&mut c, 1);
    assert_eq!(c.pc, 0x202);
    run(&mut c, 3);
    assert_eq!(c.v[0], 0, "stalled until vblank");
    assert_eq!(c.pc, 0x202);
    c.tick_timers();
    run(&mut c, 1);
    assert_eq!(c.v[0], 1);
}

// ---- Timers ----

#[test]
fn timers_set_read_and_tick() {
    let mut c = machine(&[0x6005, 0xF015, 0xF018, 0xF107]);
    run(&mut c, 3);
    assert_eq!((c.dt, c.st), (5, 5));
    assert!(c.sound_active());
    c.tick_timers();
    c.tick_timers();
    run(&mut c, 1);
    assert_eq!(c.v[1], 3);
    for _ in 0..10 {
        c.tick_timers();
    }
    assert_eq!((c.dt, c.st), (0, 0), "timers stop at zero");
    assert!(!c.sound_active());
}

#[test]
fn step_does_not_touch_timers() {
    let mut c = machine(&[0x1200]);
    c.dt = 10;
    run(&mut c, 100);
    assert_eq!(c.dt, 10);
}

// ---- Keypad ----

#[test]
fn key_skips() {
    let mut c = machine(&[0xE09E]);
    c.v[0] = 0xA;
    c.set_key(0xA, true);
    run(&mut c, 1);
    assert_eq!(c.pc, 0x204);

    let mut c = machine(&[0xE0A1]);
    c.v[0] = 0xA;
    run(&mut c, 1);
    assert_eq!(c.pc, 0x204);
    let mut c = machine(&[0xE0A1]);
    c.v[0] = 0xA;
    c.set_key(0xA, true);
    run(&mut c, 1);
    assert_eq!(c.pc, 0x202);
}

#[test]
fn set_key_ignores_out_of_range() {
    let mut c = Chip8::new();
    c.set_key(0x10, true);
    assert!(c.keys.iter().all(|&k| !k));
}

#[test]
fn fx0a_waits_for_press_and_release() {
    let mut c = machine(&[0xF30A, 0x6101]);
    run(&mut c, 3);
    assert_eq!(c.pc, 0x200, "no key: still waiting");

    c.set_key(0x7, true);
    run(&mut c, 3);
    assert_eq!(c.pc, 0x200, "pressed but not released: still waiting");
    assert_eq!(c.v[3], 0);

    c.set_key(0x7, false);
    run(&mut c, 1);
    assert_eq!(c.v[3], 0x7);
    assert_eq!(c.pc, 0x202);
    run(&mut c, 1);
    assert_eq!(c.v[1], 1);
}

#[test]
fn fx0a_timers_keep_running_while_waiting() {
    let mut c = machine(&[0xF00A]);
    c.dt = 3;
    run(&mut c, 1);
    c.tick_timers();
    run(&mut c, 1);
    assert_eq!(c.dt, 2);
    assert_eq!(c.pc, 0x200);
}

// ---- Quirk presets ----

#[test]
fn quirk_presets() {
    let vip = Quirks::cosmac_vip();
    assert!(vip.vf_reset && vip.memory_increment_i && vip.shift_uses_vy);
    assert!(!vip.jump_uses_vx && vip.clip_sprites && vip.display_wait);
    let schip = Quirks::superchip();
    assert!(!schip.vf_reset && !schip.memory_increment_i && !schip.shift_uses_vy);
    assert!(schip.jump_uses_vx && schip.clip_sprites && !schip.display_wait);
}
