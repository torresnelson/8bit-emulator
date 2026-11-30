//! Opcode names for tracing and test reports.

/// Assembler template of each opcode in Sony syntax: `dp` direct page,
/// `abs` absolute, `m.b` 13-bit address plus bit, `rel` branch offset,
/// `#imm` immediate, `up` `PCALL` page offset, `dd, ds` destination and
/// source direct-page operands (encoded source first).
#[rustfmt::skip]
const MNEMONICS: [&str; 256] = [
    // $0x
    "NOP", "TCALL 0", "SET1 dp.0", "BBS dp.0, rel",
    "OR A, dp", "OR A, abs", "OR A, (X)", "OR A, [dp+X]",
    "OR A, #imm", "OR dd, ds", "OR1 C, m.b", "ASL dp",
    "ASL abs", "PUSH PSW", "TSET1 abs", "BRK",
    // $1x
    "BPL rel", "TCALL 1", "CLR1 dp.0", "BBC dp.0, rel",
    "OR A, dp+X", "OR A, abs+X", "OR A, abs+Y", "OR A, [dp]+Y",
    "OR dp, #imm", "OR (X), (Y)", "DECW dp", "ASL dp+X",
    "ASL A", "DEC X", "CMP X, abs", "JMP [abs+X]",
    // $2x
    "CLRP", "TCALL 2", "SET1 dp.1", "BBS dp.1, rel",
    "AND A, dp", "AND A, abs", "AND A, (X)", "AND A, [dp+X]",
    "AND A, #imm", "AND dd, ds", "OR1 C, /m.b", "ROL dp",
    "ROL abs", "PUSH A", "CBNE dp, rel", "BRA rel",
    // $3x
    "BMI rel", "TCALL 3", "CLR1 dp.1", "BBC dp.1, rel",
    "AND A, dp+X", "AND A, abs+X", "AND A, abs+Y", "AND A, [dp]+Y",
    "AND dp, #imm", "AND (X), (Y)", "INCW dp", "ROL dp+X",
    "ROL A", "INC X", "CMP X, dp", "CALL abs",
    // $4x
    "SETP", "TCALL 4", "SET1 dp.2", "BBS dp.2, rel",
    "EOR A, dp", "EOR A, abs", "EOR A, (X)", "EOR A, [dp+X]",
    "EOR A, #imm", "EOR dd, ds", "AND1 C, m.b", "LSR dp",
    "LSR abs", "PUSH X", "TCLR1 abs", "PCALL up",
    // $5x
    "BVC rel", "TCALL 5", "CLR1 dp.2", "BBC dp.2, rel",
    "EOR A, dp+X", "EOR A, abs+X", "EOR A, abs+Y", "EOR A, [dp]+Y",
    "EOR dp, #imm", "EOR (X), (Y)", "CMPW YA, dp", "LSR dp+X",
    "LSR A", "MOV X, A", "CMP Y, abs", "JMP abs",
    // $6x
    "CLRC", "TCALL 6", "SET1 dp.3", "BBS dp.3, rel",
    "CMP A, dp", "CMP A, abs", "CMP A, (X)", "CMP A, [dp+X]",
    "CMP A, #imm", "CMP dd, ds", "AND1 C, /m.b", "ROR dp",
    "ROR abs", "PUSH Y", "DBNZ dp, rel", "RET",
    // $7x
    "BVS rel", "TCALL 7", "CLR1 dp.3", "BBC dp.3, rel",
    "CMP A, dp+X", "CMP A, abs+X", "CMP A, abs+Y", "CMP A, [dp]+Y",
    "CMP dp, #imm", "CMP (X), (Y)", "ADDW YA, dp", "ROR dp+X",
    "ROR A", "MOV A, X", "CMP Y, dp", "RETI",
    // $8x
    "SETC", "TCALL 8", "SET1 dp.4", "BBS dp.4, rel",
    "ADC A, dp", "ADC A, abs", "ADC A, (X)", "ADC A, [dp+X]",
    "ADC A, #imm", "ADC dd, ds", "EOR1 C, m.b", "DEC dp",
    "DEC abs", "MOV Y, #imm", "POP PSW", "MOV dp, #imm",
    // $9x
    "BCC rel", "TCALL 9", "CLR1 dp.4", "BBC dp.4, rel",
    "ADC A, dp+X", "ADC A, abs+X", "ADC A, abs+Y", "ADC A, [dp]+Y",
    "ADC dp, #imm", "ADC (X), (Y)", "SUBW YA, dp", "DEC dp+X",
    "DEC A", "MOV X, SP", "DIV YA, X", "XCN A",
    // $Ax
    "EI", "TCALL 10", "SET1 dp.5", "BBS dp.5, rel",
    "SBC A, dp", "SBC A, abs", "SBC A, (X)", "SBC A, [dp+X]",
    "SBC A, #imm", "SBC dd, ds", "MOV1 C, m.b", "INC dp",
    "INC abs", "CMP Y, #imm", "POP A", "MOV (X)+, A",
    // $Bx
    "BCS rel", "TCALL 11", "CLR1 dp.5", "BBC dp.5, rel",
    "SBC A, dp+X", "SBC A, abs+X", "SBC A, abs+Y", "SBC A, [dp]+Y",
    "SBC dp, #imm", "SBC (X), (Y)", "MOVW YA, dp", "INC dp+X",
    "INC A", "MOV SP, X", "DAS A", "MOV A, (X)+",
    // $Cx
    "DI", "TCALL 12", "SET1 dp.6", "BBS dp.6, rel",
    "MOV dp, A", "MOV abs, A", "MOV (X), A", "MOV [dp+X], A",
    "CMP X, #imm", "MOV abs, X", "MOV1 m.b, C", "MOV dp, Y",
    "MOV abs, Y", "MOV X, #imm", "POP X", "MUL YA",
    // $Dx
    "BNE rel", "TCALL 13", "CLR1 dp.6", "BBC dp.6, rel",
    "MOV dp+X, A", "MOV abs+X, A", "MOV abs+Y, A", "MOV [dp]+Y, A",
    "MOV dp, X", "MOV dp+Y, X", "MOVW dp, YA", "MOV dp+X, Y",
    "DEC Y", "MOV A, Y", "CBNE dp+X, rel", "DAA A",
    // $Ex
    "CLRV", "TCALL 14", "SET1 dp.7", "BBS dp.7, rel",
    "MOV A, dp", "MOV A, abs", "MOV A, (X)", "MOV A, [dp+X]",
    "MOV A, #imm", "MOV X, abs", "NOT1 m.b", "MOV Y, dp",
    "MOV Y, abs", "NOTC", "POP Y", "SLEEP",
    // $Fx
    "BEQ rel", "TCALL 15", "CLR1 dp.7", "BBC dp.7, rel",
    "MOV A, dp+X", "MOV A, abs+X", "MOV A, abs+Y", "MOV A, [dp]+Y",
    "MOV X, dp", "MOV X, dp+Y", "MOV dd, ds", "MOV Y, dp+X",
    "INC Y", "MOV Y, A", "DBNZ Y, rel", "STOP",
];

/// Assembler template of `opcode`, for example `"MOV A, [dp]+Y"` for `$F7`.
pub fn mnemonic(opcode: u8) -> &'static str {
    MNEMONICS[usize::from(opcode)]
}
