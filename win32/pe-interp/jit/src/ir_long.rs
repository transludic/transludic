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
}

impl Ty {
    pub fn bits(self) -> u32 {
        match self {
            Ty::I1 => 1,
            Ty::I8 => 8,
            Ty::I16 => 16,
            Ty::I32 | Ty::F32 => 32,
            Ty::I64 | Ty::F64 => 64,
            Ty::I128 => 128,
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
        matches!(self, Ty::F32 | Ty::F64)
    }

    pub fn ll(self) -> &'static str {
        match self {
            Ty::I1 => "i1",
            Ty::I8 => "i8",
            Ty::I16 => "i16",
            Ty::I32 => "i32",
            Ty::I64 => "i64",
            Ty::I128 => "i128",
            Ty::F32 => "float",
            Ty::F64 => "double",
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
    FAdd,
    FSub,
    FMul,
    FDiv,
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
    /// The same bits as the other kind of the same width (i32 and f32, i64 and f64).
    Bits,
    /// Signed integer to float, rounding to nearest.
    SiToFp,
    FpExt,
    FpTrunc,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Op {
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
    /// Square root (f32, f64).
    Sqrt(V),
    /// x86's result for a float add, sub, mul or div of the first two values whose result is
    /// the third: that result, or for a NaN the first operand's NaN quieted, else the
    /// second's, else the default NaN (Intel SDM vol. 1 table 4-7).
    FixNan(V, V, V),
    /// A divide error (#DE) at instruction `at` when the i1 is set: the state is written back
    /// and the runtime raises it (it doesn't return).
    Guard(V, u32),
    /// Rust mode's spin check at a loop head (tc func.rs spin_heads): the runtime's
    /// `spin_wait` every time round when set, else every 4096th time the function's loops
    /// with one come round. It reads and writes no guest state.
    Spin(bool),
    /// A runtime function. `sync`: it reads or writes the registers and flags in the Context,
    /// so the locals are written back before it and read again after. An I128 argument is
    /// passed by address, and an I128 result through a first out pointer; `st` is passed
    /// first when `st` is set.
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
}

impl Op {
    /// The type of the value the op makes (`tys`: the block's earlier values'), if any.
    pub fn ty(&self, tys: &[Option<Ty>]) -> Option<Ty> {
        let of = |v: V| tys[v as usize].expect("ir_long: a value with no type used");
        Some(match self {
            Op::Const(t, _) | Op::Load(t, _) | Op::Cast(_, t, _) => *t,
            Op::Reg(_) | Op::GsBase => Ty::I64,
            Op::Flag(_) | Op::Cmp(..) | Op::Parity(_) => Ty::I1,
            Op::Xmm(_) => Ty::I128,
            Op::Bin(_, a, _) | Op::Sqrt(a) | Op::FixNan(a, _, _) => of(*a),
            Op::Select(_, a, _) => of(*a),
            Op::Call { ret, .. } => return *ret,
            Op::SetReg(..)
            | Op::SetFlag(..)
            | Op::SetXmm(..)
            | Op::Store(..)
            | Op::Guard(..)
            | Op::Spin(_) => {
                return None;
            }
        })
    }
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
                Op::Const(..) | Op::Reg(_) | Op::Flag(_) | Op::Xmm(_) | Op::GsBase => true,
                Op::SetReg(n, v) => *n < 16 && is(*v, Ty::I64),
                Op::SetFlag(_, v) => is(*v, Ty::I1),
                Op::SetXmm(n, v) => *n < 16 && is(*v, Ty::I128),
                Op::Load(t, a) => is(*a, Ty::I64) && !t.is_float() && *t != Ty::I1,
                Op::Store(a, v) => is(*a, Ty::I64) && get(*v).is_some_and(|t| t != Ty::I1),
                Op::Bin(o, a, c) => {
                    let float = matches!(o, Bin::FAdd | Bin::FSub | Bin::FMul | Bin::FDiv);
                    let logic = matches!(o, Bin::And | Bin::Or | Bin::Xor);
                    get(*a) == get(*c)
                        && get(*a).is_some_and(|t| match t {
                            Ty::I1 => logic,
                            t => t.is_float() == float,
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
                Op::Select(c, a, d) => is(*c, Ty::I1) && get(*a).is_some() && get(*a) == get(*d),
                Op::Cast(c, to, v) => get(*v).is_some_and(|from| match c {
                    Cast::Trunc => !from.is_float() && !to.is_float() && to.bits() < from.bits(),
                    Cast::Zext | Cast::Sext => {
                        !from.is_float() && !to.is_float() && to.bits() > from.bits()
                    }
                    Cast::Bits => from.is_float() != to.is_float() && from.bits() == to.bits(),
                    Cast::SiToFp => matches!(from, Ty::I32 | Ty::I64) && to.is_float(),
                    Cast::FpExt => from == Ty::F32 && *to == Ty::F64,
                    Cast::FpTrunc => from == Ty::F64 && *to == Ty::F32,
                }),
                Op::Parity(v) => is(*v, Ty::I8),
                Op::Sqrt(v) => get(*v).is_some_and(Ty::is_float),
                Op::FixNan(a, c, r) => {
                    get(*a).is_some_and(Ty::is_float) && get(*a) == get(*c) && get(*a) == get(*r)
                }
                Op::Guard(c, _) => is(*c, Ty::I1),
                Op::Spin(_) => true,
                Op::Call { args, ret, .. } => {
                    args.iter().all(|a| get(*a).is_some_and(|t| t != Ty::I1))
                        && *ret != Some(Ty::I1)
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
