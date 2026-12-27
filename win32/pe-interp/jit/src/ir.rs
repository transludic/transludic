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
pub const P_ESP: u32 = 6;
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
    /// llvm.rs lowers these (FDiv, Op::F32Sqrt, the packed and the double forms too) to LLVM's
    /// own operation and nothing more: a NaN result is some NaN, not necessarily x86's
    /// (deusex-web issue 15: NaN bits aren't kept). wasm.rs keeps x86's, for the JIT's
    /// byte-for-byte check against the interpreter.
    FAdd,
    FSub,
    FMul,
    // irsimd: divss, divps (jit_supported keeps them out of the JIT's regions for now).
    /// Single-precision a / b, as FAdd (x / 0 is a signed infinity, 0 / 0 and inf / inf the
    /// default NaN).
    FDiv,
    /// Single-precision ordered compares on the bit patterns, 1 or 0: a == b, a < b, a <= b
    /// (each false on a NaN), and unordered (either is a NaN).
    FEq,
    FLt,
    FLe,
    FUno,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exit {
    pub kind: u32,
    pub at: u32,
    pub count: u32,
    pub pc: V,
    pub frame: u32,
    pub next: u32,
    /// Tracked arithmetic flags (iced `RflagsBits`) this exit may observe; 0 when none.
    pub flags: u32,
    /// True for the fallback exit of an incomplete jump table (e.g., an unbounded table whose
    /// inline target list was trimmed against a suspected neighbour, or whose cross-function
    /// unkept targets go through the dispatcher): `facts.rs::table_default` must treat this
    /// exit as reachable, not dead.
    pub incomplete: bool,
    pub state: [V; NP],
}

/// Interpret on at `pc` (`at` was an ordinary instruction).
pub const EXIT_NEXT: u32 = runtime::exit_kind::EXIT_NEXT;
/// The jump at `at` goes to `pc`.
pub const EXIT_JUMP: u32 = runtime::exit_kind::EXIT_JUMP;
/// A fallback instruction changed control flow (the host keeps its Flow).
pub const EXIT_FLOW: u32 = runtime::exit_kind::EXIT_FLOW;
/// The call at `at` calls `pc`, returning to `next` (the host pushes `next`).
pub const EXIT_CALL: u32 = runtime::exit_kind::EXIT_CALL;
/// The `ret` at `at` returned to `pc` (already popped).
pub const EXIT_RET: u32 = runtime::exit_kind::EXIT_RET;
/// A function with `Region::entries` (tc) was entered at an address none of them is: `pc` is it.
/// (5 to 8 are front.rs's EXIT_POLL, EXIT_SMC, EXIT_NOTE and EXIT_MODE, which the JIT's regions
/// use; tc's kinds are numbered apart from them.)
pub const EXIT_ENTRY: u32 = runtime::exit_kind::EXIT_ENTRY;
/// tc's flavour only: a call returned to `pc`, not its return address, or a divide error's
/// handler goes on at `pc` (Op::DivError); out as EXIT_RET would (`pc` is where to go on), the
/// runtime marking the unwind (runtime tcir.rs, issue 2433).
pub const EXIT_UNWIND: u32 = runtime::exit_kind::EXIT_UNWIND;
/// tc: the instruction at `pc` starts a block of the function and the compiled code doesn't run
/// it (a trap): the runtime runs it in the interpreter, as Rust mode's translation gap does, and
/// goes on where that ends. (EXIT_NEXT there would dispatch straight back into the function.)
pub const EXIT_GAP: u32 = runtime::exit_kind::EXIT_GAP;
/// tc: the instruction at `pc` is a trap (int3, int1, ud2, hlt, int n; a retf to another code
/// segment), which the compiled code leaves to the runtime as Rust mode's translation gap
/// does: the state written back, it calls `tcir_trap(st, pc)`, which does what the
/// interpreter's step there does (the `interp-unimplemented` report and panic, or the
/// instruction run), and leaves with the exit it returns. llvm.rs turns it into that call: the
/// kind never reaches the runtime.
pub const EXIT_TRAP: u32 = runtime::exit_kind::EXIT_TRAP;
/// tc: the program rewrote the instruction at `pc` (front::Formed::with_checks): its code bytes
/// aren't the ones the compiled code was made from. The runtime runs it in the interpreter, as
/// for EXIT_GAP, and counts it (runtime ircount::guard).
pub const EXIT_GUARD: u32 = runtime::exit_kind::EXIT_GUARD;
/// tc: a jump, a fall-through or a call's return to `pc`, a block of another chunk of the same
/// split function (front::Formed::with_chunks, `Region::chunks`). No function returns it: the
/// LLVM back end makes it a tail call of that chunk (llvm_chunk.rs), or a return of that
/// address with `EXIT_RET` where it can't (the module for every target, a sibling that isn't
/// lowered, an interrupt wanted): up to the trampoline, as Rust mode's `goto` there. The JIT's
/// back ends never see it.
pub const EXIT_CHUNK: u32 = runtime::exit_kind::EXIT_CHUNK;

/// An edge to a block of the region, with its arguments. `count`: the guest instructions run in
/// this block up to and including the branch. A back edge has `poll`: the exit taken instead
/// every so often (the host's interrupt, preemption and thread-yield checks), with the flags in
/// its `state` materialised even where `args` leave them dead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub to: B,
    pub args: [V; NP],
    pub count: u32,
    pub poll: Option<Box<Exit>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Block(Edge),
    Out(Exit),
}

/// A guest call the region doesn't run inline. The state (`exit.state`) is written back first;
/// `exit.pc` is the callee. With `cont` (tc), the host pushes `exit.next`, runs the callee on the
/// state struct and returns the address it returned to: `exit.next` goes on in block `cont`, whose
/// parameters are read back from the state struct; any other address leaves the region with
/// `EXIT_RET` and that pc, the state struct as the callee left it (an unwind, longjmp). Without
/// `cont`, the region exits with `EXIT_CALL` (the JIT).
/// Which result of an `Op::Div`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DivPart {
    Ok,
    Quot,
    Rem,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub conv: Conv,
    /// Bytes the callee pops past its return address (`ret n`), when known.
    pub stack_adj: Option<u32>,
    pub exit: Exit,
    pub cont: Option<B>,
    /// The normal continuation kills all modeled arithmetic flags before
    /// any read, fault check or exit. Other return addresses can use them.
    pub flags_dead: bool,
    /// The only modeled arithmetic bit live at the normal continuation
    /// is CF (e.g. an INC or DEC before a branch back to another call).
    pub flags_carry_only: bool,
    /// tc: the exit kind back at the return address when `cont` is none: `EXIT_NEXT`, or
    /// `EXIT_RET` when a sibling chunk's block starts there (front::Formed::with_siblings),
    /// `EXIT_CHUNK` with front::Formed::with_chunks.
    pub after: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// Block parameter k (0..NP).
    Param(u32),
    Const(u32),
    /// The 32-bit word of the state struct at this offset.
    LoadState(u32),
    StoreState(u32, V),
    Bin(Bin, V, V),
    /// True if the value is in any of the (start, length) intervals, modulo 2^32.
    /// Keep the tests together so a back end can skip them all on a span miss.
    InRanges(V, Box<[(u32, u32)]>),
    Eqz(V),
    Popcnt(V),
    /// The single (bits) truncated to a signed i32, saturating; NaN is 0 (wasm's
    /// `i32.trunc_sat_f32_s`). x86's out-of-range result is the front end's.
    F32ToI32(V),
    /// The single (bits) rounded to an integer, to nearest with ties to even (MXCSR's reset
    /// rounding), then as F32ToI32. tc only (cvtps2dq, cvtps2pi, cvtss2si).
    F32ToI32Near(V),
    /// irsimd: the bytes of `val` whose byte in `mask` has its top bit set, stored at `addr`
    /// (maskmovq, maskmovdqu: a dword each, runtime `tcir_maskmov`). tc only.
    MaskMov {
        addr: V,
        val: V,
        mask: V,
    },
    /// A sequentially consistent fence (mfence where Rust mode emits one: TC_ATOMICS, codegen
    /// misc.rs). tc only.
    Fence,
    /// tc's counted build (TC_IR_COUNT): the guest instructions of the straight run of code
    /// from here to the next instruction that can leave (a call, a divide, a helper, an exit),
    /// that one included, by how they run: [inline, through a runtime helper]. Added to the
    /// runtime's executed-instruction counters (`tcir_count`, runtime ircount.rs). No value.
    Count([u32; 2]),
    /// tc coverage (`TC_COVERAGE=1` / `TC_COVERAGE=counts`): marks guest block `idx` in the
    /// module's coverage array. When `tick == 0`, stores 1 (`TC_COVERAGE=1`); when `tick > 0`,
    /// saturating-increments the byte up to 255 and charges `tick` guest instructions to
    /// `tcir_cov_tick` (`TC_COVERAGE=counts`). No value.
    Cov {
        idx: u32,
        tick: u32,
    },
    /// The value: guest memory's `size` bytes at `addr` before an atomic swap with `val`
    /// (xchg with memory where Rust mode makes it atomic, TC_ATOMICS: runtime
    /// Memory::atomic_swap through `tcir_xchg`). tc only.
    Swap {
        size: u8,
        addr: V,
        val: V,
    },
    /// irops: the value: `in` from this port in Windows code (runtime::port_in, through
    /// `tcir_port_in`, the helper Rust mode calls). tc only.
    PortIn(V),
    /// irops: the value: guest memory's `size` bytes at `addr` before a lock-prefixed add, sub,
    /// and, or or xor (`op`, runtime::tcir::LOCKED_*) of `val` into them, done atomically (TC_ATOMICS:
    /// Rust mode's gen_locked CAS loop, through `tcir_locked`). tc only.
    Locked {
        op: u32,
        size: u8,
        addr: V,
        val: V,
    },
    /// irops: cmpxchg with memory: the value is guest memory's `size` bytes at `addr`; they
    /// become `new` if they were `expect` (both zero-extended). `locked` (a lock prefix under
    /// TC_ATOMICS): a compare-and-swap, Rust mode's gen_locked, through `tcir_cmpxchg`; else a
    /// load and, on a match only, a store, as Rust mode's codegen/misc.rs. tc only.
    CmpXchg {
        locked: bool,
        size: u8,
        addr: V,
        expect: V,
        new: V,
    },
    /// irops: cmpxchg8b: as CmpXchg with 8 bytes, `expect` and `new` low half first; the value
    /// is the old low half, `CmpXchg8Hi` of it the high one. tc only.
    CmpXchg8 {
        locked: bool,
        addr: V,
        expect: [V; 2],
        new: [V; 2],
    },
    CmpXchg8Hi(V),
    /// The i32 as a single (bits), rounded to nearest even (Rust's `as f32`).
    I32ToF32(V),
    /// c ? a : b
    Select(V, V, V),
    /// x86's division of the 64-bit `hi:lo` by `d` (div and idiv's edx:eax / src32), signed
    /// or not: `DivPart::Ok` is 1 where it is defined (d != 0 and the quotient fits 32 bits),
    /// else 0; `Quot` and `Rem` are its quotient and remainder there. Never traps: where it is
    /// undefined, `Quot` and `Rem` are unspecified (the front end leaves before using them).
    Div {
        signed: bool,
        part: DivPart,
        hi: V,
        lo: V,
        d: V,
    },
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
    /// A spin check at a loop head that may wait for another thread with no call in it (tc's
    /// func::spin_heads, as Rust mode's `runtime::spin_wait()`, which hands the turn over):
    /// true, every time round (a loop with `pause`, or a read-only self-loop); false, every
    /// 4096th time, by a count from 0 at the function's entry that its loops share. tc only
    /// (`tcir_spin`).
    Spin(bool),
    /// A loop barrier at the head of a loop another thread may wait on or watch (tc's
    /// func::barrier_heads, as Rust mode's `runtime::loop_barrier()`), the head block's first
    /// op, before any spin check: a compiler barrier, so no guest memory access is forwarded,
    /// hoisted or sunk across it (the loop's reads and writes happen in memory each time
    /// round), then a safepoint: one load of the runtime's request word
    /// (`tcir_safepoint_requests`) and, when it isn't 0, a call that returns
    /// (`tcir_safepoint`: a suspended thread waits there). It reads and writes no guest CPU
    /// state. A pass that replaces a loop's body, or carries guest memory across its head,
    /// declines at a block that starts with one. No value. tc only.
    Barrier,
    /// The value: rdtsc's low 32 bits from one reading of the counter (runtime::rdtsc, as Rust
    /// mode's `rdtsc()`); `RdtscHi` takes the same reading's high 32 bits. tc only
    /// (`tcir_rdtsc`).
    Rdtsc,
    /// The value: the high 32 bits of the reading that `Rdtsc` op `V` (earlier in the block) took.
    RdtscHi(V),
    /// irops: the value: eax after aaa, aas, daa or das (`op`: runtime BCD_AAA ..) on `eax`
    /// and the flags word `flags`, the instruction at guest `at` (runtime ops/bcd.rs, which
    /// notes each execution: AF isn't modelled). `BcdHi` takes the same call's flags. tc only
    /// (`tcir_bcd`).
    Bcd {
        op: u32,
        eax: V,
        flags: V,
        at: u32,
    },
    /// The value: the flags word from the `Bcd` op `V` (earlier in the block).
    BcdHi(V),
    /// The value: a runtime function of a single's bits (`RtF32`). tc only (its `tcir_*` extern).
    RtF32(RtF32, V),
    // irsimd: sqrtss, sqrtps (tc only).
    /// The value: the single's square root (bits), round to nearest, by SSE's NaN rules as
    /// Bin::FAdd's: a NaN comes back quiet, a negative non-zero gives the default NaN
    /// 0xffc0_0000, -0 stays -0 (Intel SDM vol. 2B SQRTSS; runtime interp_isa.rs Sqrtss).
    /// llvm.rs: any NaN (Bin::FAdd).
    F32Sqrt(V),
    /// ldmxcsr of the value: writes `ctx.cpu.mxcsr` and reports unmodelled modes (`tcir_ldmxcsr`).
    Ldmxcsr(V),
    /// stmxcsr: reads `ctx.cpu.mxcsr` (`tcir_stmxcsr`, F7).
    Stmxcsr,
    /// One unaligned 16-byte guest access, as in interp_isa::xget/xset.
    /// The base address wraps at 32 bits once, before accessing any lane.
    /// Load128 returns dword 0, with the rest read through PackedLane. tc only.
    Load128(V),
    /// Eight bytes at the address as one access (movq, movlps, movhps, movsd, their pd forms): dword
    /// 0, with dword 1 read through PackedLane. tc only.
    Load64(V),
    /// One unaligned eight-byte store at the wrapped base address, low dword first.
    Store64(V, [V; 2]),
    Store128(V, [V; 4]),
    // irsimd: the packed integer and floating-point forms (tc only).
    /// A packed operation on two registers' dwords, `a` the destination's: all four (`wide`:
    /// xmm), or the first two (mm; the others are ignored). The value: the result's dword 0;
    /// `PackedLane` takes the others.
    Packed {
        op: Packed,
        wide: bool,
        a: [V; 4],
        b: [V; 4],
    },
    /// The value: dword `lane` (1-3; 1 for mm) of the result of `Packed` or `Load128` op `of` (earlier in
    /// the block).
    PackedLane {
        of: V,
        lane: u8,
    },
    /// The value: 1 or 0 by a compare (`Bin::FEq`, `FLt`, `FLe`, `FUno`) of two doubles given
    /// by their halves: [a low, a high, b low, b high]. tc only (cmppd).
    FCmp64(Bin, [V; 4]),
    /// The x87 environment or state image at guest address `V` (fnstenv, fldenv, fnsave,
    /// frstor): the x87 locals go to the runtime CPU, runtime fpu.rs's Context method runs on it
    /// (the one Rust mode's codegen/fpu.rs calls), and the locals come back. tc only
    /// (`tcir_fpu_image`: a helper call, as in Rust mode).
    FpuImage(FpuImage, V),
    /// A divide error at the div/idiv `at` when `bad` is nonzero, as Rust mode delivers it (tc
    /// func.rs func_divide_error): `state` and the x87/vector locals go to the runtime CPU and
    /// `tcir_divide_error(st, at, next, y, op)` calls Context::divide_error. Its result: `next`,
    /// the state (the handler's, or the truncated quotient and remainder written with no
    /// handler) comes back and the block carries on, the front end selecting the state
    /// struct's registers and flags where `bad`; any other address, the function leaves with
    /// EXIT_UNWIND there. `y`: the divisor (operand size, zero-extended); `op`: the operand size
    /// in bytes, bit 8 set for idiv. tc only.
    DivError {
        bad: V,
        y: V,
        op: u32,
        at: u32,
        next: u32,
        state: [V; NP],
    },
    /// irops: `rep movs` (`movs`; the source through segment register `seg`, its number in the
    /// instruction encoding) or `rep stos` of `size`-byte elements: `state` goes to the state
    /// struct and `tcir_rep_movs` or `tcir_rep_stos` runs the whole instruction on it, as Rust
    /// mode does (Context::rep_movs32, rep_stos32): one bulk copy where the element loop would
    /// do the same, and the note of code copied to run elsewhere (runtime code_copy.rs). esi,
    /// edi and ecx come back in the state struct; no other register and no flag changes. A
    /// guest fault part way leaves the state as those functions have it. tc only.
    RepStr {
        movs: bool,
        size: u8,
        seg: u8,
        state: [V; NP],
    },
    /// Flat DOS programs (front_dos.rs): the value of runtime's `tcir_dos(st, id, a, b)`
    /// (runtime tcir_dos.rs names the operations). With `state`, that goes to the state struct
    /// first, and the front end reads it back after. tc only.
    Dos {
        id: u32,
        a: V,
        b: V,
        state: Option<Box<[V; NP]>>,
    },
    /// Flat DOS programs: 1 while an interrupt is requested (runtime::interrupt::max_depth()
    /// is 0). tc only.
    DosDue,
    /// Flat DOS programs: the base of this selector (runtime::dos::seg_base_of). tc only.
    SegBase(V),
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

// irsimd:
/// `Op::Packed`'s operation (Intel SDM vol. 2B, by the mnemonic; runtime ops/mmx.rs). `B` lanes
/// are bytes, `W` words, `D` dwords.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Packed {
    /// Four singles, each lane as Bin::FAdd and F32Sqrt (llvm.rs: any NaN, as there). SqrtPs
    /// uses only the source (b).
    AddPs,
    SubPs,
    MulPs,
    DivPs,
    SqrtPs,
    /// cmpps by its predicate (0-7: eq, lt, le, unord and their negations): each lane all ones
    /// or 0, as Bin::FEq .. FUno on the lanes (and Eqz for the negations).
    CmpPs(u8),
    /// minps, maxps: a < b ? a : b and b < a ? a : b on each lane, so `b` when either is a NaN
    /// or both are zeros (Intel SDM vol. 2B MINPS).
    MinPs,
    MaxPs,
    /// pmullw, pmulhw, pmulhuw: the low 16 bits of each word pair's product, or the high 16 of
    /// the signed or unsigned one.
    MulLW,
    MulHW,
    MulHUW,
    /// punpcklbw, punpcklwd (false) and punpckhbw, punpckhwd (true): the bytes or words of
    /// the low or high half of each operand interleaved, a's first.
    UnpackB(bool),
    UnpackW(bool),
    /// cvtps2dq (true: to nearest even) and cvttps2dq (false: truncated): `b`'s singles as
    /// dwords, 0x80000000 for a NaN or a magnitude of 2^31 and above (front.rs `cvt` on the
    /// lanes, range select included).
    CvtPs2Dq(bool),
    /// cvtdq2ps: `b`'s dwords as singles, to nearest even (as Op::I32ToF32 on the lanes).
    CvtDq2Ps,
    /// pand, por, pxor, pandn (!a & b) and the ps and pd forms, which are the same on the bits;
    /// paddd, psubd: wrapping dwords.
    And,
    Or,
    Xor,
    AndN,
    AddD,
    SubD,
    /// psllq, psrlq by the low qword of b. Counts >= 64 zero every lane.
    ShlQ,
    ShrQ,
    /// paddb, psubb: wrapping.
    AddB,
    SubB,
    /// paddsb, psubsb: signed saturation.
    AddSB,
    SubSB,
    /// paddusb, psubusb, paddusw: unsigned saturation.
    AddUB,
    SubUB,
    AddUW,
    /// pavgb, pavgw: (a + b + 1) >> 1, unsigned, no overflow.
    AvgB,
    AvgW,
    /// pminub, pmaxub.
    MinUB,
    MaxUB,
    /// pcmpeqb, pcmpeqw, pcmpgtb, pcmpgtw (signed): all ones or 0.
    EqB,
    EqW,
    GtB,
    GtW,
    /// packsswb, packuswb: `a`'s signed words to bytes, saturated signed or unsigned, then
    /// `b`'s.
    PackSS,
    PackUS,
    /// pmaddwd: the signed word products of each dword, added (wrapping: only four 0x8000 do).
    MaddW,
    /// psadbw: per 8 bytes, the sum of |a - b| of the unsigned bytes, in 16 bits, the rest 0.
    SadB,
    /// tc only, from here on (front.rs `packed`): the word, dword and qword forms that the
    /// other back ends compute on the dword lanes.
    /// paddw, psubw: wrapping words.
    AddW,
    SubW,
    /// paddsw, psubsw: signed saturation; psubusw: unsigned.
    AddSW,
    SubSW,
    SubUW,
    /// pmaxsw, pminsw.
    MaxSW,
    MinSW,
    /// psllw, psrlw, psraw and pslld, psrld, psrad by the low qword of b (an immediate count
    /// is that qword as constants). A count past 15 or 31 zeros every lane of the logical
    /// ones and fills every lane of the arithmetic ones with its sign.
    ShlW,
    ShrW,
    SarW,
    ShlD,
    ShrD,
    SarD,
    /// packssdw: `a`'s signed dwords to words, saturated, then `b`'s.
    PackSD,
    /// pcmpeqd, pcmpgtd (signed): all ones or 0.
    EqD,
    GtD,
    /// paddq, psubq: wrapping qwords.
    AddQ,
    SubQ,
    /// pshufw (wide=false), pshuflw (wide=true, hi=false), pshufhw (wide=true, hi=true):
    /// shuffle the four 16-bit words of the low (or high) 64-bit half of `b` by `imm8`.
    ShufW(bool, u8),
    /// movmskps, movmskpd, pmovmskb: the top bit of each of `b`'s singles, doubles or bytes,
    /// lane i's as bit i of the result (Intel SDM vol. 2B MOVMSKPS, MOVMSKPD, PMOVMSKB; runtime
    /// sse.rs movmskps, movmskpd, ops/mmx.rs pmovmskb). The result is that one integer (no
    /// `PackedLane` reads it) and `a` is not read. The first two on xmm only.
    MaskPs,
    MaskPd,
    MaskB,
}

impl Packed {
    /// Whether the operation is a sign mask (`MaskPs`, `MaskPd`, `MaskB`): its result is one
    /// integer, as a `Bin`'s, not a vector.
    pub fn is_mask(self) -> bool {
        matches!(self, Packed::MaskPs | Packed::MaskPd | Packed::MaskB)
    }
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
    /// tc only: fld / fst m64 at this guest address, as one unaligned access. The
    /// exact lowering quiets signaling NaNs. A pop after a store is a separate op.
    LoadF64(V),
    StoreF64(V),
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
    /// Push the 80-bit value with these mantissa halves and sign|exponent word (fld m80),
    /// as runtime fpu.rs f80_to_f64 computes it (tc only).
    PushF80(V, V, V),
    /// fpatan's first step: st(1) = atan2(st(1), st(0)) by the host's libm, as the
    /// interpreter's f64::atan2 (tc only); the pop follows.
    Patan,
    /// f2xm1, fscale, fyl2x and fyl2xp1's first step, by runtime x87_fns.rs (`X87Rt`) through
    /// its extern, so the bits are the interpreter's (tc only).
    Rt(X87Rt),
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
    /// fdivr). Leaves condition codes untouched. tc uses FP64 and the browser
    /// JIT uses the region's X87Mode.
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
    // irsimd: fxam, fprem, fprem1 (tc only).
    /// The value: fxam's condition codes for st(0) (runtime fpu.rs FPU::examine_st0): its
    /// class as an 80-bit register holds the double (a double's subnormal is Normal there),
    /// C1 its sign; for an empty stack (top 8) C3|C0, C1 the sign of physical register 0's
    /// stale contents, st[0]. The front end stores it in S_FCC.
    Xam,
    /// fprem (`false`) or fprem1 (`true`): st(0) = the partial remainder of st(0) by st(1);
    /// the value: the condition codes (runtime fpu.rs FPU::remainder, native-exact) through
    /// `tcir_fprem` and `tcir_fprem_cc`. The front end stores them in S_FCC.
    Prem(bool),
    // irsimd: fcomi, fucomi (and their popping forms), fcmovcc (tc only).
    /// The value: st(0) compared with st(i) as flag bits, as runtime sse.rs ucomi (fcomi,
    /// fucomi): ZF|PF|CF (0x45) unordered, CF (1) less, ZF (0x40) equal, 0 greater. The front
    /// end merges them into the flags (OF SF cleared, the rest kept) and pops for fcomip.
    Comi(u32),
    /// st(0) = st(i) when the condition (non-zero) holds (fcmovcc; st(i) past the end is
    /// st[7], as FPU::get).
    Cmov(V, u32),
}

/// Scalar SSE2 double ops on the low 64 bits of XMM registers in the state struct (S_XMM; the
/// front end reloads lanes it holds after one), as the interpreter's (runtime interp_isa.rs sse:
/// f64 arithmetic, round to nearest, x86's NaN rules from issue 2278). llvm.rs gives a NaN
/// result of Add/Sub/Mul/Div/Sqrt, ToF32 and an F32 source some NaN, not necessarily x86's
/// (Bin::FAdd); what a NaN operand decides stays x86's: Min/Max's choice, Cmp's flags, ToI32's
/// 0x8000_0000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sd {
    /// xmm(d)'s low double = op(it, the source); its high 64 bits are untouched. Add/Sub/Mul/
    /// Div: a NaN result takes x86's bits (Intel SDM vol. 1 table 4-7, as X87::Arith): the
    /// destination quiet if it is a NaN, else the source quiet, else the default NaN
    /// 0xfff8_0000_0000_0000. Min/Max: d < s ? d : s / d > s ? d : s (so the source when either
    /// is a NaN or both are zeros: SDM vol. 2B MINSD, MAXSD). Sqrt: the source's square root, a
    /// NaN quiet, the default NaN for a negative non-zero. Mov: the source as is.
    Arith(SdOp, u32, SdSrc),
    /// Arith on xmm(d)'s high double, the low 64 bits untouched: the source's high double for
    /// `SdSrc::Xmm(k)` (xmm(k)'s bits 64-127), as given for Mem and I32. tc only (addpd ..
    /// sqrtpd, cvtdq2pd: Arith then ArithHi, the sources read first).
    ArithHi(SdOp, u32, SdSrc),
    /// The value: ucomisd/comisd's flags bits comparing xmm(d)'s low double with the source,
    /// as runtime sse.rs ucomi: ZF|PF|CF (0x45) unordered, CF (1) less, ZF (0x40) equal, 0
    /// greater. The front end merges them into the flags word, OF and SF cleared.
    Cmp(u32, SdSrc),
    /// The value: the source rounded to an i32, to nearest (ties to even) when `true`, else
    /// toward zero; the "integer indefinite" 0x8000_0000 when that is out of range or NaN
    /// (runtime sse.rs cvt_i32: cvtsd2si, cvttsd2si).
    ToI32(SdSrc, bool),
    // irsimd: cvtsd2ss, cvtpd2ps (tc only).
    /// The value: the source narrowed to a single's bits, to nearest even (MXCSR isn't
    /// modelled); a NaN comes back quiet with its sign and its payload's top 22 bits (Intel SDM
    /// vol. 1, 4.8.3.4; runtime interp_isa.rs Cvtsd2ss).
    ToF32(SdSrc),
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
    // irsimd: cvtss2sd, cvtps2pd (tc only).
    /// The single with these bits, widened (exact; a NaN comes back quiet, its payload kept).
    F32(V),
}

/// X87::Rt's step (runtime x87_fns.rs; the interpreter's interp_isa.rs fpu calls the same).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum X87Rt {
    /// st(0) = 2^st(0) - 1 (`tcir_f2xm1`).
    F2xm1,
    /// st(0) = st(0) * 2^trunc(st(1)) (`tcir_fscale`).
    Scale,
    /// st(1) = st(1) * log2 st(0) (`tcir_fyl2x`); the pop follows.
    Yl2x,
    /// st(1) = st(1) * log2(st(0) + 1) (`tcir_fyl2xp1`); the pop follows.
    Yl2xp1,
}

/// Op::RtF32's function: runtime sse.rs's, called through its extern so the bits are the
/// interpreter's on every target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RtF32 {
    /// rcpss's approximate reciprocal (Intel's tables: `tcir_rcpss`).
    Rcp,
    /// rsqrtss's approximate reciprocal square root (`tcir_rsqrtss`).
    Rsqrt,
}

/// Op::FpuImage's operation; `true`: the 32-bit operand size's 28/108-byte image (else the
/// 16-bit one's 14/94 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FpuImage {
    Stenv(bool),
    Ldenv(bool),
    Save(bool),
    Rstor(bool),
    // irsimd: fxsave, fxrstor's 512-byte image (x87, MMX, xmm0-7, MXCSR): operation words 8, 9.
    FxSave,
    FxRstor,
    // fxtract, fbld, fbstp (the runtime's, on the state written back): 16, 17, 18.
    Xtract,
    Bld,
    Bstp,
    /// Sync deferred MMX-mode transition and dirty-slot bitmask to `ctx.cpu.fpu` before a
    /// state-image save (`fnsave`/`fnstenv`/`fxsave`): `0x100 | (mask << 16)`.
    MmxSync(u8),
}

impl FpuImage {
    /// `tcir_fpu_image`'s operation word: bits 0-1 the operation in the order above, bit 2 the
    /// 32-bit image; fxsave 8, fxrstor 9.
    pub fn code(self) -> u32 {
        let (k, wide) = match self {
            FpuImage::Stenv(w) => (0, w),
            FpuImage::Ldenv(w) => (1, w),
            FpuImage::Save(w) => (2, w),
            FpuImage::Rstor(w) => (3, w),
            FpuImage::FxSave => return 8,
            FpuImage::FxRstor => return 9,
            FpuImage::Xtract => return 16,
            FpuImage::Bld => return 17,
            FpuImage::Bstp => return 18,
            FpuImage::MmxSync(mask) => return 0x100 | ((mask as u32) << 16),
        };
        k | (wide as u32) << 2
    }
}

/// X87::Un's operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FUn {
    Chs,
    Abs,
    Sqrt,
    /// frndint: by the control word's RC (runtime fpu.rs round); a NaN quieted.
    Round,
    /// fsin, fcos: the host's libm, as the interpreter's f64::sin, f64::cos (tc only: the
    /// wasm JIT has no libm).
    Sin,
    Cos,
    /// fptan's first step (st(0) = tan st(0)): the host's libm tan, as f64::tan (tc only).
    Tan,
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
    /// tc only: m64 at this guest address, as one unaligned access.
    Mem64(V),
    /// A double's low and high halves, as they are in memory.
    F64(V, V),
    /// An integer (fiadd .. ficom's m16int/m32int, sign-extended to 32 bits), converted
    /// exactly (runtime interp_isa.rs: `get_int(..) as f64`).
    I32(V),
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
                // irsimd:
                | X87::Xam
                | X87::Prem(_)
                | X87::Comi(_)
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
    /// A chunk of a split tc function. A call to its own PC may enter
    /// with live flags from another chunk.
    pub split: bool,
    /// tc, a chunk lowered with front::Formed::with_chunks: each block of its sibling chunks
    /// and the entry of the chunk it is in (the name of that chunk's function), for the
    /// `EXIT_CHUNK` exits. Empty otherwise.
    pub chunks: std::collections::HashMap<u32, u32>,
    /// With `chunks`: the whole function's entry.
    pub whole: u32,
    pub blocks: Vec<Block>,
    /// Local slots used (`LoadSlot`/`StoreSlot` indices are below this).
    pub slots: u32,
    /// Inline-call frames: frame id -> the return addresses of the calls run inline, outermost
    /// first (frame 0 is the region's own level, with none).
    pub frames: Vec<Vec<u32>>,
    /// A whole function's entry points (tc): (guest pc, block). Empty: block 0 is the only entry
    /// (the JIT). Otherwise the region takes the entry pc as an argument and starts at its block,
    /// with that block's parameters from the state struct; an entry pc not listed leaves with
    /// `EXIT_ENTRY`.
    pub entries: Vec<(u32, B)>,
    /// tc: the instructions left to an interpreter step (front.rs `Formed::stepped`). An
    /// `EXIT_TRAP` at one of them comes back, by dispatch.
    pub stepped: std::collections::HashSet<u32>,
    /// The control words its x87 ops are emitted for (front.rs lower_cfg).
    pub x87: X87Mode,
    /// A flat DOS program's function (front_dos.rs): calls pass the flags both ways, and the
    /// back end leaves out the Windows-only call shapes.
    pub dos: bool,
    /// True if any instruction in the region writes the direction flag (`cld`, `std`, `popf`,
    /// `popfd`, `iret`, `iretd`). Used by flat-DOS lowering (H72) so only functions that change
    /// `DF` force `writes_direction` on calls and exits.
    pub writes_df: bool,
    /// A real-mode 16-bit DOS function (front_real.rs): 16-bit segmented addressing, 16-bit
    /// `SS:SP` stack, full flag + DF preservation, VGA planar memory guards, and real-mode
    /// interrupts/divide errors.
    pub real: bool,
    /// tc: indices of `End::RepLoop` blocks in `blocks` (bounded short-count element loops for
    /// `rep movs` / `rep stos`, entered only with `1 <= ecx <= front::REP_INLINE`).
    pub rep_loops: Vec<B>,
    /// A `TC_HOOK` function: calls `tcir_entry_hook` at its primary entry before running its
    /// body, and is never inlined or bypassed by callers.
    pub hooked: bool,
    /// Number of `ret` instructions where `front.rs` dropped flags because ESP was unknown (H433).
    pub unknown_esp_rets: u32,
    /// True when `front.rs` lowered this region with `returns_flags == false`, so any remaining
    /// `x.flags != 0` on `EXIT_RET` marks a `may_be_intra` return (`push T; ret`).
    pub drop_ret_flags: bool,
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

impl Op {
    /// Lowered as a call to the runtime helper Rust mode uses, whatever the operands: in tc's
    /// static columns (`Region::helper_ops`) and the counted build's `HELPER` (`Op::Count`). A
    /// divide isn't: only its fault path calls (`Op::DivError`).
    pub fn is_helper(&self) -> bool {
        matches!(
            self,
            Op::Rdtsc
                | Op::Bcd { .. }
                | Op::RtF32(..)
                | Op::FpuImage(..)
                | Op::Swap { .. }
                | Op::Locked { .. }
                | Op::CmpXchg { locked: true, .. }
                | Op::CmpXchg8 { locked: true, .. }
                | Op::RepStr { .. }
                | Op::PortIn(_)
                | Op::Dos { .. }
                | Op::X87(X87::Rt(_) | X87::Prem(_))
                | Op::MaskMov { .. }
                | Op::Ldmxcsr(_)
                | Op::Stmxcsr
        )
    }
}

/// tc's coverage columns for one region (`Region::helper_ops`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HelperOps {
    /// Ops lowered as a call to the runtime helper Rust mode uses: rdtsc, rcp/rsqrt, f2xm1 ..
    /// fyl2xp1, fprem, the x87 images, the locked read-modify-writes, rep movs and rep stos,
    /// maskmov, ldmxcsr, divide errors.
    pub helpers: u32,
    /// Of `helpers`, the divide errors (`Op::DivError`, Context::divide_error in place).
    pub divide: u32,
    /// Of `helpers`, the traps (EXIT_TRAP: `tcir_trap`, the interpreter step's report in
    /// place).
    pub traps: u32,
    /// Exits for the interpreter to step one instruction where Rust mode has a translation gap
    /// (EXIT_GAP).
    pub steps: u32,
    /// Self-modified code guards (EXIT_GUARD): compares of code bytes the program rewrites,
    /// with an exit for the interpreter when they changed.
    pub guards: u32,
}

impl Region {
    /// tc's coverage columns (`HelperOps`).
    pub fn helper_ops(&self) -> HelperOps {
        let gap = |t: &Target| matches!(t, Target::Out(e) if e.kind == EXIT_GAP);
        let trap = |t: &Target| matches!(t, Target::Out(e) if e.kind == EXIT_TRAP);
        let guard = |t: &Target| matches!(t, Target::Out(e) if e.kind == EXIT_GUARD);
        let mut h = HelperOps::default();
        for op in self.blocks.iter().flat_map(|b| &b.ops) {
            match op {
                op if op.is_helper() => h.helpers += 1,
                Op::DivError { .. } => {
                    h.helpers += 1;
                    h.divide += 1;
                }
                Op::Br(t) | Op::BrIf(_, t) if trap(t) => {
                    h.helpers += 1;
                    h.traps += 1;
                }
                Op::Br(t) | Op::BrIf(_, t) if gap(t) => h.steps += 1,
                Op::Br(t) | Op::BrIf(_, t) if guard(t) => h.guards += 1,
                _ => {}
            }
        }
        h
    }
}

// ---- The state struct: Regs' first eight words, then flags and the exit's fields.
/// The FS segment base (runtime Regs::fs_base, the thread's TEB in Win32 code), read only: an
/// `fs:` operand's address adds it. Regs' own offset, so tc's state struct (the CPU itself) has
/// it in place; the JIT's host copies it in (lib.rs `exec`).
pub const S_FS: u32 = 44;
/// tc only: the segment registers' selectors, runtime Regs' cs, ds, es, fs, gs, ss (u16s from
/// here, after the GPRs), as three words: [cs | ds << 16, es | fs << 16, gs | ss << 16]. 32-bit
/// Windows code moves them (push/pop, mov, les ..) but addresses nothing through them (fs's
/// base is S_FS). The JIT's state struct has no such words.
pub const TC_SREGS: u32 = 32;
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
/// Nonzero once the region stored into a page of compiled code (wasm.rs, Options::code_map):
/// the host moves runtime::code_epoch on and clears it (lib.rs `exec`).
pub const S_CW: u32 = 84;
/// Chaining (chain.rs). The code epoch (8 bytes, runtime::code_epoch) a chain compares its
/// targets' last checks with: the host sets it before a region runs, and again after each call
/// out of one.
pub const S_EPOCH: u32 = 88;
/// The vector registers the state struct holds (front.rs Stats::xmm).
pub const S_HAVE: u32 = 96;
/// The transfers left before the chain comes back to the host (0: none is made).
pub const S_LEFT: u32 = 100;
/// The chain's open calls: their return addresses are S_RETS[..S_SP], outermost first.
pub const S_SP: u32 = 104;
/// The running region's index (lib.rs Jit::regions), which each region stores as it starts.
pub const S_CUR: u32 = 108;
/// The x87 operation the host runs for a region (wasm.rs X87_EXT): its operands' bits (f64), and
/// the result in S_X87A. After the chain's words: none of the state struct's fields overlap
/// (tests_state_layout.rs).
pub const S_X87A: u32 = 112;
pub const S_X87B: u32 = 120;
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
/// Reserved word below the chain's return address stack.
pub const S_FCWNOTE: u32 = 396;
/// The return addresses of a chain's open calls (S_SP).
pub const S_RETS: u32 = 400;
pub const RETS: u32 = 16;
/// The SSE control/status register (runtime CPU::mxcsr), copied in for regions that run stmxcsr.
pub const S_MXCSR: u32 = S_RETS + 4 * RETS;
pub const STATE_SIZE: u32 = (S_MXCSR + 4).next_multiple_of(16);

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

/// Checks the region's invariants: every block ends in exactly one terminator, values are defined
/// before use, edges name existing blocks.
pub fn verify(r: &Region) -> Result<(), String> {
    let nb = r.blocks.len() as u32;
    if let Some((pc, b)) = r.entries.iter().find(|&&(_, b)| b >= nb) {
        return Err(format!("entry {pc:#x} names block {b}"));
    }
    for (bi, b) in r.blocks.iter().enumerate() {
        let n = b.ops.len();
        if n == 0 || !b.ops[n - 1].is_terminator() {
            return Err(format!("block {bi} doesn't end in a terminator"));
        }
        let ok_v = |v: V, at: usize| (v as usize) < at;
        let fsrc_ok = |src: FSrc, at: usize| match src {
            FSrc::St(k) => k < 8,
            FSrc::F32(x) | FSrc::Mem64(x) => ok_v(x, at),
            FSrc::F64(x, y) => ok_v(x, at) && ok_v(y, at),
            FSrc::I32(x) => ok_v(x, at),
        };
        let sdsrc_ok = |src: SdSrc, at: usize| match src {
            SdSrc::Xmm(k) => k < 8,
            // irsimd: + F32.
            SdSrc::I32(x) | SdSrc::F32(x) => ok_v(x, at),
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
                Op::Spin(_)
                | Op::Barrier
                | Op::Rdtsc
                | Op::Stmxcsr
                | Op::Fence
                | Op::Count(_)
                | Op::Cov { .. }
                | Op::DosDue => true,
                Op::Swap { size, addr, val } => {
                    matches!(size, 1 | 2 | 4) && ok_v(*addr, i) && ok_v(*val, i)
                }
                Op::Locked {
                    op,
                    size,
                    addr,
                    val,
                } => {
                    *op <= runtime::tcir::LOCKED_XOR
                        && matches!(size, 1 | 2 | 4)
                        && ok_v(*addr, i)
                        && ok_v(*val, i)
                }
                Op::CmpXchg {
                    size,
                    addr,
                    expect,
                    new,
                    ..
                } => matches!(size, 1 | 2 | 4) && [addr, expect, new].iter().all(|&&v| ok_v(v, i)),
                Op::CmpXchg8 {
                    addr, expect, new, ..
                } => ok_v(*addr, i) && expect.iter().chain(new).all(|&v| ok_v(v, i)),
                Op::CmpXchg8Hi(x) => {
                    ok_v(*x, i) && matches!(b.ops.get(*x as usize), Some(Op::CmpXchg8 { .. }))
                }
                Op::RdtscHi(x) => ok_v(*x, i) && matches!(b.ops.get(*x as usize), Some(Op::Rdtsc)),
                Op::Bcd { eax, flags, .. } => ok_v(*eax, i) && ok_v(*flags, i),
                Op::BcdHi(x) => {
                    ok_v(*x, i) && matches!(b.ops.get(*x as usize), Some(Op::Bcd { .. }))
                }
                Op::RtF32(_, x) | Op::FpuImage(_, x) | Op::PortIn(x) => ok_v(*x, i),
                Op::DivError {
                    bad, y, op, state, ..
                } => {
                    matches!(op & 0xff, 1 | 2 | 4)
                        && op >> 9 == 0
                        && ok_v(*bad, i)
                        && ok_v(*y, i)
                        && state.iter().all(|&a| ok_v(a, i))
                }
                Op::RepStr {
                    size, seg, state, ..
                } => matches!(size, 1 | 2 | 4) && *seg < 6 && state.iter().all(|&a| ok_v(a, i)),
                Op::Dos { a, b, state, .. } => {
                    ok_v(*a, i)
                        && ok_v(*b, i)
                        && state.iter().flat_map(|s| s.iter()).all(|&a| ok_v(a, i))
                }
                Op::SegBase(x) => ok_v(*x, i),
                Op::FCmp64(b, v) => {
                    matches!(b, Bin::FEq | Bin::FLt | Bin::FLe | Bin::FUno)
                        && v.iter().all(|x| ok_v(*x, i))
                }
                // irsimd:
                Op::Load128(addr) | Op::Load64(addr) => ok_v(*addr, i),
                Op::Store64(addr, lanes) => ok_v(*addr, i) && lanes.iter().all(|x| ok_v(*x, i)),
                Op::Store128(addr, lanes) => ok_v(*addr, i) && lanes.iter().all(|x| ok_v(*x, i)),
                Op::Packed { op, wide, a, b } => {
                    use Packed::*;
                    (*wide
                        || !matches!(
                            op,
                            AddPs | SubPs
                                | MulPs
                                | DivPs
                                | SqrtPs
                                | CmpPs(_)
                                | MinPs
                                | MaxPs
                                | CvtDq2Ps
                                | CvtPs2Dq(_)
                                | MaskPs
                                | MaskPd
                        ))
                        && !matches!(op, CmpPs(8..))
                        && a.iter().chain(b).all(|x| ok_v(*x, i))
                }
                Op::MaskMov { addr, val, mask } => ok_v(*addr, i) && ok_v(*val, i) && ok_v(*mask, i),
                Op::PackedLane { of, lane } => {
                    ok_v(*of, i)
                        && match b.ops.get(*of as usize) {
                            Some(Op::Load128(_)) => *lane < 4,
                            Some(Op::Load64(_)) => *lane < 2,
                            Some(Op::Packed { op, wide, .. }) => {
                                !op.is_mask() && *lane < if *wide { 4 } else { 2 }
                            }
                            _ => false,
                        }
                }
                Op::LoadSlot(s) => *s < r.slots,
                Op::StoreSlot(s, x) => *s < r.slots && ok_v(*x, i),
                Op::StoreState(_, x)
                | Op::Eqz(x)
                | Op::Popcnt(x)
                | Op::F32ToI32(x)
                | Op::F32ToI32Near(x)
                | Op::I32ToF32(x)
                // irsimd:
                | Op::F32Sqrt(x)
                | Op::Ldmxcsr(x) => ok_v(*x, i),
                Op::InRanges(x, ranges) => ok_v(*x, i) && !ranges.is_empty(),
                Op::Bin(_, x, y) => ok_v(*x, i) && ok_v(*y, i),
                Op::Select(c, x, y) => ok_v(*c, i) && ok_v(*x, i) && ok_v(*y, i),
                Op::Div { hi, lo, d, .. } => ok_v(*hi, i) && ok_v(*lo, i) && ok_v(*d, i),
                Op::X87(X87::PushF32(x) | X87::LoadF64(x) | X87::StoreF64(x)) => ok_v(*x, i),
                Op::X87(X87::PushF64(x, y) | X87::PushI64(x, y)) => ok_v(*x, i) && ok_v(*y, i),
                Op::X87(X87::PushI32(x)) => ok_v(*x, i),
                Op::X87(X87::PushF80(x, y, z)) => ok_v(*x, i) && ok_v(*y, i) && ok_v(*z, i),
                Op::X87(X87::PushSt(k) | X87::SetSt(k) | X87::Xch(k)) => *k < 8,
                // irsimd:
                Op::X87(X87::Comi(k)) => *k < 8,
                Op::X87(X87::Cmov(c, k)) => ok_v(*c, i) && *k < 8,
                Op::X87(X87::Arith(_, d, src)) => *d < 8 && fsrc_ok(*src, i),
                Op::X87(X87::Com(src)) => fsrc_ok(*src, i),
                Op::Sd(Sd::Arith(_, d, src) | Sd::ArithHi(_, d, src) | Sd::Cmp(d, src)) => {
                    *d < 8 && sdsrc_ok(*src, i)
                }
                // irsimd: + ToF32.
                Op::Sd(Sd::ToI32(src, _) | Sd::ToF32(src)) => sdsrc_ok(*src, i),
                Op::X87(
                    X87::Pop
                    | X87::Patan
                    | X87::Rt(_)
                    | X87::Un(_)
                    | X87::St0F32
                    | X87::St0Lo
                    | X87::St0Hi
                    | X87::St0I16
                    | X87::St0I32
                    | X87::St0I64Lo
                    | X87::St0I64Hi
                    // irsimd:
                    | X87::Xam
                    | X87::Prem(_),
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

/// `r`, a copy of a function that the back end rewrote. An invariant that doesn't hold is a fault
/// in tc and stops it, in every build. (A function as it was lowered: tc's tcir.rs try_ir.)
pub fn verified(r: Region) -> Region {
    if let Err(why) = verify(&r) {
        panic!(
            "tc IR: a copy of the function at {:#x} is wrong: {why}",
            r.pc
        );
    }
    r
}
