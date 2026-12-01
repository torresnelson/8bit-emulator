extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

use retro_state::{Snapshot, StateError, StateReader, StateWriter};

use super::*;

const STOP: u8 = 0x00;
const NOP_OP: u8 = 0x01;
const ALT1: u8 = 0x3D;
const ALT2: u8 = 0x3E;
const ALT3: u8 = 0x3F;

fn to(n: u8) -> u8 {
    0x10 | n
}
fn with(n: u8) -> u8 {
    0x20 | n
}
fn from(n: u8) -> u8 {
    0xB0 | n
}
fn ibt(n: u8, v: i8) -> [u8; 2] {
    [0xA0 | n, v as u8]
}
fn iwt(n: u8, v: u16) -> [u8; 3] {
    let [lo, hi] = v.to_le_bytes();
    [0xF0 | n, lo, hi]
}

/// 64K ROM and 128K RAM.
struct Mem {
    rom: Vec<u8>,
    ram: Vec<u8>,
}

impl Mem {
    fn new() -> Self {
        Mem {
            rom: vec![0; 0x1_0000],
            ram: vec![0; 0x2_0000],
        }
    }
}

impl GsuBus for Mem {
    fn rom_read(&mut self, offset: u32) -> u8 {
        GamePak {
            rom: &self.rom,
            ram: &mut [],
        }
        .rom_read(offset)
    }
    fn ram_read(&mut self, offset: u32) -> u8 {
        self.ram[offset as usize % self.ram.len()]
    }
    fn ram_write(&mut self, offset: u32, value: u8) {
        let n = self.ram.len();
        self.ram[offset as usize % n] = value;
    }
}

/// Writes register `n` through the SNES ports (high byte last, which
/// starts the GSU when `n` is 15).
fn set_r(g: &mut Gsu, n: u16, v: u16) {
    let [lo, hi] = v.to_le_bytes();
    g.write_io(0x3000 + 2 * n, lo);
    g.write_io(0x3001 + 2 * n, hi);
}

/// A GSU owning ROM and RAM, with `code` at ROM offset 0 (GSU
/// `$00:0000`).
fn setup(code: &[u8]) -> (Gsu, Mem) {
    let mut mem = Mem::new();
    mem.rom[..code.len()].copy_from_slice(code);
    let mut g = Gsu::new();
    g.write_io(0x303A, scmr::RON | scmr::RAN);
    (g, mem)
}

/// Starts at `pc` and runs until `STOP` (with a cap).
fn run_from(g: &mut Gsu, mem: &mut Mem, pc: u16) -> u64 {
    set_r(g, 15, pc);
    let mut cycles = 0u64;
    for _ in 0..1_000_000 {
        if !g.running() {
            break;
        }
        cycles += u64::from(g.step(mem));
    }
    assert!(!g.running(), "program did not stop");
    // Let the buffers complete like a catch-up of a stopped GSU does.
    g.run(mem, 100);
    cycles
}

/// Runs `code` (which must end in `STOP`) from address 0 with the given
/// starting registers.
fn exec(code: &[u8], regs: &[(u16, u16)]) -> (Gsu, Mem) {
    let (mut g, mut mem) = setup(code);
    for &(n, v) in regs {
        set_r(&mut g, n, v);
    }
    run_from(&mut g, &mut mem, 0);
    (g, mem)
}

fn prog(parts: &[&[u8]]) -> Vec<u8> {
    let mut v: Vec<u8> = parts.concat();
    v.extend_from_slice(&[STOP, NOP_OP]);
    v
}

fn flags(g: &Gsu) -> (bool, bool, bool, bool) {
    let f = g.sfr();
    (
        f & sfr::Z != 0,
        f & sfr::CY != 0,
        f & sfr::S != 0,
        f & sfr::OV != 0,
    )
}

// ---- Moves and prefixes -------------------------------------------------

#[test]
fn iwt_ibt_move_moves() {
    let code = prog(&[
        &iwt(1, 0x1234),
        &ibt(2, -2),
        &[with(1), to(3)], // MOVE R3, R1
        &ibt(4, -128),
        &[with(5), from(4)], // MOVES R5, R4
    ]);
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.reg(1), 0x1234);
    assert_eq!(g.reg(2), 0xFFFE);
    assert_eq!(g.reg(3), 0x1234);
    assert_eq!(g.reg(5), 0xFF80);
    let (z, _, s, ov) = flags(&g);
    assert!(!z && s && ov, "MOVES sets S, OV from bit 7, Z");
}

#[test]
fn from_to_select_operands_and_reset_after_use() {
    let code = prog(&[
        &iwt(1, 5),
        &iwt(2, 7),
        &[from(1), to(3), 0x52], // R3 = R1 + R2
        &iwt(0, 1),
        &[0x50], // R0 = R0 + R0 (prefixes were reset)
    ]);
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.reg(3), 12);
    assert_eq!(g.reg(0), 2);
    assert_eq!(g.sfr() & (sfr::ALT1 | sfr::ALT2 | sfr::B), 0);
}

// ---- ALU -----------------------------------------------------------------

#[test]
fn add_adc_flags() {
    let (g, _) = exec(&prog(&[&[0x3E, 0x51]]), &[(0, 0x7FFF)]);
    assert_eq!(g.reg(0), 0x8000);
    assert_eq!(flags(&g), (false, false, true, true));

    let (g, _) = exec(&prog(&[&[0x51]]), &[(0, 0xFFFF), (1, 1)]);
    assert_eq!(g.reg(0), 0);
    assert_eq!(flags(&g), (true, true, false, false));

    // Carry in: 0xFFFF + 1 sets CY, then ADC #3 adds 3 + 1.
    let (g, _) = exec(
        &prog(&[&[0x51], &iwt(0, 10), &[ALT3, 0x53]]),
        &[(0, 0xFFFF), (1, 1)],
    );
    assert_eq!(g.reg(0), 14);
    // ADC R2 without carry.
    let (g, _) = exec(&prog(&[&[ALT1, 0x52]]), &[(0, 1), (2, 2)]);
    assert_eq!(g.reg(0), 3);
}

#[test]
fn sub_sbc_cmp_flags() {
    let (g, _) = exec(&prog(&[&[ALT2, 0x61]]), &[(0, 0x8000)]);
    assert_eq!(g.reg(0), 0x7FFF);
    assert_eq!(flags(&g), (false, true, false, true));

    let (g, _) = exec(&prog(&[&[0x61]]), &[(0, 0), (1, 1)]);
    assert_eq!(g.reg(0), 0xFFFF);
    assert_eq!(flags(&g), (false, false, true, false));

    // SBC with CY clear (borrow) subtracts one more.
    let (g, _) = exec(
        &prog(&[&[0x61], &iwt(0, 10), &[ALT1, 0x62]]),
        &[(0, 0), (1, 1), (2, 3)],
    );
    assert_eq!(g.reg(0), 6);

    // CMP sets flags but keeps the destination.
    let (g, _) = exec(&prog(&[&[ALT3, 0x61]]), &[(0, 5), (1, 5)]);
    assert_eq!(g.reg(0), 5);
    assert_eq!(flags(&g), (true, true, false, false));
}

#[test]
fn logic_ops() {
    let (g, _) = exec(
        &prog(&[
            &[from(1), to(3), 0x72],       // AND R2
            &[from(1), to(4), ALT1, 0x72], // BIC R2
            &[from(1), to(5), ALT2, 0x7F], // AND #15
            &[from(1), to(6), ALT3, 0x73], // BIC #3
            &[from(1), to(7), 0xC2],       // OR R2
            &[from(1), to(8), ALT1, 0xC2], // XOR R2
            &[from(1), to(9), ALT2, 0xCF], // OR #15
            &[from(1), to(10), ALT3, 0xC1],
            &[from(1), to(11), 0x4F], // NOT
        ]),
        &[(1, 0xF0F3), (2, 0x0FF1)],
    );
    assert_eq!(g.reg(3), 0x00F1);
    assert_eq!(g.reg(4), 0xF002);
    assert_eq!(g.reg(5), 0x0003);
    assert_eq!(g.reg(6), 0xF0F0);
    assert_eq!(g.reg(7), 0xFFF3);
    assert_eq!(g.reg(8), 0xFF02);
    assert_eq!(g.reg(9), 0xF0FF);
    assert_eq!(g.reg(10), 0xF0F2);
    assert_eq!(g.reg(11), 0x0F0C);
    let (z, _, s, _) = flags(&g);
    assert!(!z && !s);
}

#[test]
fn shifts_and_rotates() {
    // LSR: carry out of bit 0.
    let (g, _) = exec(&prog(&[&[0x03]]), &[(0, 0x8001)]);
    assert_eq!(g.reg(0), 0x4000);
    assert_eq!(flags(&g), (false, true, false, false));
    // ASR keeps the sign.
    let (g, _) = exec(&prog(&[&[0x96]]), &[(0, 0x8002)]);
    assert_eq!(g.reg(0), 0xC001);
    assert_eq!(flags(&g), (false, false, true, false));
    // DIV2: -1 / 2 = 0, -3 / 2 = -2.
    let (g, _) = exec(&prog(&[&[ALT1, 0x96]]), &[(0, 0xFFFF)]);
    assert_eq!(g.reg(0), 0);
    assert!(flags(&g).0);
    let (g, _) = exec(&prog(&[&[ALT1, 0x96]]), &[(0, 0xFFFD)]);
    assert_eq!(g.reg(0), 0xFFFE);
    // ROL / ROR through carry: LSR sets CY, ROL shifts it in.
    let (g, _) = exec(
        &prog(&[&[from(1), 0x03], &[from(2), to(2), 0x04]]),
        &[(1, 1), (2, 0x8000)],
    );
    assert_eq!(g.reg(2), 0x0001);
    assert!(flags(&g).1, "bit 15 out to CY");
    let (g, _) = exec(
        &prog(&[&[from(1), 0x03], &[from(2), to(2), 0x97]]),
        &[(1, 1), (2, 0x0002)],
    );
    assert_eq!(g.reg(2), 0x8001);
    assert!(!flags(&g).1);
}

#[test]
fn byte_ops_and_merge() {
    let (g, _) = exec(
        &prog(&[
            &[from(1), to(2), 0x4D], // SWAP
            &[from(1), to(3), 0x95], // SEX
            &[from(1), to(4), 0x9E], // LOB
            &[from(1), to(5), 0xC0], // HIB
        ]),
        &[(1, 0x12F4)],
    );
    assert_eq!(g.reg(2), 0xF412);
    assert_eq!(g.reg(3), 0xFFF4);
    assert_eq!(g.reg(4), 0x00F4);
    assert_eq!(g.reg(5), 0x0012);
    assert_eq!(flags(&g), (false, false, false, false), "HIB: S is bit 7");

    let (g, _) = exec(&prog(&[&[0x70]]), &[(7, 0x8AFF), (8, 0x40AA)]);
    assert_eq!(g.reg(0), 0x8A40);
    // S: & 8080, OV: & C0C0, CY: & E0E0, Z: & F0F0 (set when nonzero).
    assert_eq!(flags(&g), (true, true, true, true));
    let (g, _) = exec(&prog(&[&[0x70]]), &[(7, 0x0FFF), (8, 0x0F00)]);
    assert_eq!(g.reg(0), 0x0F0F);
    assert_eq!(flags(&g), (false, false, false, false));
}

#[test]
fn multiplies() {
    let (g, _) = exec(
        &prog(&[
            &[from(1), to(3), 0x82],       // MULT R2
            &[from(1), to(4), ALT1, 0x82], // UMULT R2
            &[from(1), to(5), ALT2, 0x87], // MULT #7
            &[from(1), to(7), ALT3, 0x87], // UMULT #7
        ]),
        &[(1, 0x00FD), (2, 0x0005)],
    );
    assert_eq!(g.reg(3), (-15i16) as u16);
    assert_eq!(g.reg(4), 0xFD * 5);
    assert_eq!(g.reg(5), (-21i16) as u16);
    assert_eq!(g.reg(7), 0xFD * 7);

    // FMULT: high word of the signed product.
    let (g, _) = exec(&prog(&[&[0x9F]]), &[(0, 0x4000), (6, 0xC000)]);
    assert_eq!(g.reg(0), 0xF000);
    let (_, cy, s, _) = flags(&g);
    assert!(s && !cy);
    // LMULT: low word to R4.
    let (g, _) = exec(&prog(&[&[ALT1, 0x9F]]), &[(0, 0x1234), (6, 0x0100)]);
    assert_eq!(g.reg(0), 0x0012);
    assert_eq!(g.reg(4), 0x3400);
}

#[test]
fn inc_dec_wrap() {
    let (g, _) = exec(&prog(&[&[0xD1, 0xE2]]), &[(1, 0xFFFF), (2, 0)]);
    assert_eq!(g.reg(1), 0);
    assert_eq!(g.reg(2), 0xFFFF);
    assert_eq!(flags(&g), (false, false, true, false));
}

// ---- Control flow --------------------------------------------------------

#[test]
fn branch_runs_delay_slot() {
    let code = [
        0xA1, 0x00, // 0: IBT R1, #0
        0x05, 0x02, // 2: BRA +2 -> 6
        0xD1, // 4: INC R1 (delay slot)
        0xD2, // 5: INC R2 (skipped)
        0xD3, // 6: INC R3
        STOP, NOP_OP,
    ];
    let (g, _) = exec(&code, &[]);
    assert_eq!((g.reg(1), g.reg(2), g.reg(3)), (1, 0, 1));
    // STOP at 7 leaves R15 at 9.
    assert_eq!(g.reg(15), 9);

    // Not taken: BEQ with Z clear falls through.
    let code = [0xD1, 0x09, 0x02, 0xD2, 0xD3, STOP, NOP_OP];
    let (g, _) = exec(&code, &[]);
    assert_eq!((g.reg(1), g.reg(2), g.reg(3)), (1, 1, 1));
}

#[test]
fn branch_keeps_prefix_for_delay_slot() {
    // ALT2 ; BRA +1 ; ADD #5 (delay slot, ALT2 still set) ; STOP
    let code = [ALT2, 0x05, 0x01, 0x55, STOP, NOP_OP];
    let (g, _) = exec(&code, &[(5, 100)]);
    assert_eq!(g.reg(0), 5);
}

#[test]
fn signed_branches() {
    // Each condition: compare, branch over INC R1 (with NOP delay).
    let cases: [(u8, u16, u16, bool); 7] = [
        (0x06, 1, 2, false),      // BGE: 1 - 2 < 0
        (0x07, 1, 2, true),       // BLT
        (0x06, 0x8000, 1, false), // BGE: -32768 - 1 overflows, S != OV
        (0x07, 0x8000, 1, true),  // BLT
        (0x0C, 1, 2, true),       // BCC: borrow
        (0x0D, 2, 1, true),       // BCS
        (0x0F, 0x8000, 1, true),  // BVS
    ];
    for (op, a, b, taken) in cases {
        let code = [
            ALT3, 0x62, op, 0x02, NOP_OP, 0xD1, STOP, NOP_OP, STOP, NOP_OP,
        ];
        let (g, _) = exec(&code, &[(0, a), (2, b)]);
        assert_eq!(g.reg(1) == 0, taken, "op {op:02X} {a:04X} - {b:04X}");
    }
}

#[test]
fn link_jmp_and_return() {
    let mut code = vec![0u8; 0x20];
    let main = [
        0x94, // 0: LINK #4 -> R11 = 5
        0xFF, 0x10, 0x00,   // 1: IWT R15, #$10
        NOP_OP, // 4: delay slot
        0xD2,   // 5: INC R2
        STOP, NOP_OP,
    ];
    code[..main.len()].copy_from_slice(&main);
    code[0x10..0x13].copy_from_slice(&[0xD1, 0x9B, NOP_OP]); // INC R1; JMP R11
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.reg(11), 5);
    assert_eq!((g.reg(1), g.reg(2)), (1, 1));
}

#[test]
fn loop_counts_down_r12() {
    let code = [
        0xAC, 0x05, // IBT R12, #5
        0xAD, 0x05,   // IBT R13, #5
        NOP_OP, // 4
        0xD1,   // 5: INC R1
        0x3C,   // 6: LOOP
        0xD2,   // 7: INC R2 (delay slot, every pass)
        STOP, NOP_OP,
    ];
    let (g, _) = exec(&code, &[]);
    assert_eq!((g.reg(1), g.reg(2), g.reg(12)), (5, 5, 0));
}

#[test]
fn ljmp_switches_bank_and_cache() {
    let mut code = prog(&[
        &ibt(8, 1),
        &iwt(1, 0x8000),
        &[from(1), ALT1, 0x98], // LJMP R8: PBR = 1, R15 = R1
        &[NOP_OP],
    ]);
    code.resize(0x8000, 0);
    code.extend_from_slice(&prog(&[&ibt(2, 0x42)]));
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.pbr(), 1);
    assert_eq!(g.reg(2), 0x42);
    assert_eq!(g.cbr(), 0x8000);
}

// ---- Memory ---------------------------------------------------------------

#[test]
fn ram_loads_and_stores() {
    let code = prog(&[
        &iwt(0, 0x1234),
        &iwt(1, 0x0100),
        &[0x31], // STW (R1)
        &iwt(3, 0x0201),
        &[0x33], // STW (R3), odd address: bytes swapped
        &iwt(4, 0x0300),
        &[ALT1, 0x34],             // STB (R4)
        &[to(5), 0x41],            // LDW (R1)
        &[to(6), ALT1, 0x41],      // LDB (R1)
        &[ALT2, 0xF0, 0x00, 0x04], // SM ($400), R0
        &[ALT1, 0xF7, 0x00, 0x04], // LM R7, ($400)
        &[ALT2, 0xA0, 0x10],       // SMS ($20), R0
        &[ALT1, 0xA8, 0x10],       // LMS R8, ($20)
        &iwt(0, 0xBEEF),
        &[0x90], // SBK -> $20
        &ibt(0, 1),
        &[ALT2, 0xDF], // RAMB = 1
        &iwt(0, 0xCAFE),
        &[0x31], // STW (R1) in bank $71
    ]);
    let (g, mem) = exec(&code, &[]);
    assert_eq!(&mem.ram[0x100..0x102], &[0x34, 0x12]);
    assert_eq!(&mem.ram[0x200..0x202], &[0x12, 0x34]);
    assert_eq!(&mem.ram[0x300..0x302], &[0x34, 0x00]);
    assert_eq!(g.reg(5), 0x1234);
    assert_eq!(g.reg(6), 0x0034);
    assert_eq!(&mem.ram[0x400..0x402], &[0x34, 0x12]);
    assert_eq!(g.reg(7), 0x1234);
    assert_eq!(g.reg(8), 0x1234);
    assert_eq!(&mem.ram[0x20..0x22], &[0xEF, 0xBE]);
    assert_eq!(g.rambr(), 1);
    assert_eq!(&mem.ram[0x1_0100..0x1_0102], &[0xFE, 0xCA]);
}

#[test]
fn rom_reads_through_r14_buffer() {
    let mut code = prog(&[
        &iwt(14, 0x1000),
        &[to(1), 0xEF],       // GETB
        &[to(2), ALT1, 0xEF], // GETBH (low byte from Sreg = R0)
        &[to(3), ALT2, 0xEF], // GETBL
        &[to(4), ALT3, 0xEF], // GETBS
        &[0xDF],              // GETC
        &ibt(0, 1),
        &[ALT3, 0xDF], // ROMB = 1
        &iwt(14, 0x8005),
        &[to(5), 0xEF],
    ]);
    code.resize(0x9000, 0);
    code[0x1000] = 0x9C;
    code[0x8005] = 0x77;
    let (g, _) = exec(&code, &[(0, 0xAB55)]);
    assert_eq!(g.reg(1), 0x009C);
    assert_eq!(g.reg(2), 0x9C55);
    assert_eq!(g.reg(3), 0xAB9C);
    assert_eq!(g.reg(4), 0xFF9C);
    assert_eq!(g.colr(), 0x9C);
    assert_eq!(g.rombr(), 1);
    assert_eq!(g.reg(5), 0x0077);
}

#[test]
fn getb_waits_for_rom_buffer() {
    let mut code = prog(&[&iwt(14, 0x1000), &[0xEF], &[NOP_OP]]);
    code.resize(0x1001, 0x5A);
    let (mut g, mut mem) = setup(&code);
    set_r(&mut g, 15, 0);
    let costs: Vec<u32> = (0..8).map(|_| g.step(&mut mem)).collect();
    // Steps: NOP (pipeline), IWT, GETB, NOP. The GETB waits for the
    // buffer reload started by the IWT and costs more than the NOP.
    assert!(costs[2] > costs[3], "{costs:?}");
    assert_eq!(g.reg(0), 0x5A);
}

// ---- Cache ------------------------------------------------------------------

#[test]
fn cache_op_sets_cbr_and_snes_window_shows_code() {
    let mut code = vec![NOP_OP; 0x40];
    code[0x25] = 0x02; // CACHE -> CBR = $20
    code[0x26..0x28].copy_from_slice(&ibt(1, 7));
    code[0x28] = STOP;
    let (mut g, mut mem) = setup(&code);
    run_from(&mut g, &mut mem, 0x25);
    assert_eq!(g.cbr(), 0x20);
    assert_eq!(g.reg(1), 7);
    assert_eq!(g.read_io(0x303E), 0x20);
    for i in 0x20..0x30u16 {
        assert_eq!(
            g.read_io(0x3100 + i),
            code[usize::from(i)],
            "cache byte {i:#x}"
        );
    }
}

#[test]
fn snes_loaded_cache_code_runs_without_rom() {
    // ROM is all STOP; the cached line is the real program.
    let (mut g, mut mem) = setup(&[]);
    let line = [0xA1, 0x55, STOP, NOP_OP, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1];
    for (i, &b) in line.iter().enumerate() {
        g.write_io(0x3100 + i as u16, b);
    }
    g.write_io(0x303A, 0); // the SNES keeps the Game Pak buses
    run_from(&mut g, &mut mem, 0);
    assert_eq!(g.reg(1), 0x55);
}

#[test]
fn clearing_go_aborts_and_flushes_cache() {
    let mut code = vec![NOP_OP; 0x40];
    code[0x30] = 0x02; // CACHE
    code[0x31..0x33].copy_from_slice(&[0x05, 0xFE]); // BRA -2 (to $31)
    let (mut g, mut mem) = setup(&code);
    set_r(&mut g, 15, 0x30);
    g.run(&mut mem, 5000);
    assert!(g.running());
    assert_eq!(g.cbr(), 0x30);
    g.write_io(0x3030, 0);
    assert!(!g.running());
    assert_eq!(g.cbr(), 0);
    assert!(!g.irq_line(), "aborting does not raise the IRQ");
}

// ---- STOP and IRQ ------------------------------------------------------------

#[test]
fn stop_raises_irq_cleared_by_sfr_read() {
    let (mut g, _) = exec(&[NOP_OP, STOP, NOP_OP], &[]);
    assert!(!g.running());
    assert!(g.irq_line());
    assert_eq!(g.reg(15), 3);
    assert_eq!(g.read_io(0x3031) & 0x80, 0x80);
    assert!(!g.irq_line());
    assert_eq!(g.read_io(0x3031) & 0x80, 0);

    // Masked through CFGR bit 7.
    let (mut g, mut mem) = setup(&[STOP, NOP_OP]);
    g.write_io(0x3037, cfgr::IRQ_MASK);
    run_from(&mut g, &mut mem, 0);
    assert!(!g.running() && !g.irq_line());
}

#[test]
fn io_mirrors_and_versions() {
    let mut g = Gsu::new();
    set_r(&mut g, 1, 0xBEEF);
    assert_eq!(g.read_io(0x3002), 0xEF);
    assert_eq!(g.read_io(0x3343), 0xBE, "$3300-$34FF mirror $3000");
    assert_eq!(g.read_io(0x3042), 0xEF);
    assert_eq!(g.read_io(0x303B), VERSION_GSU2);
    assert_eq!(g.read_io(0x302B), VERSION_GSU2, "$3020 mirrors $3030");
    assert_eq!(g.read_io(0x3037), 0, "write-only reads 0");
    g.write_io(0x3034, 0x85);
    assert_eq!(g.pbr(), 0x05);
    g.write_io(0x3039, 0xFF);
    assert!(g.fast_clock());
    // Bus ownership needs GO.
    g.write_io(0x303A, scmr::RON | scmr::RAN);
    assert!(!g.rom_owned() && !g.ram_owned());
    g.write_io(0x3030, sfr::GO as u8);
    assert!(g.rom_owned() && g.ram_owned());
}

// ---- Timing ----------------------------------------------------------------

#[test]
fn clock_select_and_cache_speed() {
    // Uncached (ROM) NOPs: one memory access each.
    let (mut g, mut mem) = setup(&[NOP_OP; 0x400]);
    set_r(&mut g, 15, 0x300);
    let slow = g.step(&mut mem);
    g.write_io(0x3039, 1);
    let fast = g.step(&mut mem);
    assert_eq!((slow, fast), (6, 5));

    // Cached NOPs: one GSU cycle each, after the line fill.
    let (mut g, mut mem) = setup(&[NOP_OP; 64]);
    set_r(&mut g, 15, 0);
    let fill = g.step(&mut mem);
    let hit = g.step(&mut mem);
    assert_eq!((fill, hit), (16 * 6, 2));
    g.write_io(0x3039, 1);
    assert_eq!(g.step(&mut mem), 1);

    // FMULT costs extra cycles, fewer with CFGR.MS0.
    let (mut g, mut mem) = setup(&[0x9F; 32]);
    set_r(&mut g, 15, 0);
    g.step(&mut mem);
    g.step(&mut mem);
    let fmult = g.step(&mut mem);
    g.write_io(0x3037, cfgr::MS0);
    let fmult_fast = g.step(&mut mem);
    assert_eq!((fmult, fmult_fast), (2 + 14, 2 + 6));
}

#[test]
fn run_pays_overshoot_on_next_call() {
    let (mut g, mut mem) = setup(&[]);
    let line = [0x05, 0xFE, NOP_OP, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1];
    for (i, &b) in line.iter().enumerate() {
        g.write_io(0x3100 + i as u16, b);
    }
    set_r(&mut g, 15, 0);
    // A cached instruction costs 2 master cycles: 1 cycle of budget
    // runs one and leaves 1 of debt, so the next 1 runs nothing.
    g.run(&mut mem, 1);
    let r15 = g.reg(15);
    g.run(&mut mem, 1);
    assert_eq!(g.reg(15), r15);
    g.run(&mut mem, 2);
    assert_ne!(g.reg(15), r15);
}

// ---- Bitmap unit -------------------------------------------------------------

/// Independent restatement of fullsnes' tile number formulas.
fn tile_number(height: u8, x: u32, y: u32) -> u32 {
    match height {
        0 => (x / 8) * 0x10 + y / 8,
        1 => (x / 8) * 0x14 + y / 8,
        2 => (x / 8) * 0x18 + y / 8,
        _ => (y / 0x80) * 0x200 + (x / 0x80) * 0x100 + ((y / 8) & 15) * 0x10 + ((x / 8) & 15),
    }
}

/// Pixel (`x`, `y`) decoded from SNES bitplanes in `ram`.
fn pixel_at(ram: &[u8], md: u8, height: u8, scbr: u8, x: u32, y: u32) -> u8 {
    let bpp = [2, 4, 4, 8][usize::from(md)];
    let row = tile_number(height, x, y) * bpp * 8 + u32::from(scbr) * 0x400 + (y & 7) * 2;
    let mut v = 0;
    for n in 0..bpp {
        let byte = ram[((row + (n / 2) * 16 + (n & 1)) & 0x1_FFFF) as usize];
        v |= ((byte >> (7 - (x & 7))) & 1) << n;
    }
    v
}

fn scmr_value(md: u8, height: u8) -> u8 {
    md | ((height & 1) << 2) | ((height & 2) << 4) | scmr::RON | scmr::RAN
}

/// COLOR (from R0) ; PLOT ; DEC R1 ; RPIX (into R0) ; STOP.
const PLOT_PROG: [u8; 7] = [0x4E, 0x4C, 0xE1, ALT1, 0x4C, STOP, NOP_OP];

#[test]
fn plot_layouts_all_depths_and_heights() {
    let points = [
        (0u16, 0u16),
        (7, 0),
        (8, 9),
        (100, 127),
        (255, 50),
        (37, 150),
        (200, 191),
    ];
    for md in [0u8, 1, 3] {
        for height in 0u8..4 {
            for &(x, y) in &points {
                let max_y = [128, 160, 192, 256][usize::from(height)];
                if y >= max_y {
                    continue;
                }
                let color = [3u8, 13, 0xA7][[0, 1, 1, 2][usize::from(md)]];
                let scbr = 2;
                let (mut g, mut mem) = setup(&PLOT_PROG);
                g.write_io(0x303A, scmr_value(md, height));
                g.write_io(0x3038, scbr);
                set_r(&mut g, 0, u16::from(color));
                set_r(&mut g, 1, x);
                set_r(&mut g, 2, y);
                run_from(&mut g, &mut mem, 0);
                let ctx = (md, height, x, y);
                assert_eq!(g.reg(0), u16::from(color), "RPIX read back {ctx:?}");
                assert_eq!(g.reg(1), x, "PLOT increments R1, DEC undoes it");
                let (x, y) = (u32::from(x), u32::from(y));
                assert_eq!(pixel_at(&mem.ram, md, height, scbr, x, y), color, "{ctx:?}");
                // Exactly the bits of this pixel were set.
                let set: u32 = mem.ram.iter().map(|b| b.count_ones()).sum();
                assert_eq!(set, color.count_ones(), "{ctx:?}");
            }
        }
    }
}

#[test]
fn plot_obj_mode_from_por() {
    // POR.OBJ overrides the SCMR height: (200, 140) is tile $3?? in OBJ
    // layout.
    let code = [
        0xA0, 0x10, // IBT R0, #$10
        ALT1, 0x4E, // CMODE: OBJ
        0xA0, 0x02, // IBT R0, #2
        0x4E, 0x4C, 0xE1, ALT1, 0x4C, STOP, NOP_OP,
    ];
    let (mut g, mut mem) = setup(&code);
    g.write_io(0x303A, scmr_value(0, 0));
    set_r(&mut g, 1, 200);
    set_r(&mut g, 2, 140);
    run_from(&mut g, &mut mem, 0);
    assert_eq!(g.por(), por::OBJ);
    assert_eq!(g.reg(0), 2);
    assert_eq!(pixel_at(&mem.ram, 0, 3, 0, 200, 140), 2);
}

#[test]
fn plot_row_fills_and_partial_rows_merge_with_ram() {
    // 2 bpp: plot x=1 with color 2 over RAM already holding $FF planes.
    let (mut g, mut mem) = setup(&PLOT_PROG);
    mem.ram[0] = 0xFF;
    mem.ram[1] = 0xFF;
    mem.ram[2] = 0x11;
    g.write_io(0x303A, scmr_value(0, 0));
    set_r(&mut g, 0, 2);
    set_r(&mut g, 1, 1);
    run_from(&mut g, &mut mem, 0);
    assert_eq!(&mem.ram[..3], &[0xBF, 0xFF, 0x11]);

    // A full row of 8 plots is written without reading RAM.
    let mut code = vec![0x4E];
    code.extend_from_slice(&[0x4C; 8]);
    code.extend_from_slice(&[ALT1, 0x4C, STOP, NOP_OP]);
    let (mut g, mut mem) = setup(&code);
    mem.ram[0] = 0x0F;
    g.write_io(0x303A, scmr_value(0, 0));
    set_r(&mut g, 0, 2);
    run_from(&mut g, &mut mem, 0);
    assert_eq!(&mem.ram[..2], &[0x00, 0xFF]);
    assert_eq!(g.reg(1), 8);
}

#[test]
fn plot_transparency_and_dither() {
    // Color 0 is skipped unless POR bit 0 is set.
    for (por_bits, expect) in [(0u8, 0xFFu8), (por::TRANSPARENT, 0x7F)] {
        let code = [
            0xA0,
            por_bits as i8 as u8,
            ALT1,
            0x4E, // CMODE
            0xA0,
            0x00,
            0x4E,
            0x4C, // COLOR 0, PLOT (0,0)
            ALT1,
            0x4C,
            STOP,
            NOP_OP,
        ];
        let (mut g, mut mem) = setup(&code);
        mem.ram[0] = 0xFF;
        g.write_io(0x303A, scmr_value(0, 0));
        run_from(&mut g, &mut mem, 0);
        assert_eq!(mem.ram[0], expect, "POR {por_bits:#x}");
    }
    // 256 colors: only the whole byte 0 is transparent, or the low
    // nibble with freeze-high.
    for (por_bits, color, plotted) in [(0u8, 0x10u8, true), (por::FREEZE_HIGH, 0x10, false)] {
        let code = [
            0xA0, por_bits, ALT1, 0x4E, 0x4C, 0xE1, ALT1, 0x4C, STOP, NOP_OP,
        ];
        let (mut g, mut mem) = setup(&code);
        g.write_io(0x303A, scmr_value(3, 0));
        // Set COLR directly through a COLOR before the CMODE.
        let mut pre = vec![0xA0, color as i8 as u8, 0x4E];
        pre.extend_from_slice(&code);
        mem.rom[..pre.len()].copy_from_slice(&pre);
        run_from(&mut g, &mut mem, 0);
        assert_eq!(g.reg(0) != 0, plotted, "POR {por_bits:#x}");
    }
    // Dither: odd x ^ y takes the high nibble.
    let mut code = vec![0xA0, por::DITHER, ALT1, 0x4E, 0xA0, 0x31, 0x4E];
    code.extend_from_slice(&[0x4C, 0x4C, ALT1, 0x4C, STOP, NOP_OP]);
    let (mut g, mut mem) = setup(&code);
    g.write_io(0x303A, scmr_value(1, 0));
    run_from(&mut g, &mut mem, 0);
    assert_eq!(pixel_at(&mem.ram, 1, 0, 0, 0, 0), 1);
    assert_eq!(pixel_at(&mem.ram, 1, 0, 0, 1, 0), 3);
}

#[test]
fn color_high_nibble_and_freeze_high() {
    let code = [
        0xA0,
        0x50,
        0x4E, // COLOR $50
        0xA0,
        por::FREEZE_HIGH as i8 as u8,
        ALT1,
        0x4E,
        0xA0,
        0x3C,
        0x4E, // COLOR $3C -> $5C
        to(3),
        0xA0,
        0x00, // keep COLR in R3 below
        STOP,
        NOP_OP,
    ];
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.colr(), 0x5C);

    let code = [
        0xA0,
        0x50,
        0x4E,
        0xA0,
        por::HIGH_NIBBLE as i8 as u8,
        ALT1,
        0x4E,
        0xA0,
        0x3C,
        0x4E, // COLOR: low nibble <- $3
        STOP,
        NOP_OP,
    ];
    let (g, _) = exec(&code, &[]);
    assert_eq!(g.colr(), 0x53);
}

// ---- Robustness and save states ---------------------------------------------

fn lcg(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(1442695040888963407);
    *seed >> 33
}

#[test]
fn random_programs_and_io_never_panic() {
    let mut seed = 0x5EED_u64;
    for _ in 0..40 {
        let mut mem = Mem::new();
        for b in &mut mem.rom {
            *b = lcg(&mut seed) as u8;
        }
        let mut g = Gsu::new();
        for _ in 0..64 {
            let addr = 0x3000 + (lcg(&mut seed) as u16 % 0x500);
            if lcg(&mut seed) & 1 == 0 {
                g.write_io(addr, lcg(&mut seed) as u8);
            } else {
                g.read_io(addr);
            }
        }
        set_r(&mut g, 15, lcg(&mut seed) as u16);
        for _ in 0..20 {
            g.run(&mut mem, 5_000);
            if !g.running() {
                g.write_io(0x301F, lcg(&mut seed) as u8);
            }
        }
    }
}

fn save(g: &Gsu) -> Vec<u8> {
    let mut w = StateWriter::new();
    g.save(&mut w);
    w.finish()
}

#[test]
fn save_state_round_trip_resumes_identically() {
    let mut mem = Mem::new();
    let mut seed = 7;
    for b in &mut mem.rom {
        *b = lcg(&mut seed) as u8;
    }
    let mut g = Gsu::new();
    g.write_io(0x303A, scmr::RON | scmr::RAN | 1);
    set_r(&mut g, 15, 0x1234);
    g.run(&mut mem, 3_333);
    let state = save(&g);
    let ram = mem.ram.clone();

    let mut h = Gsu::new();
    let mut r = StateReader::new(&state);
    h.load(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(save(&h), state);

    let mut mem2 = Mem {
        rom: mem.rom.clone(),
        ram,
    };
    g.run(&mut mem, 20_000);
    h.run(&mut mem2, 20_000);
    assert_eq!(save(&g), save(&h));
    assert_eq!(mem.ram, mem2.ram);
}

#[test]
fn corrupt_states_are_rejected() {
    let state = save(&Gsu::new());
    for len in [0, 10, state.len() - 1] {
        let mut r = StateReader::new(&state[..len]);
        assert_eq!(Gsu::new().load(&mut r), Err(StateError::Truncated));
    }
    // Source register 16.
    let mut bad = state.clone();
    bad[34] = 16;
    let mut r = StateReader::new(&bad);
    assert!(matches!(
        Gsu::new().load(&mut r),
        Err(StateError::Invalid(_))
    ));
    // Positive budget (the last 8 bytes).
    let mut bad = state.clone();
    let n = bad.len();
    bad[n - 8] = 1;
    let mut r = StateReader::new(&bad);
    assert!(matches!(
        Gsu::new().load(&mut r),
        Err(StateError::Invalid(_))
    ));
}

#[test]
fn reset_keeps_nothing_but_version() {
    let (mut g, _) = exec(&prog(&[&ibt(3, 9)]), &[]);
    g.reset();
    assert_eq!(g.reg(3), 0);
    assert!(!g.irq_line());
    assert_eq!(g.read_io(0x303B), VERSION_GSU2);
}

#[test]
fn rom_vectors_point_to_wram() {
    assert_eq!(
        u16::from_le_bytes([ROM_VECTORS[0xE], ROM_VECTORS[0xF]]),
        0x010C
    );
    assert_eq!(
        u16::from_le_bytes([ROM_VECTORS[0xA], ROM_VECTORS[0xB]]),
        0x0108
    );
}
