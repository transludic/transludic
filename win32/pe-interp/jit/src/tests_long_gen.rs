//! Every form of every instruction front_long lowers, against the host processor
//! (tests_long_hw.rs): for each of iced's `Code`s whose mnemonic is in `front_long::LOWERED`
//! an instance per operand arrangement (legacy, extended, high-byte and repeated registers;
//! memory through a base, a scaled index, 32-bit address registers, rip and an absolute
//! address; a spread of immediates), each run from every input. The instruction follows a
//! `cmp r14, r15`, so it starts from flags that differ by input and its untouched flags are
//! checked too.
//!
//! Left to tests_long_flow.rs, by hand: the instructions that move the stack pointer or
//! control, divide, take a string or a bit string, or load MXCSR. The forms the front end
//! refuses are listed here (`REFUSED`), and a test holds every lowered mnemonic to having an
//! executed case.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::front_long::{self, LOWERED};
use crate::tests_long_hw::{Case, Lay, assemble, case, check, lay, lower};
use iced_x86::code_asm::*;
use iced_x86::{
    Code, Encoder, EncodingKind, Instruction, Mnemonic, OpCodeOperandKind as K, OpKind, Register,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// How an instance's memory operand is addressed.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Mem {
    /// [rsi+0x40]
    Base,
    /// [rbx+rdi*8+0x30]
    Sib,
    /// [ebx+edi*8+0x30]: 32-bit address registers.
    Sib32,
    /// [rip+d]
    Rip,
    /// An absolute 64-bit address (mov's moffs forms).
    Abs,
}

/// An arrangement of operands: the register numbers for the operand positions, whether
/// 8-bit registers are the high bytes, and how a register-or-memory operand is taken.
struct Var {
    regs: [u32; 3],
    high8: bool,
    mem: Option<Mem>,
}

const VARS: [Var; 9] = [
    Var {
        regs: [0, 1, 2],
        high8: false,
        mem: None,
    },
    Var {
        regs: [2, 0, 1],
        high8: false,
        mem: Some(Mem::Base),
    },
    Var {
        regs: [8, 13, 10],
        high8: false,
        mem: None,
    },
    Var {
        regs: [11, 9, 14],
        high8: false,
        mem: Some(Mem::Sib),
    },
    // ah, bh, ch (wider operands: rdx, rax, rcx).
    Var {
        regs: [2, 0, 1],
        high8: true,
        mem: None,
    },
    // sil, dil, bpl need a REX prefix.
    Var {
        regs: [6, 7, 5],
        high8: false,
        mem: None,
    },
    // One register in every position.
    Var {
        regs: [3, 3, 3],
        high8: false,
        mem: None,
    },
    Var {
        regs: [12, 15, 9],
        high8: false,
        mem: Some(Mem::Rip),
    },
    Var {
        regs: [1, 2, 0],
        high8: false,
        mem: Some(Mem::Sib32),
    },
];

/// The unsigned 8-bit immediates every imm8 form is also run with (shift and rotate
/// counts at, around and past the operand widths; selectors; byte shift counts).
const IMM8: [i64; 13] = [0, 1, 2, 7, 8, 15, 16, 31, 32, 63, 64, 0x81, 0xff];

/// By hand in tests_long_flow.rs (and the gaps and refusals in tests_long_edge.rs).
fn by_hand(m: Mnemonic) -> bool {
    use Mnemonic::*;
    // The x87 instructions (tests_long_x87.rs) need values on the stack, and none left.
    if format!("{m:?}").starts_with('F') || m == Wait {
        return true;
    }
    matches!(
        m,
        Call | Jmp
            | Ja
            | Jae
            | Jb
            | Jbe
            | Je
            | Jg
            | Jge
            | Jl
            | Jle
            | Jne
            | Jno
            | Jnp
            | Jns
            | Jo
            | Jp
            | Jrcxz
            | Js
            | Ret
            | Push
            | Pop
            | Leave
            | Div
            | Idiv
            | Cpuid
            | Ldmxcsr
            | Stmxcsr
    )
}

fn gpr(bits: u32, n: u32, high8: bool) -> Register {
    match bits {
        8 if high8 => [Register::AH, Register::BH, Register::CH][n as usize % 3],
        8 if n < 4 => Register::AL + n,
        8 if n < 8 => Register::SPL + (n - 4),
        8 => Register::R8L + (n - 8),
        16 => Register::AX + n,
        32 => Register::EAX + n,
        _ => Register::RAX + n,
    }
}

/// An MMX operand among the sizes in bits.
const MM: u32 = 65;

/// One instance: the instruction and what its case needs set up.
pub(crate) struct Inst {
    pub code: Code,
    pub instr: Instruction,
    mem: Option<Mem>,
    pub name: String,
}

/// The instruction of `code` in arrangement `var` (None: it has an operand kind no
/// arrangement here covers, or doesn't encode this way). `imm`: the 8-bit immediate, else
/// one picked by the arrangement.
fn instance(code: Code, v: usize, imm: Option<i64>, l: &Lay) -> Result<Option<Inst>, K> {
    let var = &VARS[v];
    let info = code.op_code();
    let mut i = Instruction::default();
    i.set_code(code);
    let mut used = None;
    let mut name = format!("{code:?}");
    let bt = matches!(
        code.mnemonic(),
        Mnemonic::Bt | Mnemonic::Bts | Mnemonic::Btr | Mnemonic::Btc
    );
    for n in 0..info.op_count() {
        let kind = info.op_kind(n);
        let pos = n as usize;
        // The high-byte arrangement keeps the wider operands off the registers it uses.
        let num = |bits: u32| {
            if var.high8 && bits == 8 {
                pos as u32
            } else {
                var.regs[pos]
            }
        };
        let reg = |i: &mut Instruction, r: Register, name: &mut String| {
            i.set_op_kind(n, OpKind::Register);
            i.set_op_register(n, r);
            name.push_str(&format!(" {r:?}"));
        };
        let (bits, or_mem) = match kind {
            K::r8_or_mem => (8, true),
            K::r16_or_mem => (16, true),
            K::r32_or_mem => (32, true),
            K::r64_or_mem => (64, true),
            K::r8_reg | K::r8_opcode => (8, false),
            K::r16_reg | K::r16_rm | K::r16_opcode => (16, false),
            K::r32_reg | K::r32_rm | K::r32_opcode => (32, false),
            K::r64_reg | K::r64_rm | K::r64_opcode => (64, false),
            K::xmm_or_mem => (128, true),
            K::xmm_reg | K::xmm_rm => (128, false),
            K::mm_or_mem => (MM, true),
            K::mm_reg | K::mm_rm => (MM, false),
            K::mem => (0, true),
            K::mem_offs => (0, true),
            _ => (1, false),
        };
        match kind {
            K::al => reg(&mut i, Register::AL, &mut name),
            K::cl => reg(&mut i, Register::CL, &mut name),
            K::ax => reg(&mut i, Register::AX, &mut name),
            K::dx => reg(&mut i, Register::DX, &mut name),
            K::eax => reg(&mut i, Register::EAX, &mut name),
            K::rax => reg(&mut i, Register::RAX, &mut name),
            K::imm8_const_1 => {
                i.set_op_kind(n, OpKind::Immediate8);
                i.set_immediate8(1);
                name.push_str(" 1");
            }
            K::imm8
            | K::imm8sex16
            | K::imm8sex32
            | K::imm8sex64
            | K::imm16
            | K::imm32
            | K::imm32sex64
            | K::imm64 => {
                let pick = |list: &[i64]| list[v % list.len()];
                let small = pick(&[1, 0x7f, -0x80, -1, 0, 5, 0x40, -2, 0x10]);
                match kind {
                    K::imm8 => {
                        let x = imm.unwrap_or(pick(&[3, 0x1b, 0xe4, 0x4e, 0xb1, 5, 0x93, 0x39, 6]));
                        i.set_op_kind(n, OpKind::Immediate8);
                        i.set_immediate8(x as u8);
                        name.push_str(&format!(" {x:#x}"));
                    }
                    K::imm8sex16 => {
                        i.set_op_kind(n, OpKind::Immediate8to16);
                        i.set_immediate8to16(small as i16);
                        name.push_str(&format!(" {small}"));
                    }
                    K::imm8sex32 => {
                        i.set_op_kind(n, OpKind::Immediate8to32);
                        i.set_immediate8to32(small as i32);
                        name.push_str(&format!(" {small}"));
                    }
                    K::imm8sex64 => {
                        i.set_op_kind(n, OpKind::Immediate8to64);
                        i.set_immediate8to64(small);
                        name.push_str(&format!(" {small}"));
                    }
                    K::imm16 => {
                        let x = pick(&[0x1234, 0xffff, 0x8000, 1, 0x7fff, 0, 0xff00, 0x80, 0x55aa]);
                        i.set_op_kind(n, OpKind::Immediate16);
                        i.set_immediate16(x as u16);
                        name.push_str(&format!(" {x:#x}"));
                    }
                    K::imm32 => {
                        let x = pick(&[
                            0x1234_5678,
                            0xffff_ffff,
                            0x8000_0000,
                            1,
                            0x7fff_ffff,
                            0,
                            0xff00_ff00,
                            0x8000,
                            0x1_0000,
                        ]);
                        i.set_op_kind(n, OpKind::Immediate32);
                        i.set_immediate32(x as u32);
                        name.push_str(&format!(" {x:#x}"));
                    }
                    K::imm32sex64 => {
                        let x = pick(&[
                            0x1234_5678,
                            -1,
                            -0x8000_0000,
                            1,
                            0x7fff_ffff,
                            0,
                            -0x1_0000,
                            0x8000,
                            -0x1234,
                        ]);
                        i.set_op_kind(n, OpKind::Immediate32to64);
                        i.set_immediate32to64(x);
                        name.push_str(&format!(" {x:#x}"));
                    }
                    _ => {
                        let x = pick(&[
                            0x1122_3344_5566_7788,
                            -1,
                            i64::MIN,
                            1,
                            i64::MAX,
                            0x1_0000_0000,
                            0xffff_ffff,
                            0x8000_0000,
                            0xfedc_ba98_7654_3210u64 as i64,
                        ]) as u64;
                        i.set_op_kind(n, OpKind::Immediate64);
                        i.set_immediate64(x);
                        name.push_str(&format!(" {x:#x}"));
                    }
                }
            }
            _ if bits == 1 => return Err(kind),
            _ => {
                let m = match kind {
                    K::mem_offs => Some(Mem::Abs),
                    K::mem => Some(var.mem.unwrap_or(Mem::Base)),
                    _ if or_mem => var.mem,
                    _ => None,
                };
                match m {
                    Some(m) => {
                        // A register bit offset reaches any address: by hand.
                        if bt && info.op_kind(1) != K::imm8 {
                            return Ok(None);
                        }
                        i.set_op_kind(n, OpKind::Memory);
                        let (base, index, disp) = match m {
                            Mem::Base => (Register::RSI, Register::None, 0x40),
                            Mem::Sib => (Register::RBX, Register::RDI, 0x30),
                            Mem::Sib32 => (Register::EBX, Register::EDI, 0x30),
                            Mem::Rip => (Register::RIP, Register::None, l.data + 0x380),
                            Mem::Abs => (Register::None, Register::None, l.data + 0x3c0),
                        };
                        i.set_memory_base(base);
                        i.set_memory_index(index);
                        i.set_memory_index_scale(8);
                        i.set_memory_displacement64(disp);
                        i.set_memory_displ_size(if disp > 0xff { 8 } else { 1 });
                        used = Some(m);
                        name.push_str(&format!(" {m:?}"));
                    }
                    None if bits == MM => reg(&mut i, Register::MM0 + var.regs[pos] % 8, &mut name),
                    None if bits == 128 => reg(&mut i, Register::XMM0 + var.regs[pos], &mut name),
                    None => reg(&mut i, gpr(bits, num(bits), var.high8), &mut name),
                }
            }
        }
    }
    if Encoder::new(64).encode(&i, l.base).is_err() {
        return Ok(None);
    }
    Ok(Some(Inst {
        code,
        instr: i,
        mem: used,
        name,
    }))
}

/// Every instance, in `Code` order; and the operand kinds that left a form out, each with
/// the forms.
pub(crate) fn instances(l: &Lay) -> (Vec<Inst>, BTreeMap<String, Vec<Code>>) {
    let mut out = Vec::new();
    let mut left: BTreeMap<String, Vec<Code>> = BTreeMap::new();
    let mut seen = HashSet::new();
    for code in Code::values() {
        let info = code.op_code();
        if !LOWERED.contains(&code.mnemonic())
            || by_hand(code.mnemonic())
            || !info.is_instruction()
            || !info.mode64()
            || info.encoding() != EncodingKind::Legacy
        {
            continue;
        }
        let imm8 = (0..info.op_count()).any(|n| info.op_kind(n) == K::imm8);
        let mut tries: Vec<(usize, Option<i64>)> = (0..VARS.len()).map(|v| (v, None)).collect();
        if imm8 {
            tries.extend(IMM8.iter().map(|x| (0, Some(*x))));
            tries.extend([1, 33, 0xff].iter().map(|x| (1, Some(*x))));
        }
        for (v, imm) in tries {
            match instance(code, v, imm, l) {
                Err(kind) => {
                    left.entry(format!("{kind:?}")).or_default().push(code);
                    break;
                }
                Ok(None) => {}
                Ok(Some(inst)) => {
                    let mut bytes = Vec::new();
                    let mut e = Encoder::new(64);
                    e.encode(&inst.instr, l.base).unwrap();
                    bytes.extend(e.take_buffer());
                    if seen.insert((bytes, inst.mem)) {
                        out.push(inst);
                    }
                }
            }
        }
    }
    (out, left)
}

fn case_of(inst: &Inst) -> Case {
    let (instr, mem) = (inst.instr, inst.mem);
    case(inst.name.clone(), move |a, l| {
        match mem {
            Some(Mem::Base) => a.mov(rsi, l.data + 0x100)?,
            Some(Mem::Sib | Mem::Sib32) => {
                a.mov(rbx, l.data + 0x200)?;
                a.mov(rdi, 2u64)?;
            }
            _ => {}
        }
        a.cmp(r14, r15)?;
        a.add_instruction(instr)?;
        a.ret()
    })
}

/// The forms the front end refuses, by mnemonic and reason: every instance of them, and no
/// other instance, is refused.
const REFUSED: &[(Mnemonic, &str)] = &[
    // Undefined with a 16-bit register.
    (Mnemonic::Bswap, "operand size"),
    // SSE4.1's store form; the SSE2 form (to a register) is lowered.
    (Mnemonic::Pextrw, "operand kind"),
];

/// Part `k` of `n` of the instances that lower, as cases.
fn part(k: usize, n: usize) -> Vec<Case> {
    let l = lay();
    let (all, _) = instances(&l);
    let cases: Vec<Case> = all.iter().map(case_of).collect();
    let built = assemble(&cases, &l);
    let keep: Vec<bool> = built.iter().map(|b| lower(b).is_ok()).collect();
    let (lo, hi) = (all.len() * k / n, all.len() * (k + 1) / n);
    cases
        .into_iter()
        .zip(keep)
        .enumerate()
        .filter(|(at, (_, keep))| (lo..hi).contains(at) && *keep)
        .map(|(_, (c, _))| c)
        .collect()
}

macro_rules! parts {
    ($($name:ident $k:literal)*) => {$(
        #[test]
        fn $name() {
            check(part($k, 12), stringify!($name));
        }
    )*};
}
parts! {
    every_form_0 0 every_form_1 1 every_form_2 2 every_form_3 3 every_form_4 4 every_form_5 5
    every_form_6 6 every_form_7 7 every_form_8 8 every_form_9 9 every_form_10 10
    every_form_11 11
}

#[test]
fn the_refused_forms_are_the_listed_ones() {
    let l = lay();
    let (all, left) = instances(&l);
    let cases: Vec<Case> = all.iter().map(case_of).collect();
    let built = assemble(&cases, &l);
    let mut refused = BTreeSet::new();
    let mut lowered = 0;
    for (inst, b) in all.iter().zip(&built) {
        match lower(b) {
            Ok(_) => lowered += 1,
            Err(r) => {
                refused.insert((
                    format!("{:?}", inst.code.mnemonic()),
                    r.why,
                    inst.name.clone(),
                ));
            }
        }
    }
    let unlisted: Vec<_> = refused
        .iter()
        .filter(|(m, why, _)| {
            !REFUSED
                .iter()
                .any(|(rm, rw)| format!("{rm:?}") == *m && rw == why)
        })
        .collect();
    assert!(unlisted.is_empty(), "refused but not listed: {unlisted:#?}");
    for (m, why) in REFUSED {
        assert!(
            refused
                .iter()
                .any(|(rm, rw, _)| format!("{m:?}") == *rm && rw == why),
            "listed as refused but never refused: {m:?} ({why})"
        );
    }
    // The forms no instance was made of are the ones with operands outside this pipeline:
    // segment, control and debug registers. (tests_long_edge.rs has the front end refuse a
    // sample of them.)
    let kinds: Vec<&str> = left.keys().map(String::as_str).collect();
    for k in &kinds {
        assert!(
            ["seg_reg", "cr_reg", "dr_reg", "tr_reg"].contains(k)
                || k.starts_with("seg_r")
                || k.starts_with("es_r"),
            "forms left out for operand kind {k}: {:?}",
            left[*k]
        );
    }
    println!(
        "tests_long_gen: {lowered} instances lowered, {} refused; forms left out by operand \
         kind: {:?}",
        refused.len(),
        left.iter()
            .map(|(k, v)| (k.as_str(), v.len()))
            .collect::<Vec<_>>()
    );
    assert!(lowered > 1000, "only {lowered} instances");
}

/// Every mnemonic in `LOWERED` is in a case that is run and compared: an instance here, or
/// a case by hand in tests_long_flow.rs or tests_long_x87.rs; cpuid alone is checked against the runtime's own
/// (tests_long_edge.rs), having no fixed result.
#[test]
fn every_lowered_mnemonic_has_an_executed_case() {
    let l = lay();
    let mut run: HashSet<Mnemonic> = HashSet::new();
    let (all, _) = instances(&l);
    let cases: Vec<Case> = all.iter().map(case_of).collect();
    for (inst, b) in all.iter().zip(assemble(&cases, &l)) {
        if lower(&b).is_ok() {
            run.insert(inst.code.mnemonic());
        }
    }
    for cases in [crate::tests_long_flow::all(), crate::tests_long_x87::all()] {
        for b in assemble(&cases, &l) {
            run.extend(b.instrs.iter().map(|i| i.mnemonic()));
        }
    }
    run.insert(Mnemonic::Cpuid);
    let missing: Vec<_> = LOWERED.iter().filter(|m| !run.contains(m)).collect();
    assert!(missing.is_empty(), "no executed case for {missing:?}");
    // And nothing is listed twice or is also a gap.
    let set: HashSet<_> = LOWERED.iter().collect();
    assert_eq!(set.len(), LOWERED.len());
    assert!(!LOWERED.iter().any(|m| front_long::is_gap(*m)));
}

/// Every x86/x86-64 instruction mnemonic that tc's retired Rust-mode codegen handled before its
/// removal (extracted from `1e092d3a6:tc/src/codegen/{control_flow,fpu,math,misc,mmx,sse,string}.rs`
/// and `func.rs::jcc_cond`), kept as test data so `front_long::LOWERED` can be compared against it
/// (H521, ticket 3485).
#[rustfmt::skip]
const RUST_MODE_MNEMONICS: &[Mnemonic] = {
    use Mnemonic::*;
    &[
        Aaa, Aad, Aam, Aas, Adc, Add, Addpd, Addps, Addsd, Addss, Addsubpd, Addsubps, And, Andnpd,
        Andnps, Andpd, Andps, Bsf, Bsr, Bswap, Bt, Btc, Btr, Bts, Call, Cbw, Cdq, Cdqe, Clc, Cld,
        Cli, Cmc, Cmova, Cmovae, Cmovb, Cmovbe, Cmove, Cmovg, Cmovge, Cmovl, Cmovle, Cmovne,
        Cmovno, Cmovnp, Cmovns, Cmovo, Cmovp, Cmovs, Cmp, Cmppd, Cmpps, Cmpsb, Cmpsd, Cmpsq,
        Cmpss, Cmpsw, Cmpxchg, Cmpxchg8b, Comisd, Comiss, Cpuid, Cqo, Cvtdq2pd, Cvtdq2ps,
        Cvtpd2dq, Cvtpd2ps, Cvtpi2ps, Cvtps2dq, Cvtps2pd, Cvtps2pi, Cvtsd2si, Cvtsd2ss, Cvtsi2sd,
        Cvtsi2ss, Cvtss2sd, Cvtss2si, Cvttpd2dq, Cvttps2dq, Cvttps2pi, Cvttsd2si, Cvttss2si, Cwd,
        Cwde, Daa, Das, Dec, Div, Divpd, Divps, Divsd, Divss, Emms, Endbr64, Enter, F2xm1, Fabs,
        Fadd, Faddp, Fchs, Fcmovb, Fcmovbe, Fcmove, Fcmovnb, Fcmovnbe, Fcmovne, Fcmovnu, Fcmovu,
        Fcom, Fcomi, Fcomip, Fcomp, Fcompp, Fcos, Fdiv, Fdivp, Fdivr, Fdivrp, Femms, Ffree, Fiadd,
        Ficom, Ficomp, Fidiv, Fidivr, Fild, Fimul, Fincstp, Fist, Fistp, Fisttp, Fisub, Fisubr,
        Fld, Fld1, Fldcw, Fldenv, Fldl2e, Fldl2t, Fldlg2, Fldln2, Fldpi, Fldz, Fmul, Fmulp,
        Fnclex, Fninit, Fnop, Fnsave, Fnstcw, Fnstenv, Fnstsw, Fpatan, Fprem, Fprem1, Fptan,
        Frndint, Frstor, Fsave, Fscale, Fsin, Fsincos, Fsqrt, Fst, Fstenv, Fstp, Fsub, Fsubp,
        Fsubr, Fsubrp, Ftst, Fucom, Fucomi, Fucomip, Fucomp, Fucompp, Fxam, Fxch, Fxrstor,
        Fxrstor64, Fxsave, Fxsave64, Fyl2x, Fyl2xp1, Haddpd, Haddps, Hsubpd, Hsubps, Idiv, Imul,
        In, Inc, Int, Int3, Iret, Ja, Jae, Jb, Jbe, Jcxz, Je, Jecxz, Jg, Jge, Jl, Jle, Jmp, Jne,
        Jno, Jnp, Jns, Jo, Jp, Jrcxz, Js, Lahf, Lddqu, Ldmxcsr, Lds, Lea, Leave, Les, Lfence, Lfs,
        Lgs, Lodsb, Lodsd, Lodsq, Lodsw, Loop, Loope, Loopne, Lss, Maskmovdqu, Maskmovq, Maxpd,
        Maxps, Maxsd, Maxss, Mfence, Minpd, Minps, Minsd, Minss, Mov, Movapd, Movaps, Movd,
        Movddup, Movdq2q, Movdqa, Movdqu, Movhlps, Movhpd, Movhps, Movlhps, Movlpd, Movlps,
        Movmskpd, Movmskps, Movntdq, Movnti, Movntpd, Movntps, Movntq, Movq, Movq2dq, Movsb,
        Movsd, Movshdup, Movsldup, Movsq, Movss, Movsw, Movsx, Movsxd, Movupd, Movups, Movzx, Mul,
        Mulpd, Mulps, Mulsd, Mulss, Neg, Nop, Not, Or, Orpd, Orps, Out, Packssdw, Packsswb,
        Packuswb, Paddb, Paddd, Paddq, Paddsb, Paddsw, Paddusb, Paddusw, Paddw, Pand, Pandn,
        Pause, Pavgb, Pavgw, Pcmpeqb, Pcmpeqd, Pcmpeqw, Pcmpgtb, Pcmpgtd, Pcmpgtw, Pextrw, Pinsrw,
        Pmaddwd, Pmaxsw, Pmaxub, Pminsw, Pminub, Pmovmskb, Pmulhuw, Pmulhw, Pmullw, Pmuludq, Pop,
        Popa, Popad, Popf, Popfd, Popfq, Por, Prefetchnta, Prefetcht0, Prefetcht1, Prefetcht2,
        Prefetchw, Psadbw, Pshufd, Pshufhw, Pshuflw, Pshufw, Pslld, Pslldq, Psllq, Psllw, Psrad, Psraw,
        Psrld, Psrldq, Psrlq, Psrlw, Psubb, Psubd, Psubq, Psubsb, Psubsw, Psubusb, Psubusw,
        Psubw, Punpckhbw, Punpckhdq, Punpckhqdq, Punpckhwd, Punpcklbw, Punpckldq, Punpcklqdq,
        Punpcklwd, Push, Pusha, Pushad, Pushf, Pushfd, Pushfq, Pxor, Rcl, Rcpps, Rcpss, Rcr,
        Rdtsc, Ret, Retf, Rol, Ror, Rsqrtps, Rsqrtss, Sahf, Sal, Sar, Sbb, Scasb, Scasd, Scasq,
        Scasw, Seta, Setae, Setb, Setbe, Sete, Setg, Setge, Setl, Setle, Setne, Setno, Setnp,
        Setns, Seto, Setp, Sets, Sfence, Shl, Shld, Shr, Shrd, Shufpd, Shufps, Smsw, Sqrtpd,
        Sqrtps, Sqrtsd, Sqrtss, Stc, Std, Sti, Stmxcsr, Stosb, Stosd, Stosq, Stosw, Sub, Subpd,
        Subps, Subsd, Subss, Test, Tzcnt, Ucomisd, Ucomiss, Unpckhpd, Unpckhps, Unpcklpd,
        Unpcklps, Wait, Xadd, Xchg, Xgetbv, Xlatb, Xor, Xorpd, Xorps,
    ]
};

/// Every mnemonic from `RUST_MODE_MNEMONICS` that `front_long::LOWERED` does not list, paired
/// with why it is absent (H531, H521, ticket 3485). Remove entries here as `front_long` lowers
/// them.
const MISSING_FROM_FRONT_LONG: &[(Mnemonic, &str)] = {
    use Mnemonic::*;
    &[
        (Aaa, "invalid in 64-bit mode (#UD, BCD)"),
        (Aad, "invalid in 64-bit mode (#UD, BCD)"),
        (Aam, "invalid in 64-bit mode (#UD, BCD)"),
        (Aas, "invalid in 64-bit mode (#UD, BCD)"),
        (Cli, "privileged/real-mode DOS only"),
        (Cmpxchg8b, "not yet lowered in front_long (ticket 3485)"),
        (Cvtpi2ps, "MMX/SSE conversion not yet lowered (ticket 3485)"),
        (Cvtps2pi, "SSE/MMX conversion not yet lowered (ticket 3485)"),
        (
            Cvttps2pi,
            "SSE/MMX conversion not yet lowered (ticket 3485)",
        ),
        (Daa, "invalid in 64-bit mode (#UD, BCD)"),
        (Das, "invalid in 64-bit mode (#UD, BCD)"),
        (Endbr64, "CET no-op not yet lowered (ticket 3485)"),
        (
            Enter,
            "stack frame instruction not yet lowered (ticket 3485)",
        ),
        (Fcmovb, "x87 conditional move not yet lowered (ticket 3485)"),
        (
            Fcmovbe,
            "x87 conditional move not yet lowered (ticket 3485)",
        ),
        (Fcmove, "x87 conditional move not yet lowered (ticket 3485)"),
        (
            Fcmovnb,
            "x87 conditional move not yet lowered (ticket 3485)",
        ),
        (
            Fcmovnbe,
            "x87 conditional move not yet lowered (ticket 3485)",
        ),
        (
            Fcmovne,
            "x87 conditional move not yet lowered (ticket 3485)",
        ),
        (
            Fcmovnu,
            "x87 conditional move not yet lowered (ticket 3485)",
        ),
        (Fcmovu, "x87 conditional move not yet lowered (ticket 3485)"),
        (Fcomi, "x87 EFLAGS compare not yet lowered (ticket 3485)"),
        (Fcomip, "x87 EFLAGS compare not yet lowered (ticket 3485)"),
        (
            Femms,
            "3DNow! MMX state reset not yet lowered (ticket 3485)",
        ),
        (Ffree, "x87 tag free not yet lowered (ticket 3485)"),
        (Fiadd, "integer x87 form not yet lowered (ticket 3485)"),
        (Ficom, "integer x87 form not yet lowered (ticket 3485)"),
        (Ficomp, "integer x87 form not yet lowered (ticket 3485)"),
        (Fidiv, "integer x87 form not yet lowered (ticket 3485)"),
        (Fidivr, "integer x87 form not yet lowered (ticket 3485)"),
        (Fimul, "integer x87 form not yet lowered (ticket 3485)"),
        (
            Fincstp,
            "x87 stack pointer inc not yet lowered (ticket 3485)",
        ),
        (Fisub, "integer x87 form not yet lowered (ticket 3485)"),
        (Fisubr, "integer x87 form not yet lowered (ticket 3485)"),
        (Fldenv, "x87 environment load not yet lowered (ticket 3485)"),
        (Fnclex, "x87 exception clear not yet lowered (ticket 3485)"),
        (Fnop, "x87 no-op not yet lowered (ticket 3485)"),
        (Fnsave, "x87 state save not yet lowered (ticket 3485)"),
        (
            Fnstenv,
            "x87 environment store not yet lowered (ticket 3485)",
        ),
        (Fptan, "x87 tangent not yet lowered (ticket 3485)"),
        (Frstor, "x87 state restore not yet lowered (ticket 3485)"),
        (
            Fsave,
            "x87 waiting state save not yet lowered (ticket 3485)",
        ),
        (Fsincos, "x87 sin+cos not yet lowered (ticket 3485)"),
        (
            Fstenv,
            "x87 waiting env store not yet lowered (ticket 3485)",
        ),
        (Ftst, "x87 compare-with-zero not yet lowered (ticket 3485)"),
        (Fucomi, "x87 EFLAGS compare not yet lowered (ticket 3485)"),
        (Fucomip, "x87 EFLAGS compare not yet lowered (ticket 3485)"),
        (Fxrstor, "FX state restore not yet lowered (ticket 3485)"),
        (
            Fxrstor64,
            "64-bit FX state restore not yet lowered (ticket 3485)",
        ),
        (Fxsave, "FX state save not yet lowered (ticket 3485)"),
        (
            Fxsave64,
            "64-bit FX state save not yet lowered (ticket 3485)",
        ),
        (In, "privileged/DOS port I/O only"),
        (Int, "handled by front_long::is_gap (EXIT_GAP)"),
        (
            Int3,
            "handled by front_long::trap_code (EXCEPTION_BREAKPOINT)",
        ),
        (Iret, "privileged/real-mode interrupt return only"),
        (Jcxz, "invalid in 64-bit mode (no 16-bit address size)"),
        (Jecxz, "32-bit ECX branch not yet lowered (ticket 3485)"),
        (Lahf, "not yet lowered in front_long (ticket 3485)"),
        (Lddqu, "SSE3 unaligned load not yet lowered (ticket 3485)"),
        (Lds, "invalid in 64-bit mode (#UD, far pointer load)"),
        (Les, "invalid in 64-bit mode (#UD, far pointer load)"),
        (Lfence, "memory fence not yet lowered (ticket 3485)"),
        (
            Lfs,
            "segment load not yet lowered in front_long (ticket 3485)",
        ),
        (
            Lgs,
            "segment load not yet lowered in front_long (ticket 3485)",
        ),
        (Loop, "loop instruction not yet lowered (ticket 3485)"),
        (Loope, "loop instruction not yet lowered (ticket 3485)"),
        (Loopne, "loop instruction not yet lowered (ticket 3485)"),
        (
            Lss,
            "segment load not yet lowered in front_long (ticket 3485)",
        ),
        (
            Maskmovdqu,
            "SSE2 masked store not yet lowered (ticket 3485)",
        ),
        (Maskmovq, "MMX masked store not yet lowered (ticket 3485)"),
        (Mfence, "memory fence not yet lowered (ticket 3485)"),
        (Movdq2q, "SSE2/MMX move not yet lowered (ticket 3485)"),
        (Movnti, "non-temporal store not yet lowered (ticket 3485)"),
        (
            Movntq,
            "MMX non-temporal store not yet lowered (ticket 3485)",
        ),
        (Movq2dq, "MMX/SSE2 move not yet lowered (ticket 3485)"),
        (Out, "privileged/DOS port I/O only"),
        (Pause, "spin-loop hint not yet lowered (ticket 3485)"),
        (Popa, "invalid in 64-bit mode (#UD)"),
        (Popad, "invalid in 64-bit mode (#UD)"),
        (Popf, "flags stack op not yet lowered (ticket 3485)"),
        (Popfd, "invalid in 64-bit mode (32-bit EFLAGS pop)"),
        (Popfq, "flags stack op not yet lowered (ticket 3485)"),
        (
            Prefetchnta,
            "prefetch hint not yet lowered (H515 / ticket 3485)",
        ),
        (
            Prefetcht0,
            "prefetch hint not yet lowered (H515 / ticket 3485)",
        ),
        (
            Prefetcht1,
            "prefetch hint not yet lowered (H515 / ticket 3485)",
        ),
        (
            Prefetcht2,
            "prefetch hint not yet lowered (H515 / ticket 3485)",
        ),
        (
            Prefetchw,
            "prefetch hint not yet lowered (H515 / ticket 3485)",
        ),
        (Pshufw, "MMX shuffle not yet lowered (ticket 3485)"),
        (Pusha, "invalid in 64-bit mode (#UD)"),
        (Pushad, "invalid in 64-bit mode (#UD)"),
        (Pushf, "flags stack op not yet lowered (ticket 3485)"),
        (Pushfd, "invalid in 64-bit mode (32-bit EFLAGS push)"),
        (Pushfq, "flags stack op not yet lowered (ticket 3485)"),
        (Rcl, "rotate-through-carry not yet lowered (ticket 3485)"),
        (Rcr, "rotate-through-carry not yet lowered (ticket 3485)"),
        (Rdtsc, "timestamp counter not yet lowered (ticket 3485)"),
        (Retf, "handled by front_long::is_gap (EXIT_GAP)"),
        (Sfence, "memory fence not yet lowered (ticket 3485)"),
        (Shld, "double-precision shift not yet lowered (ticket 3485)"),
        (Shrd, "double-precision shift not yet lowered (ticket 3485)"),
        (
            Smsw,
            "machine status word not yet lowered in front_long (ticket 3485)",
        ),
        (Sti, "privileged/real-mode DOS only"),
        (Tzcnt, "BMI1/rep bsf not yet lowered (ticket 3485)"),
        (Xadd, "not yet lowered on 454602eaf (H515 / ticket 3485)"),
        (
            Xgetbv,
            "extended control register read not yet lowered (ticket 3485)",
        ),
        (Xlatb, "table lookup not yet lowered (ticket 3485)"),
    ]
};

#[test]
fn rust_mode_mnemonics_compared_with_front_long() {
    let names: Vec<String> = RUST_MODE_MNEMONICS
        .iter()
        .map(|m| format!("{m:?}"))
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        names, sorted,
        "RUST_MODE_MNEMONICS must be unique and sorted"
    );

    let miss_names: Vec<String> = MISSING_FROM_FRONT_LONG
        .iter()
        .map(|(m, _)| format!("{m:?}"))
        .collect();
    let mut miss_sorted = miss_names.clone();
    miss_sorted.sort();
    miss_sorted.dedup();
    assert_eq!(
        miss_names, miss_sorted,
        "MISSING_FROM_FRONT_LONG must be unique and sorted"
    );

    let rust_set: HashSet<Mnemonic> = RUST_MODE_MNEMONICS.iter().copied().collect();
    let lowered_set: HashSet<Mnemonic> = LOWERED.iter().copied().collect();
    let mut accounted: HashSet<Mnemonic> = HashSet::new();
    for &(m, reason) in MISSING_FROM_FRONT_LONG {
        assert!(!reason.is_empty(), "empty reason for {m:?}");
        assert!(
            rust_set.contains(&m),
            "{m:?} in MISSING_FROM_FRONT_LONG is not in RUST_MODE_MNEMONICS"
        );
        assert!(
            !lowered_set.contains(&m),
            "{m:?} is now lowered in front_long::LOWERED; remove from MISSING_FROM_FRONT_LONG"
        );
        if reason.contains("is_gap") {
            assert!(
                front_long::is_gap(m),
                "{m:?} expected to be front_long::is_gap"
            );
        }
        if reason.contains("trap_code") {
            assert!(
                front_long::trap_code(m).is_some(),
                "{m:?} expected to have front_long::trap_code"
            );
        }
        accounted.insert(m);
    }

    let unexplained: Vec<Mnemonic> = RUST_MODE_MNEMONICS
        .iter()
        .copied()
        .filter(|m| !lowered_set.contains(m) && !accounted.contains(m))
        .collect();
    assert!(
        unexplained.is_empty(),
        "RUST_MODE_MNEMONICS missing from front_long::LOWERED without a listed reason: {unexplained:?}"
    );
}
