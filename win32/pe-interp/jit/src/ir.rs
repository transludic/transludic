//! The region IR (deusex-web traces/jit-NOTES.md, "IR shape for tc").
//!
//! A `Region` is a small control-flow graph of `Block`s compiled as one unit (one wasm function,
//! one LLVM function). Inside a block, values are SSA: every op defines at most one value, its
//! own index in the block's `ops`, once. Values never cross blocks: a block receives the guest
//! state as **block parameters** (`Param(k)`: the eight GPRs in state-struct order, then the
//! flags word), and every edge into a block passes all `NP` of them as arguments. There are no
//! phis; a back end that wants them (LLVM) derives them from the edges.
//!
//! The CPU state struct (`LoadState`/`StoreState`, offsets below) is the region's interface with
//! the interpreter: it is read at region entry (the entry block's parameters) and after a
//! fallback, and written at every exit and before every fallback, so faults, the interpreter
//! and other threads always see an ordinary Context at a region edge.
//!
//! Local slots (`LoadSlot`/`StoreSlot`) are for guest stack slots a frame analysis has promoted
//! (tc's frame.rs); the JIT front end doesn't create any yet. `Call` carries its calling
//! convention and stack adjustment, as tc knows them; the JIT passes `Conv::Unknown`.

/// An SSA value: the index of the op that defines it, within its block.
pub type V = u32;
/// A block of the region.
pub type B = u32;

/// Block parameters: eax ecx edx ebx esi edi esp ebp (the state struct's first eight words, as
/// runtime::Regs lays them out), then the flags word.
pub const NP: usize = 9;
pub const P_FLAGS: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Add,
    Sub,
    And,
    Or,
    Xor,
    Shl,
    ShrU,
    ShrS,
    Eq,
    Ne,
    LtU,
    LtS,
    LeU,
    LeS,
    GtU,
    GtS,
    GeU,
    GeS,
    /// The low 32 bits of the product.
    Mul,
    /// The high 32 bits of the signed 64-bit product.
    MulHS,
    /// The high 32 bits of the unsigned 64-bit product.
    MulHU,
    /// Single-precision a + b, a - b, a * b on the values' bit patterns, round to nearest, by
    /// SSE's NaN rules (Intel SDM vol. 1, table 4-7): a NaN operand comes back quiet, the
    /// first one if both are NaNs; an invalid operation (inf - inf, 0 * inf) gives the default
    /// NaN 0xffc0_0000. Denormals in and out, as MXCSR's reset value has it.
    FAdd,
    FSub,
    FMul,
}

/// A calling convention, where the producer knows it (tc's call analysis); `Unknown` for the JIT,
/// which runs the callee by guest semantics (pushes and `ret n`) whatever it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conv {
    Unknown,
    Cdecl,
    Stdcall,
    Thiscall,
    Fastcall,
}

/// Leaving the region: the state values to write back, how it leaves (`kind`), the last guest
/// instruction run (`at`), the instructions run in this block (`count`; the back end adds the
/// region's running total), the next guest pc (a value), the inline-call frame it leaves from
/// (`Region::frames`), and for a call, its return address (`next`).
#[derive(Clone, Debug)]
pub struct Exit {
    pub kind: u32,
    pub at: u32,
    pub count: u32,
    pub pc: V,
    pub frame: u32,
    pub next: u32,
    pub state: [V; NP],
}

/// Interpret on at `pc` (`at` was an ordinary instruction).
pub const EXIT_NEXT: u32 = 0;
/// The jump at `at` goes to `pc`.
pub const EXIT_JUMP: u32 = 1;
/// A fallback instruction changed control flow (the host keeps its Flow).
pub const EXIT_FLOW: u32 = 2;
/// The call at `at` calls `pc`, returning to `next` (the host pushes `next`).
pub const EXIT_CALL: u32 = 3;
/// The `ret` at `at` returned to `pc` (already popped).
pub const EXIT_RET: u32 = 4;

/// An edge to a block of the region, with its arguments. `count`: the guest instructions run in
/// this block up to and including the branch. A back edge has `poll`: the exit taken instead
/// every so often (the host's interrupt, preemption and thread-yield checks), with the flags in
/// its `state` materialised even where `args` leave them dead.
#[derive(Clone, Debug)]
pub struct Edge {
    pub to: B,
    pub args: [V; NP],
    pub count: u32,
    pub poll: Option<Box<Exit>>,
}

#[derive(Clone, Debug)]
pub enum Target {
    Block(Edge),
    Out(Exit),
}

/// A guest call the region doesn't run inline. The state (`exit.state`) is written back first;
/// `exit.pc` is the callee. With `cont`, the call returns into block `cont`, whose parameters are
/// read back from the state struct (tc); without, the region exits with `EXIT_CALL` (the JIT).
#[derive(Clone, Debug)]
pub struct Call {
    pub conv: Conv,
    /// Bytes the callee pops past its return address (`ret n`), when known.
    pub stack_adj: Option<u32>,
    pub exit: Exit,
    pub cont: Option<B>,
}

#[derive(Clone, Debug)]
pub enum Op {
    /// Block parameter k (0..NP).
    Param(u32),
    Const(u32),
    /// The 32-bit word of the state struct at this offset.
    LoadState(u32),
    StoreState(u32, V),
    Bin(Bin, V, V),
    Eqz(V),
    Popcnt(V),
    /// The single (bits) truncated to a signed i32, saturating; NaN is 0 (wasm's
    /// `i32.trunc_sat_f32_s`). x86's out-of-range result is the front end's.
    F32ToI32(V),
    /// c ? a : b
    Select(V, V, V),
    /// The x87 register stack in the state struct (`X87`).
    X87(X87),
    /// Scalar SSE2 doubles in the state struct's XMM registers (`Sd`).
    Sd(Sd),
    /// Guest memory at a guest address, 1, 2 or 4 bytes.
    Load {
        size: u8,
        signed: bool,
        addr: V,
    },
    Store {
        size: u8,
        addr: V,
        val: V,
    },
    /// A promoted local slot (tc: a guest stack slot).
    LoadSlot(u32),
    StoreSlot(u32, V),
    /// `state` is written back, then the interpreter steps the region's instruction `k`; the
    /// state struct then holds the state. If the step changed control flow, the region exits
    /// (`EXIT_FLOW`) having run `count` instructions of this block, from inline frame `frame`.
    Fallback {
        k: u32,
        count: u32,
        frame: u32,
        state: [V; NP],
    },
    /// A tail jump to `target` out of an inline frame, which the host may run in place (a call
    /// through an import thunk, `jmp [iat]`): `state` is written back, then the host runs
    /// `target` if it is a builtin, as the interpreter's `jmp` to it would (dispatch), and
    /// writes the state and the address it returned to (`S_RES`). The value: 0 if the host
    /// declined (nothing ran; the jump leaves the region), 1 if it ran and the region may carry
    /// on, 2 if it ran but the region's code changed meanwhile (leave at `S_RES`).
    Ext {
        target: V,
        state: [V; NP],
    },
    /// If the value is non-zero, take the target; else carry on with the next op.
    BrIf(V, Target),
    /// Terminators.
    Br(Target),
    Call(Box<Call>),
}

/// The x87 stack as the interpreter keeps it (runtime fpu.rs): f64 st[8] at S_ST and the top
/// index at S_FTOP, 8 when empty. A push at top 0 and a pop at 8 do nothing; st(i) is st[top + i],
/// st[7] past the end. Values in and out are bit patterns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X87 {
    /// Push the single with these bits, widened (a NaN comes back quiet, its payload kept:
    /// Intel SDM vol. 1, 4.8.3.4 and table 4-7, as cvtss2sd and fld m32 do).
    PushF32(V),
    /// Push the double with these low and high halves, as is (the front end has made a
    /// signalling NaN quiet, as fld m64 does).
    PushF64(V, V),
    /// Push st(i).
    PushSt(u32),
    /// st(i) = st(0).
    SetSt(u32),
    Pop,
    /// The value: st(0) narrowed to a single's bits, rounded by the control word's RC (S_FCW
    /// bits 10-11; runtime fpu_pc.rs x87_to_f32, deusex-web issue 2463; a NaN comes back quiet
    /// with its payload's top bits, as cvtsd2ss and fst m32 do).
    St0F32,
    /// The value: st(0)'s low or high 32 bits, as is (fst m64's quieting is the front end's).
    St0Lo,
    St0Hi,
    /// Push the signed 32-bit integer (fild m16, sign-extended, and m32: exact).
    PushI32(V),
    /// Push the signed 64-bit integer with these low and high halves, rounded to nearest, ties
    /// to even (fild m64; Rust's `i64 as f64`).
    PushI64(V, V),
    /// Swap st(0) and st(i) (fxch; both past the end are st[7]).
    Xch(u32),
    /// The values: st(0) rounded to an integer by the control word's rounding mode (S_FCW bits
    /// 10-11: nearest even, down, up, toward zero), or the "integer indefinite" (the type's
    /// minimum) when that is out of the type's range or NaN, as runtime fpu.rs to_i16, to_i32
    /// and to_i64 (fist/fistp). An i16 comes sign-extended; an i64 as its low and high halves.
    St0I16,
    St0I32,
    St0I64Lo,
    St0I64Hi,
    /// st(d) = st(d) op the source, or the source op st(d) for the reversed ops (fsubr,
    /// fdivr): f64 arithmetic as the interpreter's (runtime interp_isa.rs fpu; the condition
    /// codes untouched), rounded by the control word's precision and rounding control (S_FCW
    /// bits 8-11; runtime fpu_pc.rs x87_add .. x87_div, deusex-web issue 2463: wasm.rs by the
    /// region's X87Mode, the host's where its own could differ; llvm.rs doesn't yet, issue 2511). A NaN
    /// result takes the x87's bits (runtime sse.rs x87_nan64, probed on hardware; not SSE's
    /// first-operand rule): of two NaNs a QNaN over an SNaN, else the larger significand,
    /// quieted (equal significands: the positive one); one NaN quieted; none, the default NaN
    /// 0xfff8_0000_0000_0000 (Intel SDM vol. 1 table 4-7, x87 column).
    Arith(FOp, u32, FSrc),
    /// The value: the condition codes after comparing st(0) with the source (fcom, fucom and
    /// their popping forms), as runtime fpu.rs FPU::compared: C0 (0x100) if less, C3 (0x4000)
    /// if equal, 0 if greater, C3|C2|C0 (0x4500) if unordered. The front end stores it in
    /// S_FCC.
    Com(FSrc),
    /// st(0) = op st(0) (fchs, fabs, fsqrt), as the interpreter's (runtime interp_isa.rs fpu):
    /// fchs flips and fabs clears the sign bit of the double's bits (a NaN too); fsqrt is the
    /// f64 square root, by the control word's PC and RC as X87::Arith, with x86's NaN (Intel
    /// SDM vol. 1 table 4-7: a NaN operand comes back quiet, a negative non-zero one gives the
    /// default NaN 0xfff8_0000_0000_0000; -0 stays -0).
    /// The condition codes are left as they are.
    Un(FUn),
}

/// Scalar SSE2 double ops on the low 64 bits of XMM registers in the state struct (S_XMM; the
/// front end reloads lanes it holds after one), as the interpreter's (runtime interp_isa.rs sse:
/// f64 arithmetic, round to nearest, x86's NaN rules from issue 2278).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sd {
    /// xmm(d)'s low double = op(it, the source); its high 64 bits are untouched. Add/Sub/Mul/
    /// Div: a NaN result takes x86's bits (Intel SDM vol. 1 table 4-7, as X87::Arith): the
    /// destination quiet if it is a NaN, else the source quiet, else the default NaN
    /// 0xfff8_0000_0000_0000. Min/Max: d < s ? d : s / d > s ? d : s (so the source when either
    /// is a NaN or both are zeros: SDM vol. 2B MINSD, MAXSD). Sqrt: the source's square root, a
    /// NaN quiet, the default NaN for a negative non-zero. Mov: the source as is.
    Arith(SdOp, u32, SdSrc),
    /// The value: ucomisd/comisd's flags bits comparing xmm(d)'s low double with the source,
    /// as runtime sse.rs ucomi: ZF|PF|CF (0x45) unordered, CF (1) less, ZF (0x40) equal, 0
    /// greater. The front end merges them into the flags word, OF and SF cleared.
    Cmp(u32, SdSrc),
    /// The value: the source rounded to an i32, to nearest (ties to even) when `true`, else
    /// toward zero; the "integer indefinite" 0x8000_0000 when that is out of range or NaN
    /// (runtime sse.rs cvt_i32: cvtsd2si, cvttsd2si).
    ToI32(SdSrc, bool),
}

/// Sd::Arith's operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdOp {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Sqrt,
    Mov,
}

/// An Sd op's source double.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SdSrc {
    /// xmm(k)'s low 64 bits.
    Xmm(u32),
    /// A double's low and high halves, as they are in memory.
    Mem(V, V),
    /// The signed 32-bit integer, converted (exact: cvtsi2sd).
    I32(V),
}

/// X87::Un's operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FUn {
    Chs,
    Abs,
    Sqrt,
}

/// X87::Arith's operation: fadd, fsub, fsubr, fmul, fdiv, fdivr (and their popping forms).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FOp {
    Add,
    Sub,
    SubR,
    Mul,
    Div,
    DivR,
}

/// X87::Arith's and X87::Com's source operand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FSrc {
    /// st(i).
    St(u32),
    /// A single's bits, widened with a NaN kept signalling or quiet (runtime sse.rs
    /// widen_raw32: the arithmetic's NaN rule tells them apart; X87::PushF32 quiets).
    F32(V),
    /// A double's low and high halves, as they are in memory.
    F64(V, V),
}

impl X87 {
    /// Whether the op defines a value.
    pub fn has_value(&self) -> bool {
        matches!(
            self,
            X87::St0F32
                | X87::St0Lo
                | X87::St0Hi
                | X87::St0I16
                | X87::St0I32
                | X87::St0I64Lo
                | X87::St0I64Hi
                | X87::Com(_)
        )
    }
}

impl Op {
    pub fn is_terminator(&self) -> bool {
        matches!(self, Op::Br(_) | Op::Call(_))
    }
}

#[derive(Clone, Debug)]
pub struct Block {
    /// The guest address it starts at (several blocks may share one: inline frames).
    pub pc: u32,
    pub ops: Vec<Op>,
}

/// Block 0 is the entry: its parameters come from the state struct.
#[derive(Clone, Debug, Default)]
pub struct Region {
    pub pc: u32,
    pub blocks: Vec<Block>,
    /// Local slots used (`LoadSlot`/`StoreSlot` indices are below this).
    pub slots: u32,
    /// Inline-call frames: frame id -> the return addresses of the calls run inline, outermost
    /// first (frame 0 is the region's own level, with none).
    pub frames: Vec<Vec<u32>>,
    /// The control words its x87 ops are emitted for (front.rs lower_cfg).
    pub x87: X87Mode,
}

/// The x87 control words a region's ops that round by the control word (X87::Arith, fsqrt,
/// fst m32) are emitted for (deusex-web issues 2463, 2620): the mode of the control word its
/// head was entered with. A region of another mode than Generic leaves (front::EXIT_MODE) at
/// its entry and wherever the control word may have changed (after fldcw, a fallback or an
/// Op::Ext), before its next such op or its block's last instruction, when the control word
/// isn't of its mode; the host then compiles the head again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum X87Mode {
    /// Any control word: each op tests it, and takes the host's (runtime fpu_pc.rs) unless it is
    /// plain. Regions with no such op are Generic too, with no test.
    #[default]
    Generic,
    /// RC nearest, PC 53 or 64 bits (or the reserved value): the f64 ops as they are (runtime
    /// x87_cw_plain: (cw & 0xf00) - 0x100 < 0x300 unsigned).
    Plain,
    /// RC nearest, PC 24 bits (Direct3D's control word without FPU_PRESERVE): the f64 result
    /// rounded to 24 bits by its bits, or the host's where that could differ (wasm.rs pc24).
    Pc24,
    /// RC nearest, any PC: for regions whose only such op is fst m32 (RC alone).
    Near,
}

impl X87Mode {
    /// The mode a region compiled under control word `cw` gets: `arith` if it has X87::Arith or
    /// fsqrt (PC and RC), else it has only fst m32 (RC). With PC = 24 ignored (the default,
    /// runtime x87_pc_force) a control word is read as PC = 53: never Pc24.
    pub fn of(cw: u16, arith: bool) -> X87Mode {
        let c = (cw | runtime::x87_pc_force()) & 0xf00;
        match (c & 0xc00 != 0, arith, c == 0) {
            (true, _, _) => X87Mode::Generic,
            (false, false, _) => X87Mode::Near,
            (false, true, true) => X87Mode::Pc24,
            (false, true, false) => X87Mode::Plain,
        }
    }

    /// Whether control word `cw` is of this mode.
    pub fn fits(self, cw: u16) -> bool {
        let c = (cw | runtime::x87_pc_force()) & 0xf00;
        match self {
            X87Mode::Generic => true,
            X87Mode::Plain => c.wrapping_sub(0x100) < 0x300,
            X87Mode::Pc24 => c == 0,
            X87Mode::Near => c & 0xc00 == 0,
        }
    }
}

// ---- The state struct: Regs' first eight words, then flags and the exit's fields.
/// The FS segment base (runtime Regs::fs_base, the thread's TEB in Win32 code), read only: an
/// `fs:` operand's address adds it. Regs' own offset, so tc's state struct (the CPU itself) has
/// it in place; the JIT's host copies it in (lib.rs `exec`).
pub const S_FS: u32 = 44;
pub const S_FLAGS: u32 = 52;
pub const S_KIND: u32 = 56;
pub const S_AT: u32 = 60;
pub const S_COUNT: u32 = 64;
pub const S_FRAME: u32 = 68;
pub const S_NEXT: u32 = 72;
/// The JIT's poll countdown at the exit (the back edges taken are the start value less this).
pub const S_POLL: u32 = 76;
/// `Op::Ext`: the address the builtin returned to.
pub const S_RES: u32 = 80;
/// The x87 operation the host runs for a region (wasm.rs X87_EXT): its operands' bits (f64), and
/// the result in S_X87A.
pub const S_X87A: u32 = 96;
pub const S_X87B: u32 = 104;
/// Nonzero once the region stored into a page of compiled code (wasm.rs, Options::code_map):
/// the host moves runtime::code_epoch on and clears it (lib.rs `exec`).
pub const S_CW: u32 = 84;
/// xmm0-7, 16 bytes each (lane 0 first), for the regions whose code uses them; the host copies
/// the registers such a region uses in and out around it (front.rs Stats::xmm).
pub const S_XMM: u32 = 128;
/// mm0-7, 8 bytes each (lane 0 first), as the XMM registers: front.rs's vector registers 8-15.
pub const S_MM: u32 = 256;
/// The x87 stack's top index (runtime FPU::st_top), then st[0..8] as f64, for the regions whose
/// code uses them (front.rs Stats::xmm's X87 bit).
pub const S_FTOP: u32 = 320;
/// The x87 condition codes (runtime FPU::cc, zero-extended: C0, C1, C2, C3 in their status
/// word bits), with the stack: the compares set them, fnstsw reads them with the top.
pub const S_FCC: u32 = 324;
pub const S_ST: u32 = 328;
/// The x87 control word (runtime FPU::control, zero-extended), with the stack: fldcw and fnstcw
/// move it, fist/fistp round by its RC field.
pub const S_FCW: u32 = 392;
pub const STATE_SIZE: u32 = 400;

/// The state struct offset of vector register `r`'s 32-bit lane `lane`: xmm0-7 are 0-7, mm0-7
/// are 8-15.
pub fn xmm_off(r: u32, lane: u32) -> u32 {
    if r < 8 {
        S_XMM + r * 16 + lane * 4
    } else {
        S_MM + (r - 8) * 8 + lane * 4
    }
}

/// The state struct offset of block parameter k.
pub fn param_off(k: u32) -> u32 {
    if k == P_FLAGS { S_FLAGS } else { k * 4 }
}

/// Checks the region's invariants (debug builds and tests): every block ends in exactly one
/// terminator, values are defined before use, edges name existing blocks.
pub fn verify(r: &Region) -> Result<(), String> {
    let nb = r.blocks.len() as u32;
    for (bi, b) in r.blocks.iter().enumerate() {
        let n = b.ops.len();
        if n == 0 || !b.ops[n - 1].is_terminator() {
            return Err(format!("block {bi} doesn't end in a terminator"));
        }
        let ok_v = |v: V, at: usize| (v as usize) < at;
        let fsrc_ok = |src: FSrc, at: usize| match src {
            FSrc::St(k) => k < 8,
            FSrc::F32(x) => ok_v(x, at),
            FSrc::F64(x, y) => ok_v(x, at) && ok_v(y, at),
        };
        let sdsrc_ok = |src: SdSrc, at: usize| match src {
            SdSrc::Xmm(k) => k < 8,
            SdSrc::I32(x) => ok_v(x, at),
            SdSrc::Mem(x, y) => ok_v(x, at) && ok_v(y, at),
        };
        let ok_t = |t: &Target, at: usize| match t {
            Target::Block(e) => {
                e.to < nb
                    && e.args.iter().all(|&a| ok_v(a, at))
                    && e.poll
                        .as_ref()
                        .is_none_or(|x| x.state.iter().all(|&a| ok_v(a, at)))
            }
            Target::Out(x) => ok_v(x.pc, at) && x.state.iter().all(|&a| ok_v(a, at)),
        };
        for (i, op) in b.ops.iter().enumerate() {
            let good = match op {
                Op::Param(k) => (*k as usize) < NP,
                Op::Const(_) | Op::LoadState(_) => true,
                Op::LoadSlot(s) => *s < r.slots,
                Op::StoreSlot(s, x) => *s < r.slots && ok_v(*x, i),
                Op::StoreState(_, x) | Op::Eqz(x) | Op::Popcnt(x) | Op::F32ToI32(x) => ok_v(*x, i),
                Op::Bin(_, x, y) => ok_v(*x, i) && ok_v(*y, i),
                Op::Select(c, x, y) => ok_v(*c, i) && ok_v(*x, i) && ok_v(*y, i),
                Op::X87(X87::PushF32(x)) => ok_v(*x, i),
                Op::X87(X87::PushF64(x, y) | X87::PushI64(x, y)) => ok_v(*x, i) && ok_v(*y, i),
                Op::X87(X87::PushI32(x)) => ok_v(*x, i),
                Op::X87(X87::PushSt(k) | X87::SetSt(k) | X87::Xch(k)) => *k < 8,
                Op::X87(X87::Arith(_, d, src)) => *d < 8 && fsrc_ok(*src, i),
                Op::X87(X87::Com(src)) => fsrc_ok(*src, i),
                Op::Sd(Sd::Arith(_, d, src) | Sd::Cmp(d, src)) => *d < 8 && sdsrc_ok(*src, i),
                Op::Sd(Sd::ToI32(src, _)) => sdsrc_ok(*src, i),
                Op::X87(
                    X87::Pop
                    | X87::Un(_)
                    | X87::St0F32
                    | X87::St0Lo
                    | X87::St0Hi
                    | X87::St0I16
                    | X87::St0I32
                    | X87::St0I64Lo
                    | X87::St0I64Hi,
                ) => true,
                Op::Load { addr, .. } => ok_v(*addr, i),
                Op::Store { addr, val, .. } => ok_v(*addr, i) && ok_v(*val, i),
                Op::Fallback { state, .. } => state.iter().all(|&a| ok_v(a, i)),
                Op::Ext { target, state } => ok_v(*target, i) && state.iter().all(|&a| ok_v(a, i)),
                Op::BrIf(c, t) => ok_v(*c, i) && ok_t(t, i),
                Op::Br(t) => i + 1 == n && ok_t(t, i),
                Op::Call(c) => {
                    i + 1 == n
                        && ok_v(c.exit.pc, i)
                        && c.exit.state.iter().all(|&a| ok_v(a, i))
                        && c.cont.is_none_or(|b| b < nb)
                }
            };
            if !good {
                return Err(format!("block {bi} op {i}: {op:?}"));
            }
        }
    }
    Ok(())
}
