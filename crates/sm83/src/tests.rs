use super::flags::*;
use super::*;

/// Flat 64K RAM bus with `IE` at `$FFFF` and `IF` at `$FF0F` in memory,
/// a tick counter and a configurable `STOP` hook.
struct Ram {
    mem: [u8; 0x10000],
    ticks: u32,
    stop_calls: u32,
    speed_switch: bool,
    /// IF bits to set during tick number `.0` (counting from 1).
    irq_at_tick: Option<(u32, u8)>,
    /// What [`Bus::halt_pending_interrupts`] reports, if not the
    /// default.
    halt_view: Option<u8>,
}

impl Ram {
    fn new() -> Self {
        Ram {
            mem: [0; 0x10000],
            ticks: 0,
            stop_calls: 0,
            speed_switch: false,
            irq_at_tick: None,
            halt_view: None,
        }
    }

    fn load(&mut self, addr: u16, bytes: &[u8]) {
        let start = usize::from(addr);
        self.mem[start..start + bytes.len()].copy_from_slice(bytes);
    }

    fn request(&mut self, ie: u8, iflag: u8) {
        self.mem[0xFFFF] = ie;
        self.mem[0xFF0F] = iflag;
    }
}

impl Bus for Ram {
    fn read(&mut self, addr: u16) -> u8 {
        self.mem[usize::from(addr)]
    }

    fn write(&mut self, addr: u16, value: u8) {
        self.mem[usize::from(addr)] = value;
    }

    fn tick(&mut self) {
        self.ticks += 1;
        if let Some((tick, bits)) = self.irq_at_tick
            && tick == self.ticks
        {
            self.mem[0xFF0F] |= bits;
        }
    }

    fn pending_interrupts(&mut self) -> u8 {
        self.mem[0xFFFF] & self.mem[0xFF0F] & interrupts::ALL
    }

    fn halt_pending_interrupts(&mut self) -> u8 {
        match self.halt_view {
            Some(bits) => bits,
            None => self.pending_interrupts(),
        }
    }

    fn acknowledge_interrupt(&mut self, mask: u8) {
        self.mem[0xFF0F] &= !mask;
    }

    fn stop(&mut self) -> bool {
        self.stop_calls += 1;
        self.speed_switch
    }
}

const ORG: u16 = 0x0200;

/// CPU with `program` at `ORG`, `PC = ORG`, `SP = $FFFE`, all else zero.
fn setup(program: &[u8]) -> (Cpu, Ram) {
    let mut bus = Ram::new();
    bus.load(ORG, program);
    let mut cpu = Cpu::new();
    cpu.pc = ORG;
    cpu.sp = 0xFFFE;
    (cpu, bus)
}

/// Runs one step, checks that the bus saw one tick per M-cycle, and
/// returns the M-cycles.
fn step(cpu: &mut Cpu, bus: &mut Ram) -> u32 {
    let before = bus.ticks;
    let n = cpu.step(bus).unwrap();
    assert_eq!(bus.ticks - before, n, "ticks vs returned M-cycles");
    n
}

fn run(cpu: &mut Cpu, bus: &mut Ram, n: usize) {
    for _ in 0..n {
        step(cpu, bus);
    }
}

// Loads

#[test]
fn ld_r_n_and_r_r() {
    // LD B,$12; LD C,B; LD A,C
    let (mut cpu, mut bus) = setup(&[0x06, 0x12, 0x48, 0x79]);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!((cpu.b, cpu.c, cpu.a), (0x12, 0x12, 0x12));
    assert_eq!(cpu.pc, ORG + 4);
}

#[test]
fn ld_indirect_hl_and_post_increment() {
    // LD HL,$C000; LD (HL),$5A; LD A,(HL+); LD (HL-),A; LD A,(HL)
    let (mut cpu, mut bus) = setup(&[0x21, 0x00, 0xC0, 0x36, 0x5A, 0x2A, 0x32, 0x7E]);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(bus.mem[0xC000], 0x5A);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((cpu.a, cpu.hl()), (0x5A, 0xC001));
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((bus.mem[0xC001], cpu.hl()), (0x5A, 0xC000));
    assert_eq!(step(&mut cpu, &mut bus), 2);
}

#[test]
fn ldh_and_ld_c_and_absolute() {
    // LD A,$77; LDH ($80),A; LD C,$81; LD ($FF00+C),A; LD ($C123),A;
    // LDH A,($80); LD A,($C123); LD A,($FF00+C)
    let (mut cpu, mut bus) = setup(&[
        0x3E, 0x77, 0xE0, 0x80, 0x0E, 0x81, 0xE2, 0xEA, 0x23, 0xC1, 0xF0, 0x80, 0xFA, 0x23, 0xC1,
        0xF2,
    ]);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(
        (bus.mem[0xFF80], bus.mem[0xFF81], bus.mem[0xC123]),
        (0x77, 0x77, 0x77)
    );
    cpu.a = 0;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.a, 0x77);
    cpu.a = 0;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.a, 0x77);
    cpu.a = 0;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.a, 0x77);
}

#[test]
fn ld_nn_sp_stores_little_endian() {
    let (mut cpu, mut bus) = setup(&[0x08, 0x00, 0xC0]);
    cpu.sp = 0xBEEF;
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!((bus.mem[0xC000], bus.mem[0xC001]), (0xEF, 0xBE));
}

// Stack

#[test]
fn push_pop_and_pop_af_masks_low_nibble() {
    // LD BC,$12FF; PUSH BC; POP AF
    let (mut cpu, mut bus) = setup(&[0x01, 0xFF, 0x12, 0xC5, 0xF1]);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.sp, 0xFFFC);
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x12, 0xFF));
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!((cpu.a, cpu.f, cpu.sp), (0x12, 0xF0, 0xFFFE));
}

#[test]
fn sp_arithmetic_flags() {
    // ADD SP,-1 ; LD HL,SP+$01
    let (mut cpu, mut bus) = setup(&[0xE8, 0xFF, 0xF8, 0x01]);
    cpu.sp = 0x00FF;
    cpu.f = ZERO | SUBTRACT;
    assert_eq!(step(&mut cpu, &mut bus), 4);
    // $FF + $FF on the low byte: both carries, Z and N cleared.
    assert_eq!((cpu.sp, cpu.f), (0x00FE, HALF_CARRY | CARRY));
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!((cpu.hl(), cpu.f), (0x00FF, 0));
    // LD SP,HL
    let (mut cpu, mut bus) = setup(&[0xF9]);
    cpu.set_hl(0x1234);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.sp, 0x1234);
}

// 8-bit ALU

#[test]
fn add_and_adc_flags() {
    // ADD A,$01 with A=$0F: half carry. ADD A,$F0 with A=$10: carry, zero.
    let (mut cpu, mut bus) = setup(&[0xC6, 0x01, 0xC6, 0xF0, 0xCE, 0x00]);
    cpu.a = 0x0F;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x10, HALF_CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x00, ZERO | CARRY));
    // ADC A,$00 with carry in.
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x01, 0));
}

#[test]
fn sub_sbc_cp_flags() {
    // SUB $01 from $10: half borrow. SBC $FF with carry: borrow. CP $02.
    let (mut cpu, mut bus) = setup(&[0xD6, 0x01, 0xDE, 0xFE, 0xFE, 0x02]);
    cpu.a = 0x10;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x0F, SUBTRACT | HALF_CARRY));
    cpu.set_flag(CARRY, true);
    step(&mut cpu, &mut bus);
    // $0F - $FE - 1 = $10, borrow; low nibble $F - $E - 1 = 0, no half.
    assert_eq!((cpu.a, cpu.f), (0x10, SUBTRACT | CARRY));
    cpu.a = 0x02;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x02, ZERO | SUBTRACT));
}

#[test]
fn logic_ops_flags() {
    // AND B; XOR A; OR (HL)
    let (mut cpu, mut bus) = setup(&[0xA0, 0xAF, 0xB6]);
    cpu.a = 0xF0;
    cpu.b = 0x0F;
    cpu.f = CARRY;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x00, ZERO | HALF_CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x00, ZERO));
    cpu.set_hl(0xC000);
    bus.mem[0xC000] = 0x81;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((cpu.a, cpu.f), (0x81, 0));
}

#[test]
fn inc_dec_keep_carry() {
    // INC A; DEC B; INC (HL)
    let (mut cpu, mut bus) = setup(&[0x3C, 0x05, 0x34]);
    cpu.a = 0xFF;
    cpu.b = 0x10;
    cpu.f = CARRY;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x00, ZERO | HALF_CARRY | CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.b, cpu.f), (0x0F, SUBTRACT | HALF_CARRY | CARRY));
    cpu.set_hl(0xC000);
    bus.mem[0xC000] = 0x41;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!((bus.mem[0xC000], cpu.f), (0x42, CARRY));
}

#[test]
fn daa_after_add_and_sub() {
    // $15 + $27 = $3C -> $42; $42 - $15 = $2D -> $27; $99 + $01 -> $00 C.
    let (mut cpu, mut bus) = setup(&[0xC6, 0x27, 0x27, 0xD6, 0x15, 0x27, 0xC6, 0x01, 0x27]);
    cpu.a = 0x15;
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.a, cpu.f), (0x42, 0));
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.a, cpu.f), (0x27, SUBTRACT));
    cpu.a = 0x99;
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.a, cpu.f), (0x00, ZERO | CARRY));
}

#[test]
fn cpl_scf_ccf() {
    let (mut cpu, mut bus) = setup(&[0x2F, 0x37, 0x3F]);
    cpu.a = 0x35;
    cpu.f = ZERO;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0xCA, ZERO | SUBTRACT | HALF_CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.f, ZERO | CARRY);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.f, ZERO);
}

// 16-bit ALU

#[test]
fn add_hl_rr_and_inc_dec_rr() {
    // ADD HL,BC; INC DE; DEC SP
    let (mut cpu, mut bus) = setup(&[0x09, 0x13, 0x3B]);
    cpu.set_hl(0x8FFF);
    cpu.set_bc(0x7001);
    cpu.f = ZERO | SUBTRACT;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((cpu.hl(), cpu.f), (0x0000, ZERO | HALF_CARRY | CARRY));
    cpu.set_de(0xFFFF);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((cpu.de(), cpu.f), (0x0000, ZERO | HALF_CARRY | CARRY));
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.sp, 0xFFFD);
}

// Rotates, shifts and CB

#[test]
fn accumulator_rotates_clear_zero() {
    // RLCA; RRA
    let (mut cpu, mut bus) = setup(&[0x07, 0x1F]);
    cpu.a = 0x80;
    cpu.f = ZERO;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x01, CARRY));
    cpu.a = 0x00;
    step(&mut cpu, &mut bus);
    // RRA rotates the carry in; Z is always cleared.
    assert_eq!((cpu.a, cpu.f), (0x80, 0));
}

#[test]
fn cb_rotates_shifts_swap() {
    // RLC B; RR C; SLA D; SRA E; SWAP H; SRL L; RL A
    let (mut cpu, mut bus) = setup(&[
        0xCB, 0x00, 0xCB, 0x19, 0xCB, 0x22, 0xCB, 0x2B, 0xCB, 0x34, 0xCB, 0x3D, 0xCB, 0x17,
    ]);
    cpu.b = 0x00;
    cpu.c = 0x01;
    cpu.d = 0x80;
    cpu.e = 0x81;
    cpu.h = 0xF1;
    cpu.l = 0x01;
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!((cpu.b, cpu.f), (0x00, ZERO));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.c, cpu.f), (0x00, ZERO | CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.d, cpu.f), (0x00, ZERO | CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.e, cpu.f), (0xC0, CARRY));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.h, cpu.f), (0x1F, 0));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.l, cpu.f), (0x00, ZERO | CARRY));
    cpu.a = 0x40;
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.f), (0x81, 0));
}

#[test]
fn cb_bit_res_set_and_timing_on_hl() {
    // BIT 7,(HL); RES 7,(HL); SET 0,(HL); BIT 0,A
    let (mut cpu, mut bus) = setup(&[0xCB, 0x7E, 0xCB, 0xBE, 0xCB, 0xC6, 0xCB, 0x47]);
    cpu.set_hl(0xC000);
    bus.mem[0xC000] = 0x80;
    cpu.f = CARRY;
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.f, HALF_CARRY | CARRY);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(bus.mem[0xC000], 0x00);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(bus.mem[0xC000], 0x01);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.f, ZERO | HALF_CARRY | CARRY);
}

// Jumps, calls, returns

#[test]
fn jr_timing_taken_and_not_taken() {
    // JR NZ,+2 (taken); JR Z,-2 (not taken); JR -4
    let (mut cpu, mut bus) = setup(&[0x20, 0x02, 0x00, 0x00, 0x28, 0xFE, 0x18, 0xFC]);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.pc, ORG + 4);
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(cpu.pc, ORG + 6);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.pc, ORG + 4);
}

#[test]
fn jp_timing_and_jp_hl() {
    // JP C,$1234 (not taken); JP NC,$0300 (taken); at $0300: JP HL
    let (mut cpu, mut bus) = setup(&[0xDA, 0x34, 0x12, 0xD2, 0x00, 0x03]);
    bus.load(0x0300, &[0xE9]);
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!(cpu.pc, 0x0300);
    cpu.set_hl(0x4000);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(cpu.pc, 0x4000);
}

#[test]
fn call_ret_and_conditional_timing() {
    // CALL $0300; at $0300: RET Z (not taken); RET NZ (taken)
    let (mut cpu, mut bus) = setup(&[0xCD, 0x00, 0x03, 0xCC, 0x00, 0x04]);
    bus.load(0x0300, &[0xC8, 0xC0]);
    assert_eq!(step(&mut cpu, &mut bus), 6);
    assert_eq!((cpu.pc, cpu.sp), (0x0300, 0xFFFC));
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x03));
    assert_eq!(step(&mut cpu, &mut bus), 2);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!((cpu.pc, cpu.sp), (ORG + 3, 0xFFFE));
    // CALL Z,$0400 not taken.
    assert_eq!(step(&mut cpu, &mut bus), 3);
    assert_eq!(cpu.pc, ORG + 6);
}

#[test]
fn rst_pushes_and_jumps() {
    let (mut cpu, mut bus) = setup(&[0xEF]);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert_eq!((cpu.pc, cpu.sp), (0x0028, 0xFFFC));
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x01));
}

// Interrupts

#[test]
fn dispatch_timing_vector_priority_and_ack() {
    let (mut cpu, mut bus) = setup(&[0x00]);
    cpu.ime = true;
    bus.request(0x1F, interrupts::TIMER | interrupts::SERIAL);
    assert_eq!(step(&mut cpu, &mut bus), INTERRUPT_MCYCLES);
    assert_eq!(cpu.pc, 0x0050);
    assert!(!cpu.ime);
    assert_eq!(bus.mem[0xFF0F], interrupts::SERIAL);
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x00));
    // IME is now off: the serial request waits.
    bus.load(0x0050, &[0x00]);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(cpu.pc, 0x0051);
}

#[test]
fn every_vector() {
    for (bit, vector) in [(0, 0x40), (1, 0x48), (2, 0x50), (3, 0x58), (4, 0x60)] {
        let (mut cpu, mut bus) = setup(&[0x00]);
        cpu.ime = true;
        bus.request(1 << bit, 1 << bit);
        step(&mut cpu, &mut bus);
        assert_eq!(cpu.pc, vector);
    }
}

#[test]
fn disabled_interrupt_is_not_dispatched() {
    let (mut cpu, mut bus) = setup(&[0x00]);
    cpu.ime = true;
    bus.request(interrupts::VBLANK, interrupts::TIMER);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(cpu.pc, ORG + 1);
}

#[test]
fn ie_overwritten_by_push_cancels_dispatch() {
    let (mut cpu, mut bus) = setup(&[0x00]);
    cpu.ime = true;
    cpu.sp = 0x0000;
    // PC high byte ($02) lands in IE and disables VBlank.
    bus.request(interrupts::VBLANK, interrupts::VBLANK);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.pc, 0x0000);
    assert_eq!(bus.mem[0xFF0F], interrupts::VBLANK);
}

#[test]
fn ei_takes_effect_after_next_instruction() {
    // EI; NOP; NOP
    let (mut cpu, mut bus) = setup(&[0xFB, 0x00, 0x00]);
    bus.request(interrupts::VBLANK, interrupts::VBLANK);
    step(&mut cpu, &mut bus);
    assert!(!cpu.ime && cpu.ei_pending);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pc, ORG + 2);
    assert!(cpu.ime);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.pc, 0x0040);
}

#[test]
fn ei_di_keeps_interrupts_off() {
    let (mut cpu, mut bus) = setup(&[0xFB, 0xF3, 0x00]);
    bus.request(interrupts::VBLANK, interrupts::VBLANK);
    run(&mut cpu, &mut bus, 3);
    assert!(!cpu.ime && !cpu.ei_pending);
    assert_eq!(cpu.pc, ORG + 3);
}

#[test]
fn reti_enables_ime_immediately() {
    let (mut cpu, mut bus) = setup(&[0xD9]);
    cpu.sp = 0xC000;
    bus.load(0xC000, &[0x34, 0x12]);
    assert_eq!(step(&mut cpu, &mut bus), 4);
    assert!(cpu.ime);
    assert_eq!(cpu.pc, 0x1234);
    bus.request(interrupts::JOYPAD, interrupts::JOYPAD);
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.pc, 0x0060);
}

// HALT and STOP

#[test]
fn halt_waits_then_wakes_without_ime() {
    // HALT; INC A
    let (mut cpu, mut bus) = setup(&[0x76, 0x3C]);
    step(&mut cpu, &mut bus);
    assert!(cpu.halted);
    for _ in 0..3 {
        assert_eq!(step(&mut cpu, &mut bus), 1);
    }
    assert_eq!(cpu.pc, ORG + 1);
    bus.request(interrupts::TIMER, interrupts::TIMER);
    // Wakes and runs INC A in the same step; IF is left alone.
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert!(!cpu.halted);
    assert_eq!((cpu.a, cpu.pc), (1, ORG + 2));
    assert_eq!(bus.mem[0xFF0F], interrupts::TIMER);
}

#[test]
fn halt_wakes_into_dispatch_with_ime() {
    let (mut cpu, mut bus) = setup(&[0x76, 0x00]);
    cpu.ime = true;
    step(&mut cpu, &mut bus);
    assert!(cpu.halted);
    bus.request(interrupts::VBLANK, interrupts::VBLANK);
    // The halted cycle that sees the interrupt is the first of the 5.
    assert_eq!(step(&mut cpu, &mut bus), INTERRUPT_MCYCLES);
    assert_eq!(cpu.pc, 0x0040);
    // Returns to the instruction after HALT.
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x01));
}

#[test]
fn interrupt_raised_in_the_fetch_cycle_preempts_the_instruction() {
    // NOP; INC A: the request lands in INC A's fetch cycle (tick 2).
    let (mut cpu, mut bus) = setup(&[0x00, 0x3C]);
    cpu.ime = true;
    bus.mem[0xFFFF] = interrupts::TIMER;
    bus.irq_at_tick = Some((2, interrupts::TIMER));
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(step(&mut cpu, &mut bus), INTERRUPT_MCYCLES);
    assert_eq!((cpu.pc, cpu.a), (0x0050, 0));
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x01));
}

#[test]
fn halted_cpu_sampling_phases() {
    // HALT at tick 1. Halted cycle 1 (tick 2) samples at its end, cycle
    // 2 (tick 3) does not sample, later cycles use
    // `halt_pending_interrupts`.
    let (mut cpu, mut bus) = setup(&[0x76, 0x00]);
    cpu.ime = true;
    bus.mem[0xFFFF] = interrupts::VBLANK;
    bus.irq_at_tick = Some((3, interrupts::VBLANK));
    bus.halt_view = Some(0);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(step(&mut cpu, &mut bus), 1, "second cycle ignores IF");
    assert_eq!(step(&mut cpu, &mut bus), 1, "halt view says nothing yet");
    assert!(cpu.halted);
    bus.halt_view = None;
    assert_eq!(step(&mut cpu, &mut bus), INTERRUPT_MCYCLES);
    assert_eq!(cpu.pc, 0x0040);

    // A request in the first halted cycle is seen at its end.
    let (mut cpu, mut bus) = setup(&[0x76, 0x00]);
    cpu.ime = true;
    bus.mem[0xFFFF] = interrupts::VBLANK;
    bus.irq_at_tick = Some((2, interrupts::VBLANK));
    bus.halt_view = Some(0);
    step(&mut cpu, &mut bus);
    assert_eq!(step(&mut cpu, &mut bus), INTERRUPT_MCYCLES);
    assert_eq!(cpu.pc, 0x0040);
}

#[test]
fn halt_bug_reads_next_byte_twice() {
    // HALT; INC A; (INC A again from the repeated fetch)
    let (mut cpu, mut bus) = setup(&[0x76, 0x3C, 0x00]);
    bus.request(interrupts::SERIAL, interrupts::SERIAL);
    step(&mut cpu, &mut bus);
    assert!(!cpu.halted);
    assert!(cpu.halt_bug);
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.pc), (1, ORG + 1));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.pc), (2, ORG + 2));
}

#[test]
fn halt_bug_operand_byte_is_reread() {
    // HALT; LD A,$3C (bug: LD A,$3E then INC A)
    let (mut cpu, mut bus) = setup(&[0x76, 0x3E, 0x3C]);
    bus.request(interrupts::SERIAL, interrupts::SERIAL);
    run(&mut cpu, &mut bus, 2);
    assert_eq!((cpu.a, cpu.pc), (0x3E, ORG + 2));
    step(&mut cpu, &mut bus);
    assert_eq!((cpu.a, cpu.pc), (0x3F, ORG + 3));
}

#[test]
fn ei_halt_with_pending_interrupt_returns_to_halt() {
    let (mut cpu, mut bus) = setup(&[0xFB, 0x76, 0x00]);
    bus.request(interrupts::VBLANK, interrupts::VBLANK);
    run(&mut cpu, &mut bus, 2);
    assert!(!cpu.halted);
    assert_eq!(step(&mut cpu, &mut bus), 5);
    assert_eq!(cpu.pc, 0x0040);
    // The return address is the HALT itself.
    assert_eq!((bus.mem[0xFFFD], bus.mem[0xFFFC]), (0x02, 0x01));
}

#[test]
fn stop_enters_stop_mode_and_skips_one_byte() {
    let (mut cpu, mut bus) = setup(&[0x10, 0x00, 0x3C]);
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert!(cpu.stopped);
    assert_eq!((cpu.pc, bus.stop_calls), (ORG + 2, 1));
    assert_eq!(step(&mut cpu, &mut bus), 1);
    assert_eq!(cpu.pc, ORG + 2);
    cpu.stopped = false;
    step(&mut cpu, &mut bus);
    assert_eq!(cpu.a, 1);
}

#[test]
fn stop_as_speed_switch_continues() {
    let (mut cpu, mut bus) = setup(&[0x10, 0x00, 0x3C]);
    bus.speed_switch = true;
    run(&mut cpu, &mut bus, 2);
    assert!(!cpu.stopped);
    assert_eq!((cpu.a, bus.stop_calls), (1, 1));
}

// Errors and constructors

#[test]
fn illegal_opcode_reports_and_stays() {
    let (mut cpu, mut bus) = setup(&[0xDD]);
    let err = cpu.step(&mut bus).unwrap_err();
    assert_eq!(
        err,
        Error::IllegalOpcode {
            opcode: 0xDD,
            addr: ORG
        }
    );
    assert_eq!(cpu.pc, ORG);
    assert!(cpu.step(&mut bus).is_err());
}

#[test]
fn post_boot_states() {
    let dmg = Cpu::post_boot_dmg(0x3B);
    assert_eq!(
        (dmg.af(), dmg.bc(), dmg.de(), dmg.hl()),
        (0x01B0, 0x0013, 0x00D8, 0x014D)
    );
    assert_eq!((dmg.sp, dmg.pc, dmg.ime), (0xFFFE, 0x0100, false));
    assert_eq!(Cpu::post_boot_dmg(0).f, ZERO);
    let cgb = Cpu::post_boot_cgb();
    assert_eq!(
        (cgb.af(), cgb.bc(), cgb.de(), cgb.hl()),
        (0x1180, 0x0000, 0xFF56, 0x000D)
    );
    let compat = Cpu::post_boot_cgb_dmg_mode(0x43);
    assert_eq!(
        (compat.af(), compat.bc(), compat.de(), compat.hl()),
        (0x1180, 0x4300, 0x0008, 0x991A)
    );
    assert_eq!(Cpu::post_boot_cgb_dmg_mode(0).hl(), 0x007C);
}

#[test]
fn mcycle_counter_accumulates() {
    let (mut cpu, mut bus) = setup(&[0x00, 0xCD, 0x00, 0x03]);
    run(&mut cpu, &mut bus, 2);
    assert_eq!(cpu.mcycles, 7);
    assert_eq!(bus.ticks, 7);
}
