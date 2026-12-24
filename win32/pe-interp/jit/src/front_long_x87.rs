//! The x87 instructions of the 64-bit pipeline's front end (front_long.rs; ticket 2853): plain
//! f64 arithmetic, as in the 32-bit pipeline. 64-bit Windows code passes and returns nothing
//! on the x87 stack, so a function's stack is its own: how many values are on it is known at
//! every instruction (`depths`), each stack position is a local (`Op::St`), and a function
//! for which that isn't so is refused by name.

use super::*;

/// Why a function is refused whose instruction takes a value that isn't there, or adds a ninth.
pub(super) const DEPTH: &str = "x87 stack over- or underflow";

/// The depth after `i`, from the depth before it: None when it would leave 0 to 8.
fn after(i: &Instruction, depth: u8) -> Option<u8> {
    match i.mnemonic() {
        Mnemonic::Fninit => Some(0),
        // The MMX registers are kept apart from the stack.
        Mnemonic::Emms => Some(depth),
        // (iced counts TOP, which goes down for a push.)
        _ => {
            let d = depth as i32 - i.fpu_stack_increment_info().increment();
            (0..=8).contains(&d).then_some(d as u8)
        }
    }
}

/// The stack's depth at the start of every block, for a function with x87 instructions (else
/// none). It is empty at entry, and must be wherever the function calls or leaves.
pub(super) fn depths(
    entry: u32,
    code: &[(u32, &[Instruction])],
) -> Result<HashMap<u32, u8>, Refusal> {
    let mut at: HashMap<u32, u8> = HashMap::new();
    let moves = |i: &Instruction| after(i, 4) != Some(4);
    if !code.iter().any(|(_, is)| is.iter().any(moves)) {
        return Ok(at);
    }
    let blocks: HashMap<u32, &[Instruction]> = code.iter().copied().collect();
    let refuse = |why, i: &Instruction| Refusal {
        why,
        at: i.ip32(),
        mnemonic: i.mnemonic(),
        note: String::new(),
    };
    // Where a block goes, but for its indirect jumps.
    let next = |is: &[Instruction]| -> Vec<u32> {
        let Some(i) = is.last() else { return vec![] };
        let target = i.near_branch_target() as u32;
        match i.flow_control() {
            FlowControl::Next | FlowControl::Call | FlowControl::IndirectCall => {
                vec![i.next_ip32()]
            }
            FlowControl::UnconditionalBranch => vec![target],
            FlowControl::ConditionalBranch => vec![target, i.next_ip32()],
            _ => vec![],
        }
    };
    // From the entry, then from blocks nothing goes to directly (a jump table's), then from
    // what is left.
    let direct: HashSet<u32> = code.iter().flat_map(|(_, is)| next(is)).collect();
    let mut starts = vec![entry];
    starts.extend(code.iter().map(|b| b.0).filter(|b| !direct.contains(b)));
    starts.extend(code.iter().map(|b| b.0));
    for start in starts {
        if at.contains_key(&start) || !blocks.contains_key(&start) {
            continue;
        }
        at.insert(start, 0);
        let mut work = vec![start];
        while let Some(pc) = work.pop() {
            let is = blocks[&pc];
            let mut d = at[&pc];
            for i in is {
                let leaves = matches!(
                    i.flow_control(),
                    FlowControl::Call
                        | FlowControl::IndirectCall
                        | FlowControl::Return
                        | FlowControl::IndirectBranch
                );
                if leaves && d != 0 {
                    return Err(refuse("values on the x87 stack where it leaves", i));
                }
                d = after(i, d).ok_or_else(|| refuse(DEPTH, i))?;
            }
            for to in next(is) {
                let Some(first) = blocks.get(&to).and_then(|is| is.first()) else {
                    if d != 0 {
                        let i = is.last().expect("a block with a successor");
                        return Err(refuse("values on the x87 stack where it leaves", i));
                    }
                    continue;
                };
                match at.insert(to, d) {
                    None => work.push(to),
                    Some(before) if before == d => {}
                    Some(_) => return Err(refuse("x87 stack depths differ", first)),
                }
            }
        }
    }
    Ok(at)
}

/// The condition codes C0, C1, C2 and C3 in the status word.
const C0: u128 = 0x100;
const C1: u128 = 0x200;
const C2: u128 = 0x400;
const C3: u128 = 0x4000;

impl B {
    /// The slot of st(n).
    fn slot(&self, n: u8) -> R<u8> {
        (self.depth.checked_sub(n + 1)).ok_or(DEPTH)
    }
    fn st(&mut self, n: u8) -> R<V> {
        let s = self.slot(n)?;
        Ok(self.op(Op::St(s)))
    }
    fn set_st(&mut self, n: u8, v: V) -> R<()> {
        let s = self.slot(n)?;
        self.op(Op::SetSt(s, v));
        Ok(())
    }
    fn f64(&mut self, v: f64) -> V {
        let v = self.c(Ty::I64, v.to_bits() as u128);
        self.cast(Cast::Bits, Ty::F64, v)
    }

    /// The operand `n` as an f64: a stack register, or a float or integer in memory.
    fn x87_src(&mut self, i: &Instruction, n: u32) -> R<V> {
        if i.op_kind(n) == OpKind::Register {
            return self.st(i.op_register(n).number() as u8);
        }
        use iced_x86::MemorySize as M;
        let a = self.ea(i)?;
        let t = match i.memory_size() {
            M::Int16 => Ty::I16,
            M::Int32 | M::Float32 => Ty::I32,
            M::Int64 | M::Float64 => Ty::I64,
            // The significand, then the sign and exponent.
            M::Float80 => {
                let low = self.op(Op::Load(Ty::I64, a));
                let c = self.c(Ty::I64, 8);
                let b = self.bin(Bin::Add, a, c);
                let high = self.op(Op::Load(Ty::I16, b));
                let high = self.zx(Ty::I32, high);
                return Ok(self.call("tcir_long_fld80", false, vec![low, high], Some(Ty::F64)));
            }
            _ => return Err("operand size"),
        };
        let v = self.op(Op::Load(t, a));
        Ok(match i.memory_size() {
            M::Float32 => {
                let v = self.cast(Cast::Bits, Ty::F32, v);
                self.cast(Cast::FpExt, Ty::F64, v)
            }
            M::Float64 => self.cast(Cast::Bits, Ty::F64, v),
            _ => {
                let v = if t == Ty::I16 { self.sx(Ty::I32, v) } else { v };
                self.cast(Cast::SiToFp, Ty::F64, v)
            }
        })
    }

    /// fst, fstp: st(0) to memory in the operand's format, or to a stack register.
    fn x87_store(&mut self, i: &Instruction) -> R<()> {
        use iced_x86::MemorySize as M;
        let v = self.st(0)?;
        if i.op_kind(0) == OpKind::Register {
            return self.set_st(i.op_register(0).number() as u8, v);
        }
        let a = self.ea(i)?;
        let v = match i.memory_size() {
            M::Float32 => {
                let v = self.cast(Cast::FpTrunc, Ty::F32, v);
                self.cast(Cast::Bits, Ty::I32, v)
            }
            M::Float64 => self.cast(Cast::Bits, Ty::I64, v),
            M::Float80 => {
                let high = self.call("tcir_long_fst80_high", false, vec![v], Some(Ty::I32));
                let high = self.zx(Ty::I16, high);
                let c = self.c(Ty::I64, 8);
                let b = self.bin(Bin::Add, a, c);
                self.op(Op::Store(b, high));
                self.call("tcir_long_fst80_low", false, vec![v], Some(Ty::I64))
            }
            _ => return Err("operand size"),
        };
        self.op(Op::Store(a, v));
        Ok(())
    }

    /// The x87 instructions; false for any other.
    pub(super) fn x87(&mut self, i: &Instruction) -> R<bool> {
        use Mnemonic::*;
        let m = i.mnemonic();
        let next = after(i, self.depth).ok_or(DEPTH);
        // A push: st(0) is the new value once the depth is the next one.
        let load = match m {
            Fld | Fild => Some(self.x87_src(i, 0)?),
            Fld1 => Some(self.f64(1.0)),
            Fldz => Some(self.f64(0.0)),
            Fldpi => Some(self.f64(std::f64::consts::PI)),
            Fldl2e => Some(self.f64(std::f64::consts::LOG2_E)),
            Fldl2t => Some(self.f64(std::f64::consts::LOG2_10)),
            Fldlg2 => Some(self.f64(std::f64::consts::LOG10_2)),
            Fldln2 => Some(self.f64(std::f64::consts::LN_2)),
            _ => None,
        };
        if let Some(v) = load {
            self.depth = next?;
            self.set_st(0, v)?;
            return Ok(true);
        }
        match m {
            Fst | Fstp => self.x87_store(i)?,
            // Rounded as the control word says (fisttp: truncated); the lowest integer when
            // it doesn't fit.
            Fist | Fistp | Fisttp => {
                let v = self.st(0)?;
                let v = if m == Fisttp {
                    v
                } else {
                    self.op(Op::RoundCw(v))
                };
                let t = int(size(i, 0)?)?;
                let v = if t == Ty::I16 {
                    let v = self.op(Op::ToInt(false, Ty::I32, v));
                    let low = self.zx(t, v);
                    let back = self.sx(Ty::I32, low);
                    let fits = self.cmp(Cc::Eq, back, v);
                    let min = self.c(t, 0x8000);
                    self.sel(fits, low, min)
                } else {
                    self.op(Op::ToInt(false, t, v))
                };
                self.wr(i, 0, v)?;
            }
            Fadd | Faddp | Fsub | Fsubp | Fsubr | Fsubrp | Fmul | Fmulp | Fdiv | Fdivp | Fdivr
            | Fdivrp => {
                // (destination, source), the destination st(0) for a memory operand.
                let (to, src) = if i.op_count() == 1 {
                    (0, self.x87_src(i, 0)?)
                } else {
                    (i.op_register(0).number() as u8, self.x87_src(i, 1)?)
                };
                let dst = self.st(to)?;
                let (o, a, b) = match m {
                    Fadd | Faddp => (Bin::FAdd, dst, src),
                    Fmul | Fmulp => (Bin::FMul, dst, src),
                    Fsub | Fsubp => (Bin::FSub, dst, src),
                    Fsubr | Fsubrp => (Bin::FSub, src, dst),
                    Fdiv | Fdivp => (Bin::FDiv, dst, src),
                    _ => (Bin::FDiv, src, dst),
                };
                let v = self.bin(o, a, b);
                self.set_st(to, v)?;
            }
            Fcom | Fcomp | Fcompp | Fucom | Fucomp | Fucompp => {
                let a = self.st(0)?;
                let b = match i.op_count() {
                    0 => self.st(1)?,
                    n => self.x87_src(i, n - 1)?,
                };
                // C3, C2 and C0 for unordered, C0 for less, C3 for equal (SDM table 8-6).
                let (less, equal) = (self.cmp(Cc::FOlt, a, b), self.cmp(Cc::FOeq, a, b));
                let none = self.cmp(Cc::FUno, a, b);
                let mut v = self.c(Ty::I16, 0);
                for (on, code) in [(less, C0), (equal, C3), (none, C3 | C2 | C0)] {
                    let code = self.c(Ty::I16, code);
                    v = self.sel(on, code, v);
                }
                self.op(Op::SetFcc(v));
            }
            // The class: a NaN C0, a number C2, an infinity both, zero C3; and the sign in
            // C1 (SDM FXAM).
            Fxam => {
                let v = self.st(0)?;
                let v = self.cast(Cast::Bits, Ty::I64, v);
                let (one, inf) = (self.c(Ty::I64, 1), self.c(Ty::I64, 0x7ff0 << 48));
                let negative = self.msb(v);
                let v2 = self.bin(Bin::Shl, v, one);
                let abs = self.bin(Bin::Lshr, v2, one);
                let zero = self.is0(abs);
                let (finite, infinite) = (self.cmp(Cc::Ult, abs, inf), self.cmp(Cc::Eq, abs, inf));
                let mut v = self.c(Ty::I16, C0);
                for (on, code) in [(infinite, C2 | C0), (finite, C2), (zero, C3)] {
                    let code = self.c(Ty::I16, code);
                    v = self.sel(on, code, v);
                }
                let (sign, no) = (self.c(Ty::I16, C1), self.c(Ty::I16, 0));
                let sign = self.sel(negative, sign, no);
                let v = self.bin(Bin::Or, v, sign);
                self.op(Op::SetFcc(v));
            }
            Fxch => {
                let n = i.op_register(1).number() as u8;
                let (a, b) = (self.st(0)?, self.st(n)?);
                self.set_st(0, b)?;
                self.set_st(n, a)?;
            }
            Fchs => {
                let v = self.st(0)?;
                let v = self.cast(Cast::Bits, Ty::I64, v);
                let sign = self.c(Ty::I64, 1 << 63);
                let v = self.bin(Bin::Xor, v, sign);
                let v = self.cast(Cast::Bits, Ty::F64, v);
                self.set_st(0, v)?;
            }
            Fabs | Fsqrt | Fsin | Fcos => {
                let v = self.st(0)?;
                let v = self.op(Op::Fun(
                    match m {
                        Fabs => Fun::Fabs,
                        Fsqrt => Fun::Sqrt,
                        Fsin => Fun::Sin,
                        _ => Fun::Cos,
                    },
                    v,
                ));
                self.set_st(0, v)?;
                if matches!(m, Fsin | Fcos) {
                    // C2 clear: the operand was in range.
                    let z = self.c(Ty::I16, 0);
                    self.op(Op::SetFcc(z));
                }
            }
            Frndint => {
                let v = self.st(0)?;
                let v = self.op(Op::RoundCw(v));
                self.set_st(0, v)?;
            }
            F2xm1 => {
                let v = self.st(0)?;
                let v = self.call("tcir_f2xm1", false, vec![v], Some(Ty::F64));
                self.set_st(0, v)?;
            }
            Fscale => {
                let args = vec![self.st(0)?, self.st(1)?];
                let v = self.call("tcir_fscale", false, args, Some(Ty::F64));
                self.set_st(0, v)?;
            }
            // st(1) becomes the result, and st(0) goes.
            Fyl2x | Fyl2xp1 | Fpatan => {
                let (x, y) = (self.st(0)?, self.st(1)?);
                let (f, args) = match m {
                    Fyl2x => ("tcir_fyl2x", vec![x, y]),
                    Fyl2xp1 => ("tcir_fyl2xp1", vec![x, y]),
                    _ => ("atan2", vec![y, x]),
                };
                let v = self.call(f, false, args, Some(Ty::F64));
                self.set_st(1, v)?;
            }
            Fprem | Fprem1 => {
                let nearest = self.c(Ty::I32, (m == Fprem1) as u128);
                let args = vec![self.st(0)?, self.st(1)?, nearest];
                let cc = self.call("tcir_fprem_cc", false, args.clone(), Some(Ty::I32));
                let cc = self.zx(Ty::I16, cc);
                let v = self.call("tcir_fprem", false, args, Some(Ty::F64));
                self.set_st(0, v)?;
                self.op(Op::SetFcc(cc));
            }
            // The condition codes; the other bits read as zero.
            Fnstsw => {
                let v = self.op(Op::Fcc);
                self.wr(i, 0, v)?;
            }
            Fnstcw => {
                let v = self.op(Op::Fcw);
                self.wr(i, 0, v)?;
            }
            Fldcw => {
                let v = self.rd(i, 0)?;
                self.op(Op::SetFcw(v));
            }
            Fninit => {
                let (cw, z) = (self.c(Ty::I16, 0x37f), self.c(Ty::I16, 0));
                self.op(Op::SetFcw(cw));
                self.op(Op::SetFcc(z));
            }
            // No x87 exception is ever pending.
            Wait => {}
            _ => return Ok(false),
        }
        self.depth = next?;
        Ok(true)
    }
}
