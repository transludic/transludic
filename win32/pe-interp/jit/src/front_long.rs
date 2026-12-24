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
use std::collections::{HashMap, HashSet};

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
}

/// Every mnemonic the front end lowers. One not listed refuses its function ("no test").
#[rustfmt::skip]
pub const LOWERED: &[Mnemonic] = {
    use Mnemonic::*;
    &[
        // Integer.
        Adc, Add, And, Bt, Btc, Btr, Bts, Call, Cbw, Cdq, Cdqe, Clc, Cld, Cmc, Cmova, Cmovae,
        Cmovb, Cmovbe, Cmove, Cmovg, Cmovge, Cmovl, Cmovle, Cmovne, Cmovno, Cmovnp, Cmovns,
        Cmovo, Cmovp, Cmovs, Cmp, Cmpsb, Cmpsd, Cmpsq, Cmpsw, Cpuid, Cqo, Cwd, Cwde, Dec, Div,
        Idiv, Imul, Inc, Ja, Jae, Jb, Jbe, Je, Jg, Jge, Jl, Jle, Jmp, Jne, Jno, Jnp, Jns, Jo,
        Jp, Jrcxz, Js, Lea, Leave, Lodsb, Lodsd, Lodsq, Lodsw, Mov, Movsb, Movsd, Movsq,
        Movsw, Movsx, Movsxd, Movzx, Mul, Neg, Nop, Not, Or, Pop, Push, Ret, Rol, Ror, Sar,
        Sbb, Scasb, Scasd, Scasq, Scasw, Seta, Setae, Setb, Setbe, Sete, Setg, Setge, Setl,
        Setle, Setne, Setno, Setnp, Setns, Seto, Setp, Sets, Shl, Shr, Std, Stc, Stosb, Stosd,
        Stosq, Stosw, Sub, Test, Xchg, Xor,
        // SSE, SSE2, SSE3 on the XMM registers.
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
    ]
};

/// The instructions Rust mode has no translation for either (its translation gap, which in
/// 64-bit code is a panic naming the place): the compiled code leaves there with EXIT_GAP.
pub fn is_gap(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(m, Int3 | Ud2 | Hlt | Int | Int1 | Retf)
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

fn xn(r: Register) -> R<u8> {
    if r.is_xmm() && r.number() < 16 {
        Ok(r.number() as u8)
    } else if r.is_mm() {
        Err("mmx register")
    } else {
        Err("not an xmm register")
    }
}

fn is_x(i: &Instruction, n: u32) -> bool {
    i.op_kind(n) == OpKind::Register && i.op_register(n).is_xmm()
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

/// The block being built.
#[derive(Default)]
struct B {
    ops: Vec<Op>,
    tys: Vec<Option<Ty>>,
}

enum Step {
    Next,
    End(Term),
    /// A builtin call, which the code goes on after.
    Builtin(Callee),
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
    fn c(&mut self, t: Ty, v: u128) -> V {
        let v = if t.bits() == 128 {
            v
        } else {
            v & ((1u128 << t.bits()) - 1)
        };
        self.op(Op::Const(t, v))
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
            Mnemonic::Shl => {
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

    // ---- SSE.

    /// An XMM register or memory operand as 128 bits (memory of the operand's own size,
    /// zero-extended).
    fn xrd(&mut self, i: &Instruction, n: u32) -> R<V> {
        match i.op_kind(n) {
            OpKind::Register => {
                let k = xn(i.op_register(n))?;
                Ok(self.op(Op::Xmm(k)))
            }
            OpKind::Memory => {
                let t = match i.memory_size().size() {
                    s @ (2 | 4 | 8 | 16) => Ty::int(s as u32),
                    _ => return Err("operand size"),
                };
                let a = self.ea(i)?;
                let v = self.op(Op::Load(t, a));
                Ok(self.zx(Ty::I128, v))
            }
            _ => Err("operand kind"),
        }
    }

    fn xset(&mut self, r: Register, v: V) -> R<()> {
        let k = xn(r)?;
        self.op(Op::SetXmm(k, v));
        Ok(())
    }

    /// `x` with its low lane (v's width) replaced by `v`.
    fn with_lo(&mut self, x: V, v: V) -> V {
        let bits = self.ty(v).bits();
        let keep = self.c(Ty::I128, !((1u128 << bits) - 1));
        let kept = self.bin(Bin::And, x, keep);
        let w = self.zx(Ty::I128, v);
        self.bin(Bin::Or, kept, w)
    }

    /// A scalar float operand: an XMM register's low lane, or memory.
    fn frd(&mut self, i: &Instruction, n: u32, double: bool) -> R<V> {
        let (it, ft) = if double {
            (Ty::I64, Ty::F64)
        } else {
            (Ty::I32, Ty::F32)
        };
        let bits = match i.op_kind(n) {
            OpKind::Register => {
                let k = xn(i.op_register(n))?;
                let x = self.op(Op::Xmm(k));
                self.zx(it, x)
            }
            OpKind::Memory => {
                let a = self.ea(i)?;
                self.op(Op::Load(it, a))
            }
            _ => return Err("operand kind"),
        };
        Ok(self.cast(Cast::Bits, ft, bits))
    }

    /// Set the low lane of the XMM register operand 0 to a float (or an integer of a lane's
    /// width); the rest stays.
    fn fset(&mut self, i: &Instruction, v: V) -> R<()> {
        let k = xn(i.op_register(0))?;
        let bits = match self.ty(v) {
            Ty::F32 => self.cast(Cast::Bits, Ty::I32, v),
            Ty::F64 => self.cast(Cast::Bits, Ty::I64, v),
            _ => v,
        };
        let x = self.op(Op::Xmm(k));
        let nx = self.with_lo(x, bits);
        self.op(Op::SetXmm(k, nx));
        Ok(())
    }

    /// A runtime function `tcir_long_<name>` on values.
    fn call(&mut self, name: &str, args: Vec<V>, ret: Option<Ty>) -> V {
        self.op(Op::Call {
            sym: format!("tcir_long_{name}"),
            st: false,
            sync: false,
            args,
            ret,
        })
    }

    /// The SSE instructions; false for any other.
    fn sse(&mut self, i: &Instruction) -> R<bool> {
        use Mnemonic::*;
        let m = i.mnemonic();
        let name = format!("{m:?}").to_lowercase();
        let double = matches!(
            m,
            Movsd
                | Addsd
                | Subsd
                | Mulsd
                | Divsd
                | Minsd
                | Maxsd
                | Sqrtsd
                | Cvtsi2sd
                | Cvttsd2si
                | Cvtsd2si
                | Ucomisd
                | Comisd
                | Cmpsd
        );
        let it = if double { Ty::I64 } else { Ty::I32 };
        match m {
            // Scalar moves: register to register merges the low lane, a load clears the rest.
            Movss | Movsd => {
                if !is_x(i, 0) && !is_x(i, 1) {
                    return Ok(false);
                }
                if !is_x(i, 0) {
                    let x = self.xrd(i, 1)?;
                    let v = self.zx(it, x);
                    self.wr(i, 0, v)?;
                } else if is_x(i, 1) {
                    let s = self.xrd(i, 1)?;
                    let v = self.zx(it, s);
                    self.fset(i, v)?;
                } else {
                    let v = self.xrd(i, 1)?;
                    self.xset(i.op_register(0), v)?;
                }
            }
            // 128-bit moves; the non-temporal stores are plain ones.
            Movaps | Movups | Movapd | Movupd | Movdqa | Movdqu | Movntps | Movntpd | Movntdq => {
                if is_x(i, 0) {
                    let v = self.xrd(i, 1)?;
                    self.xset(i.op_register(0), v)?;
                } else {
                    let v = self.xrd(i, 1)?;
                    self.wr(i, 0, v)?;
                }
            }
            // movd, movq between XMM and general registers or memory: zero-extended into XMM.
            Movd | Movq => {
                if is_x(i, 0) {
                    let v = if is_x(i, 1) {
                        let x = self.xrd(i, 1)?;
                        self.zx(Ty::I64, x)
                    } else {
                        self.rd(i, 1)?
                    };
                    let v = self.zx(Ty::I128, v);
                    self.xset(i.op_register(0), v)?;
                } else {
                    if i.op_kind(1) != OpKind::Register {
                        return Err("operand kind");
                    }
                    let k = xn(i.op_register(1))?;
                    let t = int(size(i, 0)?)?;
                    let x = self.op(Op::Xmm(k));
                    let v = self.zx(t, x);
                    self.wr(i, 0, v)?;
                }
            }
            Addss | Addsd | Subss | Subsd | Mulss | Mulsd | Divss | Divsd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let o = match m {
                    Addss | Addsd => Bin::FAdd,
                    Subss | Subsd => Bin::FSub,
                    Mulss | Mulsd => Bin::FMul,
                    _ => Bin::FDiv,
                };
                let r = self.bin(o, a, b);
                let v = self.op(Op::FixNan(a, b, r));
                self.fset(i, v)?;
            }
            // min, max: the second operand when unordered or both zero (SDM MINSS).
            Minss | Minsd | Maxss | Maxsd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let cc = if matches!(m, Minss | Minsd) {
                    Cc::FOlt
                } else {
                    Cc::FOgt
                };
                let c = self.cmp(cc, a, b);
                let v = self.sel(c, a, b);
                self.fset(i, v)?;
            }
            Sqrtss | Sqrtsd => {
                let b = self.frd(i, 1, double)?;
                let r = self.op(Op::Sqrt(b));
                let v = self.op(Op::FixNan(b, b, r));
                self.fset(i, v)?;
            }
            Rcpss | Rsqrtss => {
                let x = self.xrd(i, 1)?;
                let x = self.zx(Ty::I32, x);
                let v = self.call(&name, vec![x], Some(Ty::I32));
                self.fset(i, v)?;
            }
            Xorps | Xorpd | Pxor | Andps | Andpd | Pand | Orps | Orpd | Por | Andnps | Andnpd
            | Pandn => {
                let (a, b) = (self.xrd(i, 0)?, self.xrd(i, 1)?);
                let v = match m {
                    Xorps | Xorpd | Pxor => self.bin(Bin::Xor, a, b),
                    Andps | Andpd | Pand => self.bin(Bin::And, a, b),
                    Orps | Orpd | Por => self.bin(Bin::Or, a, b),
                    _ => {
                        let na = self.not(a);
                        self.bin(Bin::And, na, b)
                    }
                };
                self.xset(i.op_register(0), v)?;
            }
            Cvtsi2ss | Cvtsi2sd => {
                let v = self.rd(i, 1)?;
                if !matches!(self.ty(v), Ty::I32 | Ty::I64) {
                    return Err("operand size");
                }
                let ft = if double { Ty::F64 } else { Ty::F32 };
                let f = self.cast(Cast::SiToFp, ft, v);
                self.fset(i, f)?;
            }
            // To an integer: the runtime's conversion (truncating, or to nearest even), which
            // gives the indefinite integer for a NaN or out of range.
            Cvttss2si | Cvttsd2si | Cvtss2si | Cvtsd2si => {
                let round = matches!(m, Cvtss2si | Cvtsd2si);
                let mut v = self.frd(i, 1, double)?;
                if !double {
                    v = self.cast(Cast::FpExt, Ty::F64, v);
                }
                let r = self.c(Ty::I32, round as u128);
                let t = int(size(i, 0)?)?;
                let f = if t == Ty::I64 { "cvt_i64" } else { "cvt_i32" };
                let v = self.call(f, vec![v, r], Some(t));
                self.wr(i, 0, v)?;
            }
            Cvtss2sd => {
                let v = self.frd(i, 1, false)?;
                let v = self.cast(Cast::FpExt, Ty::F64, v);
                self.fset(i, v)?;
            }
            Cvtsd2ss => {
                let v = self.frd(i, 1, true)?;
                let v = self.cast(Cast::FpTrunc, Ty::F32, v);
                self.fset(i, v)?;
            }
            // ZF, PF, CF: all set when unordered, else ZF for equal, CF for less; OF and SF
            // clear (SDM UCOMISS).
            Ucomiss | Ucomisd | Comiss | Comisd => {
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                let z = self.cmp(Cc::FUeq, a, b);
                let p = self.cmp(Cc::FUno, a, b);
                let c = self.cmp(Cc::FUlt, a, b);
                self.setf(Flag::ZF, z);
                self.setf(Flag::PF, p);
                self.setf(Flag::CF, c);
                let no = self.c(Ty::I1, 0);
                self.setf(Flag::OF, no);
                self.setf(Flag::SF, no);
            }
            // cmpss, cmpsd with a predicate: an all-ones or zero mask in the low lane.
            Cmpss | Cmpsd => {
                if !is_x(i, 0) {
                    return Ok(false);
                }
                let (a, b) = (self.frd(i, 0, double)?, self.frd(i, 1, double)?);
                // Only the predicate's low three bits count without VEX.
                let cc = match i.immediate8() & 7 {
                    0 => Cc::FOeq,
                    1 => Cc::FOlt,
                    2 => Cc::FOle,
                    3 => Cc::FUno,
                    4 => Cc::FUne,
                    5 => Cc::FUge,
                    6 => Cc::FUgt,
                    _ => Cc::FOrd,
                };
                let c = self.cmp(cc, a, b);
                let (ones, zero) = (self.c(it, u128::MAX), self.c(it, 0));
                let v = self.sel(c, ones, zero);
                self.fset(i, v)?;
            }
            // Packed operations of (destination, source): the runtime's.
            Addps | Addpd | Subps | Subpd | Mulps | Mulpd | Divps | Divpd | Minps | Minpd
            | Maxps | Maxpd | Haddps | Haddpd | Hsubps | Hsubpd | Addsubps | Addsubpd | Paddsb
            | Paddsw | Paddusb | Pmullw | Pmulhw | Packuswb | Psubusb | Psubw | Paddb | Paddw
            | Paddd | Paddusw | Psubb | Psubd | Psubsb | Psubsw | Psubusw | Pmaddwd | Packsswb
            | Packssdw | Punpckhbw | Punpckhwd | Punpckhdq | Pcmpeqb | Pcmpeqw | Pcmpeqd
            | Pcmpgtb | Pcmpgtw | Pcmpgtd | Paddq | Psubq | Pmuludq | Pmulhuw | Pminub | Pmaxub
            | Pminsw | Pmaxsw | Pavgb | Pavgw | Psadbw | Punpcklqdq | Punpckhqdq | Punpcklbw
            | Punpcklwd | Punpckldq | Unpcklps | Unpckhps | Unpcklpd | Unpckhpd => {
                // The float unpacks are the integer ones on dword and qword lanes.
                let f = match m {
                    Unpcklps => "punpckldq",
                    Unpckhps => "punpckhdq",
                    Unpcklpd => "punpcklqdq",
                    Unpckhpd => "punpckhqdq",
                    _ => &name,
                };
                if i.op_kind(1) == OpKind::Memory && i.memory_size().size() != 16 {
                    return Err("operand size");
                }
                let (a, b) = (self.xrd(i, 0)?, self.xrd(i, 1)?);
                let v = self.call(f, vec![a, b], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            // Of the source alone.
            Sqrtps | Sqrtpd | Rcpps | Rsqrtps | Cvtps2pd | Cvtpd2ps | Cvtdq2ps | Cvttps2dq
            | Cvtps2dq | Cvtdq2pd | Cvttpd2dq | Cvtpd2dq | Movsldup | Movshdup => {
                let b = self.xrd(i, 1)?;
                let v = self.call(&name, vec![b], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            Pshufd | Pshuflw | Pshufhw => {
                let b = self.xrd(i, 1)?;
                let imm = self.c(Ty::I32, i.immediate8() as u128);
                let v = self.call(&name, vec![b, imm], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            Psrldq | Pslldq => {
                let a = self.xrd(i, 0)?;
                let imm = self.c(Ty::I32, i.immediate8() as u128);
                let v = self.call(&name, vec![a, imm], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            Shufps | Shufpd | Cmpps | Cmppd => {
                let (a, b) = (self.xrd(i, 0)?, self.xrd(i, 1)?);
                // A compare's predicate is the low three bits (without VEX).
                let mask = if matches!(m, Cmpps | Cmppd) { 7 } else { 0xff };
                let imm = self.c(Ty::I32, (i.immediate8() & mask) as u128);
                let v = self.call(&name, vec![a, b, imm], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            // Shifts by an immediate, or by the low 64 bits of an XMM register or memory.
            Psllw | Pslld | Psllq | Psrlw | Psrld | Psrlq | Psraw | Psrad => {
                let a = self.xrd(i, 0)?;
                let n = if i.op_kind(1) == OpKind::Immediate8 {
                    self.c(Ty::I64, i.immediate8() as u128)
                } else {
                    let x = self.xrd(i, 1)?;
                    self.zx(Ty::I64, x)
                };
                let v = self.call(&name, vec![a, n], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            Pinsrw => {
                let a = self.xrd(i, 0)?;
                let v = self.rd(i, 1)?;
                let v = self.zx(Ty::I32, v);
                let imm = self.c(Ty::I32, i.immediate8() as u128);
                let v = self.call(&name, vec![a, v, imm], Some(Ty::I128));
                self.xset(i.op_register(0), v)?;
            }
            Pextrw | Movmskps | Movmskpd | Pmovmskb => {
                if i.op_kind(0) != OpKind::Register || i.op_kind(1) != OpKind::Register {
                    return Err("operand kind");
                }
                let k = xn(i.op_register(1))?;
                let b = self.op(Op::Xmm(k));
                let mut args = vec![b];
                if m == Pextrw {
                    args.push(self.c(Ty::I32, i.immediate8() as u128));
                }
                let v = self.call(&name, args, Some(Ty::I32));
                let v = self.zx(int(size(i, 0)?)?, v);
                self.wr(i, 0, v)?;
            }
            // Moves of one 64-bit half: to memory a store; between registers and from memory
            // they replace the destination's low or high half.
            Movhps | Movhpd | Movlps | Movlpd | Movhlps | Movlhps | Movddup => {
                let high = matches!(m, Movhps | Movhpd);
                let c64 = self.c(Ty::I128, 64);
                if !is_x(i, 0) {
                    let mut x = self.xrd(i, 1)?;
                    if high {
                        x = self.bin(Bin::Lshr, x, c64);
                    }
                    let v = self.zx(Ty::I64, x);
                    self.wr(i, 0, v)?;
                    return Ok(true);
                }
                let (d, s) = (self.xrd(i, 0)?, self.xrd(i, 1)?);
                let lo = self.c(Ty::I128, u64::MAX as u128);
                let hi = self.c(Ty::I128, (u64::MAX as u128) << 64);
                let s_lo = self.bin(Bin::And, s, lo);
                let v = match m {
                    Movhps | Movhpd | Movlhps => {
                        let d = self.bin(Bin::And, d, lo);
                        let s = self.bin(Bin::Shl, s_lo, c64);
                        self.bin(Bin::Or, d, s)
                    }
                    Movlps | Movlpd => {
                        let d = self.bin(Bin::And, d, hi);
                        self.bin(Bin::Or, d, s_lo)
                    }
                    Movhlps => {
                        let d = self.bin(Bin::And, d, hi);
                        let s = self.bin(Bin::Lshr, s, c64);
                        self.bin(Bin::Or, d, s)
                    }
                    _ => {
                        let up = self.bin(Bin::Shl, s_lo, c64);
                        self.bin(Bin::Or, up, s_lo)
                    }
                };
                self.xset(i.op_register(0), v)?;
            }
            // MXCSR: round to nearest with every exception masked is all that is modelled
            // (Rust mode's too); the runtime reports another value loaded.
            Stmxcsr => {
                let v = self.c(Ty::I32, 0x1f80);
                self.wr(i, 0, v)?;
            }
            Ldmxcsr => {
                let v = self.rd(i, 0)?;
                self.call("ldmxcsr", vec![v], None);
            }
            // No MMX register is lowered, so there is no x87 tag word to clear.
            Emms => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// One instruction that goes on to the next.
    fn instr(&mut self, i: &Instruction) -> R<()> {
        use Mnemonic::*;
        if self.sse(i)? {
            return Ok(());
        }
        let m = i.mnemonic();
        match m {
            Nop => {}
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
                let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                let c = (m == Adc).then(|| self.flag(Flag::CF));
                let r = self.add(a, b, c, true);
                self.wr(i, 0, r)?;
            }
            Sub | Sbb | Cmp => {
                let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                let c = (m == Sbb).then(|| self.flag(Flag::CF));
                let r = self.sub(a, b, c, true);
                if m != Cmp {
                    self.wr(i, 0, r)?;
                }
            }
            And | Or | Xor | Test => {
                let (a, b) = (self.rd(i, 0)?, self.rd(i, 1)?);
                let o = match m {
                    Or => Bin::Or,
                    Xor => Bin::Xor,
                    _ => Bin::And,
                };
                let r = self.bin(o, a, b);
                self.logic(r);
                if m != Test {
                    self.wr(i, 0, r)?;
                }
            }
            Inc | Dec => {
                let a = self.rd(i, 0)?;
                let one = self.c(self.ty(a), 1);
                let r = if m == Inc {
                    self.add(a, one, None, false)
                } else {
                    self.sub(a, one, None, false)
                };
                self.wr(i, 0, r)?;
            }
            Neg => {
                let a = self.rd(i, 0)?;
                let z = self.c(self.ty(a), 0);
                let r = self.sub(z, a, None, true);
                self.wr(i, 0, r)?;
            }
            Not => {
                let a = self.rd(i, 0)?;
                let r = self.not(a);
                self.wr(i, 0, r)?;
            }
            Shl | Shr | Sar => self.shift(i)?,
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
            // With memory it is an atomic exchange (Rust mode's too): not lowered yet.
            Xchg => {
                if i.op_kind(0) != OpKind::Register || i.op_kind(1) != OpKind::Register {
                    return Err("xchg with memory");
                }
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
        if !LOWERED.contains(&m) {
            // Every x87 mnemonic starts with F (wait is its own).
            let x87 = format!("{m:?}").starts_with('F') || m == Mnemonic::Wait;
            return Err(if x87 { "x87" } else { "no test" });
        }
        if i.has_lock_prefix() {
            return Err("lock prefix");
        }
        if (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Register && i.op_register(n).is_mm()) {
            return Err("mmx register");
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
    };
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
        let mut b = B::default();
        if let Some(&each) = env.spins.get(&pc) {
            b.op(Op::Spin(each));
        }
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
                        To::Block(Label { pc, part: part + 1 })
                    },
                },
                Step::Gap => {
                    f.gaps.push(i.ip32());
                    Term::Jump(To::Out(ir::EXIT_GAP, i.ip32()))
                }
            };
            let gap = f.gaps.last() == Some(&i.ip32());
            let done = std::mem::take(&mut b);
            f.blocks.push(Block {
                label: Label { pc, part },
                ops: done.ops,
                term,
            });
            part += 1;
            // What follows a gap in its block is never reached: the gap doesn't return.
            if gap {
                break;
            }
        }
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
