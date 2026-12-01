extern crate std;

use std::vec;
use std::vec::Vec;

use super::*;

/// Flat 16 MB RAM that counts internal cycles and logs writes.
#[derive(Clone)]
struct Ram {
    mem: Vec<u8>,
    idles: u32,
    writes: Vec<(u32, u8)>,
}

impl Ram {
    fn new() -> Self {
        Ram {
            mem: vec![0; 1 << 24],
            idles: 0,
            writes: Vec::new(),
        }
    }

    fn load(&mut self, addr: u32, bytes: &[u8]) {
        let start = addr as usize;
        self.mem[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn get16(&self, addr: u32) -> u16 {
        u16::from_le_bytes([self.mem[addr as usize], self.mem[addr as usize + 1]])
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u32) -> u8 {
        assert!(addr <= ADDR_MASK);
        self.mem[addr as usize]
    }

    fn write(&mut self, addr: u32, value: u8) {
        assert!(addr <= ADDR_MASK);
        self.mem[addr as usize] = value;
        self.writes.push((addr, value));
    }

    fn idle(&mut self, addr: u32) {
        assert!(addr <= ADDR_MASK);
        self.idles += 1;
    }
}

const ORG: u32 = 0x00_8000;

/// Emulation-mode CPU (power-on state) with `program` at `$00:8000`.
fn setup(program: &[u8]) -> (Cpu, Ram) {
    let mut bus = Ram::new();
    bus.load(ORG, program);
    let mut cpu = Cpu::new();
    cpu.pc = ORG as u16;
    (cpu, bus)
}

/// Native-mode CPU with 16-bit A and X/Y (`P = $04`).
fn setup_native(program: &[u8]) -> (Cpu, Ram) {
    let (mut cpu, bus) = setup(program);
    cpu.e = false;
    cpu.p = IRQ_DISABLE;
    (cpu, bus)
}

/// Runs `n` steps and returns the cycles of the last one.
fn run(cpu: &mut Cpu, bus: &mut Ram, n: usize) -> u32 {
    let mut last = 0;
    for _ in 0..n {
        last = cpu.step(bus);
    }
    last
}

// ---- Reset and modes ----

#[test]
fn reset_loads_vector_and_enters_emulation_mode() {
    let mut bus = Ram::new();
    bus.load(0xFFFC, &[0x34, 0x12]);
    let mut cpu = Cpu::new();
    cpu.e = false;
    cpu.p = DECIMAL;
    cpu.x = 0x1234;
    cpu.s = 0x1FF0;
    cpu.d = 0x2000;
    cpu.dbr = 0x7E;
    cpu.pbr = 0x12;
    let cycles = cpu.reset(&mut bus);
    assert_eq!(cycles, 7);
    assert_eq!(cpu.pc, 0x1234);
    assert!(cpu.e);
    assert_eq!(cpu.p & (MEMORY_8 | INDEX_8 | IRQ_DISABLE | DECIMAL), 0x34);
    assert_eq!(
        (cpu.x, cpu.s, cpu.d, cpu.dbr, cpu.pbr),
        (0x34, 0x01F0, 0, 0, 0)
    );
    assert_eq!(cpu.run_state(), RunState::Running);
}

#[test]
fn xce_rep_sep_switch_widths() {
    // CLC; XCE; REP #$30; LDA #$1234; LDX #$5678; SEP #$10; SEC; XCE
    let (mut cpu, mut bus) = setup(&[
        0x18, 0xFB, 0xC2, 0x30, 0xA9, 0x34, 0x12, 0xA2, 0x78, 0x56, 0xE2, 0x10, 0x38, 0xFB,
    ]);
    run(&mut cpu, &mut bus, 2);
    assert!(!cpu.e);
    assert!(cpu.flag(CARRY), "XCE moves the old E into C");
    assert_eq!(run(&mut cpu, &mut bus, 1), 3, "REP is 3 cycles");
    assert_eq!(run(&mut cpu, &mut bus, 1), 3, "16-bit LDA # is 3 cycles");
    assert_eq!(cpu.a, 0x1234);
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.x, 0x5678);
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.x, 0x78, "setting X clears the index high byte");
    run(&mut cpu, &mut bus, 2);
    assert!(cpu.e);
    assert_eq!(cpu.p & (MEMORY_8 | INDEX_8), MEMORY_8 | INDEX_8);
    assert_eq!(cpu.a, 0x1234, "B survives the switch");
}

#[test]
fn emulation_mode_cannot_clear_m_and_x() {
    let (mut cpu, mut bus) = setup(&[0xC2, 0x30]);
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.p & 0x30, 0x30);
}

// ---- Loads, stores and addressing ----

#[test]
fn lda_immediate_8bit_keeps_b() {
    let (mut cpu, mut bus) = setup(&[0xA9, 0x80]);
    cpu.a = 0x1200;
    assert_eq!(run(&mut cpu, &mut bus, 1), 2);
    assert_eq!(cpu.a, 0x1280);
    assert!(cpu.flag(NEGATIVE));
}

#[test]
fn abs_x_penalty_on_page_cross_or_16bit_index() {
    // LDA $10F0,X with X = $20 crosses a page in 8-bit index mode.
    let (mut cpu, mut bus) = setup(&[0xBD, 0xF0, 0x10, 0xBD, 0x00, 0x10]);
    cpu.x = 0x20;
    bus.load(0x1110, &[0x42]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.a & 0xFF, 0x42);
    assert_eq!(run(&mut cpu, &mut bus, 1), 4, "no cross, 8-bit index");

    let (mut cpu, mut bus) = setup_native(&[0xBD, 0x00, 0x10]);
    cpu.p |= MEMORY_8;
    cpu.x = 0x0001;
    assert_eq!(run(&mut cpu, &mut bus, 1), 5, "16-bit index always pays");
}

#[test]
fn data_addresses_carry_into_the_next_bank() {
    // LDA $FFFF (16-bit) with DBR = $12 reads $12:FFFF and $13:0000.
    let (mut cpu, mut bus) = setup_native(&[0xAD, 0xFF, 0xFF, 0xBF, 0xFF, 0xFF, 0x12]);
    cpu.dbr = 0x12;
    bus.load(0x12_FFFF, &[0x34, 0x12]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.a, 0x1234);
    // LDA $12FFFF,X with X = 2 reads $13:0001.
    cpu.x = 2;
    bus.load(0x13_0001, &[0xCD, 0xAB]);
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.a, 0xABCD);
}

#[test]
fn direct_page_penalty_and_bank0_wrap() {
    // LDA $FF (16-bit) with D = $FF01 reads $00:0000 and $00:0001.
    let (mut cpu, mut bus) = setup_native(&[0xA5, 0xFF]);
    cpu.d = 0xFF01;
    bus.load(0x0000, &[0x78, 0x56]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5, "2 + 2 data + DL != 0");
    assert_eq!(cpu.a, 0x5678);
}

#[test]
fn emulation_direct_page_wraps_inside_the_page_when_dl_is_zero() {
    // LDA $F0,X with D = $0200, X = $20 reads $0210, not $0310.
    let (mut cpu, mut bus) = setup(&[0xB5, 0xF0]);
    cpu.d = 0x0200;
    cpu.x = 0x20;
    bus.load(0x0210, &[0x11]);
    bus.load(0x0310, &[0x22]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    assert_eq!(cpu.a & 0xFF, 0x11);

    // With DL != 0 the same access does not wrap.
    let (mut cpu, mut bus) = setup(&[0xB5, 0xF0]);
    cpu.d = 0x0201;
    cpu.x = 0x20;
    bus.load(0x0311, &[0x33]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.a & 0xFF, 0x33);
}

#[test]
fn indirect_long_and_stack_relative() {
    // LDA [$10],Y; LDA $03,S
    let (mut cpu, mut bus) = setup_native(&[0xB7, 0x10, 0xA3, 0x03]);
    cpu.y = 0x0002;
    cpu.s = 0x01F0;
    bus.load(0x0010, &[0x00, 0x20, 0x7E]);
    bus.load(0x7E_2002, &[0xEF, 0xBE]);
    bus.load(0x01F3, &[0x0D, 0xF0]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 7);
    assert_eq!(cpu.a, 0xBEEF);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.a, 0xF00D);
}

#[test]
fn stores_write_at_register_width() {
    // STA $2000; STX $2002; STZ $2004
    let (mut cpu, mut bus) = setup_native(&[0x8D, 0x00, 0x20, 0x8E, 0x02, 0x20, 0x9C, 0x04, 0x20]);
    cpu.p |= INDEX_8;
    cpu.a = 0xA1B2;
    cpu.x = 0x33;
    bus.load(0x2003, &[0x99]);
    bus.load(0x2004, &[0x55, 0x66]);
    run(&mut cpu, &mut bus, 3);
    assert_eq!(bus.get16(0x2000), 0xA1B2);
    assert_eq!(bus.get16(0x2002), 0x9933, "8-bit STX leaves the next byte");
    assert_eq!(bus.get16(0x2004), 0);
}

// ---- ALU ----

#[test]
fn adc_binary_16bit_flags() {
    let (mut cpu, mut bus) = setup_native(&[0x69, 0x01, 0x00, 0x69, 0x00, 0x80]);
    cpu.a = 0x7FFF;
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.a, 0x8000);
    assert!(cpu.flag(OVERFLOW) && cpu.flag(NEGATIVE) && !cpu.flag(CARRY));
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.a, 0x0000);
    assert!(cpu.flag(CARRY) && cpu.flag(ZERO) && cpu.flag(OVERFLOW));
}

#[test]
fn adc_sbc_decimal_both_widths() {
    // SED; ADC #$0001 (16-bit): 9999 + 1 = 0000 carry.
    let (mut cpu, mut bus) = setup_native(&[0xF8, 0x69, 0x01, 0x00, 0x38, 0xE9, 0x01, 0x00]);
    cpu.a = 0x9999;
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.a, 0x0000);
    assert!(cpu.flag(CARRY) && cpu.flag(ZERO));
    // SEC; SBC #$0001: 0000 - 1 = 9999 borrow.
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.a, 0x9999);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));

    // 8-bit: 0x58 + 0x46 + 1 = 0x05 carry.
    let (mut cpu, mut bus) = setup(&[0xF8, 0x38, 0x69, 0x46]);
    cpu.a = 0x0058;
    run(&mut cpu, &mut bus, 3);
    assert_eq!(cpu.a, 0x0005);
    assert!(cpu.flag(CARRY));
}

#[test]
fn compare_and_bit() {
    // CPX #$1000 (16-bit) with X = $0FFF; BIT #$8000 with A = $00FF.
    let (mut cpu, mut bus) = setup_native(&[0xE0, 0x00, 0x10, 0x89, 0x00, 0x80]);
    cpu.x = 0x0FFF;
    cpu.a = 0x00FF;
    run(&mut cpu, &mut bus, 1);
    assert!(!cpu.flag(CARRY) && cpu.flag(NEGATIVE));
    run(&mut cpu, &mut bus, 1);
    assert!(cpu.flag(ZERO));
    assert!(cpu.flag(NEGATIVE), "BIT # leaves N alone");
}

// ---- Read-modify-write ----

#[test]
fn rmw_16bit_and_emulation_cycles() {
    // INC $2000 (16-bit): $00FF -> $0100, 8 cycles (6 + 2 for 16-bit).
    let (mut cpu, mut bus) = setup_native(&[0xEE, 0x00, 0x20]);
    bus.load(0x2000, &[0xFF, 0x00]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 8);
    assert_eq!(bus.get16(0x2000), 0x0100);
    assert_eq!(
        bus.writes,
        [(0x2001, 0x01), (0x2000, 0x00)],
        "high byte first"
    );

    // ASL $10 in emulation: the dummy write is an internal cycle.
    let (mut cpu, mut bus) = setup(&[0x06, 0x10]);
    bus.load(0x0010, &[0x81]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(bus.mem[0x10], 0x02);
    assert!(cpu.flag(CARRY));
    assert_eq!(bus.writes.len(), 1);
}

#[test]
fn tsb_trb_set_z_from_a_and_memory() {
    let (mut cpu, mut bus) = setup(&[0x04, 0x10, 0x14, 0x10]);
    cpu.a = 0x0F;
    bus.load(0x0010, &[0xF0]);
    run(&mut cpu, &mut bus, 1);
    assert_eq!(bus.mem[0x10], 0xFF);
    assert!(cpu.flag(ZERO));
    run(&mut cpu, &mut bus, 1);
    assert_eq!(bus.mem[0x10], 0xF0);
    assert!(!cpu.flag(ZERO));
}

// ---- Transfers ----

#[test]
fn transfers_follow_destination_width() {
    // TAX with 16-bit index and 8-bit A copies all of C.
    let (mut cpu, mut bus) = setup_native(&[0xAA, 0xEB, 0x1B]);
    cpu.p |= MEMORY_8;
    cpu.a = 0x1280;
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.x, 0x1280);
    // XBA swaps and sets N/Z from the new low byte.
    assert_eq!(run(&mut cpu, &mut bus, 1), 3);
    assert_eq!(cpu.a, 0x8012);
    assert!(!cpu.flag(NEGATIVE));
    // TCS in native mode is 16-bit.
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.s, 0x8012);
}

#[test]
fn tcs_in_emulation_keeps_page_one() {
    let (mut cpu, mut bus) = setup(&[0x1B]);
    cpu.a = 0x1234;
    run(&mut cpu, &mut bus, 1);
    assert_eq!(cpu.s, 0x0134);
}

// ---- Stack ----

#[test]
fn emulation_stack_wraps_inside_page_one() {
    // PHA; PHA with S = $0100 writes $0100 then $01FF.
    let (mut cpu, mut bus) = setup(&[0x48, 0x48]);
    cpu.s = 0x0100;
    cpu.a = 0x55;
    run(&mut cpu, &mut bus, 2);
    assert_eq!(bus.writes, [(0x0100, 0x55), (0x01FF, 0x55)]);
    assert_eq!(cpu.s, 0x01FE);
}

#[test]
fn new_stack_instructions_leave_page_one_in_emulation() {
    // PEA $1234 with S = $0100 writes $0100 and $00FF, then S = $01FE.
    let (mut cpu, mut bus) = setup(&[0xF4, 0x34, 0x12]);
    cpu.s = 0x0100;
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(bus.writes, [(0x0100, 0x12), (0x00FF, 0x34)]);
    assert_eq!(cpu.s, 0x01FE);
}

#[test]
fn phd_pld_plb_phk() {
    // PHD; PLD; PHK; PLB
    let (mut cpu, mut bus) = setup_native(&[0x0B, 0x2B, 0x4B, 0xAB]);
    cpu.s = 0x1FFF;
    cpu.d = 0x8000;
    cpu.pbr = 0x00;
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    cpu.d = 0;
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.d, 0x8000);
    assert!(cpu.flag(NEGATIVE));
    assert_eq!(run(&mut cpu, &mut bus, 1), 3);
    cpu.dbr = 0x55;
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    assert_eq!(cpu.dbr, 0);
    assert!(cpu.flag(ZERO));
    assert_eq!(cpu.s, 0x1FFF);
}

#[test]
fn pha_pla_16bit() {
    let (mut cpu, mut bus) = setup_native(&[0x48, 0x68]);
    cpu.s = 0x1FFF;
    cpu.a = 0xBEEF;
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    cpu.a = 0;
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.a, 0xBEEF);
}

// ---- Branches, jumps and calls ----

#[test]
fn branch_cycles_native_and_emulation() {
    // BRA -3 from $8100 lands on $80FF, across a page: 4 cycles in
    // emulation mode, 3 in native mode.
    let mut bus = Ram::new();
    bus.load(0x8100, &[0x80, 0xFD]);
    let mut cpu = Cpu::new();
    cpu.pc = 0x8100;
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    assert_eq!(cpu.pc, 0x80FF);
    let mut cpu = Cpu::new();
    cpu.e = false;
    cpu.pc = 0x8100;
    assert_eq!(run(&mut cpu, &mut bus, 1), 3);
    // Not taken: 2 cycles.
    let (mut cpu, mut bus) = setup(&[0xF0, 0x10]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 2);
    assert_eq!(cpu.pc, 0x8002);
}

#[test]
fn brl_and_jml() {
    // BRL -3 loops onto itself; JML $12:3456.
    let (mut cpu, mut bus) = setup(&[0x82, 0xFD, 0xFF]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 4);
    assert_eq!(cpu.pc, 0x8000);
    let (mut cpu, mut bus) = setup(&[0x5C, 0x56, 0x34, 0x12]);
    run(&mut cpu, &mut bus, 1);
    assert_eq!((cpu.pbr, cpu.pc), (0x12, 0x3456));
}

#[test]
fn jsl_rtl_and_jsr_rts_round_trip() {
    let (mut cpu, mut bus) = setup_native(&[0x22, 0x00, 0x90, 0x01, 0x20, 0x00, 0xA0]);
    cpu.s = 0x1FFF;
    bus.load(0x01_9000, &[0x6B]); // RTL
    bus.load(0x00_A000, &[0x60]); // RTS
    assert_eq!(run(&mut cpu, &mut bus, 1), 8);
    assert_eq!((cpu.pbr, cpu.pc, cpu.s), (0x01, 0x9000, 0x1FFC));
    assert_eq!(bus.mem[0x1FFF], 0x00, "PBR pushed first");
    assert_eq!(
        bus.get16(0x1FFD),
        0x8003,
        "address of the last operand byte"
    );
    assert_eq!(run(&mut cpu, &mut bus, 1), 6);
    assert_eq!((cpu.pbr, cpu.pc, cpu.s), (0x00, 0x8004, 0x1FFF));
    assert_eq!(run(&mut cpu, &mut bus, 1), 6);
    assert_eq!(cpu.pc, 0xA000);
    assert_eq!(run(&mut cpu, &mut bus, 1), 6);
    assert_eq!(cpu.pc, 0x8007);
}

#[test]
fn indirect_jumps() {
    // JMP ($1000); JMP ($2000,X) reads from the program bank; JML [$3000].
    let (mut cpu, mut bus) = setup(&[0x6C, 0x00, 0x10]);
    cpu.pbr = 0x00;
    bus.load(0x1000, &[0x00, 0x90]);
    bus.load(0x9000, &[0x7C, 0x00, 0x20]);
    bus.load(0x2004, &[0x00, 0xA0]);
    bus.load(0xA000, &[0xDC, 0x00, 0x30]);
    bus.load(0x3000, &[0x11, 0x22, 0x33]);
    cpu.x = 4;
    assert_eq!(run(&mut cpu, &mut bus, 1), 5);
    assert_eq!(cpu.pc, 0x9000);
    assert_eq!(run(&mut cpu, &mut bus, 1), 6);
    assert_eq!(cpu.pc, 0xA000);
    assert_eq!(run(&mut cpu, &mut bus, 1), 6);
    assert_eq!((cpu.pbr, cpu.pc), (0x33, 0x2211));
}

// ---- Block moves ----

#[test]
fn mvn_moves_one_byte_per_step() {
    // MVN $7E,$01: copy 3 bytes from $01:1000 to $7E:2000.
    let (mut cpu, mut bus) = setup_native(&[0x54, 0x7E, 0x01, 0xEA]);
    cpu.a = 2;
    cpu.x = 0x1000;
    cpu.y = 0x2000;
    bus.load(0x01_1000, &[1, 2, 3]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 7);
    assert_eq!(cpu.pc, 0x8000, "repeats until A wraps");
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.pc, 0x8003);
    assert_eq!(&bus.mem[0x7E_2000..0x7E_2003], &[1, 2, 3]);
    assert_eq!(
        (cpu.a, cpu.x, cpu.y, cpu.dbr),
        (0xFFFF, 0x1003, 0x2003, 0x7E)
    );
}

#[test]
fn mvp_moves_downwards_with_8bit_index() {
    let (mut cpu, mut bus) = setup_native(&[0x44, 0x00, 0x00]);
    cpu.p |= INDEX_8;
    cpu.a = 1;
    cpu.x = 0x01;
    cpu.y = 0xFF;
    bus.load(0x0000, &[0xAA, 0xBB]);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(&bus.mem[0xFE..0x100], &[0xAA, 0xBB]);
    assert_eq!((cpu.x, cpu.y), (0xFF, 0xFD), "8-bit index wraps");
}

// ---- Interrupts ----

#[test]
fn brk_native_pushes_pbr_and_uses_native_vector() {
    let mut bus = Ram::new();
    bus.load(0x12_3456, &[0x00, 0xEE]);
    bus.load(u32::from(vectors::NATIVE_BRK), &[0x00, 0x90]);
    let mut cpu = Cpu::new();
    cpu.e = false;
    cpu.p = DECIMAL;
    cpu.s = 0x1FFF;
    cpu.pbr = 0x12;
    cpu.pc = 0x3456;
    assert_eq!(run(&mut cpu, &mut bus, 1), 8);
    assert_eq!((cpu.pbr, cpu.pc), (0x00, 0x9000));
    assert_eq!(
        bus.writes,
        [
            (0x1FFF, 0x12),
            (0x1FFE, 0x34),
            (0x1FFD, 0x58),
            (0x1FFC, DECIMAL)
        ]
    );
    assert!(cpu.flag(IRQ_DISABLE) && !cpu.flag(DECIMAL));
}

#[test]
fn cop_emulation_and_rti() {
    let (mut cpu, mut bus) = setup(&[0x02, 0x00]);
    cpu.s = 0x01FF;
    bus.load(u32::from(vectors::EMULATION_COP), &[0x00, 0x90]);
    bus.load(0x9000, &[0x40]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 7);
    assert_eq!(cpu.pc, 0x9000);
    assert_eq!(
        run(&mut cpu, &mut bus, 1),
        6,
        "RTI without PBR in emulation"
    );
    assert_eq!(cpu.pc, 0x8002);
    assert_eq!(cpu.s, 0x01FF);
}

#[test]
fn irq_and_nmi_native() {
    let (mut cpu, mut bus) = setup_native(&[0xEA, 0xEA]);
    cpu.s = 0x1FFF;
    cpu.pbr = 0;
    bus.load(u32::from(vectors::NATIVE_IRQ), &[0x00, 0xA0]);
    bus.load(u32::from(vectors::NATIVE_NMI), &[0x00, 0xB0]);
    cpu.set_irq(true);
    assert_eq!(run(&mut cpu, &mut bus, 1), 2, "masked by I");
    cpu.p &= !IRQ_DISABLE;
    assert_eq!(run(&mut cpu, &mut bus, 1), 8);
    assert_eq!(cpu.pc, 0xA000);
    assert_eq!(bus.get16(0x1FFD), 0x8001, "return address");
    cpu.trigger_nmi();
    assert_eq!(run(&mut cpu, &mut bus, 1), 8, "NMI wins over IRQ");
    assert_eq!(cpu.pc, 0xB000);
}

#[test]
fn irq_in_emulation_pushes_b_clear() {
    let (mut cpu, mut bus) = setup(&[0xEA]);
    cpu.p &= !IRQ_DISABLE;
    cpu.s = 0x01FF;
    bus.load(u32::from(vectors::EMULATION_IRQ_BRK), &[0x00, 0xA0]);
    cpu.set_irq(true);
    assert_eq!(run(&mut cpu, &mut bus, 1), 7);
    assert_eq!(bus.mem[0x01FD] & BREAK, 0);
    assert_eq!(cpu.pc, 0xA000);
    assert!(cpu.flag(BREAK), "P itself keeps bit 4 in emulation mode");
}

#[test]
fn wai_sleeps_until_interrupt() {
    // WAI; NOP with I set: an IRQ wakes the CPU without being serviced.
    let (mut cpu, mut bus) = setup(&[0xCB, 0xEA]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 3);
    assert_eq!(cpu.run_state(), RunState::Waiting);
    assert_eq!(run(&mut cpu, &mut bus, 5), 1);
    assert_eq!(cpu.pc, 0x8001);
    cpu.set_irq(true);
    assert_eq!(run(&mut cpu, &mut bus, 1), 2, "resumes with the NOP");
    assert_eq!(cpu.run_state(), RunState::Running);
    assert_eq!(cpu.pc, 0x8002);

    // An NMI wakes and is serviced.
    let (mut cpu, mut bus) = setup(&[0xCB]);
    bus.load(u32::from(vectors::EMULATION_NMI), &[0x00, 0xC0]);
    run(&mut cpu, &mut bus, 2);
    cpu.trigger_nmi();
    assert_eq!(run(&mut cpu, &mut bus, 1), 7);
    assert_eq!(cpu.pc, 0xC000);
}

#[test]
fn latches_round_trip_into_a_fresh_cpu() {
    // WAI with an NMI pending: a copy rebuilt from the registers and
    // the latches services the NMI exactly like the original.
    let (mut cpu, mut bus) = setup(&[0xCB]);
    bus.load(u32::from(vectors::EMULATION_NMI), &[0x00, 0xC0]);
    run(&mut cpu, &mut bus, 2);
    cpu.trigger_nmi();
    cpu.set_irq(true);
    let latches = cpu.latches();
    assert_eq!(
        latches,
        Latches {
            run_state: RunState::Waiting,
            nmi_pending: true,
            irq_line: true,
        }
    );
    let mut copy = Cpu {
        a: cpu.a,
        x: cpu.x,
        y: cpu.y,
        s: cpu.s,
        d: cpu.d,
        dbr: cpu.dbr,
        pbr: cpu.pbr,
        pc: cpu.pc,
        p: cpu.p,
        e: cpu.e,
        cycles: cpu.cycles,
        ..Cpu::new()
    };
    copy.set_latches(latches);
    let mut copy_bus = bus.clone();
    assert_eq!(run(&mut copy, &mut copy_bus, 1), run(&mut cpu, &mut bus, 1));
    assert_eq!((copy.pc, copy.cycles), (cpu.pc, cpu.cycles));
    assert_eq!(copy.latches(), cpu.latches());
}

#[test]
fn stp_halts_until_reset() {
    let (mut cpu, mut bus) = setup(&[0xDB]);
    bus.load(0xFFFC, &[0x00, 0x80]);
    assert_eq!(run(&mut cpu, &mut bus, 1), 3);
    cpu.trigger_nmi();
    cpu.set_irq(true);
    assert_eq!(run(&mut cpu, &mut bus, 3), 1);
    assert_eq!(cpu.run_state(), RunState::Stopped);
    assert_eq!(cpu.pc, 0x8001);
    cpu.reset(&mut bus);
    assert_eq!(cpu.run_state(), RunState::Running);
    assert_eq!(cpu.pc, 0x8000);
}

#[test]
fn every_opcode_runs_in_both_modes() {
    // Smoke test: each opcode executes from a busy state without panics,
    // keeps addresses on the 24-bit bus and takes 2..=8 cycles.
    for e in [true, false] {
        for opcode in 0..=255u8 {
            let mut bus = Ram::new();
            bus.load(0xFE_FFFE, &[opcode, 0xFF]);
            bus.load(0xFF_0000, &[0xFF, 0xFF]);
            let mut cpu = Cpu::new();
            cpu.e = e;
            cpu.p = if e { 0xFF } else { 0x00 };
            cpu.pbr = 0xFE;
            cpu.pc = 0xFFFE;
            cpu.dbr = 0xFF;
            cpu.d = 0xFFFF;
            cpu.s = 0xFFFF;
            cpu.a = 0x1234;
            cpu.x = 0xFFFF;
            cpu.y = 0xFFFF;
            cpu.normalize();
            let cycles = cpu.step(&mut bus);
            assert!((2..=9).contains(&cycles), "{opcode:02X} e={e}: {cycles}");
        }
    }
}
