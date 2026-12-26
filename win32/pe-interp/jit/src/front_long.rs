//! The front end of tc's 64-bit (long mode) pipeline (ticket 2853): a function's x86-64
//! instructions, as tc's partition has them, lowered to ir_long. It refuses a function whole
//! (`Refusal`) rather than leave an instruction to an interpreter: there is none for 64-bit
//! code.
//!
//! What it lowers is what Rust mode's code generator translates (tc/src/codegen), instruction
//! by instruction, with the results the processor gives (Intel SDM vol. 2; the tests in
//! tests_long_*.rs run each form on the host processor and compare). Where the SDM leaves a
//! flag undefined the value here is arbitrary. `LOWERED` is every mnemonic it takes, and a
//! test fails if one of them has no executed case.

use crate::ir;
use crate::ir_long::*;
use iced_x86::{ConditionCode, FlowControl, Instruction, Mnemonic, OpKind, Register};
use runtime::tcir::{LOCKED_ADD, LOCKED_AND, LOCKED_NEG, LOCKED_OR, LOCKED_SUB, LOCKED_XOR};
use std::collections::{HashMap, HashSet};

#[path = "front_long_vec.rs"]
mod vec;
#[path = "front_long_x87.rs"]
mod x87;

/// Why a function is not lowered: the reason, and the instruction.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub why: &'static str,
    pub at: u32,
    pub mnemonic: Mnemonic,
    /// More about it (the verifier's finding), or empty.
    pub note: String,
}

/// What a direct call's target is.
pub enum Target {
    /// Block `pc` of the translated function `owner`, which has a C entry (`tcc_`).
    Func { owner: u32, pc: u32 },
    /// A builtin: `Callee::BuiltinAt` or `Callee::Builtin`.
    Builtin(Callee),
    /// Anything else: the runtime's dispatch.
    Dispatch,
}

/// The function's surroundings: tc's partition, or a test's own.
pub struct Env<'a> {
    /// What a direct call to this address calls.
    pub direct: &'a dyn Fn(u32) -> Target,
    /// The builtin that the call instruction at this address calls, when tc knows it (a call
    /// through an import slot).
    pub hinted: &'a dyn Fn(u32) -> Option<Callee>,
    /// The blocks of the other chunks of a split function (`Func::siblings`).
    pub siblings: &'a HashSet<u32>,
    /// The blocks that start with a spin check (`Op::Spin`), and whether every time round.
    pub spins: &'a HashMap<u32, bool>,
    /// The loop heads that start with a loop barrier (`Op::Barrier`).
    pub barriers: &'a HashSet<u32>,
    /// Optional coverage marks (`TC_COVERAGE=1` / `TC_COVERAGE=counts`): block pc -> (index, tick).
    pub coverage: Option<&'a HashMap<u32, (u32, u32)>>,
}

/// Every mnemonic the front end lowers. One not listed refuses its function ("no test").
#[rustfmt::skip]
pub const LOWERED: &[Mnemonic] = {
    use Mnemonic::*;
    &[
        // Integer.
        Adc, Add, And, Bsf, Bsr, Bswap, Bt, Btc, Btr, Bts, Call, Cbw, Cdq, Cdqe, Clc, Cld, Cmc, Cmova, Cmovae,
        Cmovb, Cmovbe, Cmove, Cmovg, Cmovge, Cmovl, Cmovle, Cmovne, Cmovno, Cmovnp, Cmovns,
        Cmovo, Cmovp, Cmovs, Cmp, Cmpsb, Cmpsd, Cmpsq, Cmpsw, Cmpxchg, Cpuid, Cqo, Cwd, Cwde, Dec, Div,
        Idiv, Imul, Inc, Ja, Jae, Jb, Jbe, Je, Jg, Jge, Jl, Jle, Jmp, Jne, Jno, Jnp, Jns, Jo,
        Jp, Jrcxz, Js, Lea, Leave, Lodsb, Lodsd, Lodsq, Lodsw, Mov, Movsb, Movsd, Movsq,
        Movsw, Movsx, Movsxd, Movzx, Mul, Neg, Nop, Not, Or, Pop, Prefetch, Prefetchnta,
        Prefetcht0, Prefetcht1, Prefetcht2, Prefetchw, Prefetchwt1, Push, Ret, Rol, Ror, Sahf, Sal,
        Sar, Sbb, Scasb, Scasd, Scasq, Scasw, Seta, Setae, Setb, Setbe, Sete, Setg, Setge, Setl,
        Setle, Setne, Setno, Setnp, Setns, Seto, Setp, Sets, Shl, Shr, Std, Stc, Stosb, Stosd,
        Stosq, Stosw, Sub, Test, Xadd, Xchg, Xor,
        // SSE, SSE2, SSE3 and MMX.
        Addpd, Addps, Addsd, Addss, Addsubpd, Addsubps, Andnpd, Andnps, Andpd, Andps, Cmppd,
        Cmpps, Cmpss, Comisd, Comiss, Cvtdq2pd, Cvtdq2ps, Cvtpd2dq, Cvtpd2ps, Cvtps2dq,
        Cvtps2pd, Cvtsd2si, Cvtsd2ss, Cvtsi2sd, Cvtsi2ss, Cvtss2sd, Cvtss2si, Cvttpd2dq,
        Cvttps2dq, Cvttsd2si, Cvttss2si, Divpd, Divps, Divsd, Divss, Emms, Haddpd, Haddps,
        Hsubpd, Hsubps, Ldmxcsr, Maxpd, Maxps, Maxsd, Maxss, Minpd, Minps, Minsd, Minss,
        Movapd, Movaps, Movd, Movddup, Movdqa, Movdqu, Movhlps, Movhpd, Movhps, Movlhps,
        Movlpd, Movlps, Movmskpd, Movmskps, Movntdq, Movntpd, Movntps, Movq, Movshdup,
        Movsldup, Movss, Movupd, Movups, Mulpd, Mulps, Mulsd, Mulss, Orpd, Orps, Packssdw,
        Packsswb, Packuswb, Paddb, Paddd, Paddq, Paddsb, Paddsw, Paddusb, Paddusw, Paddw,
        Pand, Pandn, Pavgb, Pavgw, Pcmpeqb, Pcmpeqd, Pcmpeqw, Pcmpgtb, Pcmpgtd, Pcmpgtw,
        Pextrw, Pinsrw, Pmaddwd, Pmaxsw, Pmaxub, Pminsw, Pminub, Pmovmskb, Pmulhuw, Pmulhw,
        Pmullw, Pmuludq, Por, Psadbw, Pshufd, Pshufhw, Pshuflw, Pslld, Pslldq, Psllq, Psllw,
        Psrad, Psraw, Psrld, Psrldq, Psrlq, Psrlw, Psubb, Psubd, Psubq, Psubsb, Psubsw,
        Psubusb, Psubusw, Psubw, Punpckhbw, Punpckhdq, Punpckhqdq, Punpckhwd, Punpcklbw,
        Punpckldq, Punpcklqdq, Punpcklwd, Pxor, Rcpps, Rcpss, Rsqrtps, Rsqrtss, Shufpd,
        Shufps, Sqrtpd, Sqrtps, Sqrtsd, Sqrtss, Stmxcsr, Subpd, Subps, Subsd, Subss, Ucomisd,
        Ucomiss, Unpckhpd, Unpckhps, Unpcklpd, Unpcklps, Xorpd, Xorps,
        // x87.
        F2xm1, Fabs, Fadd, Faddp, Fchs, Fcom, Fcomp, Fcompp, Fcos, Fdiv, Fdivp, Fdivr, Fdivrp,
        Fild, Fist, Fistp, Fisttp, Fld, Fld1, Fldcw, Fldl2e, Fldl2t, Fldlg2, Fldln2, Fldpi,
        Fldz, Fmul, Fmulp, Fninit, Fnstcw, Fnstsw, Fpatan, Fprem, Fprem1, Frndint, Fscale, Fsin,
        Fsqrt, Fst, Fstp, Fsub, Fsubp, Fsubr, Fsubrp, Fucom, Fucomp, Fucompp, Fxam, Fxch, Fyl2x,
        Fyl2xp1, Wait,
    ]
};

/// The instructions Rust mode has no translation for either (its translation gap, which in
/// 64-bit code is a panic naming the place): the compiled code leaves there with EXIT_GAP.
pub fn is_gap(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(m, Hlt | Int | Retf)
}

/// Trap instructions lowered to native Windows exceptions at their address (issue 3123):
/// `int3` -> `EXCEPTION_BREAKPOINT` (`0x80000003`), `int1` -> `EXCEPTION_SINGLE_STEP`
/// (`0x80000004`), `ud2` -> `EXCEPTION_ILLEGAL_INSTRUCTION` (`0xc000001d`).
pub fn trap_code(m: Mnemonic) -> Option<u32> {
    use Mnemonic::*;
    match m {
        Int3 => Some(0x8000_0003),
        Int1 => Some(0x8000_0004),
        Ud2 => Some(0xc000_001d),
        _ => None,
    }
}

type R<T> = Result<T, &'static str>;

const RSP: u8 = 4;

/// A general register's number, and whether it is one of the high bytes (ah, ch, dh, bh).
fn gpr(r: Register) -> R<(u8, bool)> {
    if !r.is_gpr() {
        return Err("not a general register");
    }
    let high = matches!(r, Register::AH | Register::CH | Register::DH | Register::BH);
    Ok((r.full_register().number() as u8, high))
}

/// An operand's size in bytes.
fn size(i: &Instruction, n: u32) -> R<u32> {
    Ok(match i.op_kind(n) {
        OpKind::Register => i.op_register(n).size() as u32,
        OpKind::Memory => i.memory_size().size() as u32,
        OpKind::Immediate8 => 1,
        OpKind::Immediate16 | OpKind::Immediate8to16 => 2,
        OpKind::Immediate32 | OpKind::Immediate8to32 => 4,
        OpKind::Immediate64 | OpKind::Immediate8to64 | OpKind::Immediate32to64 => 8,
        _ => return Err("operand kind"),
    })
}

fn int(bytes: u32) -> R<Ty> {
    match bytes {
        1 | 2 | 4 | 8 | 16 => Ok(Ty::int(bytes)),
        _ => Err("operand size"),
    }
}

fn mem_int(i: &Instruction, n: u32) -> R<Ty> {
    match size(i, n)? {
        s @ (1 | 2 | 4 | 8) => Ok(Ty::int(s)),
        _ => Err("operand size"),
    }
}

/// The block being built.
#[derive(Default)]
struct B {
    ops: Vec<Op>,
    tys: Vec<Option<Ty>>,
    /// How many values are on the x87 stack here (front_long_x87.rs).
    depth: u8,
}

enum Step {
    Next,
    End(Term),
    /// A builtin call, which the code goes on after.
    Builtin(Callee),
    Trap(u32),
    Gap,
}

impl B {
    fn op(&mut self, op: Op) -> V {
        self.tys.push(op.ty(&self.tys));
        self.ops.push(op);
        (self.ops.len() - 1) as V
    }
    fn ty(&self, v: V) -> Ty {
        self.tys[v as usize].expect("front_long: a value with no type")
    }
    /// A constant; of a vector type, `v` in every lane.
    fn c(&mut self, t: Ty, v: u128) -> V {
        self.op(Op::Const(t, v & (u128::MAX >> (128 - t.lane().bits()))))
    }
    fn bin(&mut self, o: Bin, a: V, b: V) -> V {
        self.op(Op::Bin(o, a, b))
    }
    fn cmp(&mut self, cc: Cc, a: V, b: V) -> V {
        self.op(Op::Cmp(cc, a, b))
    }
    fn sel(&mut self, c: V, a: V, b: V) -> V {
        self.op(Op::Select(c, a, b))
    }
    fn cast(&mut self, k: Cast, t: Ty, v: V) -> V {
        self.op(Op::Cast(k, t, v))
    }
    /// An integer at another width: truncated, or zero-extended.
    fn zx(&mut self, t: Ty, v: V) -> V {
        let from = self.ty(v).bits();
        match from.cmp(&t.bits()) {
            std::cmp::Ordering::Equal => v,
            std::cmp::Ordering::Less => self.cast(Cast::Zext, t, v),
            std::cmp::Ordering::Greater => self.cast(Cast::Trunc, t, v),
        }
    }
    /// An integer at another width: truncated, or sign-extended.
    fn sx(&mut self, t: Ty, v: V) -> V {
        if self.ty(v).bits() < t.bits() {
            self.cast(Cast::Sext, t, v)
        } else {
            self.zx(t, v)
        }
    }
    fn not(&mut self, v: V) -> V {
        let ones = self.c(self.ty(v), u128::MAX);
        self.bin(Bin::Xor, v, ones)
    }
    fn msb(&mut self, v: V) -> V {
        let z = self.c(self.ty(v), 0);
        self.cmp(Cc::Slt, v, z)
    }
    fn is0(&mut self, v: V) -> V {
        let z = self.c(self.ty(v), 0);
        self.cmp(Cc::Eq, v, z)
    }
    fn reg(&mut self, n: u8) -> V {
        self.op(Op::Reg(n))
    }
    fn flag(&mut self, f: Flag) -> V {
        self.op(Op::Flag(f))
    }
    fn setf(&mut self, f: Flag, v: V) {
        self.op(Op::SetFlag(f, v));
    }

    /// A general register at its own size.
    fn greg(&mut self, r: Register) -> R<V> {
        let (n, high) = gpr(r)?;
        let full = self.reg(n);
        Ok(match (r.size(), high) {
            (8, _) => full,
            (1, true) => {
                let c = self.c(Ty::I64, 8);
                let s = self.bin(Bin::Lshr, full, c);
                self.cast(Cast::Trunc, Ty::I8, s)
            }
            (s, _) => self.cast(Cast::Trunc, int(s as u32)?, full),
        })
    }

    /// Write a general register at its own size: 32 bits clear the upper half, 8 and 16 keep
    /// the rest (Intel SDM vol. 1, 3.4.1.1).
    fn sreg(&mut self, r: Register, v: V) -> R<()> {
        let (n, high) = gpr(r)?;
        let size = r.size() as u32;
        if self.ty(v) != int(size)? {
            return Err("register write of another size");
        }
        let full = match size {
            8 => v,
            4 => self.cast(Cast::Zext, Ty::I64, v),
            _ => {
                let old = self.reg(n);
                let (mask, shift) = match (size, high) {
                    (2, _) => (0xffffu128, 0u128),
                    (_, true) => (0xff00, 8),
                    _ => (0xff, 0),
                };
                let keep = self.c(Ty::I64, !mask);
                let kept = self.bin(Bin::And, old, keep);
                let mut w = self.cast(Cast::Zext, Ty::I64, v);
                if shift != 0 {
                    let c = self.c(Ty::I64, shift);
                    w = self.bin(Bin::Shl, w, c);
                }
                self.bin(Bin::Or, kept, w)
            }
        };
        self.op(Op::SetReg(n, full));
        Ok(())
    }

    /// The memory operand's address without its segment's base (lea's value): 64 bits, or
    /// with 32-bit addressing the sum's low 32.
    fn ea_raw(&mut self, i: &Instruction) -> R<V> {
        if i.is_ip_rel_memory_operand() {
            return Ok(self.c(Ty::I64, i.ip_rel_memory_address() as u128));
        }
        let mut a = self.c(Ty::I64, i.memory_displacement64() as u128);
        let mut narrow = false;
        for (r, scale) in [
            (i.memory_base(), 1),
            (i.memory_index(), i.memory_index_scale()),
        ] {
            if r == Register::None {
                continue;
            }
            match r.size() {
                8 => {}
                4 => narrow = true,
                _ => return Err("address register"),
            }
            let (n, _) = gpr(r)?;
            let mut v = self.reg(n);
            if scale != 1 {
                let c = self.c(Ty::I64, scale as u128);
                v = self.bin(Bin::Mul, v, c);
            }
            a = self.bin(Bin::Add, a, v);
        }
        if narrow {
            let m = self.c(Ty::I64, 0xffff_ffff);
            a = self.bin(Bin::And, a, m);
        }
        Ok(a)
    }

    /// The memory operand's address: gs: adds the gs base (the TEB); the other segments are
    /// flat.
    fn ea(&mut self, i: &Instruction) -> R<V> {
        let a = self.ea_raw(i)?;
        match i.segment_prefix() {
            Register::GS => {
                let g = self.op(Op::GsBase);
                Ok(self.bin(Bin::Add, a, g))
            }
            Register::FS => Err("fs segment"),
            _ => Ok(a),
        }
    }

    /// An integer operand's value, at its size.
    fn rd(&mut self, i: &Instruction, n: u32) -> R<V> {
        match i.op_kind(n) {
            OpKind::Register => self.greg(i.op_register(n)),
            OpKind::Memory => {
                let t = match size(i, n)? {
                    s @ (1 | 2 | 4 | 8) => Ty::int(s),
                    _ => return Err("operand size"),
                };
                let a = self.ea(i)?;
                Ok(self.op(Op::Load(t, a)))
            }
            _ => {
                let t = int(size(i, n)?)?;
                Ok(self.c(t, i.immediate(n) as u128))
            }
        }
    }

    fn wr(&mut self, i: &Instruction, n: u32, v: V) -> R<()> {
        match i.op_kind(n) {
            OpKind::Register => self.sreg(i.op_register(n), v),
            OpKind::Memory => {
                if self.ty(v).bits() != size(i, n)? * 8 {
                    return Err("memory write of another size");
                }
                let a = self.ea(i)?;
                self.op(Op::Store(a, v));
                Ok(())
            }
            _ => Err("operand kind"),
        }
    }

    /// ZF, SF and PF of a result.
    fn zsp(&mut self, res: V) {
        let z = self.is0(res);
        self.setf(Flag::ZF, z);
        let s = self.msb(res);
        self.setf(Flag::SF, s);
        let b = self.zx(Ty::I8, res);
        let p = self.op(Op::Parity(b));
        self.setf(Flag::PF, p);
    }

    /// a + b (+ carry) and its flags; inc keeps CF.
    fn add(&mut self, a: V, b: V, carry: Option<V>, cf: bool) -> V {
        let t = self.ty(a);
        let mut res = self.bin(Bin::Add, a, b);
        if let Some(c) = carry {
            let c = self.cast(Cast::Zext, t, c);
            res = self.bin(Bin::Add, res, c);
        }
        // The carry out of each bit: both operands' bits, or one of them without the sum's.
        let and = self.bin(Bin::And, a, b);
        let or = self.bin(Bin::Or, a, b);
        let nres = self.not(res);
        let x = self.bin(Bin::And, or, nres);
        let cy = self.bin(Bin::Or, and, x);
        if cf {
            let c = self.msb(cy);
            self.setf(Flag::CF, c);
        }
        let ar = self.bin(Bin::Xor, a, res);
        let br = self.bin(Bin::Xor, b, res);
        let o = self.bin(Bin::And, ar, br);
        let o = self.msb(o);
        self.setf(Flag::OF, o);
        self.zsp(res);
        res
    }

    /// a - b (- borrow) and its flags; dec keeps CF.
    fn sub(&mut self, a: V, b: V, borrow: Option<V>, cf: bool) -> V {
        let t = self.ty(a);
        let mut res = self.bin(Bin::Sub, a, b);
        if let Some(c) = borrow {
            let c = self.cast(Cast::Zext, t, c);
            res = self.bin(Bin::Sub, res, c);
        }
        // The borrow into each bit.
        let na = self.not(a);
        let and = self.bin(Bin::And, na, b);
        let or = self.bin(Bin::Or, na, b);
        let x = self.bin(Bin::And, or, res);
        let bw = self.bin(Bin::Or, and, x);
        if cf {
            let c = self.msb(bw);
            self.setf(Flag::CF, c);
        }
        let ab = self.bin(Bin::Xor, a, b);
        let ar = self.bin(Bin::Xor, a, res);
        let o = self.bin(Bin::And, ab, ar);
        let o = self.msb(o);
        self.setf(Flag::OF, o);
        self.zsp(res);
        res
    }

    /// and, or, xor, test: CF and OF clear.
    fn logic(&mut self, res: V) {
        let z = self.c(Ty::I1, 0);
        self.setf(Flag::CF, z);
        self.setf(Flag::OF, z);
        self.zsp(res);
    }

    fn cond(&mut self, cc: ConditionCode) -> R<V> {
        use ConditionCode as C;
        let (f, neg) = match cc {
            C::o => (self.flag(Flag::OF), false),
            C::no => (self.flag(Flag::OF), true),
            C::b => (self.flag(Flag::CF), false),
            C::ae => (self.flag(Flag::CF), true),
            C::e => (self.flag(Flag::ZF), false),
            C::ne => (self.flag(Flag::ZF), true),
            C::s => (self.flag(Flag::SF), false),
            C::ns => (self.flag(Flag::SF), true),
            C::p => (self.flag(Flag::PF), false),
            C::np => (self.flag(Flag::PF), true),
            C::be | C::a => {
                let (c, z) = (self.flag(Flag::CF), self.flag(Flag::ZF));
                (self.bin(Bin::Or, c, z), cc == C::a)
            }
            C::l | C::ge => {
                let (s, o) = (self.flag(Flag::SF), self.flag(Flag::OF));
                (self.bin(Bin::Xor, s, o), cc == C::ge)
            }
            C::le | C::g => {
                let (s, o) = (self.flag(Flag::SF), self.flag(Flag::OF));
                let l = self.bin(Bin::Xor, s, o);
                let z = self.flag(Flag::ZF);
                (self.bin(Bin::Or, l, z), cc == C::g)
            }
            C::None => return Err("no condition"),
        };
        Ok(if neg { self.not(f) } else { f })
    }

    fn push(&mut self, v: V) {
        let sp = self.reg(RSP);
        let c = self.c(Ty::I64, 8);
        let n = self.bin(Bin::Sub, sp, c);
        self.op(Op::SetReg(RSP, n));
        self.op(Op::Store(n, v));
    }

    fn pop(&mut self) -> V {
        let sp = self.reg(RSP);
        let v = self.op(Op::Load(Ty::I64, sp));
        let c = self.c(Ty::I64, 8);
        let n = self.bin(Bin::Add, sp, c);
        self.op(Op::SetReg(RSP, n));
        v
    }

    /// A flag's new value where `on` holds, else as it was (a shift by zero changes none).
    fn setf_if(&mut self, on: V, f: Flag, v: V) {
        let old = self.flag(f);
        let v = self.sel(on, v, old);
        self.setf(f, v);
    }

    /// shl, shr, sar (Intel SDM vol. 2B SAL/SAR/SHL/SHR): the count is masked to 5 bits (6
    /// for 64-bit operands); a zero count changes no flag. CF is the last bit shifted out, OF
    /// is defined for a count of 1.
    fn shift(&mut self, i: &Instruction) -> R<()> {
        let a = self.rd(i, 0)?;
        let t = self.ty(a);
        let n = t.bits();
        let cnt = self.rd(i, 1)?;
        if self.ty(cnt) != Ty::I8 {
            return Err("shift count");
        }
        let w = Ty::I128;
        let c = self.zx(w, cnt);
        let mask = self.c(w, if n == 64 { 63 } else { 31 });
        let c = self.bin(Bin::And, c, mask);
        let one = self.c(w, 1);
        let m = i.mnemonic();
        let (res, cf, of) = match m {
            Mnemonic::Shl | Mnemonic::Sal => {
                let aw = self.zx(w, a);
                let rw = self.bin(Bin::Shl, aw, c);
                let res = self.zx(t, rw);
                let nn = self.c(w, n as u128);
                let out = self.bin(Bin::Lshr, rw, nn);
                let cf = self.cast(Cast::Trunc, Ty::I1, out);
                let s = self.msb(res);
                let of = self.bin(Bin::Xor, s, cf);
                (res, cf, of)
            }
            _ => {
                let arith = m == Mnemonic::Sar;
                let (aw, sh) = if arith {
                    (self.sx(w, a), Bin::Ashr)
                } else {
                    (self.zx(w, a), Bin::Lshr)
                };
                let rw = self.bin(sh, aw, c);
                let res = self.zx(t, rw);
                // Bit count-1 of the operand.
                let a2 = self.bin(Bin::Shl, aw, one);
                let out = self.bin(Bin::Lshr, a2, c);
                let cf = self.cast(Cast::Trunc, Ty::I1, out);
                let of = if arith {
                    self.c(Ty::I1, 0)
                } else {
                    self.msb(a)
                };
                (res, cf, of)
            }
        };
        let zero = self.c(w, 0);
        let on = self.cmp(Cc::Ne, c, zero);
        self.setf_if(on, Flag::CF, cf);
        self.setf_if(on, Flag::OF, of);
        let z = self.is0(res);
        self.setf_if(on, Flag::ZF, z);
        let s = self.msb(res);
        self.setf_if(on, Flag::SF, s);
        let b = self.zx(Ty::I8, res);
        let p = self.op(Op::Parity(b));
        self.setf_if(on, Flag::PF, p);
        self.wr(i, 0, res)
    }

    /// rol, ror (Intel SDM vol. 2B RCL/RCR/ROL/ROR): the count masked to 5 bits (6 for 64-bit
    /// operands), then modulo the width; CF (and OF, defined for a count of 1) change when
    /// the masked count is not zero, the other flags never.
    fn rotate(&mut self, i: &Instruction) -> R<()> {
        let a = self.rd(i, 0)?;
        let t = self.ty(a);
        let n = t.bits();
        let cnt = self.rd(i, 1)?;
        if self.ty(cnt) != Ty::I8 {
            return Err("rotate count");
        }
        let mask = self.c(Ty::I8, if n == 64 { 63 } else { 31 });
        let c = self.bin(Bin::And, cnt, mask);
        let zero8 = self.c(Ty::I8, 0);
        let on = self.cmp(Cc::Ne, c, zero8);
        let c = self.zx(t, c);
        let nm = self.c(t, (n - 1) as u128);
        let cm = self.bin(Bin::And, c, nm);
        let nn = self.c(t, n as u128);
        let back = self.bin(Bin::Sub, nn, cm);
        let back = self.bin(Bin::And, back, nm);
        let left = i.mnemonic() == Mnemonic::Rol;
        let (x, y) = if left {
            (self.bin(Bin::Shl, a, cm), self.bin(Bin::Lshr, a, back))
        } else {
            (self.bin(Bin::Lshr, a, cm), self.bin(Bin::Shl, a, back))
        };
        let res = self.bin(Bin::Or, x, y);
        let top = self.msb(res);
        let (cf, of) = if left {
            let cf = self.cast(Cast::Trunc, Ty::I1, res);
            (cf, self.bin(Bin::Xor, top, cf))
        } else {
            let one = self.c(t, 1);
            let r2 = self.bin(Bin::Shl, res, one);
            let next = self.msb(r2);
            (top, self.bin(Bin::Xor, top, next))
        };
        self.setf_if(on, Flag::CF, cf);
        self.setf_if(on, Flag::OF, of);
        self.wr(i, 0, res)
    }

    /// One-operand mul, imul, div, idiv on the accumulator pair (Intel SDM vol. 2A/2B). A
    /// zero divisor or a quotient that doesn't fit is a divide error (`Guard`).
    fn muldiv1(&mut self, i: &Instruction) -> R<()> {
        use Register::*;
        let m = i.mnemonic();
        let src = self.rd(i, 0)?;
        let t = self.ty(src);
        let n = t.bits();
        let w = Ty::int(n / 4);
        let signed = matches!(m, Mnemonic::Imul | Mnemonic::Idiv);
        let (lo, hi) = match n {
            8 => (AL, AH),
            16 => (AX, DX),
            32 => (EAX, EDX),
            _ => (RAX, RDX),
        };
        let nn = self.c(w, n as u128);
        let ext = |b: &mut B, v: V| if signed { b.sx(w, v) } else { b.zx(w, v) };
        if matches!(m, Mnemonic::Mul | Mnemonic::Imul) {
            let a = self.greg(lo)?;
            let (aw, sw) = (ext(self, a), ext(self, src));
            let p = self.bin(Bin::Mul, aw, sw);
            let low = self.zx(t, p);
            let h = self.bin(Bin::Lshr, p, nn);
            let over = if signed {
                let back = self.sx(w, low);
                self.cmp(Cc::Ne, p, back)
            } else {
                let z = self.c(w, 0);
                self.cmp(Cc::Ne, h, z)
            };
            let h = self.zx(t, h);
            self.sreg(lo, low)?;
            self.sreg(hi, h)?;
            self.setf(Flag::CF, over);
            self.setf(Flag::OF, over);
            return Ok(());
        }
        let (l, h) = (self.greg(lo)?, self.greg(hi)?);
        let (lw, hw) = (self.zx(w, l), self.zx(w, h));
        let hw = self.bin(Bin::Shl, hw, nn);
        let x = self.bin(Bin::Or, hw, lw);
        let y = ext(self, src);
        let mut bad = self.is0(src);
        if signed {
            let (min, ones) = (self.c(w, 1u128 << (2 * n - 1)), self.c(w, u128::MAX));
            let (a, b) = (self.cmp(Cc::Eq, x, min), self.cmp(Cc::Eq, y, ones));
            let both = self.bin(Bin::And, a, b);
            bad = self.bin(Bin::Or, bad, both);
        }
        self.op(Op::Guard(bad, i.ip32()));
        let (d, r) = if signed {
            (Bin::Sdiv, Bin::Srem)
        } else {
            (Bin::Udiv, Bin::Urem)
        };
        let q = self.bin(d, x, y);
        let r = self.bin(r, x, y);
        let ql = self.zx(t, q);
        let back = ext(self, ql);
        let over = self.cmp(Cc::Ne, q, back);
        self.op(Op::Guard(over, i.ip32()));
        let rl = self.zx(t, r);
        self.sreg(lo, ql)?;
        self.sreg(hi, rl)
    }

    /// bt, bts, btr, btc (Intel SDM vol. 2A BT): CF is the bit; a register bit offset on a
    /// memory operand is signed and reaches the words around it.
    fn bit(&mut self, i: &Instruction) -> R<()> {
        let t = int(size(i, 0)?)?;
        let n = t.bits();
        let src = self.rd(i, 1)?;
        let off = self.zx(t, src);
        let mask = self.c(t, (n - 1) as u128);
        let bit = self.bin(Bin::And, off, mask);
        let (a, at) = match i.op_kind(0) {
            OpKind::Register => (self.greg(i.op_register(0))?, None),
            OpKind::Memory => {
                let mut at = self.ea(i)?;
                if i.op_kind(1) == OpKind::Register {
                    let o = self.sx(Ty::I64, src);
                    let sh = self.c(Ty::I64, n.trailing_zeros() as u128);
                    let word = self.bin(Bin::Ashr, o, sh);
                    let scale = self.c(Ty::I64, (n / 8) as u128);
                    let d = self.bin(Bin::Mul, word, scale);
                    at = self.bin(Bin::Add, at, d);
                }
                if i.has_lock_prefix() {
                    if i.mnemonic() == Mnemonic::Bt {
                        return Err("lock prefix");
                    }
                    let one = self.c(t, 1);
                    let m1 = self.bin(Bin::Shl, one, bit);
                    let (lop, val) = match i.mnemonic() {
                        Mnemonic::Bts => (LOCKED_OR, m1),
                        Mnemonic::Btc => (LOCKED_XOR, m1),
                        _ => (LOCKED_AND, self.not(m1)),
                    };
                    let old = self.locked_rmw(lop, at, t, val);
                    let sh = self.bin(Bin::Lshr, old, bit);
                    let cf = self.cast(Cast::Trunc, Ty::I1, sh);
                    self.setf(Flag::CF, cf);
                    return Ok(());
                }
                (self.op(Op::Load(t, at)), Some(at))
            }
            _ => return Err("operand kind"),
        };
        let sh = self.bin(Bin::Lshr, a, bit);
        let cf = self.cast(Cast::Trunc, Ty::I1, sh);
        self.setf(Flag::CF, cf);
        let one = self.c(t, 1);
        let m1 = self.bin(Bin::Shl, one, bit);
        let res = match i.mnemonic() {
            Mnemonic::Bt => return Ok(()),
            Mnemonic::Bts => self.bin(Bin::Or, a, m1),
            Mnemonic::Btc => self.bin(Bin::Xor, a, m1),
            _ => {
                let nm = self.not(m1);
                self.bin(Bin::And, a, nm)
            }
        };
        match at {
            Some(at) => {
                self.op(Op::Store(at, res));
                Ok(())
            }
            None => self.sreg(i.op_register(0), res),
        }
    }

    /// The string instructions, through the runtime's (Rust mode calls the same): op 0 movs,
    /// 1 stos, 2 lods, 3 scas, 4 cmps; rep 0 none, 1 rep/repe, 2 repne.
    fn string(&mut self, i: &Instruction) -> R<()> {
        use Mnemonic::*;
        let (op, bytes): (u128, u128) = match i.mnemonic() {
            Movsb => (0, 1),
            Movsw => (0, 2),
            Movsd => (0, 4),
            Movsq => (0, 8),
            Stosb => (1, 1),
            Stosw => (1, 2),
            Stosd => (1, 4),
            Stosq => (1, 8),
            Lodsb => (2, 1),
            Lodsw => (2, 2),
            Lodsd => (2, 4),
            Lodsq => (2, 8),
            Scasb => (3, 1),
            Scasw => (3, 2),
            Scasd => (3, 4),
            Scasq => (3, 8),
            Cmpsb => (4, 1),
            Cmpsw => (4, 2),
            Cmpsd => (4, 4),
            Cmpsq => (4, 8),
            _ => return Err("no lowering"),
        };
        let flat = (0..i.op_count()).all(|k| {
            matches!(
                i.op_kind(k),
                OpKind::MemorySegRSI | OpKind::MemoryESRDI | OpKind::Register
            )
        });
        if !flat || i.segment_prefix() != Register::None {
            return Err("string instruction's addressing");
        }
        let rep = match (op >= 3, i.has_repne_prefix(), i.has_rep_prefix()) {
            (_, false, false) => 0,
            (true, true, _) => 2,
            _ => 1,
        };
        let args = vec![
            self.c(Ty::I32, op),
            self.c(Ty::I32, bytes),
            self.c(Ty::I32, rep),
        ];
        self.op(Op::Call {
            sym: "tcir_long_string".into(),
            st: true,
            sync: true,
            args,
            ret: None,
        });
        Ok(())
    }

    /// A runtime function on scalar values; `st`: with the state's address first.
    fn call(&mut self, sym: &str, st: bool, args: Vec<V>, ret: Option<Ty>) -> V {
        self.op(Op::Call {
            sym: sym.into(),
            st,
            sync: false,
            args,
            ret,
        })
    }

    /// bsf, bsr (Intel SDM vol. 2A): ZF is a zero source, which leaves the destination.
    fn scan(&mut self, i: &Instruction) -> R<()> {
        let src = self.rd(i, 1)?;
        let t = self.ty(src);
        let zero = self.is0(src);
        self.setf(Flag::ZF, zero);
        let at = if i.mnemonic() == Mnemonic::Bsf {
            self.op(Op::Fun(Fun::Cttz, src))
        } else {
            let above = self.op(Op::Fun(Fun::Ctlz, src));
            let top = self.c(t, t.bits() as u128 - 1);
            self.bin(Bin::Sub, top, above)
        };
        self.keep_if(zero, i.op_register(0), at)
    }

    /// Write a general register, or where `keep` holds leave all 64 bits of it.
    fn keep_if(&mut self, keep: V, r: Register, v: V) -> R<()> {
        let (n, _) = gpr(r)?;
        let old = self.reg(n);
        self.sreg(r, v)?;
        let new = self.reg(n);
        let v = self.sel(keep, old, new);
        self.op(Op::SetReg(n, v));
        Ok(())
    }

    /// cmpxchg (Intel SDM vol. 2A): with memory atomic, as with a lock prefix. The flags are
    /// the comparison's. The accumulator is written only when they aren't equal, and a register
    /// destination only when they are: a 32-bit one keeps its upper half otherwise (the SDM
    /// has the destination written back; Intel processors of 2020 and 2023 leave it alone).
    fn cmpxchg(&mut self, i: &Instruction) -> R<()> {
        let src = self.rd(i, 1)?;
        let t = self.ty(src);
        let ar = match t {
            Ty::I8 => Register::AL,
            Ty::I16 => Register::AX,
            Ty::I32 => Register::EAX,
            _ => Register::RAX,
        };
        let acc = self.greg(ar)?;
        let old = if i.op_kind(0) == OpKind::Memory {
            let at = self.ea(i)?;
            let at = self.zx(Ty::I32, at);
            if t == Ty::I64 {
                self.call("tcir_cmpxchg8b", true, vec![at, acc, src], Some(t))
            } else {
                let n = self.c(Ty::I32, t.bits() as u128 / 8);
                let (a, s) = (self.zx(Ty::I32, acc), self.zx(Ty::I32, src));
                let v = self.call("tcir_cmpxchg", true, vec![n, at, a, s], Some(Ty::I32));
                self.zx(t, v)
            }
        } else {
            self.greg(i.op_register(0))?
        };
        self.sub(acc, old, None, true);
        let equal = self.cmp(Cc::Eq, acc, old);
        self.keep_if(equal, ar, old)?;
        if i.op_kind(0) == OpKind::Register {
            let unequal = self.not(equal);
            self.keep_if(unequal, i.op_register(0), src)?;
        }
        Ok(())
    }

    /// xchg with memory, which is atomic without a lock prefix too (Intel SDM vol. 2D).
    fn xchg_mem(&mut self, i: &Instruction) -> R<()> {
        let r = i.op_register(1);
        let v = self.greg(r)?;
        let t = self.ty(v);
        let at = self.ea(i)?;
        let at = self.zx(Ty::I32, at);
        let old = if t == Ty::I64 {
            self.call("tcir_long_xchg", true, vec![at, v], Some(t))
        } else {
            let n = self.c(Ty::I32, t.bits() as u128 / 8);
            let v = self.zx(Ty::I32, v);
            let v = self.call("tcir_xchg", true, vec![n, at, v], Some(Ty::I32));
            self.zx(t, v)
        };
        self.sreg(r, old)
    }

    /// A lock-prefixed read-modify-write of memory at `at` (runtime `tcir_long_locked` /
    /// `tcir_locked`): returns the old value of type `t`.
    fn locked_rmw(&mut self, op: u32, at: V, t: Ty, val: V) -> V {
        let op = self.c(Ty::I32, op as u128);
        let at = self.zx(Ty::I32, at);
        if t == Ty::I64 {
            self.call("tcir_long_locked", true, vec![op, at, val], Some(Ty::I64))
        } else {
            let n = self.c(Ty::I32, t.bits() as u128 / 8);
            let val = self.zx(Ty::I32, val);
            let v = self.call("tcir_locked", true, vec![op, n, at, val], Some(Ty::I32));
            self.zx(t, v)
        }
    }

    /// xadd (Intel SDM vol. 2C): exchange and add; with a lock prefix atomic on memory.
    fn xadd(&mut self, i: &Instruction) -> R<()> {
        let r = i.op_register(1);
        let b = self.greg(r)?;
        let t = self.ty(b);
        if i.op_kind(0) == OpKind::Memory {
            if t != mem_int(i, 0)? {
                return Err("operand size");
            }
            let at = self.ea(i)?;
            let old = if i.has_lock_prefix() {
                let old = self.locked_rmw(LOCKED_ADD, at, t, b);
                self.add(old, b, None, true);
                old
            } else {
                let old = self.op(Op::Load(t, at));
                let sum = self.add(old, b, None, true);
                self.op(Op::Store(at, sum));
                old
            };
            self.sreg(r, old)
        } else {
            let dst = i.op_register(0);
            let a = self.greg(dst)?;
            let sum = self.add(a, b, None, true);
            self.sreg(r, a)?;
            self.sreg(dst, sum)
        }
    }

    /// One instruction that goes on to the next.
    fn instr(&mut self, i: &Instruction) -> R<()> {
        use Mnemonic::*;
        if self.vector(i)? || self.x87(i)? {
            return Ok(());
        }
        let m = i.mnemonic();
        match m {
            Nop | Prefetch | Prefetchnta | Prefetcht0 | Prefetcht1 | Prefetcht2 | Prefetchw
            | Prefetchwt1 => {}
            Mov => {
                let v = self.rd(i, 1)?;
                self.wr(i, 0, v)?;
            }
            Movzx | Movsx | Movsxd => {
                let v = self.rd(i, 1)?;
                let t = int(size(i, 0)?)?;
                let v = if m == Movzx {
                    self.zx(t, v)
                } else {
                    self.sx(t, v)
                };
                self.wr(i, 0, v)?;
            }
            Lea => {
                let a = self.ea_raw(i)?;
                let v = self.zx(int(size(i, 0)?)?, a);
                self.wr(i, 0, v)?;
            }
            Push => {
                let v = self.rd(i, 0)?;
                if self.ty(v) != Ty::I64 {
                    return Err("operand size");
                }
                self.push(v);
            }
            Pop => {
                if size(i, 0)? != 8 {
                    return Err("operand size");
                }
                let v = self.pop();
                self.wr(i, 0, v)?;
            }
            Add | Adc => {
                if i.has_lock_prefix() {
                    if m != Add {
                        return Err("lock prefix");
                    }
                    let (at, b) = (self.ea(i)?, self.rd(i, 1)?);
                    let t = mem_int(i, 0)?;
                    if self.ty(b) != t {
                        return Err("operand size");
                    }
                    let old = self.locked_rmw(LOCKED_ADD, at, t, b);
                    self.add(old, b, None, true);
                } else {
                    let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                    let c = (m == Adc).then(|| self.flag(Flag::CF));
                    let r = self.add(a, b, c, true);
                    self.wr(i, 0, r)?;
                }
            }
            Sub | Sbb | Cmp => {
                if i.has_lock_prefix() {
                    if m != Sub {
                        return Err("lock prefix");
                    }
                    let (at, b) = (self.ea(i)?, self.rd(i, 1)?);
                    let t = mem_int(i, 0)?;
                    if self.ty(b) != t {
                        return Err("operand size");
                    }
                    let old = self.locked_rmw(LOCKED_SUB, at, t, b);
                    self.sub(old, b, None, true);
                } else {
                    let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                    let c = (m == Sbb).then(|| self.flag(Flag::CF));
                    let r = self.sub(a, b, c, true);
                    if m != Cmp {
                        self.wr(i, 0, r)?;
                    }
                }
            }
            And | Or | Xor | Test => {
                let (o, lop) = match m {
                    Or => (Bin::Or, LOCKED_OR),
                    Xor => (Bin::Xor, LOCKED_XOR),
                    _ => (Bin::And, LOCKED_AND),
                };
                if i.has_lock_prefix() {
                    if m == Test {
                        return Err("lock prefix");
                    }
                    let (at, b) = (self.ea(i)?, self.rd(i, 1)?);
                    let t = mem_int(i, 0)?;
                    if self.ty(b) != t {
                        return Err("operand size");
                    }
                    let old = self.locked_rmw(lop, at, t, b);
                    let r = self.bin(o, old, b);
                    self.logic(r);
                } else {
                    let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                    let r = self.bin(o, a, b);
                    self.logic(r);
                    if m != Test {
                        self.wr(i, 0, r)?;
                    }
                }
            }
            Inc | Dec => {
                if i.has_lock_prefix() {
                    let t = mem_int(i, 0)?;
                    let at = self.ea(i)?;
                    let one = self.c(t, 1);
                    if m == Inc {
                        let old = self.locked_rmw(LOCKED_ADD, at, t, one);
                        self.add(old, one, None, false);
                    } else {
                        let old = self.locked_rmw(LOCKED_SUB, at, t, one);
                        self.sub(old, one, None, false);
                    }
                } else {
                    let a = self.rd(i, 0)?;
                    let one = self.c(self.ty(a), 1);
                    let r = if m == Inc {
                        self.add(a, one, None, false)
                    } else {
                        self.sub(a, one, None, false)
                    };
                    self.wr(i, 0, r)?;
                }
            }
            Neg => {
                if i.has_lock_prefix() {
                    let t = mem_int(i, 0)?;
                    let at = self.ea(i)?;
                    let z = self.c(t, 0);
                    let old = self.locked_rmw(LOCKED_NEG, at, t, z);
                    self.sub(z, old, None, true);
                } else {
                    let a = self.rd(i, 0)?;
                    let z = self.c(self.ty(a), 0);
                    let r = self.sub(z, a, None, true);
                    self.wr(i, 0, r)?;
                }
            }
            Not => {
                if i.has_lock_prefix() {
                    let t = mem_int(i, 0)?;
                    let at = self.ea(i)?;
                    let ones = self.c(t, u128::MAX);
                    self.locked_rmw(LOCKED_XOR, at, t, ones);
                } else {
                    let a = self.rd(i, 0)?;
                    let r = self.not(a);
                    self.wr(i, 0, r)?;
                }
            }
            Shl | Sal | Shr | Sar => self.shift(i)?,
            Rol | Ror => self.rotate(i)?,
            Mul | Div | Idiv => self.muldiv1(i)?,
            Imul if i.op_count() == 1 => self.muldiv1(i)?,
            // Two and three operand imul: the truncated product; CF and OF when it differs
            // from the full one.
            Imul => {
                let (a, b) = if i.op_count() == 2 {
                    (self.rd(i, 0)?, self.rd(i, 1)?)
                } else {
                    (self.rd(i, 1)?, self.rd(i, 2)?)
                };
                let t = self.ty(a);
                let w = Ty::int(t.bits() / 4);
                let b = self.sx(t, b);
                let (aw, bw) = (self.sx(w, a), self.sx(w, b));
                let p = self.bin(Bin::Mul, aw, bw);
                let r = self.zx(t, p);
                let back = self.sx(w, r);
                let over = self.cmp(Cc::Ne, p, back);
                self.setf(Flag::CF, over);
                self.setf(Flag::OF, over);
                self.wr(i, 0, r)?;
            }
            Cbw | Cwde | Cdqe => {
                use Register::*;
                let (from, to) = match m {
                    Cbw => (AL, AX),
                    Cwde => (AX, EAX),
                    _ => (EAX, RAX),
                };
                let v = self.greg(from)?;
                let v = self.sx(int(to.size() as u32)?, v);
                self.sreg(to, v)?;
            }
            Cwd | Cdq | Cqo => {
                use Register::*;
                let (from, to) = match m {
                    Cwd => (AX, DX),
                    Cdq => (EAX, EDX),
                    _ => (RAX, RDX),
                };
                let v = self.greg(from)?;
                let t = self.ty(v);
                let s = self.msb(v);
                let v = self.cast(Cast::Sext, t, s);
                self.sreg(to, v)?;
            }
            Seta | Setae | Setb | Setbe | Sete | Setg | Setge | Setl | Setle | Setne | Setno
            | Setnp | Setns | Seto | Setp | Sets => {
                let c = self.cond(i.condition_code())?;
                let v = self.cast(Cast::Zext, Ty::I8, c);
                self.wr(i, 0, v)?;
            }
            // A 32-bit cmov clears the upper half whether it moves or not (SDM CMOVcc).
            Cmova | Cmovae | Cmovb | Cmovbe | Cmove | Cmovg | Cmovge | Cmovl | Cmovle | Cmovne
            | Cmovno | Cmovnp | Cmovns | Cmovo | Cmovp | Cmovs => {
                let c = self.cond(i.condition_code())?;
                let (old, new) = (self.rd(i, 0)?, self.rd(i, 1)?);
                let v = self.sel(c, new, old);
                self.wr(i, 0, v)?;
            }
            Bt | Bts | Btr | Btc => self.bit(i)?,
            Bsf | Bsr => self.scan(i)?,
            Bswap => {
                let v = self.rd(i, 0)?;
                if self.ty(v) == Ty::I16 {
                    // Undefined (SDM BSWAP).
                    return Err("operand size");
                }
                let v = self.op(Op::Fun(Fun::Bswap, v));
                self.wr(i, 0, v)?;
            }
            // ah's bits into SF, ZF, PF and CF.
            Sahf => {
                let ah = self.greg(Register::AH)?;
                for f in [Flag::SF, Flag::ZF, Flag::PF, Flag::CF] {
                    let n = self.c(Ty::I8, f.bit() as u128);
                    let v = self.bin(Bin::Lshr, ah, n);
                    let v = self.cast(Cast::Trunc, Ty::I1, v);
                    self.setf(f, v);
                }
            }
            Cmpxchg => self.cmpxchg(i)?,
            Xadd => self.xadd(i)?,
            Xchg if i.op_kind(0) == OpKind::Memory => self.xchg_mem(i)?,
            Xchg => {
                let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                self.wr(i, 0, b)?;
                self.wr(i, 1, a)?;
            }
            Leave => {
                let bp = self.reg(5);
                self.op(Op::SetReg(RSP, bp));
                let v = self.pop();
                self.op(Op::SetReg(5, v));
            }
            Cld | Std => {
                let v = self.c(Ty::I1, (m == Std) as u128);
                self.setf(Flag::DF, v);
            }
            Clc | Stc => {
                let v = self.c(Ty::I1, (m == Stc) as u128);
                self.setf(Flag::CF, v);
            }
            Cmc => {
                let c = self.flag(Flag::CF);
                let v = self.not(c);
                self.setf(Flag::CF, v);
            }
            Cpuid => {
                self.op(Op::Call {
                    sym: "tcir_long_cpuid".into(),
                    st: true,
                    sync: true,
                    args: vec![],
                    ret: None,
                });
            }
            _ => self.string(i)?,
        }
        Ok(())
    }

    fn step(&mut self, i: &Instruction, env: &Env, goto: &dyn Fn(u32) -> To) -> R<Step> {
        let m = i.mnemonic();
        if is_gap(m) {
            return Ok(Step::Gap);
        }
        if let Some(code) = trap_code(m) {
            return Ok(Step::Trap(code));
        }
        if !LOWERED.contains(&m) {
            return Err("no test");
        }
        if i.has_lock_prefix()
            && !(i.op_kind(0) == OpKind::Memory
                && matches!(
                    m,
                    Mnemonic::Add
                        | Mnemonic::And
                        | Mnemonic::Btc
                        | Mnemonic::Btr
                        | Mnemonic::Bts
                        | Mnemonic::Cmpxchg
                        | Mnemonic::Dec
                        | Mnemonic::Inc
                        | Mnemonic::Neg
                        | Mnemonic::Not
                        | Mnemonic::Or
                        | Mnemonic::Sub
                        | Mnemonic::Xadd
                        | Mnemonic::Xchg
                        | Mnemonic::Xor
                ))
        {
            return Err("lock prefix");
        }
        let next = i.next_ip32();
        let near = |i: &Instruction| match i.op_kind(0) {
            OpKind::NearBranch64 => Ok(i.near_branch_target() as u32),
            _ => Err("branch operand"),
        };
        if m == Mnemonic::Call {
            if let Some(callee) = (env.hinted)(i.ip32()) {
                return Ok(Step::Builtin(callee));
            }
        }
        Ok(match i.flow_control() {
            FlowControl::Next => {
                self.instr(i)?;
                Step::Next
            }
            FlowControl::UnconditionalBranch => Step::End(Term::Jump(goto(near(i)?))),
            FlowControl::IndirectBranch => {
                let t = self.rd(i, 0)?;
                if self.ty(t) != Ty::I64 {
                    return Err("operand size");
                }
                Step::End(Term::JumpInd(t))
            }
            FlowControl::ConditionalBranch => {
                let c = if m == Mnemonic::Jrcxz {
                    let cx = self.reg(1);
                    self.is0(cx)
                } else {
                    self.cond(i.condition_code())?
                };
                Step::End(Term::Br(c, goto(near(i)?), goto(next)))
            }
            FlowControl::Return => {
                let t = self.pop();
                if i.op_count() == 1 {
                    let sp = self.reg(RSP);
                    let c = self.c(Ty::I64, i.immediate16() as u128);
                    let n = self.bin(Bin::Add, sp, c);
                    self.op(Op::SetReg(RSP, n));
                }
                Step::End(Term::Exit(ir::EXIT_RET, t))
            }
            FlowControl::Call => {
                let t = near(i)?;
                let callee = match (env.direct)(t) {
                    Target::Builtin(callee) => return Ok(Step::Builtin(callee)),
                    Target::Func { owner, pc } => Callee::Func { owner, pc },
                    Target::Dispatch => Callee::Dispatch(self.c(Ty::I64, t as u128)),
                };
                let ret = self.c(Ty::I64, next as u128);
                self.push(ret);
                Step::End(Term::Call {
                    callee,
                    next,
                    then: goto(next),
                })
            }
            FlowControl::IndirectCall => {
                let t = self.rd(i, 0)?;
                if self.ty(t) != Ty::I64 {
                    return Err("operand size");
                }
                let ret = self.c(Ty::I64, next as u128);
                self.push(ret);
                Step::End(Term::Call {
                    callee: Callee::Dispatch(t),
                    next,
                    then: goto(next),
                })
            }
            _ => return Err("control flow"),
        })
    }
}

/// Lower the function at `entry`, whose blocks (address and instructions) are `code`, or say
/// what stops it first.
pub fn lower(entry: u32, code: &[(u32, &[Instruction])], env: &Env) -> Result<Func, Refusal> {
    lower_or(entry, code, env, false).map_err(|mut all| all.swap_remove(0))
}

/// `lower`, or everything that stops it: each instruction not lowered, in address order
/// within its block (there is no 64-bit interpreter, so tc reports them all at once).
pub fn lower_or_all(
    entry: u32,
    code: &[(u32, &[Instruction])],
    env: &Env,
) -> Result<Func, Vec<Refusal>> {
    lower_or(entry, code, env, true)
}

/// `every`: go on after a refusal for the others; else the Err is the first.
fn lower_or(
    entry: u32,
    code: &[(u32, &[Instruction])],
    env: &Env,
    every: bool,
) -> Result<Func, Vec<Refusal>> {
    let mut refused: Vec<Refusal> = Vec::new();
    let own: HashSet<u32> = code.iter().map(|(b, _)| *b).collect();
    let goto = |pc: u32| {
        if own.contains(&pc) {
            To::Block(Label { pc, part: 0 })
        } else if env.siblings.contains(&pc) {
            To::Out(ir::EXIT_RET, pc)
        } else {
            To::Out(ir::EXIT_JUMP, pc)
        }
    };
    let mut siblings: Vec<u32> = env.siblings.iter().copied().collect();
    siblings.sort();
    let mut f = Func {
        entry,
        blocks: Vec::new(),
        gaps: Vec::new(),
        siblings,
        hooked: false,
    };
    let depths = x87::depths(entry, code).unwrap_or_else(|r| {
        refused.push(r);
        HashMap::new()
    });
    let no_depths = !refused.is_empty();
    if no_depths && !every {
        return Err(refused);
    }
    for &(pc, is) in code {
        if is.is_empty() {
            refused.push(Refusal {
                why: "an empty block",
                at: pc,
                mnemonic: Mnemonic::INVALID,
                note: String::new(),
            });
            if every {
                continue;
            }
            return Err(refused);
        }
        let mut b = B {
            depth: depths.get(&pc).copied().unwrap_or(0),
            ..B::default()
        };
        if let Some(&(idx, tick)) = env.coverage.and_then(|m| m.get(&pc)) {
            b.op(Op::Cov { idx, tick });
        }
        if env.barriers.contains(&pc) {
            b.op(Op::Barrier);
        }
        if let Some(&each) = env.spins.get(&pc) {
            b.op(Op::Spin(each));
        }
        let mut cur_pc = pc;
        let mut part = 0;
        for (k, i) in is.iter().enumerate() {
            let refuse = |why| Refusal {
                why,
                at: i.ip32(),
                mnemonic: i.mnemonic(),
                note: String::new(),
            };
            let last = k + 1 == is.len();
            let next = i.next_ip32();
            let step = match b.step(i, env, &goto) {
                Ok(Step::End(_)) if !last => Err("a branch inside a block"),
                step => step,
            };
            let step = match step {
                Ok(step) => step,
                Err(why) => {
                    refused.push(refuse(why));
                    if every {
                        // The rest of the block, for what else is refused in it.
                        continue;
                    }
                    return Err(refused);
                }
            };
            let mut is_trap = false;
            let term = match step {
                Step::Next if last => Term::Jump(goto(next)),
                Step::Next => continue,
                Step::End(t) => t,
                Step::Builtin(callee) => Term::Call {
                    callee,
                    next,
                    then: if last {
                        goto(next)
                    } else {
                        To::Block(Label {
                            pc: cur_pc,
                            part: part + 1,
                        })
                    },
                },
                Step::Trap(code) => {
                    is_trap = true;
                    Term::Trap { code, at: i.ip32() }
                }
                Step::Gap => {
                    f.gaps.push(i.ip32());
                    Term::Jump(To::Out(ir::EXIT_GAP, i.ip32()))
                }
            };
            let gap = f.gaps.last() == Some(&i.ip32());
            let done = std::mem::take(&mut b);
            f.blocks.push(Block {
                label: Label { pc: cur_pc, part },
                ops: done.ops,
                term,
            });
            if is_trap {
                // If a handler continues execution past the trap (e.g. Rip += len), the next
                // instruction starts a reachable entry block at `next`.
                cur_pc = next;
                part = 0;
            } else {
                part += 1;
            }
            // What follows a gap in its block is never reached: the gap doesn't return.
            if gap {
                break;
            }
        }
    }
    if no_depths {
        // Its x87 instructions were lowered from an unknown depth: one reason is enough.
        let first = refused.remove(0);
        refused.retain(|r| r.why != x87::DEPTH);
        refused.insert(0, first);
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    // A lowering that made ill-typed IR: a bug here, reported as a refusal that says so.
    verify(&f).map_err(|note| {
        vec![Refusal {
            why: "verify",
            at: entry,
            mnemonic: Mnemonic::INVALID,
            note,
        }]
    })?;
    Ok(f)
}
