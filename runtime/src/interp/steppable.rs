//! The instruction forms tc IR may leave to a one-instruction interpreter step (deusex-web
//! issue 2958; step.rs runs them). An allowlist: the interpreter runs many more forms than
//! these, but a form is listed only once a test has run its bytes on a processor and compared
//! the step with it (tests_step_rows.rs), so compiled code never depends on a form nobody has
//! checked. tc asks at translate time (a form not listed is reported there), and the step
//! refuses one at run time.
//!
//! To add a form: its `Code` here and its bytes in tests_step_rows.rs `CASES`. The test fails
//! for a row without a case.

use iced_x86::{
    Code, CpuidFeature, FlowControl, Instruction, InstructionInfoFactory, Mnemonic, OpAccess,
    OpKind, Register,
};

/// The listed forms, by iced-x86 `Code` (one per opcode and operand form; a register and a
/// memory operand share one, and so do the plain and the lock-prefixed instruction).
#[rustfmt::skip]
pub(super) static ROWS: &[Code] = {
    use Code::*;
    &[
        // Forms tc IR doesn't lower that programs hold (the opcode corpus's not-lowered list,
        // deusex-web issue 2421): mostly lock-prefixed, on memory.
        Neg_rm8, Neg_rm16, Neg_rm32, Not_rm8, Not_rm16, Not_rm32,
        Adc_rm8_r8, Adc_rm16_r16, Adc_rm32_r32, Adc_r8_rm8, Adc_r16_rm16, Adc_r32_rm32,
        Adc_AL_imm8, Adc_AX_imm16, Adc_EAX_imm32, Adc_rm8_imm8, Adc_rm16_imm16, Adc_rm32_imm32,
        Adc_rm8_imm8_82, Adc_rm16_imm8, Adc_rm32_imm8,
        Sbb_rm8_r8, Sbb_rm16_r16, Sbb_rm32_r32, Sbb_r8_rm8, Sbb_r16_rm16, Sbb_r32_rm32,
        Sbb_AL_imm8, Sbb_AX_imm16, Sbb_EAX_imm32, Sbb_rm8_imm8, Sbb_rm16_imm16, Sbb_rm32_imm32,
        Sbb_rm8_imm8_82, Sbb_rm16_imm8, Sbb_rm32_imm8,
        Bts_rm16_r16, Bts_rm32_r32, Bts_rm16_imm8, Bts_rm32_imm8,
        Btr_rm16_r16, Btr_rm32_r32, Btr_rm16_imm8, Btr_rm32_imm8,
        Btc_rm16_r16, Btc_rm32_r32, Btc_rm16_imm8, Btc_rm32_imm8,
        Xchg_rm8_r8, Xchg_rm16_r16, Xchg_rm32_r32,
        Shl_rm8_imm8, Shl_rm16_imm8, Shr_rm8_imm8, Shr_rm16_imm8,
        Sar_rm8_imm8, Sar_rm16_imm8, Sal_rm8_imm8, Sal_rm16_imm8,
        Rcl_rm8_1, Rcl_rm8_imm8, Rcl_rm8_CL, Rcl_rm16_1, Rcl_rm16_imm8, Rcl_rm16_CL,
        Rcl_rm32_1, Rcl_rm32_imm8, Rcl_rm32_CL,
        Rcr_rm8_1, Rcr_rm8_imm8, Rcr_rm8_CL, Rcr_rm16_1, Rcr_rm16_imm8, Rcr_rm16_CL,
        Rcr_rm32_1, Rcr_rm32_imm8, Rcr_rm32_CL,
        Popaw, Push_imm16, Pushw_imm8, Prefetchw_m8,
        // A selector's test before it is loaded (Red Alert's saved context; issue 2958).
        Verr_rm16, Verr_r32m16,
        // Ordinary forms, for code whose bytes are only known at run time (a rewritten site's
        // variant) and for the tests that force a step where tc would lower.
        Add_rm8_r8, Add_rm16_r16, Add_rm32_r32, Add_r32_rm32, Add_rm32_imm8, Add_rm32_imm32,
        Sub_rm8_r8, Sub_rm16_r16, Sub_rm32_r32, Sub_r32_rm32, Sub_rm32_imm8, Sub_rm32_imm32,
        Xor_rm8_r8, Xor_rm16_r16, Xor_rm32_r32, Xor_r32_rm32, Xor_rm32_imm8, Xor_rm32_imm32,
        Cmp_rm8_r8, Cmp_rm16_r16, Cmp_rm32_r32, Cmp_r32_rm32, Cmp_rm32_imm8, Cmp_rm32_imm32,
        Test_rm32_r32,
        Mov_rm8_r8, Mov_r8_rm8, Mov_rm32_r32, Mov_r32_rm32, Mov_r32_imm32, Mov_rm32_imm32,
        Lea_r32_m, Inc_r32, Dec_r32, Inc_rm32, Dec_rm32, Push_r32, Pop_r32,
        Jmp_rel8_32, Jmp_rel32_32, Jmp_rm32,
        Jo_rel8_32, Jno_rel8_32, Jb_rel8_32, Jae_rel8_32, Je_rel8_32, Jne_rel8_32,
        Jbe_rel8_32, Ja_rel8_32, Js_rel8_32, Jns_rel8_32, Jp_rel8_32, Jnp_rel8_32,
        Jl_rel8_32, Jge_rel8_32, Jle_rel8_32, Jg_rel8_32,
        Jo_rel32_32, Jno_rel32_32, Jb_rel32_32, Jae_rel32_32, Je_rel32_32, Jne_rel32_32,
        Jbe_rel32_32, Ja_rel32_32, Js_rel32_32, Jns_rel32_32, Jp_rel32_32, Jnp_rel32_32,
        Jl_rel32_32, Jge_rel32_32, Jle_rel32_32, Jg_rel32_32,
        Call_rel32_32, Call_rm32, Retnd, Retnd_imm16,
        Div_rm32, Idiv_rm32, Std, Cld,
    ]
};

/// tc IR may leave `i` to an interpreter step: its form is listed, with no prefix the rows'
/// tests don't cover (rep/repne, which the listed instructions ignore or take as a hint, and a
/// 16-bit address size). A segment override is as good as none: the operand's address is
/// worked out by the code every instruction shares. And a form the processor shown hasn't
/// (`absent`), whose step delivers an invalid opcode: no row, as the tests' processor has it.
pub fn can_step(i: &Instruction) -> bool {
    let wide = |r: Register| r == Register::None || r.is_gpr32();
    absent(i)
        || ROWS.contains(&i.code())
            && !i.has_rep_prefix()
            && !i.has_repne_prefix()
            && ((0..i.op_count()).all(|n| i.op_kind(n) != OpKind::Memory)
                || (wide(i.memory_base()) && wide(i.memory_index()) && i.memory_displ_size() != 2))
}

/// Whether `i` is an instruction of an extension cpuid doesn't report (leaf 1's ECX: SSSE3,
/// SSE4.1, SSE4.2, AVX, FMA, F16C, AES, PCLMULQDQ; AVX2 and SSE4a have leaves cpuid shows as
/// absent), or xgetbv, which needs CR4.OSXSAVE (ECX bit 27 shows it: 0): an invalid opcode on
/// such a processor (Intel SDM vol. 2A 2.4, table 2-18 on, "#UD: If the corresponding CPUID
/// feature flag is 0"). tests_ud.rs holds this and cpuid together. A program that asks cpuid
/// first never runs one.
pub fn absent(i: &Instruction) -> bool {
    use CpuidFeature::*;
    i.code() == Code::Xgetbv
        || i.cpuid_features().iter().any(|f| {
            matches!(
                f,
                SSSE3 | SSE4_1 | SSE4_2 | SSE4A | AVX | AVX2 | FMA | F16C | AES | PCLMULQDQ
            )
        })
}

/// Whether an operand of `i` is an XMM register.
#[inline(always)]
pub fn has_xmm(i: &Instruction) -> bool {
    (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Register && i.op_register(n).is_xmm())
}

/// MXCSR's load and store, the scalar conversions to a general register, and SSE3's `fisttp`:
/// SSE/SSE2/SSE3 instructions whose operands needn't name an XMM register.
///
/// Fences (`lfence`/`mfence`/`sfence`), `prefetch*`, and SSE1/SSE2 MMX-register integer ops
/// (`maskmovq`, `pshufw`, `pavg*`, etc.) are deliberately excluded so non-`x64` builds keep
/// running them for compatibility with `tc` without `--sse` and `tests_mfence`/`tests_maskmov`.
#[inline(always)]
pub fn sse_without_xmm(i: &Instruction) -> bool {
    matches!(
        i.mnemonic(),
        Mnemonic::Ldmxcsr
            | Mnemonic::Stmxcsr
            | Mnemonic::Cvttss2si
            | Mnemonic::Cvtss2si
            | Mnemonic::Cvttsd2si
            | Mnemonic::Cvtsd2si
            | Mnemonic::Fisttp
    )
}

/// Whether `i` is an SSE instruction, an invalid opcode where cpuid shows a processor without
/// SSE (a program translated without tc --sse).
#[allow(dead_code)] // the runtime's builds without step.rs
pub fn is_sse(i: &Instruction) -> bool {
    has_xmm(i) || sse_without_xmm(i)
}

/// The words of the compiled code's state a step works on: bits 0 to 7 the general registers
/// by x86 number (EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI), bit 8 (`FLAGS_WORD`) the flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepWords {
    /// Words that must hold the program's values when the step runs.
    pub reads: u16,
    /// Words that may hold other values after it.
    pub writes: u16,
}

pub const FLAGS_WORD: u16 = 1 << 8;
const ALL_WORDS: u16 = 0x1ff;

/// The state words the listed instruction `i` reads and writes when it is stepped (step.rs).
/// tests_step_rows.rs checks both halves against the processor for every row.
/// - A word written in part (`cl`, one flag, a register that keeps its value on some path)
///   counts as read too: the step hands back the whole word.
/// - The flags word is read by every step: where the code goes on depends on DF (step.rs
///   `go_on`).
/// - A call's callee and a fault's handler (a divide error's, an `absent` form's invalid
///   opcode's) see and may change every word.
/// - No listed form touches the x87, MMX or XMM registers, the control words or the segment
///   selectors, and none writes FS's base; an operand with an fs override reads it.
pub fn step_words(i: &Instruction) -> StepWords {
    let all = matches!(
        i.flow_control(),
        FlowControl::Call | FlowControl::IndirectCall
    ) || matches!(i.mnemonic(), Mnemonic::Div | Mnemonic::Idiv)
        || absent(i);
    if all {
        return StepWords {
            reads: ALL_WORDS,
            writes: ALL_WORDS,
        };
    }
    let (mut reads, mut writes) = (FLAGS_WORD, 0);
    if i.rflags_modified() != 0 {
        writes |= FLAGS_WORD;
    }
    for r in InstructionInfoFactory::new().info(i).used_registers() {
        let whole = r.register().full_register32();
        if !whole.is_gpr32() {
            continue;
        }
        let bit = 1u16 << whole.number();
        let (read, write) = match r.access() {
            OpAccess::None | OpAccess::NoMemAccess => (false, false),
            OpAccess::Read | OpAccess::CondRead => (true, false),
            OpAccess::Write => (r.register() != whole, true),
            OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite => (true, true),
        };
        if read {
            reads |= bit;
        }
        if write {
            writes |= bit;
        }
    }
    StepWords { reads, writes }
}
