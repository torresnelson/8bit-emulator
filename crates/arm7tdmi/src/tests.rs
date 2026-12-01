//! Unit tests: one or more per instruction group, on a flat RAM bus.

use super::*;

/// 64K of RAM mirrored over the address space, with an access log.
struct Ram {
    mem: [u8; 0x10000],
    reads: u32,
    writes: u32,
    fetches: u32,
    idles: u32,
}

impl Ram {
    fn new() -> Ram {
        Ram {
            mem: [0; 0x10000],
            reads: 0,
            writes: 0,
            fetches: 0,
            idles: 0,
        }
    }

    fn get(&self, addr: u32) -> u8 {
        self.mem[(addr & 0xFFFF) as usize]
    }

    fn set(&mut self, addr: u32, v: u8) {
        self.mem[(addr & 0xFFFF) as usize] = v;
    }

    fn word(&self, addr: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| self.get(addr + i)))
    }

    fn set_word(&mut self, addr: u32, v: u32) {
        for (i, b) in v.to_le_bytes().into_iter().enumerate() {
            self.set(addr + i as u32, b);
        }
    }

    fn arm(&mut self, addr: u32, program: &[u32]) {
        for (i, op) in program.iter().enumerate() {
            self.set_word(addr + 4 * i as u32, *op);
        }
    }

    fn thumb(&mut self, addr: u32, program: &[u16]) {
        for (i, op) in program.iter().enumerate() {
            let a = addr + 2 * i as u32;
            self.set(a, *op as u8);
            self.set(a + 1, (*op >> 8) as u8);
        }
    }
}

impl Bus for Ram {
    fn read8(&mut self, addr: u32) -> u8 {
        self.reads += 1;
        self.get(addr)
    }
    fn read16(&mut self, addr: u32) -> u16 {
        assert_eq!(addr & 1, 0, "unaligned read16");
        self.reads += 1;
        u16::from(self.get(addr)) | u16::from(self.get(addr + 1)) << 8
    }
    fn read32(&mut self, addr: u32) -> u32 {
        assert_eq!(addr & 3, 0, "unaligned read32");
        self.reads += 1;
        self.word(addr)
    }
    fn write8(&mut self, addr: u32, v: u8) {
        self.writes += 1;
        self.set(addr, v);
    }
    fn write16(&mut self, addr: u32, v: u16) {
        assert_eq!(addr & 1, 0, "unaligned write16");
        self.writes += 1;
        self.set(addr, v as u8);
        self.set(addr + 1, (v >> 8) as u8);
    }
    fn write32(&mut self, addr: u32, v: u32) {
        assert_eq!(addr & 3, 0, "unaligned write32");
        self.writes += 1;
        self.set_word(addr, v);
    }
    fn fetch16(&mut self, addr: u32) -> u16 {
        assert_eq!(addr & 1, 0, "unaligned fetch16");
        self.fetches += 1;
        u16::from(self.get(addr)) | u16::from(self.get(addr + 1)) << 8
    }
    fn fetch32(&mut self, addr: u32) -> u32 {
        assert_eq!(addr & 3, 0, "unaligned fetch32");
        self.fetches += 1;
        self.word(addr)
    }
    fn idle(&mut self, cycles: u32) {
        self.idles += cycles;
    }
}

const BASE: u32 = 0x1000;

/// A CPU in System mode (ARM) about to run `program` at `BASE`; the
/// pipeline is filled by the first step.
fn arm(program: &[u32]) -> (Cpu, Ram) {
    let mut ram = Ram::new();
    ram.arm(BASE, program);
    let mut cpu = Cpu::new();
    cpu.set_cpsr(Mode::System as u32);
    cpu.set_pc(BASE);
    (cpu, ram)
}

fn thumb(program: &[u16]) -> (Cpu, Ram) {
    let mut ram = Ram::new();
    ram.thumb(BASE, program);
    let mut cpu = Cpu::new();
    cpu.set_cpsr(Mode::System as u32 | psr::T);
    cpu.set_pc(BASE);
    (cpu, ram)
}

fn run(cpu: &mut Cpu, ram: &mut Ram, n: usize) -> u32 {
    (0..n).map(|_| cpu.step(ram)).sum()
}

fn flags(cpu: &Cpu) -> u32 {
    cpu.cpsr() >> 28
}

// ---- reset, pipeline, registers ----------------------------------------

#[test]
fn reset_state() {
    let cpu = Cpu::new();
    assert_eq!(cpu.mode(), Some(Mode::Supervisor));
    assert_eq!(cpu.cpsr() & (psr::I | psr::F | psr::T), psr::I | psr::F);
    assert_eq!(cpu.next_pc(), 0);
}

#[test]
fn skip_bios_state() {
    let mut cpu = Cpu::new();
    cpu.skip_bios();
    assert_eq!(cpu.mode(), Some(Mode::System));
    assert_eq!(cpu.cpsr(), 0x1F);
    assert_eq!(cpu.reg(13), 0x0300_7F00);
    assert_eq!(cpu.reg_in_mode(Mode::User, 13), 0x0300_7F00);
    assert_eq!(cpu.reg_in_mode(Mode::Irq, 13), 0x0300_7FA0);
    assert_eq!(cpu.reg_in_mode(Mode::Supervisor, 13), 0x0300_7FE0);
    assert_eq!(cpu.next_pc(), 0x0800_0000);
}

#[test]
fn pc_reads_plus_8_and_first_step_fills_pipeline() {
    // MOV r0, pc ; ADD r1, pc, r2, LSL r3 (register shift: PC + 12)
    let (mut cpu, mut ram) = arm(&[0xE1A0_000F, 0xE08F_1312]);
    assert_eq!(cpu.step(&mut ram), 3, "two refill fetches + one fetch");
    assert_eq!(cpu.reg(0), BASE + 8);
    assert_eq!(cpu.step(&mut ram), 2, "fetch + internal cycle");
    assert_eq!(cpu.reg(1), BASE + 4 + 12);
    assert_eq!(cpu.reg(15), BASE + 16);
    assert_eq!(cpu.next_pc(), BASE + 8);
}

#[test]
fn banked_registers_follow_mode() {
    let mut cpu = Cpu::new();
    cpu.set_cpsr(Mode::User as u32);
    for n in 0..15 {
        cpu.set_reg(n, 0x100 + n as u32);
    }
    cpu.set_cpsr(Mode::Fiq as u32);
    for n in 8..15 {
        assert_eq!(cpu.reg(n), 0, "fiq r{n} is banked");
        cpu.set_reg(n, 0xF00 + n as u32);
    }
    assert_eq!(cpu.reg(7), 0x107);
    cpu.set_cpsr(Mode::Irq as u32);
    assert_eq!(cpu.reg(12), 0x10C, "irq shares r8-r12 with user");
    assert_eq!(cpu.reg(13), 0, "irq has its own r13");
    assert_eq!(cpu.reg_in_mode(Mode::Fiq, 9), 0xF09);
    assert_eq!(cpu.reg_in_mode(Mode::User, 14), 0x10E);
    cpu.set_reg_in_mode(Mode::Supervisor, 13, 0x5555);
    cpu.set_cpsr(Mode::Supervisor as u32);
    assert_eq!(cpu.reg(13), 0x5555);
    cpu.set_cpsr(Mode::System as u32);
    assert_eq!(cpu.reg(13), 0x10D, "system uses the user bank");
}

// ---- barrel shifter and data processing ---------------------------------

#[test]
fn shifter_immediate_special_cases() {
    use alu::*;
    assert_eq!(shift_imm(LSL, 0x8000_0001, 0, true), (0x8000_0001, true));
    assert_eq!(shift_imm(LSL, 0x8000_0001, 1, false), (2, true));
    assert_eq!(shift_imm(LSR, 0x8000_0000, 0, false), (0, true), "LSR #32");
    assert_eq!(shift_imm(ASR, 0x8000_0000, 0, false), (u32::MAX, true));
    assert_eq!(shift_imm(ROR, 3, 0, true), (0x8000_0001, true), "RRX");
    assert_eq!(shift_imm(ROR, 3, 1, false), (0x8000_0001, true));
}

#[test]
fn shifter_register_special_cases() {
    use alu::*;
    assert_eq!(shift_reg(LSL, 5, 0, true), (5, true), "amount 0");
    assert_eq!(shift_reg(LSL, 1, 32, false), (0, true));
    assert_eq!(shift_reg(LSL, 1, 33, true), (0, false));
    assert_eq!(shift_reg(LSR, 0x8000_0000, 32, false), (0, true));
    assert_eq!(shift_reg(LSR, 0x8000_0000, 40, true), (0, false));
    assert_eq!(shift_reg(ASR, 0x8000_0000, 200, false), (u32::MAX, true));
    assert_eq!(shift_reg(ROR, 0x8000_0001, 32, false), (0x8000_0001, true));
    assert_eq!(
        shift_reg(ROR, 0x8000_0001, 0x104, false),
        (0x1800_0000, false)
    );
}

#[test]
fn add_sub_flags() {
    // ADDS r2, r0, r1 ; SUBS r3, r0, r1 ; RSCS r4, r0, r1 ; CMN r0, r0
    let (mut cpu, mut ram) = arm(&[0xE090_2001, 0xE050_3001, 0xE0F0_4001, 0xE170_0000]);
    cpu.set_reg(0, 0x7FFF_FFFF);
    cpu.set_reg(1, 1);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 0x8000_0000);
    assert_eq!(flags(&cpu), 0b1001, "N and V");
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(3), 0x7FFF_FFFE);
    assert_eq!(flags(&cpu), 0b0010, "C: no borrow");
    cpu.step(&mut ram);
    // RSC: 1 - 0x7FFFFFFF - !C(=0)
    assert_eq!(cpu.reg(4), 0x8000_0002);
    assert_eq!(flags(&cpu), 0b1000);
    cpu.step(&mut ram);
    assert_eq!(flags(&cpu), 0b1001, "CMN overflows");
}

#[test]
fn logical_ops_take_shifter_carry() {
    // MOVS r0, r1, LSR #1 ; ANDS r2, r1, #0x80000000 (rotated imm: C = bit 31)
    let (mut cpu, mut ram) = arm(&[0xE1B0_00A1, 0xE211_2102]);
    cpu.set_reg(1, 0x8000_0003);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(0), 0x4000_0001);
    assert_eq!(flags(&cpu), 0b0010);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 0x8000_0000);
    assert_eq!(flags(&cpu), 0b1010);
}

#[test]
fn conditions() {
    // MOVEQ r0, #1 ; MOVNE r1, #1 ; MOVGT r2, #1 ; MOVLE r3, #1
    let (mut cpu, mut ram) = arm(&[0x03A0_0001, 0x13A0_1001, 0xC3A0_2001, 0xD3A0_3001]);
    cpu.set_cpsr(cpu.cpsr() | psr::Z);
    run(&mut cpu, &mut ram, 4);
    assert_eq!(
        [cpu.reg(0), cpu.reg(1), cpu.reg(2), cpu.reg(3)],
        [1, 0, 0, 1]
    );
}

#[test]
fn movs_pc_lr_returns_from_exception() {
    // At 0x1000: MOVS pc, lr (in SVC, SPSR = Thumb user state)
    let (mut cpu, mut ram) = arm(&[0xE1B0_F00E]);
    ram.thumb(0x2000, &[0x2005]); // MOV r0, #5
    cpu.set_cpsr(Mode::Supervisor as u32);
    cpu.set_spsr(Mode::Supervisor, Mode::User as u32 | psr::T);
    cpu.set_reg(14, 0x2000);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::User));
    assert!(cpu.thumb());
    assert_eq!(cpu.next_pc(), 0x2000);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(0), 5);
}

// ---- branches ------------------------------------------------------------

#[test]
fn branch_and_link() {
    // BL +0x10 (to BASE + 8 + 0x10)
    let (mut cpu, mut ram) = arm(&[0xEB00_0004]);
    let cycles = cpu.step(&mut ram);
    assert_eq!(cycles, 2 + 3, "initial refill, then 2S + 1N");
    assert_eq!(cpu.next_pc(), BASE + 0x18);
    assert_eq!(cpu.reg(14), BASE + 4);
    // B -8 loops back on itself.
    let (mut cpu, mut ram) = arm(&[0xEAFF_FFFE]);
    run(&mut cpu, &mut ram, 3);
    assert_eq!(cpu.next_pc(), BASE);
}

#[test]
fn bx_switches_state() {
    // BX r0 -> Thumb at 0x2000: MOV r1, #7 ; BX r2 -> ARM at 0x3000
    let (mut cpu, mut ram) = arm(&[0xE12F_FF10]);
    ram.thumb(0x2000, &[0x2107, 0x4710]);
    ram.arm(0x3000, &[0xE3A0_3009]);
    cpu.set_reg(0, 0x2001);
    cpu.set_reg(2, 0x3000);
    cpu.step(&mut ram);
    assert!(cpu.thumb());
    assert_eq!(cpu.reg(15), 0x2004);
    run(&mut cpu, &mut ram, 2);
    assert!(!cpu.thumb());
    assert_eq!(cpu.next_pc(), 0x3000);
    cpu.step(&mut ram);
    assert_eq!((cpu.reg(1), cpu.reg(3)), (7, 9));
}

// ---- multiply ------------------------------------------------------------

#[test]
fn multiplies() {
    // MUL r2, r0, r1 ; MLA r3, r0, r1, r2 ; UMULL r4, r5, r0, r1 ;
    // SMLAL r4, r5, r0, r1
    let (mut cpu, mut ram) = arm(&[0xE002_0190, 0xE023_2190, 0xE085_4190, 0xE0E5_4190]);
    cpu.set_reg(0, 0xFFFF_FFFE);
    cpu.set_reg(1, 3);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 0xFFFF_FFFA);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(3), 0xFFFF_FFF4);
    let cycles = cpu.step(&mut ram);
    assert_eq!((cpu.reg(5), cpu.reg(4)), (2, 0xFFFF_FFFA));
    assert_eq!(cycles, 1 + 2, "fetch + m(1) + 1");
    cpu.step(&mut ram);
    // 2:FFFFFFFA + (-2 * 3)
    assert_eq!((cpu.reg(5), cpu.reg(4)), (2, 0xFFFF_FFF4));
}

#[test]
fn multiply_cycles_terminate_early() {
    assert_eq!(Cpu::multiply_cycles(0xFF, true), 1);
    assert_eq!(Cpu::multiply_cycles(0xFFFF_FF00, true), 1);
    assert_eq!(Cpu::multiply_cycles(0xFFFF_FF00, false), 4);
    assert_eq!(Cpu::multiply_cycles(0x1_0000, true), 3);
    assert_eq!(Cpu::multiply_cycles(0x8000_0000, true), 4);
}

#[test]
fn muls_sets_carry_from_booth_multiplier() {
    // Full 4-cycle multiply: C = (rs >> 30) == 0b10.
    assert!(mul_carry::simple(0x8000_0000));
    assert!(!mul_carry::simple(0xC000_0000));
    // Short multiply by 0 or 1 never sets carry.
    assert!(!mul_carry::lo(0x1234_5678, 1, 0));
}

// ---- single data transfer -------------------------------------------------

#[test]
fn ldr_misaligned_rotates() {
    // LDR r0, [r1] ; LDRB r2, [r1, #1] ; LDR r3, [r1, #-1]!
    let (mut cpu, mut ram) = arm(&[0xE591_0000, 0xE5D1_2001, 0xE531_3001]);
    ram.set_word(0x200, 0x4433_2211);
    cpu.set_reg(1, 0x201);
    let cycles = cpu.step(&mut ram);
    assert_eq!(cycles, 2 + 3, "refill + 1S + 1N + 1I");
    assert_eq!(cpu.reg(0), 0x1144_3322);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 0x33);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(3), 0x4433_2211);
    assert_eq!(cpu.reg(1), 0x200, "pre-indexed write-back");
}

#[test]
fn str_post_index_and_pc_plus_12() {
    // STR pc, [r1], #4 ; STRB r2, [r1]
    let (mut cpu, mut ram) = arm(&[0xE481_F004, 0xE5C1_2000]);
    cpu.set_reg(1, 0x200);
    cpu.set_reg(2, 0xABCD);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(ram.word(0x200), BASE + 12);
    assert_eq!(ram.get(0x204), 0xCD);
    assert_eq!(cpu.reg(1), 0x204);
}

#[test]
fn ldr_into_pc_branches() {
    // LDR pc, [r1]
    let (mut cpu, mut ram) = arm(&[0xE591_F000]);
    ram.set_word(0x200, 0x3000);
    cpu.set_reg(1, 0x200);
    let cycles = cpu.step(&mut ram);
    assert_eq!(cycles, 2 + 5, "refill + 1S + 1N + 1I + refill");
    assert_eq!(cpu.next_pc(), 0x3000);
}

#[test]
fn halfword_and_signed_loads() {
    // LDRH r0, [r1] ; LDRH r2, [r1, #1] ; LDRSB r3, [r1, #1] ;
    // LDRSH r4, [r1] ; LDRSH r5, [r1, #1] ; STRH r1, [r6, #2]!
    let (mut cpu, mut ram) = arm(&[
        0xE1D1_00B0,
        0xE1D1_20B1,
        0xE1D1_30D1,
        0xE1D1_40F0,
        0xE1D1_50F1,
        0xE1E6_10B2,
    ]);
    ram.set_word(0x200, 0x0000_80F0);
    cpu.set_reg(1, 0x200);
    cpu.set_reg(6, 0x300);
    run(&mut cpu, &mut ram, 6);
    assert_eq!(cpu.reg(0), 0x80F0);
    assert_eq!(cpu.reg(2), 0xF000_0080, "misaligned LDRH rotates");
    assert_eq!(cpu.reg(3), 0xFFFF_FF80);
    assert_eq!(cpu.reg(4), 0xFFFF_80F0);
    assert_eq!(cpu.reg(5), 0xFFFF_FF80, "misaligned LDRSH loads a byte");
    assert_eq!(cpu.reg(6), 0x302);
    assert_eq!(ram.word(0x300), 0x0200_0000);
}

#[test]
fn swap_word_and_byte() {
    // SWP r0, r1, [r2] ; SWPB r3, r4, [r2]
    let (mut cpu, mut ram) = arm(&[0xE102_0091, 0xE142_3094]);
    ram.set_word(0x200, 0x1122_3344);
    cpu.set_reg(1, 0xAABB_CCDD);
    cpu.set_reg(2, 0x200);
    cpu.set_reg(4, 0x55);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(cpu.reg(0), 0x1122_3344);
    assert_eq!(cpu.reg(3), 0xDD);
    assert_eq!(ram.word(0x200), 0xAABB_CC55);
}

// ---- block transfer ----------------------------------------------------------

#[test]
fn stm_ldm_with_writeback() {
    // STMDB r13!, {r0, r1, r14} ; LDMIA r13!, {r2, r3, r4}
    let (mut cpu, mut ram) = arm(&[0xE92D_4003, 0xE8BD_001C]);
    cpu.set_reg(13, 0x400);
    cpu.set_reg(0, 10);
    cpu.set_reg(1, 11);
    cpu.set_reg(14, 12);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(
        [ram.word(0x3F4), ram.word(0x3F8), ram.word(0x3FC)],
        [10, 11, 12]
    );
    assert_eq!([cpu.reg(2), cpu.reg(3), cpu.reg(4)], [10, 11, 12]);
    assert_eq!(cpu.reg(13), 0x400);
}

#[test]
fn stm_base_in_list_stores_old_base_only_when_first() {
    // STMIA r1!, {r1, r2} ; STMIA r3!, {r0, r3}
    let (mut cpu, mut ram) = arm(&[0xE8A1_0006, 0xE8A3_0009]);
    cpu.set_reg(1, 0x200);
    cpu.set_reg(3, 0x300);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(ram.word(0x200), 0x200, "first: old base");
    assert_eq!(ram.word(0x304), 0x308, "not first: new base");
}

#[test]
fn ldm_base_in_list_load_wins() {
    // LDMIA r1!, {r0, r1}
    let (mut cpu, mut ram) = arm(&[0xE8B1_0003]);
    ram.set_word(0x200, 7);
    ram.set_word(0x204, 0x1234);
    cpu.set_reg(1, 0x200);
    cpu.step(&mut ram);
    assert_eq!((cpu.reg(0), cpu.reg(1)), (7, 0x1234));
}

#[test]
fn ldm_stm_empty_list_transfers_pc() {
    // STMIA r0!, {} ; STMDA r1!, {}
    let (mut cpu, mut ram) = arm(&[0xE8A0_0000, 0xE821_0000]);
    cpu.set_reg(0, 0x200);
    cpu.set_reg(1, 0x400);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(ram.word(0x200), BASE + 12);
    assert_eq!(cpu.reg(0), 0x240);
    assert_eq!(ram.word(0x400 - 0x3C), BASE + 16);
    assert_eq!(cpu.reg(1), 0x3C0);
}

#[test]
fn stm_user_bank_and_ldm_spsr_restore() {
    // In IRQ mode: STMIA r0, {r13, r14}^ ; LDMIA r1, {r2, pc}^
    let (mut cpu, mut ram) = arm(&[0xE8C0_6000, 0xE8D1_8004]);
    ram.arm(0x3000, &[0]);
    ram.set_word(0x300, 0x99);
    ram.set_word(0x304, 0x3000);
    cpu.set_reg(13, 0xAAAA);
    cpu.set_reg(14, 0xBBBB);
    cpu.set_cpsr(Mode::Irq as u32);
    cpu.set_reg(13, 0x1111);
    cpu.set_spsr(Mode::Irq, Mode::System as u32 | psr::Z);
    cpu.set_reg(0, 0x200);
    cpu.set_reg(1, 0x300);
    run(&mut cpu, &mut ram, 2);
    assert_eq!([ram.word(0x200), ram.word(0x204)], [0xAAAA, 0xBBBB]);
    assert_eq!(cpu.mode(), Some(Mode::System));
    assert_eq!(cpu.cpsr() & psr::Z, psr::Z);
    assert_eq!(cpu.reg(2), 0x99);
    assert_eq!(cpu.next_pc(), 0x3000);
    assert_eq!(cpu.reg_in_mode(Mode::Irq, 13), 0x1111);
}

// ---- PSR transfer ------------------------------------------------------------

#[test]
fn mrs_msr() {
    // MRS r0, cpsr ; MSR cpsr_c, #0x12 ; MRS r1, spsr ; MSR spsr_f, r2
    let (mut cpu, mut ram) = arm(&[0xE10F_0000, 0xE321_F012, 0xE14F_1000, 0xE168_F002]);
    cpu.set_spsr(Mode::Irq, 0x1234_0010);
    cpu.set_reg(2, 0xF000_0000);
    run(&mut cpu, &mut ram, 4);
    assert_eq!(cpu.reg(0), 0x1F);
    assert_eq!(cpu.mode(), Some(Mode::Irq));
    assert_eq!(cpu.reg_in_mode(Mode::Irq, 1), 0x1234_0010);
    assert_eq!(cpu.spsr(Mode::Irq), Some(0xF034_0010));
}

#[test]
fn msr_in_user_mode_only_writes_flags() {
    // MSR cpsr_fc, r0
    let (mut cpu, mut ram) = arm(&[0xE129_F000]);
    cpu.set_cpsr(Mode::User as u32);
    cpu.set_reg(0, 0xA000_00D3);
    cpu.step(&mut ram);
    assert_eq!(cpu.cpsr(), 0xA000_0010);
}

/// A [`Ram`] that records the addresses its stores were given.
struct StoreLog {
    ram: Ram,
    stores: [Option<u32>; 2],
}

impl Bus for StoreLog {
    fn read8(&mut self, addr: u32) -> u8 {
        self.ram.read8(addr)
    }
    fn read16(&mut self, addr: u32) -> u16 {
        self.ram.read16(addr)
    }
    fn read32(&mut self, addr: u32) -> u32 {
        self.ram.read32(addr)
    }
    fn write8(&mut self, addr: u32, v: u8) {
        self.ram.write8(addr, v)
    }
    fn write16(&mut self, addr: u32, v: u16) {
        self.ram.write16(addr, v)
    }
    fn write32(&mut self, addr: u32, v: u32) {
        self.ram.write32(addr, v)
    }
    fn store16(&mut self, addr: u32, v: u16) {
        self.stores[0] = Some(addr);
        self.ram.write16(addr & !1, v);
    }
    fn store32(&mut self, addr: u32, v: u32) {
        self.stores[1] = Some(addr);
        self.ram.write32(addr & !3, v);
    }
}

#[test]
fn stores_pass_the_unaligned_address() {
    let (mut cpu, ram) = arm(&[
        0xE1C1_00B1, // strh r0, [r1, #1]
        0xE581_0002, // str r0, [r1, #2]
    ]);
    let mut bus = StoreLog {
        ram,
        stores: [None; 2],
    };
    cpu.set_reg(0, 0xAABB_CCDD);
    cpu.set_reg(1, 0x2000);
    cpu.step(&mut bus);
    cpu.step(&mut bus);
    assert_eq!(bus.stores, [Some(0x2001), Some(0x2002)]);
    // The default methods (used by `Ram`) store aligned.
    let (mut cpu, mut ram) = arm(&[0xE1C1_00B1]);
    cpu.set_reg(0, 0xAABB);
    cpu.set_reg(1, 0x2000);
    cpu.step(&mut ram);
    assert_eq!(ram.word(0x2000), 0xAABB);
}

// ---- exceptions and interrupts ----------------------------------------------

#[test]
fn swi_enters_supervisor() {
    let (mut cpu, mut ram) = arm(&[0xEF00_0042]);
    cpu.set_cpsr(Mode::User as u32 | psr::C);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::Supervisor));
    assert_eq!(cpu.cpsr() & psr::I, psr::I);
    assert_eq!(cpu.spsr(Mode::Supervisor), Some(Mode::User as u32 | psr::C));
    assert_eq!(cpu.reg(14), BASE + 4);
    assert_eq!(cpu.next_pc(), 0x08);
}

#[test]
fn undefined_instruction_and_coprocessor_trap() {
    for op in [0xE600_0010, 0xEE00_0000, 0xED90_0000] {
        let (mut cpu, mut ram) = arm(&[op]);
        cpu.step(&mut ram);
        assert_eq!(cpu.mode(), Some(Mode::Undefined), "{op:08X}");
        assert_eq!(cpu.reg(14), BASE + 4);
        assert_eq!(cpu.next_pc(), 0x04);
    }
}

#[test]
fn irq_respects_i_flag_and_returns() {
    // NOP-like MOVs; IRQ handler at 0x18: SUBS pc, lr, #4
    let (mut cpu, mut ram) = arm(&[0xE3A0_0001, 0xE3A0_1002, 0xE3A0_2003]);
    ram.arm(0x18, &[0xE25E_F004]);
    cpu.set_cpsr(Mode::System as u32 | psr::I);
    cpu.step(&mut ram);
    cpu.set_irq_line(true);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::System), "masked");
    cpu.set_cpsr(Mode::System as u32);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::Irq));
    assert_eq!(cpu.reg(14), BASE + 8 + 4, "next instruction + 4");
    assert_eq!(cpu.spsr(Mode::Irq), Some(Mode::System as u32));
    cpu.set_irq_line(false);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::System));
    assert_eq!(cpu.next_pc(), BASE + 8);
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 3);
}

#[test]
fn irq_from_thumb_saves_return_address() {
    let (mut cpu, mut ram) = thumb(&[0x2001, 0x2102]);
    cpu.set_cpsr(Mode::System as u32 | psr::T);
    cpu.step(&mut ram);
    cpu.set_irq_line(true);
    cpu.step(&mut ram);
    assert!(!cpu.thumb());
    assert_eq!(cpu.reg(14), BASE + 2 + 4);
    assert_eq!(cpu.spsr(Mode::Irq), Some(Mode::System as u32 | psr::T));
}

#[test]
fn fiq_banks_r8_to_r12() {
    let (mut cpu, mut ram) = arm(&[0xE3A0_8001]);
    cpu.set_reg(8, 0x88);
    cpu.set_fiq_line(true);
    cpu.set_cpsr(Mode::System as u32);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::Fiq));
    assert_eq!(cpu.cpsr() & (psr::I | psr::F), psr::I | psr::F);
    assert_eq!(cpu.reg(8), 0);
    assert_eq!(cpu.reg_in_mode(Mode::User, 8), 0x88);
}

#[test]
fn raise_aborts() {
    let (mut cpu, mut ram) = arm(&[0xE3A0_0001]);
    cpu.step(&mut ram);
    cpu.raise(Exception::DataAbort);
    assert_eq!(cpu.mode(), Some(Mode::Abort));
    assert_eq!(cpu.reg(14), BASE + 4 + 8);
    cpu.step(&mut ram);
    assert_eq!(cpu.next_pc(), 0x10 + 4);
    let (mut cpu, mut ram) = arm(&[0xE3A0_0001]);
    cpu.step(&mut ram);
    cpu.raise(Exception::PrefetchAbort);
    assert_eq!(cpu.reg(14), BASE + 4 + 4);
    assert_eq!(cpu.next_pc(), 0x0C);
}

#[test]
fn halt_until_irq_line() {
    let (mut cpu, mut ram) = arm(&[0xE3A0_0001, 0xE3A0_1001]);
    cpu.set_cpsr(Mode::System as u32 | psr::I);
    cpu.step(&mut ram);
    cpu.halt();
    let idles = ram.idles;
    assert_eq!(cpu.step(&mut ram), 1);
    assert_eq!(ram.idles, idles + 1);
    assert!(cpu.is_halted());
    cpu.set_irq_line(true);
    cpu.step(&mut ram);
    assert!(!cpu.is_halted());
    assert_eq!(
        cpu.reg(1),
        1,
        "IRQs masked: continues with the next instruction"
    );
    cpu.halt();
    cpu.wake();
    assert!(!cpu.is_halted());
}

// ---- Thumb -----------------------------------------------------------------------

#[test]
fn thumb_alu_and_immediates() {
    // MOV r0, #200 ; ADD r0, #100 ; LSL r1, r0, #24 ; CMP r0, #44 ;
    // NEG r2, r0 ; MUL r2, r0
    let (mut cpu, mut ram) = thumb(&[0x20C8, 0x3064, 0x0601, 0x282C, 0x4242, 0x4342]);
    run(&mut cpu, &mut ram, 3);
    assert_eq!(cpu.reg(0), 300);
    assert_eq!(cpu.reg(1), 0x2C00_0000);
    assert_eq!(flags(&cpu) & 0b0010, 0b0010, "LSL carry out");
    cpu.step(&mut ram);
    assert_eq!(flags(&cpu), 0b0010, "300 > 44: C set");
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 300u32.wrapping_neg());
    cpu.step(&mut ram);
    assert_eq!(cpu.reg(2), 300u32.wrapping_neg().wrapping_mul(300));
}

#[test]
fn thumb_loads_stores() {
    // LDR r0, [pc, #4] ; STR r0, [r1, #4] ; LDRH r2, [r1, #4] ;
    // LDRSB r3, [r1, r4] ; (literal at BASE + 8)
    let (mut cpu, mut ram) = thumb(&[0x4801, 0x6048, 0x888A, 0x570B, 0, 0, 0]);
    ram.set_word(BASE + 8, 0x1234_8678);
    cpu.set_reg(1, 0x200);
    cpu.set_reg(4, 5);
    run(&mut cpu, &mut ram, 4);
    assert_eq!(cpu.reg(0), 0x1234_8678);
    assert_eq!(ram.word(0x204), 0x1234_8678);
    assert_eq!(cpu.reg(2), 0x8678);
    assert_eq!(cpu.reg(3), 0xFFFF_FF86);
}

#[test]
fn thumb_push_pop_and_bl() {
    // BL +4 (two halves) ; (skipped) ; target: PUSH {r0, lr} ; POP {r1, pc}
    let (mut cpu, mut ram) = thumb(&[0xF000, 0xF802, 0, 0, 0xB501, 0xBD02]);
    cpu.set_reg(13, 0x400);
    cpu.set_reg(0, 0x77);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(cpu.reg(14), (BASE + 4) | 1);
    assert_eq!(cpu.next_pc(), BASE + 8);
    run(&mut cpu, &mut ram, 2);
    assert_eq!(cpu.reg(13), 0x400);
    assert_eq!(cpu.reg(1), 0x77);
    assert_eq!(cpu.next_pc(), BASE + 4, "POP {{pc}} clears bit 0");
    assert!(cpu.thumb());
}

#[test]
fn thumb_hi_registers_and_branches() {
    // MOV r8, r0 ; ADD r8, r8 ; CMP r8, r0 ; B +2 ; (skipped) ; BEQ -> no
    let (mut cpu, mut ram) = thumb(&[0x4680, 0x44C0, 0x4580, 0xE000, 0, 0xD0FF]);
    cpu.set_reg(0, 5);
    run(&mut cpu, &mut ram, 3);
    assert_eq!(cpu.reg(8), 10);
    assert_eq!(flags(&cpu), 0b0010);
    let cycles = cpu.step(&mut ram);
    assert_eq!(cycles, 3);
    assert_eq!(cpu.next_pc(), BASE + 10);
    assert_eq!(cpu.step(&mut ram), 1, "BEQ not taken");
}

#[test]
fn thumb_swi_and_ldmia() {
    // LDMIA r0!, {r1, r2} ; SWI 5
    let (mut cpu, mut ram) = thumb(&[0xC806, 0xDF05]);
    ram.set_word(0x200, 1);
    ram.set_word(0x204, 2);
    cpu.set_reg(0, 0x200);
    run(&mut cpu, &mut ram, 2);
    assert_eq!((cpu.reg(1), cpu.reg(2)), (1, 2));
    assert_eq!(cpu.reg_in_mode(Mode::User, 0), 0x208);
    assert_eq!(cpu.mode(), Some(Mode::Supervisor));
    assert!(!cpu.thumb());
    assert_eq!(cpu.reg(14), BASE + 4);
}

#[test]
fn thumb_undefined_traps() {
    let (mut cpu, mut ram) = thumb(&[0xE800]);
    cpu.step(&mut ram);
    assert_eq!(cpu.mode(), Some(Mode::Undefined));
    assert_eq!(cpu.reg(14), BASE + 2);
}

#[test]
fn every_opcode_steps_without_panicking() {
    // A coarse sweep over the decode space in both states with random
    // register contents: no input may panic.
    let mut ram = Ram::new();
    let mut x: u32 = 0x1234_5678;
    for i in 0..200_000u32 {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let mut cpu = Cpu::new();
        let mode = [0x10, 0x11, 0x12, 0x13, 0x17, 0x1B, 0x1F, 0x05][(i & 7) as usize];
        cpu.set_cpsr(x & 0xF000_0000 | mode | if i & 8 != 0 { psr::T } else { 0 });
        for n in 0..15 {
            cpu.set_reg(n, x.rotate_left(n as u32 * 3));
        }
        cpu.set_pipeline([x, x.rotate_left(16)]);
        cpu.step(&mut ram);
        cpu.step(&mut ram);
    }
}
