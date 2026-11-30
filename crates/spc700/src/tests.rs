//! Unit tests, one group per instruction family. The SingleStepTests
//! runner in `tests/single_step.rs` is the exhaustive check; these pin
//! the documented quirks with hand-built programs.

extern crate std;

use std::boxed::Box;

use super::*;

/// Flat 64K RAM that counts accesses by kind.
struct Ram {
    mem: [u8; 0x10000],
    reads: u32,
    writes: u32,
    idles: u32,
}

impl Ram {
    fn new() -> Self {
        Ram {
            mem: [0; 0x10000],
            reads: 0,
            writes: 0,
            idles: 0,
        }
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u16) -> u8 {
        self.reads += 1;
        self.mem[usize::from(addr)]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.writes += 1;
        self.mem[usize::from(addr)] = value;
    }

    fn idle(&mut self) {
        self.idles += 1;
    }
}

const ORG: u16 = 0x0400;

/// A CPU at `ORG` with `program` loaded there and `PSW = 0`.
fn setup(program: &[u8]) -> (Cpu, Box<Ram>) {
    let mut ram = Box::new(Ram::new());
    let start = usize::from(ORG);
    ram.mem[start..start + program.len()].copy_from_slice(program);
    let mut cpu = Cpu::new();
    cpu.pc = ORG;
    cpu.psw = 0;
    (cpu, ram)
}

/// Runs one instruction and returns its cycle count.
fn run(program: &[u8], prepare: impl FnOnce(&mut Cpu, &mut Ram)) -> (Cpu, Box<Ram>, u32) {
    let (mut cpu, mut ram) = setup(program);
    prepare(&mut cpu, &mut ram);
    let cycles = cpu.step(&mut *ram);
    (cpu, ram, cycles)
}

// Registers, reset and bookkeeping.

#[test]
fn reset_loads_vector_and_power_on_values() {
    let mut ram = Ram::new();
    ram.mem[0xFFFE] = 0xC0;
    ram.mem[0xFFFF] = 0xFF;
    let mut cpu = Cpu::new();
    cpu.a = 0x12;
    assert_eq!(cpu.reset(&mut ram), 2);
    assert_eq!(cpu.pc, 0xFFC0);
    assert_eq!(
        (cpu.a, cpu.x, cpu.y, cpu.sp, cpu.psw),
        (0, 0, 0, 0xEF, ZERO)
    );
}

#[test]
fn ya_pair_and_flag_helpers() {
    let mut cpu = Cpu::new();
    cpu.set_ya(0x1234);
    assert_eq!((cpu.y, cpu.a, cpu.ya()), (0x12, 0x34, 0x1234));
    cpu.psw = 0;
    cpu.set_flag(CARRY | ZERO, true);
    assert!(cpu.flag(CARRY | ZERO));
    cpu.set_flag(ZERO, false);
    assert!(!cpu.flag(CARRY | ZERO) && cpu.flag(CARRY));
}

#[test]
fn every_cycle_is_one_bus_call() {
    // MUL YA: opcode, dummy read, 7 idle cycles.
    let (cpu, ram, cycles) = run(&[0xCF], |_, _| {});
    assert_eq!(cycles, 9);
    assert_eq!((ram.reads, ram.writes, ram.idles), (2, 0, 7));
    assert_eq!(cpu.cycles, 9);
}

#[test]
fn mnemonics_cover_all_opcodes() {
    assert_eq!(mnemonic(0x00), "NOP");
    assert_eq!(mnemonic(0x9E), "DIV YA, X");
    assert_eq!(mnemonic(0xF7), "MOV A, [dp]+Y");
    assert_eq!(mnemonic(0xFF), "STOP");
    assert!((0..=255).all(|op| !mnemonic(op).is_empty()));
}

// Loads, stores and the direct page.

#[test]
fn mov_immediate_sets_nz() {
    let (cpu, _, cycles) = run(&[0xE8, 0x80], |_, _| {});
    assert_eq!((cpu.a, cycles), (0x80, 2));
    assert!(cpu.flag(NEGATIVE) && !cpu.flag(ZERO));
    let (cpu, _, _) = run(&[0xCD, 0x00], |_, _| {});
    assert!(cpu.flag(ZERO));
}

#[test]
fn direct_page_follows_p_flag() {
    let (cpu, _, _) = run(&[0xE4, 0x10], |_, ram| {
        ram.mem[0x0010] = 0x11;
        ram.mem[0x0110] = 0x22;
    });
    assert_eq!(cpu.a, 0x11);
    let (cpu, _, _) = run(&[0xE4, 0x10], |cpu, ram| {
        cpu.psw = DIRECT_PAGE;
        ram.mem[0x0010] = 0x11;
        ram.mem[0x0110] = 0x22;
    });
    assert_eq!(cpu.a, 0x22);
}

#[test]
fn direct_page_index_wraps_in_page() {
    // MOV A, dp+X with $F0 + $20 => $10 in page 1.
    let (cpu, _, cycles) = run(&[0xF4, 0xF0], |cpu, ram| {
        cpu.psw = DIRECT_PAGE;
        cpu.x = 0x20;
        ram.mem[0x0110] = 0x5A;
    });
    assert_eq!((cpu.a, cycles), (0x5A, 4));
}

#[test]
fn store_does_dummy_read_and_keeps_flags() {
    // MOV abs, A: opcode, 2 operand bytes, dummy read, write.
    let (cpu, ram, cycles) = run(&[0xC5, 0x34, 0x12], |cpu, _| cpu.a = 0);
    assert_eq!(cycles, 5);
    assert_eq!((ram.reads, ram.writes), (4, 1));
    assert_eq!(ram.mem[0x1234], 0);
    assert_eq!(cpu.psw, 0);
}

#[test]
fn indirect_modes() {
    // MOV A, [dp+X]: pointer at $FF/$00 wraps inside the direct page.
    let (cpu, _, cycles) = run(&[0xE7, 0xFE], |cpu, ram| {
        cpu.x = 1;
        ram.mem[0x00FF] = 0x00;
        ram.mem[0x0000] = 0x30;
        ram.mem[0x3000] = 0x77;
    });
    assert_eq!((cpu.a, cycles), (0x77, 6));
    // MOV [dp]+Y, A.
    let (_, ram, cycles) = run(&[0xD7, 0x20], |cpu, ram| {
        cpu.a = 0x99;
        cpu.y = 0x10;
        ram.mem[0x0020] = 0xF8;
        ram.mem[0x0021] = 0x30;
    });
    assert_eq!((ram.mem[0x3108], cycles), (0x99, 7));
}

#[test]
fn auto_increment_x() {
    let (cpu, _, cycles) = run(&[0xBF], |cpu, ram| {
        cpu.x = 0xFF;
        ram.mem[0x00FF] = 0x80;
    });
    assert_eq!((cpu.a, cpu.x, cycles), (0x80, 0x00, 4));
    assert!(cpu.flag(NEGATIVE));
    let (cpu, ram, cycles) = run(&[0xAF], |cpu, _| {
        cpu.x = 0x10;
        cpu.a = 0x42;
    });
    assert_eq!((ram.mem[0x0010], cpu.x, cycles), (0x42, 0x11, 4));
    assert_eq!(ram.idles, 1);
}

#[test]
fn mov_dp_dp_and_transfers() {
    let (_, ram, cycles) = run(&[0xFA, 0x10, 0x20], |_, ram| ram.mem[0x10] = 0x33);
    assert_eq!((ram.mem[0x20], cycles), (0x33, 5));
    // MOV SP, X leaves flags alone; MOV X, SP sets them.
    let (cpu, _, _) = run(&[0xBD], |cpu, _| cpu.x = 0);
    assert_eq!((cpu.sp, cpu.psw), (0, 0));
    let (cpu, _, _) = run(&[0x9D], |cpu, _| cpu.sp = 0x80);
    assert_eq!(cpu.x, 0x80);
    assert!(cpu.flag(NEGATIVE));
}

// Byte arithmetic.

#[test]
fn adc_sets_half_carry_overflow_and_carry() {
    let (cpu, _, _) = run(&[0x88, 0x01], |cpu, _| cpu.a = 0x7F);
    assert_eq!(cpu.a, 0x80);
    assert!(cpu.flag(OVERFLOW | HALF_CARRY | NEGATIVE));
    assert!(!cpu.flag(CARRY));
    let (cpu, _, _) = run(&[0x88, 0x01], |cpu, _| {
        cpu.a = 0xFF;
        cpu.psw = CARRY;
    });
    assert_eq!(cpu.a, 0x01);
    assert!(cpu.flag(CARRY | HALF_CARRY));
}

#[test]
fn sbc_borrow_is_inverted_carry() {
    let (cpu, _, _) = run(&[0xA8, 0x01], |cpu, _| cpu.a = 0x00);
    // No carry in => borrow: 0 - 1 - 1 = $FE.
    assert_eq!(cpu.a, 0xFE);
    assert!(!cpu.flag(CARRY));
    let (cpu, _, _) = run(&[0xA8, 0x01], |cpu, _| {
        cpu.a = 0x05;
        cpu.psw = CARRY;
    });
    assert_eq!(cpu.a, 0x04);
    assert!(cpu.flag(CARRY));
}

#[test]
fn memory_to_memory_alu_and_compare() {
    // OR dd, ds: source operand comes first in the encoding.
    let (_, ram, cycles) = run(&[0x09, 0x10, 0x20], |_, ram| {
        ram.mem[0x10] = 0x0F;
        ram.mem[0x20] = 0xF0;
    });
    assert_eq!((ram.mem[0x20], cycles), (0xFF, 6));
    // CMP dd, ds does not write, it spends an idle cycle instead.
    let (cpu, ram, cycles) = run(&[0x69, 0x10, 0x20], |_, ram| {
        ram.mem[0x10] = 0x05;
        ram.mem[0x20] = 0x05;
    });
    assert_eq!((ram.writes, ram.idles, cycles), (0, 1, 6));
    assert!(cpu.flag(ZERO | CARRY));
    // ADC (X), (Y).
    let (_, ram, cycles) = run(&[0x99], |cpu, ram| {
        cpu.x = 0x30;
        cpu.y = 0x31;
        ram.mem[0x30] = 2;
        ram.mem[0x31] = 3;
    });
    assert_eq!((ram.mem[0x30], cycles), (5, 5));
}

#[test]
fn shifts_and_inc_dec() {
    let (cpu, _, _) = run(&[0x7C], |cpu, _| {
        cpu.a = 0x01;
        cpu.psw = CARRY;
    });
    assert_eq!(cpu.a, 0x80);
    assert!(cpu.flag(CARRY | NEGATIVE));
    let (cpu, ram, cycles) = run(&[0xAB, 0x40], |_, ram| ram.mem[0x40] = 0xFF);
    assert_eq!((ram.mem[0x40], cycles), (0x00, 4));
    assert!(cpu.flag(ZERO));
    let (cpu, _, _) = run(&[0xDC], |cpu, _| cpu.y = 0);
    assert_eq!(cpu.y, 0xFF);
}

#[test]
fn xcn_swaps_nibbles() {
    let (cpu, _, cycles) = run(&[0x9F], |cpu, _| cpu.a = 0x8E);
    assert_eq!((cpu.a, cycles), (0xE8, 5));
    assert!(cpu.flag(NEGATIVE));
}

#[test]
fn daa_and_das() {
    // $19 + $28 = $41 binary with H set => $47 BCD.
    let (cpu, _, cycles) = run(&[0xDF], |cpu, _| {
        cpu.a = 0x41;
        cpu.psw = HALF_CARRY;
    });
    assert_eq!((cpu.a, cycles), (0x47, 3));
    // $99 + $01 = $9A => $00 with carry.
    let (cpu, _, _) = run(&[0xDF], |cpu, _| cpu.a = 0x9A);
    assert_eq!(cpu.a, 0x00);
    assert!(cpu.flag(CARRY | ZERO));
    // $10 - $01 = $0F with H clear (borrow) and C set => $09.
    let (cpu, _, _) = run(&[0xBE], |cpu, _| {
        cpu.a = 0x0F;
        cpu.psw = CARRY;
    });
    assert_eq!(cpu.a, 0x09);
    assert!(cpu.flag(CARRY));
}

// 16-bit YA operations.

#[test]
fn movw_reads_and_writes_both_bytes() {
    let (cpu, _, cycles) = run(&[0xBA, 0xFF], |_, ram| {
        ram.mem[0x00FF] = 0x00;
        ram.mem[0x0000] = 0x80; // high byte wraps to $00
    });
    assert_eq!((cpu.ya(), cycles), (0x8000, 5));
    assert!(cpu.flag(NEGATIVE) && !cpu.flag(ZERO));
    let (_, ram, cycles) = run(&[0xDA, 0x10], |cpu, _| cpu.set_ya(0xBEEF));
    assert_eq!((ram.mem[0x10], ram.mem[0x11], cycles), (0xEF, 0xBE, 5));
}

#[test]
fn incw_decw_carry_across_bytes() {
    let (cpu, ram, cycles) = run(&[0x3A, 0x10], |_, ram| {
        ram.mem[0x10] = 0xFF;
        ram.mem[0x11] = 0x7F;
    });
    assert_eq!((ram.mem[0x10], ram.mem[0x11], cycles), (0x00, 0x80, 6));
    assert!(cpu.flag(NEGATIVE));
    let (cpu, ram, _) = run(&[0x1A, 0x10], |_, ram| ram.mem[0x10] = 0x01);
    assert_eq!((ram.mem[0x10], ram.mem[0x11]), (0x00, 0x00));
    assert!(cpu.flag(ZERO));
}

#[test]
fn addw_subw_cmpw() {
    let (cpu, _, cycles) = run(&[0x7A, 0x10], |cpu, ram| {
        cpu.set_ya(0x0FFF);
        cpu.psw = CARRY; // ignored: ADDW clears carry first
        ram.mem[0x10] = 0x01;
        ram.mem[0x11] = 0x00;
    });
    assert_eq!((cpu.ya(), cycles), (0x1000, 5));
    // H comes from the high byte: carry out of bit 11.
    assert!(cpu.flag(HALF_CARRY) && !cpu.flag(CARRY));
    let (cpu, _, _) = run(&[0x9A, 0x10], |cpu, ram| {
        cpu.set_ya(0x0000);
        ram.mem[0x10] = 0x01;
    });
    assert_eq!(cpu.ya(), 0xFFFF);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
    let (cpu, _, cycles) = run(&[0x5A, 0x10], |cpu, ram| {
        cpu.set_ya(0x1234);
        ram.mem[0x10] = 0x34;
        ram.mem[0x11] = 0x12;
    });
    assert_eq!(cycles, 4);
    assert!(cpu.flag(ZERO | CARRY));
}

#[test]
fn mul_flags_follow_high_byte() {
    let (cpu, _, _) = run(&[0xCF], |cpu, _| {
        cpu.y = 0x10;
        cpu.a = 0x10;
    });
    assert_eq!(cpu.ya(), 0x0100);
    assert!(!cpu.flag(ZERO));
    let (cpu, _, _) = run(&[0xCF], |cpu, _| {
        cpu.y = 0x02;
        cpu.a = 0x40;
    });
    assert_eq!(cpu.ya(), 0x0080);
    // Y = 0 => Z set even though the product is not zero; N clear.
    assert!(cpu.flag(ZERO) && !cpu.flag(NEGATIVE));
}

#[test]
fn div_in_range() {
    let (cpu, _, cycles) = run(&[0x9E], |cpu, _| {
        cpu.set_ya(1000);
        cpu.x = 7;
    });
    assert_eq!((cpu.a, cpu.y, cycles), (142, 6, 12));
    assert!(!cpu.flag(OVERFLOW));
}

#[test]
fn div_nine_bit_quotient_sets_overflow() {
    // $80E1 / $53 = 397 r 42: A gets the low 8 bits, V the ninth.
    let (cpu, _, _) = run(&[0x9E], |cpu, _| {
        cpu.set_ya(0x80E1);
        cpu.x = 0x53;
    });
    assert_eq!((cpu.a, cpu.y), (0x8D, 0x2A));
    assert!(cpu.flag(OVERFLOW | NEGATIVE));
}

#[test]
fn div_out_of_range_and_by_zero() {
    // Quotient too large for 9 bits: hardware-specific result.
    let (cpu, _, _) = run(&[0x9E], |cpu, _| {
        cpu.set_ya(0xFFFF);
        cpu.x = 0x01;
    });
    // A = 255 - (65535 - 512) / 255 = 1, Y = 1 + 65023 % 255 = $FE.
    assert_eq!((cpu.a, cpu.y), (0x01, 0xFE));
    assert!(cpu.flag(OVERFLOW | HALF_CARRY) && !cpu.flag(ZERO));
    // Division by zero does not trap.
    let (cpu, _, _) = run(&[0x9E], |cpu, _| {
        cpu.set_ya(0x1234);
        cpu.x = 0;
    });
    // A = 255 - $1234 / 256 = $ED, Y = $1234 % 256.
    assert_eq!((cpu.a, cpu.y), (0xED, 0x34));
    assert!(cpu.flag(OVERFLOW));
}

// Bit operations.

#[test]
fn set1_clr1() {
    let (_, ram, cycles) = run(&[0xE2, 0x10], |_, _| {});
    assert_eq!((ram.mem[0x10], cycles), (0x80, 4));
    let (_, ram, _) = run(&[0x12, 0x10], |_, ram| ram.mem[0x10] = 0xFF);
    assert_eq!(ram.mem[0x10], 0xFE);
}

#[test]
fn bbs_bbc_cycles() {
    // BBS dp.1 taken: 7 cycles.
    let (cpu, _, cycles) = run(&[0x23, 0x10, 0x10], |_, ram| ram.mem[0x10] = 0x02);
    assert_eq!((cpu.pc, cycles), (ORG + 3 + 0x10, 7));
    // BBC dp.1 not taken: 5 cycles.
    let (cpu, _, cycles) = run(&[0x33, 0x10, 0x10], |_, ram| ram.mem[0x10] = 0x02);
    assert_eq!((cpu.pc, cycles), (ORG + 3, 5));
}

#[test]
fn tset1_tclr1() {
    let (cpu, ram, cycles) = run(&[0x0E, 0x00, 0x20], |cpu, ram| {
        cpu.a = 0x0F;
        ram.mem[0x2000] = 0x0F;
    });
    assert_eq!((ram.mem[0x2000], cycles), (0x0F, 6));
    // Flags from A - mem.
    assert!(cpu.flag(ZERO));
    let (_, ram, _) = run(&[0x4E, 0x00, 0x20], |cpu, ram| {
        cpu.a = 0x0F;
        ram.mem[0x2000] = 0xFF;
    });
    assert_eq!(ram.mem[0x2000], 0xF0);
}

#[test]
fn carry_bit_ops() {
    // Operand $A123 => bit 5 of $0123.
    let operand = [0x23, 0xA1];
    let with = |op: u8, carry: bool, mem: u8| {
        run(&[op, operand[0], operand[1]], |cpu, ram| {
            cpu.psw = if carry { CARRY } else { 0 };
            ram.mem[0x0123] = mem;
        })
    };
    let (cpu, _, cycles) = with(0x0A, false, 0x20); // OR1
    assert!(cpu.flag(CARRY));
    assert_eq!(cycles, 5);
    let (cpu, _, _) = with(0x2A, false, 0x20); // OR1 /
    assert!(!cpu.flag(CARRY));
    let (cpu, _, cycles) = with(0x4A, true, 0x00); // AND1
    assert!(!cpu.flag(CARRY));
    assert_eq!(cycles, 4);
    let (cpu, _, _) = with(0x6A, true, 0x00); // AND1 /
    assert!(cpu.flag(CARRY));
    let (cpu, _, _) = with(0x8A, true, 0x20); // EOR1
    assert!(!cpu.flag(CARRY));
    let (cpu, _, _) = with(0xAA, false, 0x20); // MOV1 C, m.b
    assert!(cpu.flag(CARRY));
    let (_, ram, cycles) = with(0xCA, true, 0x00); // MOV1 m.b, C
    assert_eq!((ram.mem[0x0123], cycles), (0x20, 6));
    let (_, ram, cycles) = with(0xEA, false, 0x21); // NOT1
    assert_eq!((ram.mem[0x0123], cycles), (0x01, 5));
}

#[test]
fn flag_instructions() {
    let (cpu, _, _) = run(&[0x40], |_, _| {});
    assert_eq!(cpu.psw, DIRECT_PAGE);
    let (cpu, _, _) = run(&[0x20], |cpu, _| cpu.psw = 0xFF);
    assert_eq!(cpu.psw, !DIRECT_PAGE);
    let (cpu, _, _) = run(&[0x80], |_, _| {});
    assert_eq!(cpu.psw, CARRY);
    let (cpu, _, _) = run(&[0x60], |cpu, _| cpu.psw = 0xFF);
    assert_eq!(cpu.psw, !CARRY);
    let (cpu, _, cycles) = run(&[0xA0], |_, _| {});
    assert_eq!((cpu.psw, cycles), (INTERRUPT, 3));
    let (cpu, _, _) = run(&[0xE0], |cpu, _| cpu.psw = 0xFF);
    assert_eq!(cpu.psw, !(OVERFLOW | HALF_CARRY));
    let (cpu, _, cycles) = run(&[0xED], |_, _| {});
    assert_eq!((cpu.psw, cycles), (CARRY, 3));
}

// Branches, calls and the stack.

#[test]
fn conditional_branches() {
    // BNE back by 2 taken: 4 cycles; not taken: 2 cycles.
    let (cpu, _, cycles) = run(&[0xD0, 0xFE], |_, _| {});
    assert_eq!((cpu.pc, cycles), (ORG, 4));
    let (cpu, _, cycles) = run(&[0xD0, 0xFE], |cpu, _| cpu.psw = ZERO);
    assert_eq!((cpu.pc, cycles), (ORG + 2, 2));
    let (cpu, _, _) = run(&[0x30, 0x10], |cpu, _| cpu.psw = NEGATIVE);
    assert_eq!(cpu.pc, ORG + 0x12);
}

#[test]
fn cbne_and_dbnz() {
    let (cpu, _, cycles) = run(&[0x2E, 0x10, 0x05], |cpu, ram| {
        cpu.a = 1;
        ram.mem[0x10] = 2;
    });
    assert_eq!((cpu.pc, cycles), (ORG + 8, 7));
    let (cpu, ram, cycles) = run(&[0x6E, 0x10, 0x05], |_, ram| ram.mem[0x10] = 1);
    assert_eq!((cpu.pc, ram.mem[0x10], cycles), (ORG + 3, 0, 5));
    let (cpu, _, cycles) = run(&[0xFE, 0xFE], |cpu, _| cpu.y = 2);
    assert_eq!((cpu.pc, cpu.y, cycles), (ORG, 1, 6));
}

#[test]
fn call_ret_push_pop() {
    let mut ram = Box::new(Ram::new());
    let start = usize::from(ORG);
    // CALL $0500; at $0500: PUSH A, POP X, RET.
    ram.mem[start..start + 3].copy_from_slice(&[0x3F, 0x00, 0x05]);
    ram.mem[0x0500..0x0503].copy_from_slice(&[0x2D, 0xCE, 0x6F]);
    let mut cpu = Cpu::new();
    cpu.pc = ORG;
    cpu.a = 0x5A;
    assert_eq!(cpu.step(&mut *ram), 8);
    assert_eq!((cpu.pc, cpu.sp), (0x0500, 0xED));
    assert_eq!((ram.mem[0x01EF], ram.mem[0x01EE]), (0x04, 0x03));
    assert_eq!(cpu.step(&mut *ram), 4);
    assert_eq!(cpu.step(&mut *ram), 4);
    assert_eq!(cpu.x, 0x5A);
    assert_eq!(cpu.step(&mut *ram), 5);
    assert_eq!((cpu.pc, cpu.sp), (ORG + 3, 0xEF));
}

#[test]
fn tcall_and_pcall() {
    // TCALL 15 reads its vector at $FFC0.
    let (cpu, ram, cycles) = run(&[0xF1], |_, ram| {
        ram.mem[0xFFC0] = 0x00;
        ram.mem[0xFFC1] = 0x80;
    });
    assert_eq!((cpu.pc, cycles), (0x8000, 8));
    assert_eq!((ram.mem[0x01EF], ram.mem[0x01EE]), (0x04, 0x01));
    let (cpu, _, cycles) = run(&[0x4F, 0x40], |_, _| {});
    assert_eq!((cpu.pc, cycles), (0xFF40, 6));
}

#[test]
fn brk_and_reti() {
    let (cpu, ram, cycles) = run(&[0x0F], |cpu, ram| {
        cpu.psw = INTERRUPT | CARRY;
        ram.mem[0xFFDE] = 0x00;
        ram.mem[0xFFDF] = 0x90;
        // RETI at the handler.
        ram.mem[0x9000] = 0x7F;
    });
    assert_eq!((cpu.pc, cycles), (0x9000, 8));
    assert_eq!(cpu.psw, BREAK | CARRY);
    // Pushed PC is the byte after BRK, then the old PSW.
    assert_eq!(ram.mem[0x01EF], 0x04);
    assert_eq!(ram.mem[0x01EE], 0x01);
    assert_eq!(ram.mem[0x01ED], INTERRUPT | CARRY);
    let (mut cpu, mut ram) = (cpu, ram);
    assert_eq!(cpu.step(&mut *ram), 6);
    assert_eq!(
        (cpu.pc, cpu.psw, cpu.sp),
        (ORG + 1, INTERRUPT | CARRY, 0xEF)
    );
}

#[test]
fn jmp_indexed_indirect() {
    let (cpu, _, cycles) = run(&[0x1F, 0x00, 0x30], |cpu, ram| {
        cpu.x = 4;
        ram.mem[0x3004] = 0x34;
        ram.mem[0x3005] = 0x12;
    });
    assert_eq!((cpu.pc, cycles), (0x1234, 6));
}

// SLEEP and STOP.

#[test]
fn sleep_and_stop_halt_until_woken() {
    for (opcode, state) in [(0xEF, RunState::Sleeping), (0xFF, RunState::Stopped)] {
        let (mut cpu, mut ram) = setup(&[opcode, 0xE8, 0x42]);
        assert_eq!(cpu.step(&mut *ram), 3);
        assert_eq!((cpu.state, cpu.pc), (state, ORG + 1));
        for _ in 0..5 {
            assert_eq!(cpu.step(&mut *ram), 2);
        }
        assert_eq!(cpu.pc, ORG + 1);
        cpu.wake();
        cpu.step(&mut *ram);
        assert_eq!(cpu.a, 0x42);
    }
}
