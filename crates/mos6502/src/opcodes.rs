//! Opcode decoding: mnemonic, addressing mode and base cycle count for
//! every implemented opcode.
//!
//! Cycle counts are the documented base counts. The CPU adds one cycle for
//! read instructions whose indexed address crosses a page, and one or two
//! cycles for taken branches (see [`crate::Cpu::step`]).

/// Addressing modes of the NMOS 6502.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// No operand (`CLC`, `RTS`, ...).
    Implied,
    /// Operates on the accumulator (`ASL A`).
    Accumulator,
    /// `#$nn`
    Immediate,
    /// `$nn`
    ZeroPage,
    /// `$nn,X`, wraps within the zero page.
    ZeroPageX,
    /// `$nn,Y`, wraps within the zero page.
    ZeroPageY,
    /// `$nnnn`
    Absolute,
    /// `$nnnn,X`
    AbsoluteX,
    /// `$nnnn,Y`
    AbsoluteY,
    /// `($nnnn)`, only used by `JMP`; has the page wrap bug.
    Indirect,
    /// `($nn,X)`, pointer read wraps within the zero page.
    IndirectX,
    /// `($nn),Y`, pointer read wraps within the zero page.
    IndirectY,
    /// Signed 8-bit branch offset.
    Relative,
}

impl Mode {
    /// Total instruction length in bytes (opcode plus operand).
    pub const fn instruction_len(self) -> u16 {
        match self {
            Mode::Implied | Mode::Accumulator => 1,
            Mode::Absolute | Mode::AbsoluteX | Mode::AbsoluteY | Mode::Indirect => 3,
            _ => 2,
        }
    }
}

/// Operations: the official ones and every unofficial one except `JAM`.
/// Unofficial mnemonics follow the NESdev wiki ("CPU unofficial
/// opcodes"); `LAX #imm` (`$AB`, also called `LXA`) is `Lax` with
/// [`Mode::Immediate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[rustfmt::skip]
pub enum Op {
    Adc, And, Asl, Bcc, Bcs, Beq, Bit, Bmi, Bne, Bpl, Brk, Bvc, Bvs, Clc,
    Cld, Cli, Clv, Cmp, Cpx, Cpy, Dec, Dex, Dey, Eor, Inc, Inx, Iny, Jmp,
    Jsr, Lda, Ldx, Ldy, Lsr, Nop, Ora, Pha, Php, Pla, Plp, Rol, Ror, Rti,
    Rts, Sbc, Sec, Sed, Sei, Sta, Stx, Sty, Tax, Tay, Tsx, Txa, Txs, Tya,
    // Unofficial.
    Dcp, Isb, Lax, Rla, Rra, Sax, Slo, Sre,
    Ahx, Alr, Anc, Arr, Axs, Las, Shx, Shy, Tas, Xaa,
}

impl Op {
    /// Upper-case mnemonic as used in nestest logs (`ISB`, not `ISC`).
    pub const fn mnemonic(self) -> &'static str {
        match self {
            Op::Adc => "ADC",
            Op::And => "AND",
            Op::Asl => "ASL",
            Op::Bcc => "BCC",
            Op::Bcs => "BCS",
            Op::Beq => "BEQ",
            Op::Bit => "BIT",
            Op::Bmi => "BMI",
            Op::Bne => "BNE",
            Op::Bpl => "BPL",
            Op::Brk => "BRK",
            Op::Bvc => "BVC",
            Op::Bvs => "BVS",
            Op::Clc => "CLC",
            Op::Cld => "CLD",
            Op::Cli => "CLI",
            Op::Clv => "CLV",
            Op::Cmp => "CMP",
            Op::Cpx => "CPX",
            Op::Cpy => "CPY",
            Op::Dec => "DEC",
            Op::Dex => "DEX",
            Op::Dey => "DEY",
            Op::Eor => "EOR",
            Op::Inc => "INC",
            Op::Inx => "INX",
            Op::Iny => "INY",
            Op::Jmp => "JMP",
            Op::Jsr => "JSR",
            Op::Lda => "LDA",
            Op::Ldx => "LDX",
            Op::Ldy => "LDY",
            Op::Lsr => "LSR",
            Op::Nop => "NOP",
            Op::Ora => "ORA",
            Op::Pha => "PHA",
            Op::Php => "PHP",
            Op::Pla => "PLA",
            Op::Plp => "PLP",
            Op::Rol => "ROL",
            Op::Ror => "ROR",
            Op::Rti => "RTI",
            Op::Rts => "RTS",
            Op::Sbc => "SBC",
            Op::Sec => "SEC",
            Op::Sed => "SED",
            Op::Sei => "SEI",
            Op::Sta => "STA",
            Op::Stx => "STX",
            Op::Sty => "STY",
            Op::Tax => "TAX",
            Op::Tay => "TAY",
            Op::Tsx => "TSX",
            Op::Txa => "TXA",
            Op::Txs => "TXS",
            Op::Tya => "TYA",
            Op::Dcp => "DCP",
            Op::Isb => "ISB",
            Op::Lax => "LAX",
            Op::Rla => "RLA",
            Op::Rra => "RRA",
            Op::Sax => "SAX",
            Op::Slo => "SLO",
            Op::Sre => "SRE",
            Op::Ahx => "AHX",
            Op::Alr => "ALR",
            Op::Anc => "ANC",
            Op::Arr => "ARR",
            Op::Axs => "AXS",
            Op::Las => "LAS",
            Op::Shx => "SHX",
            Op::Shy => "SHY",
            Op::Tas => "TAS",
            Op::Xaa => "XAA",
        }
    }

    /// Read instructions take one extra cycle when an indexed address
    /// (`abs,X`, `abs,Y`, `(zp),Y`) crosses a page, spent on a dummy read
    /// from the address with the unfixed high byte. Stores and
    /// read-modify-write instructions always perform that dummy read and
    /// take the fixed longer count.
    pub(crate) const fn page_cross_penalty(self) -> bool {
        matches!(
            self,
            Op::Adc
                | Op::And
                | Op::Cmp
                | Op::Eor
                | Op::Lda
                | Op::Ldx
                | Op::Ldy
                | Op::Ora
                | Op::Sbc
                | Op::Lax
                | Op::Las
                | Op::Nop
        )
    }
}

/// A decoded opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instr {
    pub op: Op,
    pub mode: Mode,
    /// Base cycle count, before page-cross and branch penalties.
    pub cycles: u8,
    /// `false` for unofficial (undocumented) opcodes.
    pub official: bool,
}

const fn o(op: Op, mode: Mode, cycles: u8) -> Option<Instr> {
    Some(Instr {
        op,
        mode,
        cycles,
        official: true,
    })
}

const fn u(op: Op, mode: Mode, cycles: u8) -> Option<Instr> {
    Some(Instr {
        op,
        mode,
        cycles,
        official: false,
    })
}

/// Decodes an opcode byte. Returns `None` only for the twelve `JAM`/`KIL`
/// opcodes (`$02 $12 $22 $32 $42 $52 $62 $72 $92 $B2 $D2 $F2`), which
/// lock up the CPU.
pub const fn decode(opcode: u8) -> Option<Instr> {
    use Mode::*;
    use Op::*;
    match opcode {
        // Loads and stores.
        0xA9 => o(Lda, Immediate, 2),
        0xA5 => o(Lda, ZeroPage, 3),
        0xB5 => o(Lda, ZeroPageX, 4),
        0xAD => o(Lda, Absolute, 4),
        0xBD => o(Lda, AbsoluteX, 4),
        0xB9 => o(Lda, AbsoluteY, 4),
        0xA1 => o(Lda, IndirectX, 6),
        0xB1 => o(Lda, IndirectY, 5),
        0xA2 => o(Ldx, Immediate, 2),
        0xA6 => o(Ldx, ZeroPage, 3),
        0xB6 => o(Ldx, ZeroPageY, 4),
        0xAE => o(Ldx, Absolute, 4),
        0xBE => o(Ldx, AbsoluteY, 4),
        0xA0 => o(Ldy, Immediate, 2),
        0xA4 => o(Ldy, ZeroPage, 3),
        0xB4 => o(Ldy, ZeroPageX, 4),
        0xAC => o(Ldy, Absolute, 4),
        0xBC => o(Ldy, AbsoluteX, 4),
        0x85 => o(Sta, ZeroPage, 3),
        0x95 => o(Sta, ZeroPageX, 4),
        0x8D => o(Sta, Absolute, 4),
        0x9D => o(Sta, AbsoluteX, 5),
        0x99 => o(Sta, AbsoluteY, 5),
        0x81 => o(Sta, IndirectX, 6),
        0x91 => o(Sta, IndirectY, 6),
        0x86 => o(Stx, ZeroPage, 3),
        0x96 => o(Stx, ZeroPageY, 4),
        0x8E => o(Stx, Absolute, 4),
        0x84 => o(Sty, ZeroPage, 3),
        0x94 => o(Sty, ZeroPageX, 4),
        0x8C => o(Sty, Absolute, 4),

        // Register transfers.
        0xAA => o(Tax, Implied, 2),
        0xA8 => o(Tay, Implied, 2),
        0xBA => o(Tsx, Implied, 2),
        0x8A => o(Txa, Implied, 2),
        0x9A => o(Txs, Implied, 2),
        0x98 => o(Tya, Implied, 2),

        // Stack.
        0x48 => o(Pha, Implied, 3),
        0x08 => o(Php, Implied, 3),
        0x68 => o(Pla, Implied, 4),
        0x28 => o(Plp, Implied, 4),

        // Logic and arithmetic.
        0x29 => o(And, Immediate, 2),
        0x25 => o(And, ZeroPage, 3),
        0x35 => o(And, ZeroPageX, 4),
        0x2D => o(And, Absolute, 4),
        0x3D => o(And, AbsoluteX, 4),
        0x39 => o(And, AbsoluteY, 4),
        0x21 => o(And, IndirectX, 6),
        0x31 => o(And, IndirectY, 5),
        0x09 => o(Ora, Immediate, 2),
        0x05 => o(Ora, ZeroPage, 3),
        0x15 => o(Ora, ZeroPageX, 4),
        0x0D => o(Ora, Absolute, 4),
        0x1D => o(Ora, AbsoluteX, 4),
        0x19 => o(Ora, AbsoluteY, 4),
        0x01 => o(Ora, IndirectX, 6),
        0x11 => o(Ora, IndirectY, 5),
        0x49 => o(Eor, Immediate, 2),
        0x45 => o(Eor, ZeroPage, 3),
        0x55 => o(Eor, ZeroPageX, 4),
        0x4D => o(Eor, Absolute, 4),
        0x5D => o(Eor, AbsoluteX, 4),
        0x59 => o(Eor, AbsoluteY, 4),
        0x41 => o(Eor, IndirectX, 6),
        0x51 => o(Eor, IndirectY, 5),
        0x24 => o(Bit, ZeroPage, 3),
        0x2C => o(Bit, Absolute, 4),
        0x69 => o(Adc, Immediate, 2),
        0x65 => o(Adc, ZeroPage, 3),
        0x75 => o(Adc, ZeroPageX, 4),
        0x6D => o(Adc, Absolute, 4),
        0x7D => o(Adc, AbsoluteX, 4),
        0x79 => o(Adc, AbsoluteY, 4),
        0x61 => o(Adc, IndirectX, 6),
        0x71 => o(Adc, IndirectY, 5),
        0xE9 => o(Sbc, Immediate, 2),
        0xE5 => o(Sbc, ZeroPage, 3),
        0xF5 => o(Sbc, ZeroPageX, 4),
        0xED => o(Sbc, Absolute, 4),
        0xFD => o(Sbc, AbsoluteX, 4),
        0xF9 => o(Sbc, AbsoluteY, 4),
        0xE1 => o(Sbc, IndirectX, 6),
        0xF1 => o(Sbc, IndirectY, 5),
        0xC9 => o(Cmp, Immediate, 2),
        0xC5 => o(Cmp, ZeroPage, 3),
        0xD5 => o(Cmp, ZeroPageX, 4),
        0xCD => o(Cmp, Absolute, 4),
        0xDD => o(Cmp, AbsoluteX, 4),
        0xD9 => o(Cmp, AbsoluteY, 4),
        0xC1 => o(Cmp, IndirectX, 6),
        0xD1 => o(Cmp, IndirectY, 5),
        0xE0 => o(Cpx, Immediate, 2),
        0xE4 => o(Cpx, ZeroPage, 3),
        0xEC => o(Cpx, Absolute, 4),
        0xC0 => o(Cpy, Immediate, 2),
        0xC4 => o(Cpy, ZeroPage, 3),
        0xCC => o(Cpy, Absolute, 4),

        // Increments and decrements.
        0xE6 => o(Inc, ZeroPage, 5),
        0xF6 => o(Inc, ZeroPageX, 6),
        0xEE => o(Inc, Absolute, 6),
        0xFE => o(Inc, AbsoluteX, 7),
        0xE8 => o(Inx, Implied, 2),
        0xC8 => o(Iny, Implied, 2),
        0xC6 => o(Dec, ZeroPage, 5),
        0xD6 => o(Dec, ZeroPageX, 6),
        0xCE => o(Dec, Absolute, 6),
        0xDE => o(Dec, AbsoluteX, 7),
        0xCA => o(Dex, Implied, 2),
        0x88 => o(Dey, Implied, 2),

        // Shifts and rotates.
        0x0A => o(Asl, Accumulator, 2),
        0x06 => o(Asl, ZeroPage, 5),
        0x16 => o(Asl, ZeroPageX, 6),
        0x0E => o(Asl, Absolute, 6),
        0x1E => o(Asl, AbsoluteX, 7),
        0x4A => o(Lsr, Accumulator, 2),
        0x46 => o(Lsr, ZeroPage, 5),
        0x56 => o(Lsr, ZeroPageX, 6),
        0x4E => o(Lsr, Absolute, 6),
        0x5E => o(Lsr, AbsoluteX, 7),
        0x2A => o(Rol, Accumulator, 2),
        0x26 => o(Rol, ZeroPage, 5),
        0x36 => o(Rol, ZeroPageX, 6),
        0x2E => o(Rol, Absolute, 6),
        0x3E => o(Rol, AbsoluteX, 7),
        0x6A => o(Ror, Accumulator, 2),
        0x66 => o(Ror, ZeroPage, 5),
        0x76 => o(Ror, ZeroPageX, 6),
        0x6E => o(Ror, Absolute, 6),
        0x7E => o(Ror, AbsoluteX, 7),

        // Jumps and calls.
        0x4C => o(Jmp, Absolute, 3),
        0x6C => o(Jmp, Indirect, 5),
        0x20 => o(Jsr, Absolute, 6),
        0x60 => o(Rts, Implied, 6),
        0x40 => o(Rti, Implied, 6),
        0x00 => o(Brk, Implied, 7),

        // Branches.
        0x90 => o(Bcc, Relative, 2),
        0xB0 => o(Bcs, Relative, 2),
        0xF0 => o(Beq, Relative, 2),
        0x30 => o(Bmi, Relative, 2),
        0xD0 => o(Bne, Relative, 2),
        0x10 => o(Bpl, Relative, 2),
        0x50 => o(Bvc, Relative, 2),
        0x70 => o(Bvs, Relative, 2),

        // Status flags.
        0x18 => o(Clc, Implied, 2),
        0xD8 => o(Cld, Implied, 2),
        0x58 => o(Cli, Implied, 2),
        0xB8 => o(Clv, Implied, 2),
        0x38 => o(Sec, Implied, 2),
        0xF8 => o(Sed, Implied, 2),
        0x78 => o(Sei, Implied, 2),

        0xEA => o(Nop, Implied, 2),

        // Unofficial NOPs: implied, DOP (2 bytes) and TOP (3 bytes). They
        // still perform the operand read.
        0x1A | 0x3A | 0x5A | 0x7A | 0xDA | 0xFA => u(Nop, Implied, 2),
        0x80 | 0x82 | 0x89 | 0xC2 | 0xE2 => u(Nop, Immediate, 2),
        0x04 | 0x44 | 0x64 => u(Nop, ZeroPage, 3),
        0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 => u(Nop, ZeroPageX, 4),
        0x0C => u(Nop, Absolute, 4),
        0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => u(Nop, AbsoluteX, 4),

        // LAX: LDA + LDX. SAX: store A & X.
        0xA7 => u(Lax, ZeroPage, 3),
        0xB7 => u(Lax, ZeroPageY, 4),
        0xAF => u(Lax, Absolute, 4),
        0xBF => u(Lax, AbsoluteY, 4),
        0xA3 => u(Lax, IndirectX, 6),
        0xB3 => u(Lax, IndirectY, 5),
        0x87 => u(Sax, ZeroPage, 3),
        0x97 => u(Sax, ZeroPageY, 4),
        0x8F => u(Sax, Absolute, 4),
        0x83 => u(Sax, IndirectX, 6),

        // SBC #imm duplicate.
        0xEB => u(Sbc, Immediate, 2),

        // Immediate combos: AND+C=N, AND+LSR, AND+ROR with odd flags,
        // (A & X) - imm into X.
        0x0B | 0x2B => u(Anc, Immediate, 2),
        0x4B => u(Alr, Immediate, 2),
        0x6B => u(Arr, Immediate, 2),
        0xCB => u(Axs, Immediate, 2),
        // LAS: A, X, SP = mem & SP.
        0xBB => u(Las, AbsoluteY, 4),

        // Unstable on real hardware (see the crate docs for the model
        // used): XAA and LAX #imm mix in a chip-dependent constant; the
        // SH* stores AND the value with the base high byte + 1.
        0x8B => u(Xaa, Immediate, 2),
        0xAB => u(Lax, Immediate, 2),
        0x93 => u(Ahx, IndirectY, 6),
        0x9F => u(Ahx, AbsoluteY, 5),
        0x9B => u(Tas, AbsoluteY, 5),
        0x9C => u(Shy, AbsoluteX, 5),
        0x9E => u(Shx, AbsoluteY, 5),

        // Read-modify-write combos: DEC+CMP, INC+SBC, ASL+ORA, ROL+AND,
        // LSR+EOR, ROR+ADC.
        0xC7 => u(Dcp, ZeroPage, 5),
        0xD7 => u(Dcp, ZeroPageX, 6),
        0xCF => u(Dcp, Absolute, 6),
        0xDF => u(Dcp, AbsoluteX, 7),
        0xDB => u(Dcp, AbsoluteY, 7),
        0xC3 => u(Dcp, IndirectX, 8),
        0xD3 => u(Dcp, IndirectY, 8),
        0xE7 => u(Isb, ZeroPage, 5),
        0xF7 => u(Isb, ZeroPageX, 6),
        0xEF => u(Isb, Absolute, 6),
        0xFF => u(Isb, AbsoluteX, 7),
        0xFB => u(Isb, AbsoluteY, 7),
        0xE3 => u(Isb, IndirectX, 8),
        0xF3 => u(Isb, IndirectY, 8),
        0x07 => u(Slo, ZeroPage, 5),
        0x17 => u(Slo, ZeroPageX, 6),
        0x0F => u(Slo, Absolute, 6),
        0x1F => u(Slo, AbsoluteX, 7),
        0x1B => u(Slo, AbsoluteY, 7),
        0x03 => u(Slo, IndirectX, 8),
        0x13 => u(Slo, IndirectY, 8),
        0x27 => u(Rla, ZeroPage, 5),
        0x37 => u(Rla, ZeroPageX, 6),
        0x2F => u(Rla, Absolute, 6),
        0x3F => u(Rla, AbsoluteX, 7),
        0x3B => u(Rla, AbsoluteY, 7),
        0x23 => u(Rla, IndirectX, 8),
        0x33 => u(Rla, IndirectY, 8),
        0x47 => u(Sre, ZeroPage, 5),
        0x57 => u(Sre, ZeroPageX, 6),
        0x4F => u(Sre, Absolute, 6),
        0x5F => u(Sre, AbsoluteX, 7),
        0x5B => u(Sre, AbsoluteY, 7),
        0x43 => u(Sre, IndirectX, 8),
        0x53 => u(Sre, IndirectY, 8),
        0x67 => u(Rra, ZeroPage, 5),
        0x77 => u(Rra, ZeroPageX, 6),
        0x6F => u(Rra, Absolute, 6),
        0x7F => u(Rra, AbsoluteX, 7),
        0x7B => u(Rra, AbsoluteY, 7),
        0x63 => u(Rra, IndirectX, 8),
        0x73 => u(Rra, IndirectY, 8),

        _ => None,
    }
}
