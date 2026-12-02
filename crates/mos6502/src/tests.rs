use super::*;

/// Flat 64K RAM bus.
struct Ram {
    mem: [u8; 0x10000],
}

impl Ram {
    fn new() -> Self {
        Ram { mem: [0; 0x10000] }
    }

    fn load(&mut self, addr: u16, bytes: &[u8]) {
        let start = usize::from(addr);
        self.mem[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn set16(&mut self, addr: u16, value: u16) {
        self.load(addr, &value.to_le_bytes());
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u16) -> u8 {
        self.mem[usize::from(addr)]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.mem[usize::from(addr)] = value;
    }
}

const ORG: u16 = 0x0200;

/// NMOS CPU with `program` at `ORG`, `PC = ORG`, `SP = $FD`, `P = $24`.
fn setup_with(config: Config, program: &[u8]) -> (Cpu, Ram) {
    let mut bus = Ram::new();
    bus.load(ORG, program);
    let mut cpu = Cpu::with_config(config);
    cpu.pc = ORG;
    cpu.sp = 0xFD;
    (cpu, bus)
}

fn setup(program: &[u8]) -> (Cpu, Ram) {
    setup_with(Config::NMOS, program)
}

/// Runs `n` instructions and returns the cycles of the last one.
fn run(cpu: &mut Cpu, bus: &mut Ram, n: usize) -> u32 {
    let mut last = 0;
    for _ in 0..n {
        last = cpu.step(bus).unwrap();
    }
    last
}

/// Runs a single instruction and returns its cycles.
fn step(cpu: &mut Cpu, bus: &mut Ram) -> u32 {
    run(cpu, bus, 1)
}

// ---- Decoding ----

#[test]
fn decode_covers_all_official_opcodes() {
    let official = (0..=255u8)
        .filter_map(decode)
        .filter(|i| i.official)
        .count();
    assert_eq!(official, 151);
}

#[test]
fn decode_unofficial_set() {
    let unofficial = (0..=255u8)
        .filter_map(decode)
        .filter(|i| !i.official)
        .count();
    // 27 NOPs + 6 LAX + 4 SAX + SBC $EB + 6 RMW combos x 7 modes, plus
    // ANC x2, ALR, ARR, AXS, LAS, XAA, LAX #imm, AHX x2, TAS, SHY, SHX.
    assert_eq!(unofficial, 27 + 6 + 4 + 1 + 42 + 13);
    assert_eq!(decode(0xEB).unwrap().op, Op::Sbc);
    // Everything decodes except the 12 JAMs.
    let jams = [
        0x02, 0x12, 0x22, 0x32, 0x42, 0x52, 0x62, 0x72, 0x92, 0xB2, 0xD2, 0xF2,
    ];
    for opcode in 0..=255u8 {
        assert_eq!(
            decode(opcode).is_none(),
            jams.contains(&opcode),
            "{opcode:02X}"
        );
    }
}

#[test]
fn instruction_lengths() {
    assert_eq!(decode(0xEA).unwrap().mode.instruction_len(), 1);
    assert_eq!(decode(0xA9).unwrap().mode.instruction_len(), 2);
    assert_eq!(decode(0x6C).unwrap().mode.instruction_len(), 3);
    assert_eq!(decode(0x1C).unwrap().mode.instruction_len(), 3);
}

#[test]
fn illegal_opcode_returns_error_without_moving_pc() {
    let (mut cpu, mut bus) = setup(&[0x02]);
    let err = cpu.step(&mut bus).unwrap_err();
    assert_eq!(
        err,
        Error::IllegalOpcode {
            opcode: 0x02,
            addr: ORG
        }
    );
    assert_eq!(cpu.pc, ORG);
    assert_eq!(cpu.cycles, 0);
}

// ---- Reset and power-on ----

#[test]
fn power_on_then_reset() {
    let mut bus = Ram::new();
    bus.set16(RESET_VECTOR, 0xC000);
    let mut cpu = Cpu::new();
    cpu.reset(&mut bus);
    assert_eq!(cpu.pc, 0xC000);
    assert_eq!(cpu.sp, 0xFD);
    assert_eq!(cpu.p, 0x24);
    assert_eq!(cpu.cycles, 7);
}

#[test]
fn registers_snapshot() {
    let (mut cpu, _) = setup(&[]);
    cpu.a = 1;
    cpu.x = 2;
    cpu.y = 3;
    cpu.cycles = 7;
    let r = cpu.registers();
    assert_eq!(
        r,
        Registers {
            pc: ORG,
            a: 1,
            x: 2,
            y: 3,
            p: 0x24,
            sp: 0xFD,
            cycles: 7
        }
    );
}

// ---- Loads and stores, addressing modes ----

#[test]
fn lda_immediate_sets_zero_and_negative() {
    let (mut cpu, mut bus) = setup(&[0xA9, 0x00, 0xA9, 0x80, 0xA9, 0x01]);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert!(cpu.flag(ZERO) && !cpu.flag(NEGATIVE));
    step(&mut cpu, &mut bus);
    assert!(!cpu.flag(ZERO) && cpu.flag(NEGATIVE));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x01);
    assert!(!cpu.flag(ZERO) && !cpu.flag(NEGATIVE));
}

#[test]
fn lda_absolute_x_page_cross_penalty() {
    // LDA $10F0,X with X=$0F (no cross), then X=$10 (cross).
    let (mut cpu, mut bus) = setup(&[0xBD, 0xF0, 0x10, 0xBD, 0xF0, 0x10]);
    bus.mem[0x10FF] = 0x11;
    bus.mem[0x1100] = 0x22;
    cpu.x = 0x0F;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.a, 0x11);
    cpu.x = 0x10;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.a, 0x22);
}

#[test]
fn absolute_y_wraps_at_end_of_memory() {
    let (mut cpu, mut bus) = setup(&[0xB9, 0xFF, 0xFF]);
    bus.mem[0x0001] = 0x5A;
    cpu.y = 2;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.a, 0x5A);
}

#[test]
fn sta_indexed_has_no_page_cross_penalty() {
    let (mut cpu, mut bus) = setup(&[0x9D, 0xF0, 0x10, 0x9D, 0x00, 0x10]);
    cpu.a = 0x77;
    cpu.x = 0x20;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(bus.mem[0x1110], 0x77);
    assert_eq!(bus.mem[0x1020], 0x77);
}

#[test]
fn zero_page_x_wraps() {
    // LDA $FF,X with X=2 reads $0001, not $0101.
    let (mut cpu, mut bus) = setup(&[0xB5, 0xFF]);
    bus.mem[0x0001] = 0x42;
    bus.mem[0x0101] = 0x99;
    cpu.x = 2;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.a, 0x42);
}

#[test]
fn ldx_zero_page_y_wraps() {
    let (mut cpu, mut bus) = setup(&[0xB6, 0x80]);
    bus.mem[0x0010] = 0x33;
    cpu.y = 0x90;
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.x, 0x33);
}

#[test]
fn indirect_x_pointer_wraps_in_zero_page() {
    // LDA ($FE,X) with X=1: pointer at $FF (lo) and $00 (hi).
    let (mut cpu, mut bus) = setup(&[0xA1, 0xFE]);
    bus.mem[0x00FF] = 0x34;
    bus.mem[0x0000] = 0x12;
    bus.mem[0x1234] = 0xAB;
    cpu.x = 1;
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.a, 0xAB);
}

#[test]
fn indirect_y_pointer_wrap_and_page_cross() {
    // LDA ($FF),Y: pointer bytes at $FF and $00.
    let (mut cpu, mut bus) = setup(&[0xB1, 0xFF, 0xB1, 0xFF]);
    bus.mem[0x00FF] = 0xF0;
    bus.mem[0x0000] = 0x12;
    bus.mem[0x12F5] = 0x01;
    bus.mem[0x1305] = 0x02;
    cpu.y = 0x05;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.a, 0x01);
    cpu.y = 0x15;
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.a, 0x02);
}

#[test]
fn stores() {
    let (mut cpu, mut bus) = setup(&[0x85, 0x10, 0x86, 0x11, 0x84, 0x12, 0x96, 0xFF]);
    cpu.a = 1;
    cpu.x = 2;
    cpu.y = 3;
    run(&mut cpu, &mut bus, 4);
    assert_eq!(&bus.mem[0x10..0x13], &[1, 2, 3]);
    // STX $FF,Y with Y=3 wraps to $02.
    assert_eq!(bus.mem[0x02], 2);
}

// ---- Transfers ----

#[test]
fn transfers_and_flags() {
    // TAX, TAY, TXA (after changing X), TSX, TXS.
    let (mut cpu, mut bus) = setup(&[0xAA, 0xA8, 0xBA, 0xA2, 0x00, 0x9A]);
    cpu.a = 0x80;
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.x, cpu.y), (0x80, 0x80));
    assert!(cpu.flag(NEGATIVE));
    step(&mut cpu, &mut bus); // TSX
    assert_eq!(cpu.x, 0xFD);
    run(&mut cpu, &mut bus, 2); // LDX #0; TXS does not touch flags.
    assert_eq!(cpu.sp, 0x00);
    assert!(cpu.flag(ZERO));
}

// ---- ADC / SBC ----

fn adc(config: Config, a: u8, m: u8, carry: bool, decimal: bool) -> Cpu {
    let (mut cpu, mut bus) = setup_with(config, &[0x69, m]);
    cpu.a = a;
    cpu.set_flag(CARRY, carry);
    cpu.set_flag(DECIMAL, decimal);
    step(&mut cpu, &mut bus);
    cpu
}

fn sbc(config: Config, a: u8, m: u8, carry: bool, decimal: bool) -> Cpu {
    let (mut cpu, mut bus) = setup_with(config, &[0xE9, m]);
    cpu.a = a;
    cpu.set_flag(CARRY, carry);
    cpu.set_flag(DECIMAL, decimal);
    step(&mut cpu, &mut bus);
    cpu
}

#[test]
fn adc_binary_flags() {
    let c = adc(Config::NMOS, 0x50, 0x50, false, false);
    assert_eq!(c.a, 0xA0);
    assert!(c.flag(OVERFLOW) && c.flag(NEGATIVE) && !c.flag(CARRY));

    let c = adc(Config::NMOS, 0xFF, 0x01, false, false);
    assert_eq!(c.a, 0x00);
    assert!(c.flag(CARRY) && c.flag(ZERO) && !c.flag(OVERFLOW));

    let c = adc(Config::NMOS, 0x80, 0x80, false, false);
    assert_eq!(c.a, 0x00);
    assert!(c.flag(CARRY) && c.flag(OVERFLOW) && c.flag(ZERO));

    let c = adc(Config::NMOS, 0x01, 0x01, true, false);
    assert_eq!(c.a, 0x03);
    assert!(!c.flag(CARRY) && !c.flag(OVERFLOW));
}

#[test]
fn sbc_binary_flags() {
    let c = sbc(Config::NMOS, 0x50, 0xB0, true, false);
    assert_eq!(c.a, 0xA0);
    assert!(c.flag(OVERFLOW) && c.flag(NEGATIVE) && !c.flag(CARRY));

    let c = sbc(Config::NMOS, 0x05, 0x05, true, false);
    assert_eq!(c.a, 0x00);
    assert!(c.flag(CARRY) && c.flag(ZERO));

    // Borrow in (carry clear) subtracts one more.
    let c = sbc(Config::NMOS, 0x05, 0x05, false, false);
    assert_eq!(c.a, 0xFF);
    assert!(!c.flag(CARRY) && c.flag(NEGATIVE));

    let c = sbc(Config::NMOS, 0x80, 0x01, true, false);
    assert_eq!(c.a, 0x7F);
    assert!(c.flag(OVERFLOW) && c.flag(CARRY));
}

#[test]
fn adc_decimal_mode() {
    let c = adc(Config::NMOS, 0x15, 0x27, false, true);
    assert_eq!(c.a, 0x42);
    assert!(!c.flag(CARRY));

    let c = adc(Config::NMOS, 0x99, 0x01, false, true);
    assert_eq!(c.a, 0x00);
    assert!(c.flag(CARRY));
    // NMOS: Z reflects the binary sum ($9A), not the BCD result.
    assert!(!c.flag(ZERO));

    let c = adc(Config::NMOS, 0x58, 0x46, true, true);
    assert_eq!(c.a, 0x05);
    assert!(c.flag(CARRY));
}

#[test]
fn sbc_decimal_mode() {
    let c = sbc(Config::NMOS, 0x42, 0x15, true, true);
    assert_eq!(c.a, 0x27);
    assert!(c.flag(CARRY));

    let c = sbc(Config::NMOS, 0x00, 0x01, true, true);
    assert_eq!(c.a, 0x99);
    assert!(!c.flag(CARRY));
}

#[test]
fn rp2a03_ignores_decimal_flag() {
    let c = adc(Config::RP2A03, 0x15, 0x27, false, true);
    assert_eq!(c.a, 0x3C);
    assert!(c.flag(DECIMAL));
    let c = sbc(Config::RP2A03, 0x42, 0x15, true, true);
    assert_eq!(c.a, 0x2D);
}

// ---- Logic, compare, BIT ----

#[test]
fn and_ora_eor() {
    let (mut cpu, mut bus) = setup(&[0x29, 0x0F, 0x09, 0x80, 0x49, 0xFF]);
    cpu.a = 0xF3;
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x03);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x83);
    assert!(cpu.flag(NEGATIVE));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x7C);
    assert!(!cpu.flag(NEGATIVE));
}

#[test]
fn compare_flags() {
    // CMP #$10 with A = $10, $20, $05.
    let (mut cpu, mut bus) = setup(&[0xC9, 0x10, 0xC9, 0x10, 0xC9, 0x10]);
    cpu.a = 0x10;
    step(&mut cpu, &mut bus);
    assert!(cpu.flag(ZERO) && cpu.flag(CARRY) && !cpu.flag(NEGATIVE));
    cpu.a = 0x20;
    step(&mut cpu, &mut bus);
    assert!(!cpu.flag(ZERO) && cpu.flag(CARRY) && !cpu.flag(NEGATIVE));
    cpu.a = 0x05;
    step(&mut cpu, &mut bus);
    assert!(!cpu.flag(ZERO) && !cpu.flag(CARRY) && cpu.flag(NEGATIVE));
}

#[test]
fn cpx_cpy() {
    let (mut cpu, mut bus) = setup(&[0xE0, 0x05, 0xC0, 0x06]);
    cpu.x = 0x05;
    cpu.y = 0x05;
    step(&mut cpu, &mut bus);
    assert!(cpu.flag(ZERO) && cpu.flag(CARRY));
    step(&mut cpu, &mut bus);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
}

#[test]
fn bit_copies_bits_6_and_7() {
    let (mut cpu, mut bus) = setup(&[0x24, 0x10, 0x2C, 0x00, 0x30]);
    bus.mem[0x10] = 0xC0;
    bus.mem[0x3000] = 0x01;
    cpu.a = 0x01;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert!(cpu.flag(NEGATIVE) && cpu.flag(OVERFLOW) && cpu.flag(ZERO));
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert!(!cpu.flag(NEGATIVE) && !cpu.flag(OVERFLOW) && !cpu.flag(ZERO));
    assert_eq!(cpu.a, 0x01);
}

// ---- Increments ----

#[test]
fn inc_dec_wrap() {
    let (mut cpu, mut bus) = setup(&[0xE6, 0x10, 0xC6, 0x11, 0xE8, 0x88]);
    bus.mem[0x10] = 0xFF;
    bus.mem[0x11] = 0x00;
    cpu.x = 0xFF;
    cpu.y = 0x00;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(bus.mem[0x10], 0x00);
    assert!(cpu.flag(ZERO));
    step(&mut cpu, &mut bus);
    assert_eq!(bus.mem[0x11], 0xFF);
    assert!(cpu.flag(NEGATIVE));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.x, 0x00);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.y, 0xFF);
}

#[test]
fn rmw_absolute_x_is_seven_cycles() {
    let (mut cpu, mut bus) = setup(&[0xFE, 0x00, 0x30]);
    assert_eq!(step(&mut cpu, &mut bus), 7);
    assert_eq!(bus.mem[0x3000], 1);
}

// ---- Shifts ----

#[test]
fn asl_lsr_accumulator() {
    let (mut cpu, mut bus) = setup(&[0x0A, 0x4A, 0x4A]);
    cpu.a = 0x81;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.a, 0x02);
    assert!(cpu.flag(CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x01);
    assert!(!cpu.flag(CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 0x00);
    assert!(cpu.flag(CARRY) && cpu.flag(ZERO));
}

#[test]
fn rol_ror_through_carry() {
    let (mut cpu, mut bus) = setup(&[0x2A, 0x6A, 0x66, 0x10]);
    cpu.a = 0x80;
    cpu.set_flag(CARRY, false);
    step(&mut cpu, &mut bus); // ROL A: $80 -> $00, C=1
    assert_eq!(cpu.a, 0x00);
    assert!(cpu.flag(CARRY) && cpu.flag(ZERO));
    step(&mut cpu, &mut bus); // ROR A: $00 + C -> $80, C=0
    assert_eq!(cpu.a, 0x80);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
    bus.mem[0x10] = 0x01;
    assert_eq!(step(&mut cpu, &mut bus), 5); // ROR $10
    assert_eq!(bus.mem[0x10], 0x00);
    assert!(cpu.flag(CARRY) && cpu.flag(ZERO));
}

// ---- Branches ----

#[test]
fn branch_not_taken_taken_and_page_cross() {
    // At $0200: BNE +2 (Z set => not taken).
    let (mut cpu, mut bus) = setup(&[0xD0, 0x02]);
    cpu.set_flag(ZERO, true);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.pc, 0x0202);

    // Taken, same page.
    let (mut cpu, mut bus) = setup(&[0xD0, 0x02]);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.pc, 0x0204);

    // Taken backwards across a page: $0202 - 3 = $01FF.
    let (mut cpu, mut bus) = setup(&[0xD0, 0xFD]);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.pc, 0x01FF);
}

#[test]
fn branch_forward_page_cross() {
    let mut bus = Ram::new();
    bus.load(0x02F0, &[0xB0, 0x10]); // BCS +$10 from $02F2 -> $0302
    let mut cpu = Cpu::new();
    cpu.pc = 0x02F0;
    cpu.set_flag(CARRY, true);
    assert_eq!(cpu.step(&mut bus).unwrap(), 4);
    assert_eq!(cpu.pc, 0x0302);
}

#[test]
fn all_branch_conditions() {
    // (opcode, flag, taken when set)
    let cases = [
        (0x90, CARRY, false),
        (0xB0, CARRY, true),
        (0xD0, ZERO, false),
        (0xF0, ZERO, true),
        (0x10, NEGATIVE, false),
        (0x30, NEGATIVE, true),
        (0x50, OVERFLOW, false),
        (0x70, OVERFLOW, true),
    ];
    for (opcode, flag, when_set) in cases {
        for set in [false, true] {
            let (mut cpu, mut bus) = setup(&[opcode, 0x10]);
            cpu.set_flag(flag, set);
            step(&mut cpu, &mut bus);
            let taken = set == when_set;
            let expected = if taken { 0x0212 } else { 0x0202 };
            assert_eq!(cpu.pc, expected, "opcode {opcode:02X} flag set={set}");
        }
    }
}

// ---- Flags ----

#[test]
fn flag_instructions() {
    let (mut cpu, mut bus) = setup(&[0x38, 0xF8, 0x78, 0x18, 0xD8, 0x58, 0xB8]);
    run(&mut cpu, &mut bus, 3);
    assert!(cpu.flag(CARRY) && cpu.flag(DECIMAL) && cpu.flag(INTERRUPT));
    cpu.set_flag(OVERFLOW, true);
    run(&mut cpu, &mut bus, 4);
    assert_eq!(cpu.p, UNUSED);
}

// ---- Stack ----

#[test]
fn php_pushes_break_and_unused() {
    let (mut cpu, mut bus) = setup(&[0x08]);
    cpu.p = UNUSED | CARRY;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(bus.mem[0x01FD], UNUSED | BREAK | CARRY);
    assert_eq!(cpu.sp, 0xFC);
    assert_eq!(cpu.p, UNUSED | CARRY);
}

#[test]
fn plp_ignores_break_and_sets_unused() {
    let (mut cpu, mut bus) = setup(&[0x28]);
    bus.mem[0x01FE] = !UNUSED;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.p, !BREAK);
}

#[test]
fn pha_pla() {
    let (mut cpu, mut bus) = setup(&[0x48, 0xA9, 0x00, 0x68]);
    cpu.a = 0x9C;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.a, 0x9C);
    assert!(cpu.flag(NEGATIVE) && !cpu.flag(ZERO));
    assert_eq!(cpu.sp, 0xFD);
}

#[test]
fn stack_pointer_wraps() {
    let (mut cpu, mut bus) = setup(&[0x48, 0x68]);
    cpu.sp = 0x00;
    cpu.a = 0x55;
    step(&mut cpu, &mut bus);
    assert_eq!(bus.mem[0x0100], 0x55);
    assert_eq!(cpu.sp, 0xFF);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.sp, 0x00);
}

// ---- Jumps and calls ----

#[test]
fn jmp_absolute() {
    let (mut cpu, mut bus) = setup(&[0x4C, 0x34, 0x12]);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.pc, 0x1234);
}

#[test]
fn jmp_indirect_page_wrap_bug() {
    // JMP ($10FF) takes the high byte from $1000, not $1100.
    let (mut cpu, mut bus) = setup(&[0x6C, 0xFF, 0x10]);
    bus.mem[0x10FF] = 0x34;
    bus.mem[0x1000] = 0x12;
    bus.mem[0x1100] = 0x56;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.pc, 0x1234);
}

#[test]
fn jsr_rts() {
    let (mut cpu, mut bus) = setup(&[0x20, 0x00, 0x30]);
    bus.mem[0x3000] = 0x60; // RTS
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.pc, 0x3000);
    // Return address pushed is the last byte of JSR ($0202).
    assert_eq!(bus.mem[0x01FD], 0x02);
    assert_eq!(bus.mem[0x01FC], 0x02);
    assert_eq!(cpu.sp, 0xFB);
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.pc, 0x0203);
    assert_eq!(cpu.sp, 0xFD);
}

// ---- Interrupts ----

#[test]
fn brk_pushes_pc_plus_two_with_break_set() {
    let (mut cpu, mut bus) = setup(&[0x00, 0xEA]);
    bus.set16(IRQ_VECTOR, 0x4000);
    bus.mem[0x4000] = 0x40; // RTI
    cpu.p = UNUSED | CARRY;
    assert_eq!(step(&mut cpu, &mut bus), 7);
    assert_eq!(cpu.pc, 0x4000);
    assert_eq!(bus.mem[0x01FD], 0x02);
    assert_eq!(bus.mem[0x01FC], 0x02);
    assert_eq!(bus.mem[0x01FB], UNUSED | BREAK | CARRY);
    assert!(cpu.flag(INTERRUPT));
    assert!(!cpu.flag(BREAK));
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.pc, 0x0202);
    assert_eq!(cpu.p, UNUSED | CARRY);
}

#[test]
fn nmi_pushes_without_break() {
    let (mut cpu, mut bus) = setup(&[0xEA]);
    bus.set16(NMI_VECTOR, 0x5000);
    cpu.p = UNUSED | INTERRUPT;
    cpu.trigger_nmi();
    assert_eq!(step(&mut cpu, &mut bus), 7);
    assert_eq!(cpu.pc, 0x5000);
    assert_eq!(bus.mem[0x01FD], 0x02);
    assert_eq!(bus.mem[0x01FC], 0x00);
    assert_eq!(bus.mem[0x01FB], UNUSED | INTERRUPT);
    assert_eq!(cpu.cycles, 7);
    // Edge triggered: serviced once.
    bus.mem[0x5000] = 0xEA;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.pc, 0x5001);
}

#[test]
fn interrupt_latches_can_be_read_and_restored() {
    let (mut cpu, mut bus) = setup(&[0xEA, 0xEA]);
    bus.set16(NMI_VECTOR, 0x5000);
    assert!(!cpu.nmi_pending() && !cpu.irq_line());
    cpu.trigger_nmi();
    cpu.set_irq(true);
    assert!(cpu.nmi_pending() && cpu.irq_line());
    // A restored state without the NMI latch runs the next instruction.
    cpu.set_nmi_pending(false);
    cpu.p = UNUSED | INTERRUPT;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.pc, 0x0201);
    cpu.set_nmi_pending(true);
    assert_eq!(step(&mut cpu, &mut bus), 7);
    assert_eq!(cpu.pc, 0x5000);
    assert!(!cpu.nmi_pending());
}

#[test]
fn irq_masked_by_interrupt_flag() {
    let (mut cpu, mut bus) = setup(&[0xEA, 0x58, 0xEA, 0xEA]);
    bus.set16(IRQ_VECTOR, 0x6000);
    cpu.p = UNUSED | INTERRUPT;
    cpu.set_irq(true);
    step(&mut cpu, &mut bus); // NOP, IRQ masked
    assert_eq!(cpu.pc, 0x0201);
    step(&mut cpu, &mut bus); // CLI: I is still set at its poll
    assert!(!cpu.flag(INTERRUPT));
    assert_eq!(step(&mut cpu, &mut bus), 2); // NOP
    assert_eq!(step(&mut cpu, &mut bus), 7); // IRQ taken
    assert_eq!(cpu.pc, 0x6000);
    assert_eq!(bus.mem[0x01FC], 0x03, "returns to the second NOP");
    assert_eq!(bus.mem[0x01FB] & (BREAK | INTERRUPT), 0);
    assert!(cpu.flag(INTERRUPT));
}

#[test]
fn set_irq_between_steps_is_serviced_next() {
    let (mut cpu, mut bus) = setup(&[0xEA, 0xEA]);
    bus.set16(IRQ_VECTOR, 0x6000);
    cpu.p = UNUSED;
    step(&mut cpu, &mut bus);
    cpu.set_irq(true);
    assert!(cpu.interrupt_state().due);
    assert_eq!(step(&mut cpu, &mut bus), 7);
    assert_eq!(cpu.pc, 0x6000);
    cpu.set_irq(false);
    assert!(!cpu.interrupt_state().due);
}

// ---- Interrupt polling (bus-driven lines) ----

/// RAM bus whose IRQ and NMI inputs are asserted from the end of the
/// given access (1-based, counted from the creation of the bus) on; IRQ
/// drops again from the end of access `irq_until`.
struct Wired {
    ram: Ram,
    accesses: u32,
    irq_from: u32,
    irq_until: u32,
    nmi_from: u32,
}

impl Wired {
    fn new(ram: Ram) -> Self {
        Wired {
            ram,
            accesses: 0,
            irq_from: u32::MAX,
            irq_until: u32::MAX,
            nmi_from: u32::MAX,
        }
    }
}

impl Bus for Wired {
    fn read(&mut self, addr: u16) -> u8 {
        self.accesses += 1;
        self.ram.read(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.accesses += 1;
        self.ram.write(addr, value);
    }

    fn interrupt_lines(&mut self) -> Option<InterruptLines> {
        Some(InterruptLines {
            irq: (self.irq_from..self.irq_until).contains(&self.accesses),
            nmi: self.accesses >= self.nmi_from,
        })
    }
}

const IRQ_HANDLER: u16 = 0x6000;
const NMI_HANDLER: u16 = 0x5000;

/// CPU with I clear and `program` at `ORG` on a [`Wired`] bus.
fn wired(program: &[u8]) -> (Cpu, Wired) {
    let (mut cpu, mut ram) = setup(program);
    ram.set16(IRQ_VECTOR, IRQ_HANDLER);
    ram.set16(NMI_VECTOR, NMI_HANDLER);
    ram.mem[usize::from(IRQ_HANDLER)] = 0xEA;
    ram.mem[usize::from(NMI_HANDLER)] = 0xEA;
    cpu.p = UNUSED;
    (cpu, Wired::new(ram))
}

/// Steps until an interrupt handler is entered; returns the address the
/// interrupt returns to, the handler and the pushed status.
fn run_to_handler(cpu: &mut Cpu, bus: &mut Wired) -> (u16, u16, u8) {
    for _ in 0..8 {
        cpu.step(bus).unwrap();
        if cpu.pc == IRQ_HANDLER || cpu.pc == NMI_HANDLER {
            let stack = &bus.ram.mem[0x0100..];
            let sp = usize::from(cpu.sp);
            let ret = u16::from_le_bytes([stack[sp + 2], stack[sp + 3]]);
            return (ret, cpu.pc, stack[sp + 1]);
        }
    }
    panic!("no interrupt taken");
}

#[test]
fn irq_is_polled_on_the_second_to_last_cycle() {
    // LDA $1234 (4 cycles), NOP, NOP.
    let program = [0xAD, 0x34, 0x12, 0xEA, 0xEA];
    // Asserted by the end of cycle 3: taken after the LDA.
    let (mut cpu, mut bus) = wired(&program);
    bus.irq_from = 3;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0203);
    // Asserted on the last cycle: the next instruction runs first.
    let (mut cpu, mut bus) = wired(&program);
    bus.irq_from = 4;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0204);
}

#[test]
fn cli_sei_and_plp_change_the_mask_one_instruction_late() {
    // CLI with IRQ asserted: one more instruction runs.
    let (mut cpu, mut bus) = wired(&[0x58, 0xEA, 0xEA]);
    cpu.p = UNUSED | INTERRUPT;
    bus.irq_from = 0;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0202);
    // SEI with IRQ asserted: the IRQ is still taken, once, and the
    // pushed status has I set.
    let (mut cpu, mut bus) = wired(&[0x78, 0xEA]);
    bus.irq_from = 0;
    let (ret, handler, pushed) = run_to_handler(&mut cpu, &mut bus);
    assert_eq!((ret, handler), (0x0201, IRQ_HANDLER));
    assert_eq!(pushed & (INTERRUPT | BREAK), INTERRUPT);
    // PLP clearing I: one more instruction runs.
    let (mut cpu, mut bus) = wired(&[0x28, 0xEA, 0xEA]);
    cpu.p = UNUSED | INTERRUPT;
    cpu.sp = 0xFC;
    bus.ram.mem[0x01FD] = UNUSED;
    bus.irq_from = 0;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0202);
}

#[test]
fn rti_changes_the_mask_immediately() {
    let (mut cpu, mut bus) = wired(&[0x40]);
    cpu.p = UNUSED | INTERRUPT;
    cpu.sp = 0xFA;
    bus.ram.mem[0x01FB] = UNUSED;
    bus.ram.mem[0x01FC..=0x01FD].copy_from_slice(&0x0300u16.to_le_bytes());
    bus.ram.mem[0x0300] = 0xEA;
    bus.irq_from = 0;
    assert_eq!(cpu.step(&mut bus).unwrap(), 6);
    // The IRQ follows the RTI, before the instruction at $0300.
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0300);
}

#[test]
fn taken_branch_without_page_cross_delays_a_late_irq() {
    // CLC, BCC +1 (taken, same page), NOP, NOP, NOP.
    let program = [0x18, 0x90, 0x01, 0xEA, 0xEA, 0xEA];
    // Asserted on the branch's first cycle: taken after the branch.
    let (mut cpu, mut bus) = wired(&program);
    bus.irq_from = 3;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0204);
    // Asserted on its second cycle, which a 2-cycle instruction would
    // poll: the instruction after the branch runs first.
    let (mut cpu, mut bus) = wired(&program);
    bus.irq_from = 4;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0205);
    // Not taken (BCS): polled on the operand fetch as usual.
    let mut not_taken = program;
    not_taken[1] = 0xB0;
    let (mut cpu, mut bus) = wired(&not_taken);
    bus.irq_from = 3;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0203);
}

#[test]
fn taken_branch_across_a_page_polls_before_the_fixup() {
    // At $02F0: CLC, BCC +$10 -> $0303 (4 cycles), then NOPs.
    let (mut cpu, mut ram) = setup(&[]);
    ram.load(0x02F0, &[0x18, 0x90, 0x10]);
    ram.load(0x0303, &[0xEA, 0xEA]);
    ram.set16(IRQ_VECTOR, IRQ_HANDLER);
    cpu.pc = 0x02F0;
    cpu.p = UNUSED;
    let mut bus = Wired::new(ram);
    // Asserted on the branch's third cycle: taken after the branch.
    bus.irq_from = 5;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0303);
}

#[test]
fn taken_branch_keeps_a_request_seen_by_its_first_poll() {
    // CLC, BCC +1 (same page): an IRQ seen at the end of the branch's
    // first cycle and gone by the end of its second is still taken
    // after the branch (AccuracyCoin "Interrupt flag latency", error E).
    let program = [0x18, 0x90, 0x01, 0xEA, 0xEA, 0xEA];
    let (mut cpu, mut bus) = wired(&program);
    bus.irq_from = 3;
    bus.irq_until = 4;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0204);

    // The same across a page ($02F0: CLC, BCC +$10 -> $0303): the
    // first poll sticks although the fixup poll sees no request.
    let (mut cpu, mut ram) = setup(&[]);
    ram.load(0x02F0, &[0x18, 0x90, 0x10]);
    ram.load(0x0303, &[0xEA, 0xEA]);
    ram.set16(IRQ_VECTOR, IRQ_HANDLER);
    cpu.pc = 0x02F0;
    cpu.p = UNUSED;
    let mut bus = Wired::new(ram);
    bus.irq_from = 3;
    bus.irq_until = 4;
    assert_eq!(run_to_handler(&mut cpu, &mut bus).0, 0x0303);
}

#[test]
fn nmi_is_edge_triggered_and_polled_like_irq() {
    // NMI asserted on LDA's last cycle: after the next instruction.
    let (mut cpu, mut bus) = wired(&[0xAD, 0x34, 0x12, 0xEA, 0xEA]);
    cpu.p = UNUSED | INTERRUPT;
    bus.nmi_from = 4;
    let (ret, handler, _) = run_to_handler(&mut cpu, &mut bus);
    assert_eq!((ret, handler), (0x0204, NMI_HANDLER));
    // The line stays asserted: no second NMI.
    assert_eq!(cpu.step(&mut bus).unwrap(), 2);
    assert_eq!(cpu.pc, NMI_HANDLER + 1);
    assert!(!cpu.nmi_pending() && !cpu.interrupt_state().due);
}

#[test]
fn nmi_during_brk_takes_over_the_vector() {
    // BRK; the NMI edge lands while the return address is pushed.
    let (mut cpu, mut bus) = wired(&[0x00, 0xEA]);
    bus.nmi_from = 4;
    assert_eq!(cpu.step(&mut bus).unwrap(), 7);
    assert_eq!(cpu.pc, NMI_HANDLER);
    assert_eq!(bus.ram.mem[0x01FB], UNUSED | BREAK, "B set on the stack");
    assert!(!cpu.nmi_pending());
    // Landing on the status push: BRK goes to the IRQ vector, and the
    // NMI follows the handler's first instruction (the sequence does not
    // poll).
    let (mut cpu, mut bus) = wired(&[0x00, 0xEA]);
    bus.nmi_from = 5;
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, IRQ_HANDLER);
    assert_eq!(cpu.step(&mut bus).unwrap(), 2);
    assert_eq!(cpu.step(&mut bus).unwrap(), 7);
    assert_eq!(cpu.pc, NMI_HANDLER);
    assert_eq!(bus.ram.mem[0x01F9], (IRQ_HANDLER + 1) as u8);
}

#[test]
fn nmi_during_irq_entry_takes_over_the_vector() {
    // NOP with IRQ asserted, then the NMI edge during the IRQ sequence.
    let (mut cpu, mut bus) = wired(&[0xEA, 0xEA]);
    bus.irq_from = 0;
    cpu.step(&mut bus).unwrap();
    bus.nmi_from = bus.accesses + 3;
    assert_eq!(cpu.step(&mut bus).unwrap(), 7);
    assert_eq!(cpu.pc, NMI_HANDLER);
    assert_eq!(bus.ram.mem[0x01FB] & BREAK, 0);
}

#[test]
fn interrupt_state_round_trips() {
    let (mut cpu, mut bus) = wired(&[0xEA, 0xEA]);
    bus.nmi_from = 1;
    cpu.step(&mut bus).unwrap();
    let state = cpu.interrupt_state();
    assert_eq!(
        state,
        InterruptState {
            nmi_pending: true,
            nmi_line: true,
            irq_line: false,
            due: true,
        }
    );
    let mut copy = Cpu::new();
    copy.set_interrupt_state(state);
    assert_eq!(copy.interrupt_state(), state);
}

#[test]
fn rti_restores_status_without_break() {
    let (mut cpu, mut bus) = setup(&[0x40]);
    cpu.sp = 0xFA;
    bus.mem[0x01FB] = 0xFF;
    bus.mem[0x01FC] = 0x34;
    bus.mem[0x01FD] = 0x12;
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(cpu.pc, 0x1234);
    assert_eq!(cpu.p, !BREAK);
    assert_eq!(cpu.sp, 0xFD);
}

// ---- Unofficial opcodes ----

#[test]
fn lax_loads_a_and_x() {
    let (mut cpu, mut bus) = setup(&[0xA7, 0x10]);
    bus.mem[0x10] = 0x80;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!((cpu.a, cpu.x), (0x80, 0x80));
    assert!(cpu.flag(NEGATIVE));
}

#[test]
fn sax_stores_a_and_x_without_flags() {
    let (mut cpu, mut bus) = setup(&[0x87, 0x10]);
    cpu.a = 0xF0;
    cpu.x = 0x3C;
    let p = cpu.p;
    step(&mut cpu, &mut bus);
    assert_eq!(bus.mem[0x10], 0x30);
    assert_eq!(cpu.p, p);
}

#[test]
fn dcp_decrements_then_compares() {
    let (mut cpu, mut bus) = setup(&[0xC7, 0x10]);
    bus.mem[0x10] = 0x41;
    cpu.a = 0x40;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(bus.mem[0x10], 0x40);
    assert!(cpu.flag(ZERO) && cpu.flag(CARRY));
}

#[test]
fn isb_increments_then_subtracts() {
    let (mut cpu, mut bus) = setup(&[0xE7, 0x10]);
    bus.mem[0x10] = 0x0F;
    cpu.a = 0x20;
    cpu.set_flag(CARRY, true);
    step(&mut cpu, &mut bus);
    assert_eq!(bus.mem[0x10], 0x10);
    assert_eq!(cpu.a, 0x10);
    assert!(cpu.flag(CARRY));
}

#[test]
fn slo_rla_sre_rra() {
    let (mut cpu, mut bus) = setup(&[0x07, 0x10, 0x27, 0x11, 0x47, 0x12, 0x67, 0x13]);
    bus.mem[0x10] = 0x81;
    bus.mem[0x11] = 0x01;
    bus.mem[0x12] = 0x03;
    bus.mem[0x13] = 0x02;
    cpu.a = 0x10;

    step(&mut cpu, &mut bus); // SLO: mem = $02, C=1, A = $10 | $02
    assert_eq!(bus.mem[0x10], 0x02);
    assert_eq!(cpu.a, 0x12);
    assert!(cpu.flag(CARRY));

    step(&mut cpu, &mut bus); // RLA: mem = $03 (C in), C=0, A = $12 & $03
    assert_eq!(bus.mem[0x11], 0x03);
    assert_eq!(cpu.a, 0x02);
    assert!(!cpu.flag(CARRY));

    step(&mut cpu, &mut bus); // SRE: mem = $01, C=1, A = $02 ^ $01
    assert_eq!(bus.mem[0x12], 0x01);
    assert_eq!(cpu.a, 0x03);
    assert!(cpu.flag(CARRY));

    step(&mut cpu, &mut bus); // RRA: mem = $81, C=0, A = $03 + $81 + 0
    assert_eq!(bus.mem[0x13], 0x81);
    assert_eq!(cpu.a, 0x84);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
}

#[test]
fn unofficial_rmw_indirect_y_has_fixed_cycles() {
    let (mut cpu, mut bus) = setup(&[0xD3, 0x10]);
    bus.set16(0x0010, 0x10FF);
    cpu.y = 0x01;
    assert_eq!(step(&mut cpu, &mut bus), 8);
    assert_eq!(bus.mem[0x1100], 0xFF);
}

#[test]
fn unofficial_nops() {
    // NOP (implied), DOP #imm, DOP zp, TOP abs, TOP abs,X (page cross).
    let (mut cpu, mut bus) = setup(&[
        0x1A, 0x80, 0x55, 0x04, 0x10, 0x0C, 0x00, 0x30, 0x1C, 0xF0, 0x30,
    ]);
    cpu.x = 0x20;
    let before = cpu.registers();
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.pc, ORG + 11);
    let after = cpu.registers();
    assert_eq!(
        (after.a, after.x, after.y, after.p),
        (before.a, before.x, before.y, before.p)
    );
}

#[test]
fn sbc_eb_matches_official_sbc() {
    let a = {
        let (mut cpu, mut bus) = setup(&[0xEB, 0x30]);
        cpu.a = 0x50;
        cpu.set_flag(CARRY, true);
        step(&mut cpu, &mut bus);
        cpu.registers()
    };
    let b = sbc(Config::NMOS, 0x50, 0x30, true, false).registers();
    assert_eq!(a, b);
}

#[test]
fn cycle_counter_accumulates() {
    let (mut cpu, mut bus) = setup(&[0xA9, 0x01, 0x85, 0x10, 0xEA]);
    cpu.cycles = 7;
    run(&mut cpu, &mut bus, 3);
    assert_eq!(cpu.cycles, 7 + 2 + 3 + 2);
}

// ---- Bus access order ----
//
// Every cycle is one bus access, in hardware order, including dummy reads
// (64doc; settled by SingleStepTests' `cycles` lists). Before these were
// added, the core skipped them, so I/O registers with read side effects
// (for example NES `$2002`/`$2007`/`$4016`) saw too few reads.

type Access = (u16, u8, bool);

const fn rd(addr: u16, value: u8) -> Access {
    (addr, value, false)
}

const fn wr(addr: u16, value: u8) -> Access {
    (addr, value, true)
}

/// RAM bus that records up to 16 accesses.
struct LogBus {
    ram: Ram,
    log: [Access; 16],
    len: usize,
}

impl LogBus {
    fn accesses(&self) -> &[Access] {
        &self.log[..self.len]
    }

    fn record(&mut self, access: Access) {
        self.log[self.len] = access;
        self.len += 1;
    }
}

impl Bus for LogBus {
    fn read(&mut self, addr: u16) -> u8 {
        let value = self.ram.read(addr);
        self.record(rd(addr, value));
        value
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.ram.write(addr, value);
        self.record(wr(addr, value));
    }
}

/// Runs one step on a logging bus and checks one access per cycle.
fn logged_step(cpu: &mut Cpu, ram: Ram) -> LogBus {
    let mut bus = LogBus {
        ram,
        log: [(0, 0, false); 16],
        len: 0,
    };
    let cycles = cpu.step(&mut bus).unwrap();
    assert_eq!(cycles as usize, bus.len, "one bus access per cycle");
    bus
}

#[test]
fn implied_reads_next_byte() {
    let (mut cpu, ram) = setup(&[0x18, 0x77]); // CLC
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(bus.accesses(), [rd(0x0200, 0x18), rd(0x0201, 0x77)]);
}

#[test]
fn zero_page_x_dummy_reads_base() {
    let (mut cpu, mut ram) = setup(&[0xB5, 0x80]); // LDA $80,X
    ram.mem[0x80] = 0x11;
    ram.mem[0x85] = 0x42;
    cpu.x = 5;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0xB5),
            rd(0x0201, 0x80),
            rd(0x0080, 0x11),
            rd(0x0085, 0x42)
        ]
    );
}

#[test]
fn indirect_x_dummy_reads_base() {
    let (mut cpu, mut ram) = setup(&[0xA1, 0x10]); // LDA ($10,X)
    ram.mem[0x10] = 0x77;
    ram.set16(0x0014, 0x3000);
    ram.mem[0x3000] = 0x99;
    cpu.x = 4;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0xA1),
            rd(0x0201, 0x10),
            rd(0x0010, 0x77),
            rd(0x0014, 0x00),
            rd(0x0015, 0x30),
            rd(0x3000, 0x99)
        ]
    );
}

#[test]
fn absolute_x_read_dummy_reads_only_on_page_cross() {
    // LDA $10F0,X: X=$05 stays in the page, X=$20 crosses to $1110 after
    // a dummy read of $1010 (high byte not yet fixed).
    let (mut cpu, mut ram) = setup(&[0xBD, 0xF0, 0x10]);
    ram.mem[0x10F5] = 0x55;
    cpu.x = 0x05;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(bus.accesses()[3..], [rd(0x10F5, 0x55)]);

    let (mut cpu, mut ram) = setup(&[0xBD, 0xF0, 0x10]);
    ram.mem[0x1010] = 0xAA;
    ram.mem[0x1110] = 0xBB;
    cpu.x = 0x20;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(bus.accesses()[3..], [rd(0x1010, 0xAA), rd(0x1110, 0xBB)]);
    assert_eq!(cpu.a, 0xBB);
}

#[test]
fn store_absolute_x_always_dummy_reads() {
    let (mut cpu, mut ram) = setup(&[0x9D, 0x00, 0x10]); // STA $1000,X
    ram.mem[0x1005] = 0x33;
    cpu.x = 5;
    cpu.a = 0x44;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(bus.accesses()[3..], [rd(0x1005, 0x33), wr(0x1005, 0x44)]);
}

#[test]
fn store_indirect_y_dummy_reads_unfixed_address() {
    let (mut cpu, mut ram) = setup(&[0x91, 0x10]); // STA ($10),Y
    ram.set16(0x0010, 0x20F8);
    ram.mem[0x2008] = 0x66;
    cpu.y = 0x10;
    cpu.a = 0x44;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses()[2..],
        [
            rd(0x0010, 0xF8),
            rd(0x0011, 0x20),
            rd(0x2008, 0x66),
            wr(0x2108, 0x44)
        ]
    );
}

#[test]
fn rmw_absolute_x_dummy_read_then_double_write() {
    let (mut cpu, mut ram) = setup(&[0xFE, 0xF0, 0x10]); // INC $10F0,X
    ram.mem[0x1010] = 0x01;
    ram.mem[0x1110] = 0x7F;
    cpu.x = 0x20;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses()[3..],
        [
            rd(0x1010, 0x01),
            rd(0x1110, 0x7F),
            wr(0x1110, 0x7F),
            wr(0x1110, 0x80)
        ]
    );
}

#[test]
fn jsr_pushes_before_fetching_high_byte() {
    let (mut cpu, mut ram) = setup(&[0x20, 0x00, 0x30]);
    ram.mem[0x01FD] = 0xEE;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0x20),
            rd(0x0201, 0x00),
            rd(0x01FD, 0xEE),
            wr(0x01FD, 0x02),
            wr(0x01FC, 0x02),
            rd(0x0202, 0x30)
        ]
    );
    assert_eq!(cpu.pc, 0x3000);
}

#[test]
fn rts_and_pla_dummy_read_stack() {
    let (mut cpu, mut ram) = setup(&[0x60, 0xEA]); // RTS
    cpu.sp = 0xFB;
    ram.mem[0x01FB] = 0x11;
    ram.set16(0x01FC, 0x3002);
    ram.mem[0x3002] = 0x5A;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0x60),
            rd(0x0201, 0xEA),
            rd(0x01FB, 0x11),
            rd(0x01FC, 0x02),
            rd(0x01FD, 0x30),
            rd(0x3002, 0x5A)
        ]
    );
    assert_eq!(cpu.pc, 0x3003);

    let (mut cpu, mut ram) = setup(&[0x68, 0xEA]); // PLA
    cpu.sp = 0xFC;
    ram.mem[0x01FC] = 0x11;
    ram.mem[0x01FD] = 0x80;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(bus.accesses()[2..], [rd(0x01FC, 0x11), rd(0x01FD, 0x80)]);
    assert_eq!(cpu.a, 0x80);
}

#[test]
fn taken_branch_dummy_reads() {
    // BCS +$10 at $02F0: reads the next opcode at $02F2, then $0202
    // (target low byte, old high byte), and lands on $0302.
    let mut ram = Ram::new();
    ram.load(0x02F0, &[0xB0, 0x10, 0xC4]);
    ram.mem[0x0202] = 0xD5;
    let mut cpu = Cpu::new();
    cpu.pc = 0x02F0;
    cpu.set_flag(CARRY, true);
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x02F0, 0xB0),
            rd(0x02F1, 0x10),
            rd(0x02F2, 0xC4),
            rd(0x0202, 0xD5)
        ]
    );
    assert_eq!(cpu.pc, 0x0302);
}

#[test]
fn brk_and_nmi_bus_order() {
    let (mut cpu, mut ram) = setup(&[0x00, 0xEA]);
    ram.set16(IRQ_VECTOR, 0x4000);
    cpu.p = UNUSED;
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0x00),
            rd(0x0201, 0xEA),
            wr(0x01FD, 0x02),
            wr(0x01FC, 0x02),
            wr(0x01FB, UNUSED | BREAK),
            rd(0xFFFE, 0x00),
            rd(0xFFFF, 0x40)
        ]
    );

    let (mut cpu, mut ram) = setup(&[0xEA]);
    ram.set16(NMI_VECTOR, 0x5000);
    cpu.p = UNUSED;
    cpu.trigger_nmi();
    let bus = logged_step(&mut cpu, ram);
    assert_eq!(
        bus.accesses(),
        [
            rd(0x0200, 0xEA),
            rd(0x0200, 0xEA),
            wr(0x01FD, 0x02),
            wr(0x01FC, 0x00),
            wr(0x01FB, UNUSED),
            rd(0xFFFA, 0x00),
            rd(0xFFFB, 0x50)
        ]
    );
}

// ---- Remaining unofficial opcodes ----

/// Runs a two-byte immediate instruction with the given A, X and carry.
fn imm(config: Config, opcode: u8, operand: u8, a: u8, x: u8, carry: bool) -> Cpu {
    let (mut cpu, mut bus) = setup_with(config, &[opcode, operand]);
    cpu.a = a;
    cpu.x = x;
    cpu.set_flag(CARRY, carry);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    cpu
}

#[test]
fn anc_copies_negative_into_carry() {
    for opcode in [0x0B, 0x2B] {
        let cpu = imm(Config::NMOS, opcode, 0x81, 0xF0, 0, false);
        assert_eq!(cpu.a, 0x80);
        assert!(cpu.flag(NEGATIVE) && cpu.flag(CARRY));
        let cpu = imm(Config::NMOS, opcode, 0x0F, 0xF0, 0, true);
        assert_eq!(cpu.a, 0x00);
        assert!(cpu.flag(ZERO) && !cpu.flag(CARRY));
    }
}

#[test]
fn alr_ands_then_shifts_right() {
    let cpu = imm(Config::NMOS, 0x4B, 0x03, 0xFF, 0, false);
    assert_eq!(cpu.a, 0x01);
    assert!(cpu.flag(CARRY) && !cpu.flag(ZERO) && !cpu.flag(NEGATIVE));
}

#[test]
fn arr_binary_flags_from_bits_6_and_5() {
    // $FF & $C0 = $C0, ROR with C=1 -> $E0: C = bit 6, V = bit 6 ^ bit 5.
    let cpu = imm(Config::NMOS, 0x6B, 0xC0, 0xFF, 0, true);
    assert_eq!(cpu.a, 0xE0);
    assert!(cpu.flag(NEGATIVE) && cpu.flag(CARRY) && !cpu.flag(OVERFLOW));
    // $40 -> $20: C = 0, V = 1.
    let cpu = imm(Config::NMOS, 0x6B, 0x40, 0xFF, 0, false);
    assert_eq!(cpu.a, 0x20);
    assert!(!cpu.flag(CARRY) && cpu.flag(OVERFLOW));
}

#[test]
fn arr_decimal_mode_fixup_only_on_nmos() {
    let run_arr = |config| {
        let (mut cpu, mut bus) = setup_with(config, &[0x6B, 0xFF]);
        cpu.a = 0xFF;
        cpu.set_flag(DECIMAL, true);
        step(&mut cpu, &mut bus);
        cpu
    };
    // $FF -> ROR $7F, then both nibble fixups: $75, + $60 = $D5, C = 1.
    let cpu = run_arr(Config::NMOS);
    assert_eq!(cpu.a, 0xD5);
    assert!(cpu.flag(CARRY) && !cpu.flag(OVERFLOW) && !cpu.flag(NEGATIVE));
    // 2A03: binary result.
    let cpu = run_arr(Config::RP2A03);
    assert_eq!(cpu.a, 0x7F);
    assert!(cpu.flag(CARRY) && !cpu.flag(OVERFLOW));
}

#[test]
fn axs_subtracts_from_a_and_x_without_borrow() {
    let cpu = imm(Config::NMOS, 0xCB, 0x10, 0xF0, 0x3C, false);
    assert_eq!(cpu.x, 0x20);
    assert!(cpu.flag(CARRY));
    let cpu = imm(Config::NMOS, 0xCB, 0x40, 0xF0, 0x3C, true);
    assert_eq!(cpu.x, 0xF0);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
    assert_eq!(cpu.a, 0xF0);
}

#[test]
fn xaa_and_lax_immediate_use_magic_constant() {
    let cpu = imm(Config::NMOS, 0x8B, 0xFF, 0x00, 0xFF, false);
    assert_eq!(cpu.a, 0xEE);
    assert!(cpu.flag(NEGATIVE));
    let cpu = imm(Config::NMOS, 0xAB, 0x13, 0x01, 0x00, false);
    assert_eq!((cpu.a, cpu.x), (0x03, 0x03));
}

#[test]
fn las_ands_memory_with_stack_pointer() {
    let (mut cpu, mut bus) = setup(&[0xBB, 0x00, 0x10]); // LAS $1000,Y
    bus.mem[0x1000] = 0xF3;
    cpu.sp = 0x5D;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!((cpu.a, cpu.x, cpu.sp), (0x51, 0x51, 0x51));
}

#[test]
fn sh_stores_and_with_high_byte_plus_one() {
    // SHX $1000,Y: X & ($10 + 1).
    let (mut cpu, mut bus) = setup(&[0x9E, 0x00, 0x10]);
    cpu.x = 0xFF;
    cpu.y = 5;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(bus.mem[0x1005], 0x11);

    // Page cross: $10F0 + $20 = $1110, but the value ($0F & $11 = $01)
    // replaces the high byte, so the write goes to $0110.
    let (mut cpu, mut bus) = setup(&[0x9E, 0xF0, 0x10]);
    cpu.x = 0x0F;
    cpu.y = 0x20;
    step(&mut cpu, &mut bus);
    assert_eq!(bus.mem[0x0110], 0x01);
    assert_eq!(bus.mem[0x1110], 0x00);

    // SHY $2000,X: Y & $21.
    let (mut cpu, mut bus) = setup(&[0x9C, 0x00, 0x20]);
    cpu.y = 0xFF;
    cpu.x = 1;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(bus.mem[0x2001], 0x21);

    // TAS $1000,Y: SP = A & X, stores SP & $11.
    let (mut cpu, mut bus) = setup(&[0x9B, 0x00, 0x10]);
    cpu.a = 0xF3;
    cpu.x = 0x3F;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.sp, 0x33);
    assert_eq!(bus.mem[0x1000], 0x11);

    // AHX ($10),Y: A & X & $11.
    let (mut cpu, mut bus) = setup(&[0x93, 0x10]);
    bus.set16(0x0010, 0x1000);
    cpu.a = 0xFF;
    cpu.x = 0xFF;
    cpu.y = 2;
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!(bus.mem[0x1002], 0x11);
}

/// RAM bus whose DMA wants `steal` cycles from the first read on or
/// after `from` accesses; logs the address of every stolen cycle.
struct DmaBus {
    ram: Ram,
    accesses: u32,
    from: u32,
    steal: usize,
    stolen: [u16; 8],
    len: usize,
    irq_on_steal: bool,
}

impl Bus for DmaBus {
    fn read(&mut self, addr: u16) -> u8 {
        self.accesses += 1;
        self.ram.read(addr)
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.accesses += 1;
        self.ram.write(addr, value);
    }

    fn interrupt_lines(&mut self) -> Option<InterruptLines> {
        Some(InterruptLines {
            irq: self.irq_on_steal && self.len > 0,
            nmi: false,
        })
    }

    fn dma_cycle(&mut self, addr: u16) -> bool {
        if self.accesses < self.from || self.len == self.steal {
            return false;
        }
        self.stolen[self.len] = addr;
        self.len += 1;
        true
    }
}

fn dma_bus(ram: Ram, from: u32, steal: usize) -> DmaBus {
    DmaBus {
        ram,
        accesses: 0,
        from,
        steal,
        stolen: [0; 8],
        len: 0,
        irq_on_steal: false,
    }
}

#[test]
fn dma_halts_on_a_read_and_counts_its_cycles() {
    // LDA $1234: the DMA wants the bus from the third access (the
    // operand's high byte) and halts that read, repeating its address.
    let (mut cpu, mut ram) = setup(&[0xAD, 0x34, 0x12]);
    ram.write(0x1234, 0x56);
    let mut bus = dma_bus(ram, 2, 3);
    assert_eq!(cpu.step(&mut bus).unwrap(), 4 + 3);
    assert_eq!(cpu.cycles, 7);
    assert_eq!(cpu.a, 0x56);
    assert_eq!(bus.stolen[..3], [ORG + 2; 3]);
}

#[test]
fn dma_waits_for_a_read_cycle() {
    // STA $10 then NOP: a DMA wanting the bus from the write (after two
    // accesses) waits for the NOP's opcode fetch.
    let (mut cpu, ram) = setup(&[0x85, 0x10, 0xEA]);
    let mut bus = dma_bus(ram, 2, 4);
    assert_eq!(cpu.step(&mut bus).unwrap(), 3);
    assert_eq!(bus.len, 0);
    assert_eq!(cpu.step(&mut bus).unwrap(), 2 + 4);
    assert_eq!(bus.stolen[..4], [ORG + 2; 4]);
}

#[test]
fn dma_cycles_poll_interrupts() {
    // An IRQ that rises during a DMA halting a NOP's last read is seen
    // by the NOP's poll (the stolen cycles come before that read).
    let (mut cpu, ram) = setup(&[0xEA, 0xEA]);
    cpu.p &= !INTERRUPT;
    let mut bus = dma_bus(ram, 1, 2);
    bus.irq_on_steal = true;
    bus.ram.load(IRQ_VECTOR, &[0x00, 0x03]);
    assert_eq!(cpu.step(&mut bus).unwrap(), 2 + 2);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x0300, "IRQ taken after the NOP");
}

#[test]
fn dma_before_the_sh_write_drops_the_and() {
    // SHX $0500,Y with Y = 0 (AccuracyCoin's RDY subtest): a DMA that
    // halts the dummy read (the fourth access) stores plain X.
    let (mut cpu, mut ram) = setup(&[0x9E, 0x00, 0x05]);
    ram.write(0x0500, 0x5A);
    cpu.x = 0xA5;
    cpu.y = 0;
    let mut bus = dma_bus(ram, 3, 1);
    assert_eq!(cpu.step(&mut bus).unwrap(), 5 + 1);
    assert_eq!(bus.stolen[0], 0x0500);
    assert_eq!(bus.ram.mem[0x0500], 0xA5);

    // A DMA halting an earlier read keeps the AND: $A5 & $06.
    let (mut cpu, mut ram) = setup(&[0x9E, 0x00, 0x05]);
    ram.write(0x0500, 0x5A);
    cpu.x = 0xA5;
    cpu.y = 0;
    let mut bus = dma_bus(ram, 2, 1);
    assert_eq!(cpu.step(&mut bus).unwrap(), 5 + 1);
    assert_eq!(bus.stolen[0], ORG + 2);
    assert_eq!(bus.ram.mem[0x0500], 0x04);

    // A page cross still corrupts the target's high byte: SHY $10F0,X
    // with X = $20 writes Y = $0F to ($0F & $11) << 8 | $10 = $0110.
    let (mut cpu, ram) = setup(&[0x9C, 0xF0, 0x10]);
    cpu.y = 0x0F;
    cpu.x = 0x20;
    let mut bus = dma_bus(ram, 3, 2);
    assert_eq!(cpu.step(&mut bus).unwrap(), 5 + 2);
    assert_eq!(bus.ram.mem[0x0110], 0x0F);
    assert_eq!(bus.ram.mem[0x1110], 0x00);

    // TAS $0500,Y and AHX ($10),Y store A & X.
    let (mut cpu, ram) = setup(&[0x9B, 0x00, 0x05]);
    cpu.a = 0x8F;
    cpu.x = 0xFF;
    cpu.y = 0;
    let mut bus = dma_bus(ram, 3, 1);
    cpu.step(&mut bus).unwrap();
    assert_eq!((cpu.sp, bus.ram.mem[0x0500]), (0x8F, 0x8F));
    let (mut cpu, mut ram) = setup(&[0x93, 0x10]);
    ram.set16(0x0010, 0x0500);
    cpu.a = 0x8F;
    cpu.x = 0xFF;
    cpu.y = 0;
    let mut bus = dma_bus(ram, 4, 1);
    assert_eq!(cpu.step(&mut bus).unwrap(), 6 + 1);
    assert_eq!(bus.ram.mem[0x0500], 0x8F);
}

#[test]
fn dma_before_a_taken_branch_third_cycle_is_not_polled() {
    // CLC, BCC +1 (same page), NOP, NOP: a DMA halts the branch's
    // third cycle and an IRQ rises during it (AccuracyCoin "Interrupt
    // flag latency", error A). The branch polled before its second
    // cycle only, so the NOP after it runs first.
    let (mut cpu, mut ram) = setup(&[0x18, 0x90, 0x01, 0xEA, 0xEA, 0xEA]);
    cpu.p &= !INTERRUPT;
    ram.load(IRQ_VECTOR, &[0x00, 0x03]);
    let mut bus = dma_bus(ram, 4, 2);
    bus.irq_on_steal = true;
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.step(&mut bus).unwrap(), 3 + 2);
    assert_eq!(bus.stolen[..2], [ORG + 3; 2]);
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x0205, "the NOP after the branch runs");
    cpu.step(&mut bus).unwrap();
    assert_eq!(cpu.pc, 0x0300, "then the IRQ");
}
