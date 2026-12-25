//! The IR of tc's 64-bit (long mode) pipeline (ticket 2853): front_long.rs lowers a function's
//! x86-64 instructions to it, llvm_long.rs writes it out as LLVM text. It is separate from
//! ir.rs, whose values are all 32 bits wide: here every value has a type, and the registers
//! and flags are slots a block reads and writes (the emitter keeps them in locals).
//!
//! A value is the index of the op that made it, within its block; no value crosses a block.

/// A value: the index of its op in the block.
pub type V = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Ty {
    I1,
    I8,
    I16,
    I32,
    I64,
    /// An XMM register's bits (lane 0 lowest), and the wide products and dividends.
    I128,
    F32,
    F64,
    /// A vector: a lane's type, and how many (`Ty::vec`). The operations on it are the
    /// scalar ones on each lane.
    V(&'static Ty, u8),
}

impl Ty {
    /// `n` lanes of `lane`; one lane is the scalar itself.
    pub fn vec(lane: Ty, n: u32) -> Ty {
        let t: &'static Ty = match lane {
            Ty::I1 => &Ty::I1,
            Ty::I8 => &Ty::I8,
            Ty::I16 => &Ty::I16,
            Ty::I32 => &Ty::I32,
            Ty::I64 => &Ty::I64,
            Ty::F32 => &Ty::F32,
            Ty::F64 => &Ty::F64,
            Ty::I128 | Ty::V(..) => panic!("ir_long: no vector of {lane:?}"),
        };
        if n == 1 { lane } else { Ty::V(t, n as u8) }
    }

    /// A lane's type (a scalar's own).
    pub fn lane(self) -> Ty {
        match self {
            Ty::V(t, _) => *t,
            t => t,
        }
    }

    pub fn lanes(self) -> u32 {
        match self {
            Ty::V(_, n) => n as u32,
            _ => 1,
        }
    }

    /// The same number of lanes of another type.
    pub fn with(self, lane: Ty) -> Ty {
        Ty::vec(lane, self.lanes())
    }

    pub fn bits(self) -> u32 {
        match self {
            Ty::I1 => 1,
            Ty::I8 => 8,
            Ty::I16 => 16,
            Ty::I32 | Ty::F32 => 32,
            Ty::I64 | Ty::F64 => 64,
            Ty::I128 => 128,
            Ty::V(t, n) => t.bits() * n as u32,
        }
    }

    /// The integer type of `bytes` bytes.
    pub fn int(bytes: u32) -> Ty {
        match bytes {
            1 => Ty::I8,
            2 => Ty::I16,
            4 => Ty::I32,
            8 => Ty::I64,
            16 => Ty::I128,
            _ => panic!("ir_long: no integer of {bytes} bytes"),
        }
    }

    pub fn is_float(self) -> bool {
        matches!(self.lane(), Ty::F32 | Ty::F64)
    }

    pub fn ll(self) -> String {
        match self {
            Ty::I1 => "i1".into(),
            Ty::I8 => "i8".into(),
            Ty::I16 => "i16".into(),
            Ty::I32 => "i32".into(),
            Ty::I64 => "i64".into(),
            Ty::I128 => "i128".into(),
            Ty::F32 => "float".into(),
            Ty::F64 => "double".into(),
            Ty::V(t, n) => format!("<{n} x {}>", t.ll()),
        }
    }

    /// Its name in an overloaded intrinsic's (`llvm.sqrt.v4f32`).
    pub fn suffix(self) -> String {
        match self {
            Ty::F32 => "f32".into(),
            Ty::F64 => "f64".into(),
            Ty::V(t, n) => format!("v{n}{}", t.suffix()),
            t => t.ll(),
        }
    }
}

/// The flags the pipeline keeps: the ones runtime::Flags has (Rust mode keeps no AF either;
/// nothing lowered reads it).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flag {
    CF,
    PF,
    ZF,
    SF,
    DF,
    OF,
}

impl Flag {
    pub const ALL: [Flag; 6] = [Flag::CF, Flag::PF, Flag::ZF, Flag::SF, Flag::DF, Flag::OF];

    /// Its bit in EFLAGS (and in runtime::Flags).
    pub fn bit(self) -> u32 {
        match self {
            Flag::CF => 0,
            Flag::PF => 2,
            Flag::ZF => 6,
            Flag::SF => 7,
            Flag::DF => 10,
            Flag::OF => 11,
        }
    }

    pub fn index(self) -> usize {
        Flag::ALL.iter().position(|f| *f == self).unwrap()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bin {
    Add,
    Sub,
    Mul,
    And,
    Or,
    Xor,
    /// The shifts: the count has the value's type and is below its width.
    Shl,
    Lshr,
    Ashr,
    /// The divisions: the divisor is not zero and the quotient fits (a `Guard` before them).
    Udiv,
    Urem,
    Sdiv,
    Srem,
    /// The x87's float operations: a result that is a NaN is any NaN (`Op::Sse` for SSE's).
    FAdd,
    FSub,
    FMul,
    FDiv,
    /// Saturating to the lane's signed or unsigned range.
    AddSatS,
    AddSatU,
    SubSatS,
    SubSatU,
}

impl Bin {
    fn is_float(self) -> bool {
        matches!(self, Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv)
    }
}

/// SSE's float operations, on a scalar (ss, sd) or on lanes (ps, pd).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SseOp {
    Add,
    Sub,
    Mul,
    Div,
    /// Of the second operand (the first is the same value).
    Sqrt,
}

/// LLVM intrinsics of one value that give its type.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fun {
    Bswap,
    /// The zero bits below the lowest one bit, or above the highest: the width for zero.
    Cttz,
    Ctlz,
    /// The x87's fsqrt, fabs, fsin, fcos.
    Sqrt,
    Fabs,
    Sin,
    Cos,
}

impl Fun {
    pub fn is_float(self) -> bool {
        !matches!(self, Fun::Bswap | Fun::Cttz | Fun::Ctlz)
    }
}

/// Integer and float comparisons (LLVM's icmp and fcmp predicates).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cc {
    Eq,
    Ne,
    Ult,
    Ule,
    Ugt,
    Uge,
    Slt,
    Sle,
    Sgt,
    Sge,
    /// Float: ordered and equal, less, less or equal; unordered; and their negations.
    FOeq,
    FOlt,
    FOle,
    FOgt,
    FUno,
    FUne,
    FUge,
    FUgt,
    FOrd,
    FUlt,
    FUeq,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cast {
    Trunc,
    Zext,
    Sext,
    /// The same bits as another type of the same width.
    Bits,
    /// Signed integer to float, rounding to nearest.
    SiToFp,
    /// The x87's conversions between float widths (`Op::SseCvt` for SSE's).
    FpExt,
    FpTrunc,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Op {
    /// An integer, or a vector with it in every lane.
    Const(Ty, u128),
    /// General register `n` (0 rax, 1 rcx, 2 rdx, 3 rbx, 4 rsp, 5 rbp, 6 rsi, 7 rdi, 8-15):
    /// its 64 bits.
    Reg(u8),
    SetReg(u8, V),
    /// A flag, as an i1.
    Flag(Flag),
    SetFlag(Flag, V),
    /// An XMM register's 128 bits.
    Xmm(u8),
    SetXmm(u8, V),
    /// An MMX register's 64 bits. (The runtime keeps them apart from the x87 stack.)
    Mm(u8),
    SetMm(u8, V),
    /// Slot `n` of the x87 stack, 0 at its bottom, as an f64: st(i) at stack depth d is slot
    /// d - 1 - i (front_long_x87.rs works the depths out). The slots are the function's own.
    St(u8),
    SetSt(u8, V),
    /// The x87 condition codes as fnstsw stores them (an i16), the function's own.
    Fcc,
    SetFcc(V),
    /// The x87 control word (an i16), in the state.
    Fcw,
    SetFcw(V),
    /// An f64 rounded to an integer by the control word's rounding control (frndint).
    RoundCw(V),
    /// The gs segment's base (the TEB's flat address).
    GsBase,
    /// Guest memory at an i64 address, of which only the low 32 bits count (as Rust mode's
    /// `as u32`).
    Load(Ty, V),
    Store(V, V),
    Bin(Bin, V, V),
    Cmp(Cc, V, V),
    Select(V, V, V),
    Cast(Cast, Ty, V),
    /// The parity flag of a byte: set when its count of one bits is even.
    Parity(V),
    Fun(Fun, V),
    /// The lanes the list picks out of the two vectors' lanes, the first's numbered first.
    Shuffle(V, V, Vec<u8>),
    /// A lane, and the vector with a lane replaced.
    Extract(V, u8),
    Insert(V, V, u8),
    /// The top bit of each lane, lane 0's lowest, as an i32 (movmskps, pmovmskb).
    Mask(V),
    /// An SSE float operation. A result that is a NaN is x86's: the first operand's NaN
    /// quieted, else the second's, else the default NaN, which is negative (Intel SDM vol. 1
    /// table 4-7), as in the 32-bit pipeline (llvm.rs F32_RESULT).
    Sse(SseOp, V, V),
    /// cvtss2sd, cvtsd2ss and their packed forms: to the other float width, a NaN quieted
    /// with its sign and the payload's upper bits.
    SseCvt(V),
    /// cvt(t)ss2si and the like: to an i32 or i64 (or lanes of them), to nearest even when
    /// set, else truncated; the lowest integer for a NaN or out of range.
    ToInt(bool, Ty, V),
    /// A divide error (#DE) at instruction `at` when the i1 is set: the state is written back
    /// and the runtime raises it (it doesn't return).
    Guard(V, u32),
    /// Rust mode's spin check at a loop head (tc func.rs spin_heads): the runtime's
    /// `spin_wait` every time round when set, else every 4096th time the function's loops
    /// with one come round. It reads and writes no guest state.
    Spin(bool),
    /// A loop barrier at the head of a loop another thread may wait on or watch, before any
    /// spin check (ir.rs `Op::Barrier`; `runtime::loop_barrier()`): a compiler barrier, then a
    /// safepoint while a thread is asked to stop. It reads and writes no guest state.
    Barrier,
    /// tc coverage (`TC_COVERAGE=1` / `TC_COVERAGE=counts`): marks guest block `idx` in the
    /// module's coverage array (set 1 when `tick == 0`; saturating increment + `tcir_cov_tick`
    /// when `tick > 0`). Reads and writes no guest state.
    Cov {
        idx: u32,
        tick: u32,
    },
    /// A runtime function. `sync`: it reads or writes the registers and flags in the Context,
    /// so the locals are written back before it and read again after. `st` is passed first
    /// when `st` is set.
    Call {
        sym: String,
        st: bool,
        sync: bool,
        args: Vec<V>,
        ret: Option<Ty>,
    },
}

/// Where a block goes on.
#[derive(Clone, PartialEq, Debug)]
pub enum To {
    /// A block of this function.
    Block(Label),
    /// Out of the compiled function: exit kind and address.
    Out(u32, u32),
}

/// What a call calls.
#[derive(Clone, PartialEq, Debug)]
pub enum Callee {
    /// A translated function's C entry `tcc_<owner>`, entered at `pc`.
    Func { owner: u32, pc: u32 },
    /// Whatever the address in this value (i64, of which the low 32 bits count) dispatches to.
    Dispatch(V),
    /// A builtin (a winapi function's block) by its address, called in place: the return
    /// address is not on the stack. The runtime's entry gives 0, or the address the builtin
    /// redirected to (an exception's handler, a longjmp).
    BuiltinAt(u32),
    /// The same through a C entry of this name that tc writes, `(st, next) -> i32`, for a
    /// module translated without a layout (no builtin has an address).
    Builtin(String),
}

#[derive(Clone, PartialEq, Debug)]
pub enum Term {
    Jump(To),
    Br(V, To, To),
    /// An indirect jump (i64, low 32 bits): to that block of this function, else out.
    JumpInd(V),
    /// A call that returns to `next` (pushed already, except for a builtin): on to `then`
    /// when it returned there; else out with the address it returned to (EXIT_UNWIND).
    Call {
        callee: Callee,
        next: u32,
        then: To,
    },
    /// Out with an address in a value (i64, low 32 bits): a `ret`.
    Exit(u32, V),
    /// A reached trap instruction (`int3`, `int1`, `ud2`) raising Windows exception `code` at
    /// `at`: writes state back, calls `tcir_long_trap`, and unwinds to the handler it returns.
    Trap {
        code: u32,
        at: u32,
    },
}

/// A block's name: the address of its first instruction, and which part of the tc block
/// there it is (a builtin call in the middle of one splits it). Part 0 can be entered from
/// outside (the function's `entry` argument).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, PartialOrd, Ord)]
pub struct Label {
    pub pc: u32,
    pub part: u32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Block {
    pub label: Label,
    pub ops: Vec<Op>,
    pub term: Term,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Func {
    pub entry: u32,
    pub blocks: Vec<Block>,
    /// The instructions left as translation gaps (EXIT_GAP there), as Rust mode leaves them.
    pub gaps: Vec<u32>,
    /// The blocks of the other chunks of a split function: an indirect jump to one leaves
    /// with EXIT_RET, back to the trampoline, as a direct one does.
    pub siblings: Vec<u32>,
    /// A `TC_HOOK` function: calls `tcir_entry_hook` when entered at `entry`.
    pub hooked: bool,
}

impl Op {
    /// The type of the value the op makes (`tys`: the block's earlier values'), if any.
    pub fn ty(&self, tys: &[Option<Ty>]) -> Option<Ty> {
        let of = |v: V| tys[v as usize].expect("ir_long: a value with no type used");
        Some(match self {
            Op::Const(t, _) | Op::Load(t, _) | Op::Cast(_, t, _) | Op::ToInt(_, t, _) => *t,
            Op::Reg(_) | Op::GsBase | Op::Mm(_) => Ty::I64,
            Op::Flag(_) | Op::Parity(_) => Ty::I1,
            Op::Cmp(_, a, _) => of(*a).with(Ty::I1),
            Op::Xmm(_) => Ty::I128,
            Op::St(_) | Op::RoundCw(_) => Ty::F64,
            Op::Fcc | Op::Fcw => Ty::I16,
            Op::Mask(_) => Ty::I32,
            Op::Bin(_, a, _) | Op::Fun(_, a) | Op::Sse(_, a, _) | Op::Insert(a, ..) => of(*a),
            Op::Shuffle(a, _, m) => Ty::vec(of(*a).lane(), m.len() as u32),
            Op::Extract(a, _) => of(*a).lane(),
            Op::SseCvt(a) => {
                let t = of(*a);
                t.with(if t.lane() == Ty::F32 {
                    Ty::F64
                } else {
                    Ty::F32
                })
            }
            Op::Select(_, a, _) => of(*a),
            Op::Call { ret, .. } => return *ret,
            Op::SetReg(..)
            | Op::SetFlag(..)
            | Op::SetXmm(..)
            | Op::SetMm(..)
            | Op::SetSt(..)
            | Op::SetFcc(_)
            | Op::SetFcw(_)
            | Op::Store(..)
            | Op::Guard(..)
            | Op::Spin(_)
            | Op::Barrier
            | Op::Cov { .. } => {
                return None;
            }
        })
    }
}

/// The operand shapes SSE's float instructions have: ss, sd, ps, pd.
fn sse_shape(t: Ty) -> bool {
    matches!((t.lane(), t.lanes()), (Ty::F32, 1 | 4) | (Ty::F64, 1 | 2))
}

/// The types of a block's values, and that each op's operands exist and have the types it
/// needs: an error names the block and op.
pub fn verify(f: &Func) -> Result<(), String> {
    let labels: std::collections::HashSet<Label> = f.blocks.iter().map(|b| b.label).collect();
    if labels.len() != f.blocks.len() {
        return Err("two blocks with one label".into());
    }
    for b in &f.blocks {
        let mut tys: Vec<Option<Ty>> = Vec::with_capacity(b.ops.len());
        let err = |k: usize, what: &str| Err(format!("{:x?} op {k}: {what}", b.label));
        for (k, op) in b.ops.iter().enumerate() {
            let get = |v: V| tys.get(v as usize).copied().flatten();
            let is = |v: V, t: Ty| get(v) == Some(t);
            let ok = match op {
                Op::Const(t, _) => !t.is_float(),
                Op::Reg(n) => *n < 16,
                Op::Xmm(n) => *n < 16,
                Op::Mm(n) | Op::St(n) => *n < 8,
                Op::Flag(_) | Op::GsBase | Op::Fcc | Op::Fcw => true,
                Op::SetReg(n, v) => *n < 16 && is(*v, Ty::I64),
                Op::SetFlag(_, v) => is(*v, Ty::I1),
                Op::SetXmm(n, v) => *n < 16 && is(*v, Ty::I128),
                Op::SetMm(n, v) => *n < 8 && is(*v, Ty::I64),
                Op::SetSt(n, v) => *n < 8 && is(*v, Ty::F64),
                Op::SetFcc(v) | Op::SetFcw(v) => is(*v, Ty::I16),
                Op::RoundCw(v) => is(*v, Ty::F64),
                Op::Load(t, a) => {
                    is(*a, Ty::I64) && !t.is_float() && t.lanes() == 1 && *t != Ty::I1
                }
                Op::Store(a, v) => {
                    is(*a, Ty::I64) && get(*v).is_some_and(|t| t != Ty::I1 && t.lanes() == 1)
                }
                Op::Bin(o, a, c) => {
                    let logic = matches!(o, Bin::And | Bin::Or | Bin::Xor);
                    get(*a) == get(*c)
                        && get(*a).is_some_and(|t| match t.lane() {
                            Ty::I1 => logic,
                            l => l.is_float() == o.is_float(),
                        })
                }
                Op::Cmp(cc, a, c) => {
                    let float = !matches!(
                        cc,
                        Cc::Eq
                            | Cc::Ne
                            | Cc::Ult
                            | Cc::Ule
                            | Cc::Ugt
                            | Cc::Uge
                            | Cc::Slt
                            | Cc::Sle
                            | Cc::Sgt
                            | Cc::Sge
                    );
                    get(*a).is_some_and(|t| t.is_float() == float) && get(*a) == get(*c)
                }
                Op::Select(c, a, d) => {
                    get(*a) == get(*d)
                        && get(*a).is_some_and(|t| is(*c, Ty::I1) || is(*c, t.with(Ty::I1)))
                }
                Op::Cast(Cast::Bits, to, v) => {
                    get(*v).is_some_and(|from| from != *to && from.bits() == to.bits())
                }
                Op::Cast(c, to, v) => get(*v).is_some_and(|from| {
                    let (f, t) = (from.lane(), to.lane());
                    let ints = !f.is_float() && !t.is_float();
                    from.lanes() == to.lanes()
                        && match c {
                            Cast::Trunc => ints && t.bits() < f.bits(),
                            Cast::Zext | Cast::Sext => ints && t.bits() > f.bits(),
                            Cast::SiToFp => matches!(f, Ty::I32 | Ty::I64) && t.is_float(),
                            Cast::FpExt => f == Ty::F32 && t == Ty::F64,
                            Cast::FpTrunc => f == Ty::F64 && t == Ty::F32,
                            Cast::Bits => false,
                        }
                }),
                Op::Parity(v) => is(*v, Ty::I8),
                Op::Fun(o, v) => get(*v).is_some_and(|t| t.is_float() == o.is_float()),
                Op::Shuffle(a, c, m) => {
                    get(*a) == get(*c)
                        && get(*a).is_some_and(|t| {
                            t.lanes() > 1 && m.iter().all(|&k| (k as u32) < 2 * t.lanes())
                        })
                }
                Op::Extract(a, k) => {
                    get(*a).is_some_and(|t| t.lanes() > 1 && (*k as u32) < t.lanes())
                }
                Op::Insert(a, x, k) => get(*a)
                    .is_some_and(|t| t.lanes() > 1 && (*k as u32) < t.lanes() && is(*x, t.lane())),
                Op::Mask(a) => {
                    get(*a).is_some_and(|t| !t.is_float() && matches!(t.lanes(), 2 | 4 | 8 | 16))
                }
                Op::Sse(_, a, c) => get(*a).is_some_and(sse_shape) && get(*a) == get(*c),
                Op::SseCvt(a) => {
                    get(*a).is_some_and(|t| t.is_float() && matches!(t.lanes(), 1 | 2))
                }
                Op::ToInt(_, to, a) => get(*a).is_some_and(|f| {
                    f.is_float()
                        && match (f.lanes(), to.lane()) {
                            (1, Ty::I32 | Ty::I64) => to.lanes() == 1,
                            // cvtps2dq's and cvtpd2dq's shapes.
                            (n, Ty::I32) => sse_shape(f) && to.lanes() == n,
                            _ => false,
                        }
                }),
                Op::Guard(c, _) => is(*c, Ty::I1),
                Op::Spin(_) | Op::Barrier | Op::Cov { .. } => true,
                Op::Call { args, ret, .. } => {
                    let plain = |t: Ty| t != Ty::I1 && t != Ty::I128 && t.lanes() == 1;
                    args.iter().all(|a| get(*a).is_some_and(plain)) && ret.is_none_or(plain)
                }
            };
            if !ok {
                return err(k, &format!("{op:?}"));
            }
            tys.push(op.ty(&tys));
        }
        let n = b.ops.len();
        let is = |v: V, t: Ty| tys.get(v as usize).copied().flatten() == Some(t);
        let to = |t: &To| match t {
            To::Block(l) => labels.contains(l),
            To::Out(..) => true,
        };
        let ok = match &b.term {
            Term::Jump(t) => to(t),
            Term::Br(c, t, e) => is(*c, Ty::I1) && to(t) && to(e),
            Term::JumpInd(v) | Term::Exit(_, v) => is(*v, Ty::I64),
            Term::Call { callee, then, .. } => {
                to(then)
                    && match callee {
                        Callee::Dispatch(v) => is(*v, Ty::I64),
                        _ => true,
                    }
            }
            Term::Trap { .. } => true,
        };
        if !ok {
            return err(n, &format!("{:?}", b.term));
        }
    }
    if !labels.contains(&Label {
        pc: f.entry,
        part: 0,
    }) {
        return Err("no block at the entry".into());
    }
    Ok(())
}
