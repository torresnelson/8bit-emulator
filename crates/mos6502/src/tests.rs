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
    // 27 NOPs + 6 LAX + 4 SAX + SBC $EB + 6 RMW combos x 7 modes.
    assert_eq!(unofficial, 27 + 6 + 4 + 1 + 42);
    assert_eq!(decode(0xEB).unwrap().op, Op::Sbc);
    assert_eq!(decode(0x02), None);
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
fn irq_masked_by_interrupt_flag() {
    let (mut cpu, mut bus) = setup(&[0xEA, 0x58, 0xEA]);
    bus.set16(IRQ_VECTOR, 0x6000);
    cpu.p = UNUSED | INTERRUPT;
    cpu.set_irq(true);
    step(&mut cpu, &mut bus); // NOP, IRQ masked
    assert_eq!(cpu.pc, 0x0201);
    step(&mut cpu, &mut bus); // CLI
    assert_eq!(step(&mut cpu, &mut bus), 7); // IRQ taken
    assert_eq!(cpu.pc, 0x6000);
    assert_eq!(bus.mem[0x01FB] & BREAK, 0);
    assert!(cpu.flag(INTERRUPT));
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
