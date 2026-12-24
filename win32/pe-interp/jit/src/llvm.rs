//! The LLVM IR back end (ahead of time; not used by the JIT at run time): a region -> one
//! textual-.ll function `i32 @r_<pc>(ptr %st, ptr %mem)`, the next guest pc. Block parameters
//! become phis, built from the edges. Guest memory and the state struct get distinct TBAA types.
//! Helpers are `extern "C"`: `jit_fallback(ptr st, i32 k) -> i32` (non-zero: the step changed
//! control flow), `jit_poll(ptr st) -> i32` (non-zero: take a back edge's poll exit) and
//! `jit_call(ptr st, ptr mem, i32 target, i32 ret) -> i32` (a call with a continuation: pushes
//! `ret`, runs the callee on the state struct, returns the address it returned to). Exits write
//! the block's own instruction count (the JIT's running total is wasm's). No bounds or overflow
//! checks.
//!
//! **tc functions** (`module_tc`; deusex-web traces/jit-NOTES.md "tc IR v1"): `i64 @t_<pc>(ptr %st,
//! ptr %mem, i32 %pc_in)` where `%st` is the Context's `CPU` itself (runtime: the GPRs, then the
//! flags at S_FLAGS, as ir.rs lays them out; nothing past them is touched), returning
//! `(kind << 32) | pc`. The entry switches to the block `Region::entries` names for it. A call
//! pushes its return address itself and calls the callee's C entry (`resolve` names it; else
//! `tcir_dispatch(ptr st, i32 target) -> i32`) on the same `%st`: no state is copied.
//! **Vector state** uses locals: %vx for xmm, %vs for mm, x87 TOP, condition codes and control
//! word. An outlined x87 window uses the CPU's XMM slots, with the caller copying the live
//! locals around the call. Acyclic routines with disjoint scalar paths can use the CPU's slots
//! throughout (TC_DIRECT_XMM). The x87 register slots (%vst) point into the CPU, but for
//! an entry that proved a fixed local depth (TC_DEPTH): that uses a local array, so LLVM can
//! promote individual slots across blocks. Local fields are copied in at entry and after each
//! call, out before calls and exits (vec_copy).

use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::*;

#[path = "llvm_indirect.rs"]
mod indirect;
pub use indirect::Indirect;

#[path = "llvm_abi.rs"]
mod abi;
#[path = "llvm_args.rs"]
mod args;
#[path = "llvm_check.rs"]
pub(crate) mod check;
#[path = "llvm_div.rs"]
mod division;
#[path = "llvm_entries.rs"]
mod entries;
pub use entries::handed;
#[path = "llvm_leaf.rs"]
mod leaf;
#[path = "llvm_predicate.rs"]
mod predicate;
#[path = "llvm_ranges.rs"]
mod ranges;
#[path = "llvm_recurrence.rs"]
mod recurrence;
#[path = "llvm_reduce.rs"]
mod reduce;
#[path = "llvm_repeat.rs"]
mod repeat;
#[path = "llvm_scan.rs"]
mod scan;
#[path = "llvm_shared.rs"]
mod shared;
#[path = "llvm_spill.rs"]
mod spill;
#[path = "llvm_trunc.rs"]
mod trunc;
#[path = "llvm_x87.rs"]
mod x87win;

pub const HEADER: &str = "declare i32 @jit_fallback(ptr, i32)\ndeclare i32 @jit_ext(ptr, i32)\ndeclare i32 @jit_poll(ptr)\ndeclare i32 @jit_call(ptr, ptr, i32, i32)\ndeclare i32 @tcir_dispatch(ptr, i32)\ndeclare void @tcir_spin()\ndeclare i64 @tcir_rdtsc()\ndeclare i32 @tcir_rcpss(i32)\ndeclare i32 @tcir_rsqrtss(i32)\ndeclare double @tcir_f2xm1(double)\ndeclare double @tcir_fscale(double, double)\ndeclare double @tcir_fyl2x(double, double)\ndeclare double @tcir_fyl2xp1(double, double)\ndeclare void @tcir_fpu_image(ptr, i32, i32)\ndeclare double @tcir_x87(i32, i32, double, double)\ndeclare void @tcir_fcw_note(i32)\ndeclare i32 @tcir_divide_error(ptr, i32, i32, i32, i32)\ndeclare i64 @tcir_trap(ptr, i32)\n@tcir_count = external global [5 x i64]\n@tcir_x87_pc_force = external global i16\ndeclare i32 @tcir_xchg(ptr, i32, i32, i32)\ndeclare i32 @llvm.ctpop.i32(i32)\ndeclare i32 @llvm.fptosi.sat.i32.f32(float)\ndeclare double @llvm.roundeven.f64(double)\ndeclare double @llvm.floor.f64(double)\ndeclare double @llvm.ceil.f64(double)\ndeclare double @llvm.trunc.f64(double)\ndeclare double @llvm.fabs.f64(double)\ndeclare i32 @llvm.fptosi.sat.i32.f64(double)\ndeclare i64 @llvm.fptosi.sat.i64.f64(double)\ndeclare double @llvm.sqrt.f64(double)\ndeclare double @llvm.sin.f64(double)\ndeclare double @llvm.powi.f64.i32(double, i32)\ndeclare double @llvm.cos.f64(double)\ndeclare double @tan(double)\ndeclare double @atan2(double, double)\ndeclare i64 @tcir_bcd(i32, i32, i32, i32)\ndeclare i32 @tcir_locked(ptr, i32, i32, i32, i32)\ndeclare i32 @tcir_port_in(i32)\ndeclare float @llvm.sqrt.f32(float)\ndeclare double @tcir_fprem(double, double, i32)\ndeclare i32 @tcir_fprem_cc(double, double, i32)\ndeclare void @tcir_ldmxcsr(i32)\ndeclare void @tcir_maskmov(ptr, i32, i32, i32)\ndeclare <8 x i8> @llvm.sadd.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.sadd.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.ssub.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.ssub.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.uadd.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.uadd.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <4 x i16> @llvm.uadd.sat.v4i16(<4 x i16>, <4 x i16>)\ndeclare <8 x i16> @llvm.uadd.sat.v8i16(<8 x i16>, <8 x i16>)\ndeclare <8 x i8> @llvm.usub.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.usub.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.umin.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.umin.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.umax.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.umax.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i16> @llvm.smin.v8i16(<8 x i16>, <8 x i16>)\ndeclare <16 x i16> @llvm.smin.v16i16(<16 x i16>, <16 x i16>)\ndeclare <8 x i16> @llvm.smax.v8i16(<8 x i16>, <8 x i16>)\ndeclare <16 x i16> @llvm.smax.v16i16(<16 x i16>, <16 x i16>)\ndeclare <8 x i32> @llvm.abs.v8i32(<8 x i32>, i1)\ndeclare i32 @llvm.vector.reduce.add.v8i32(<8 x i32>)\ndeclare i32 @tcir_cmpxchg(ptr, i32, i32, i32, i32)\ndeclare i64 @tcir_cmpxchg8b(ptr, i32, i64, i64)\ndeclare void @tcir_rep_movs(ptr, i32, i32)\ndeclare void @tcir_rep_stos(ptr, i32)\n";
pub const FOOTER: &str = "!0 = !{!\"jit tbaa\"}\n!1 = !{!\"state\", !0, i64 0}\n!2 = !{!1, !1, i64 0}\n!3 = !{!\"guest\", !0, i64 0}\n!4 = !{!3, !3, i64 0}\n";

// LLVM may choose any NaN. Only a NaN result needs the x86 payload
// rules (quiet the first NaN, else the second, else indefinite). Keep
// the ordinary result in an FP register until its next use.
const F32_RESULT: &str = r#"
define internal i32 @tcir_result32(float %r, i32 %x, i32 %y) alwaysinline {
  %ok = fcmp ord float %r, %r
  br i1 %ok, label %normal, label %fix, !prof !5
normal:
  %bits = bitcast float %r to i32
  ret i32 %bits
fix:
  %fixed = call i32 @tcir_nan32(i32 %x, i32 %y)
  ret i32 %fixed
}
define internal i32 @tcir_nan32(i32 %x, i32 %y) noinline cold {
  %ax = and i32 %x, 2147483647
  %ay = and i32 %y, 2147483647
  %nx = icmp ugt i32 %ax, 2139095040
  %ny = icmp ugt i32 %ay, 2139095040
  %qx = or i32 %x, 4194304
  %qy = or i32 %y, 4194304
  %dy = select i1 %ny, i32 %qy, i32 -4194304
  %dx = select i1 %nx, i32 %qx, i32 %dy
  ret i32 %dx
}
"#;

// One check for all lanes. The cold path selects the corrected payload
// only in lanes that actually produced NaN.
const F32X4_RESULT: &str = r#"
declare i1 @llvm.vector.reduce.or.v4i1(<4 x i1>)
define internal <4 x i32> @tcir_result4(<4 x float> %r, <4 x i32> %x, <4 x i32> %y) alwaysinline {
  %bits = bitcast <4 x float> %r to <4 x i32>
  %nan = fcmp uno <4 x float> %r, %r
  %any = call i1 @llvm.vector.reduce.or.v4i1(<4 x i1> %nan)
  %ok = xor i1 %any, true
  br i1 %ok, label %normal, label %fix, !prof !5
normal:
  ret <4 x i32> %bits
fix:
  %fixed = call <4 x i32> @tcir_nan4(<4 x i32> %bits, <4 x i32> %x, <4 x i32> %y)
  ret <4 x i32> %fixed
}
define internal <4 x i32> @tcir_nan4(<4 x i32> %r, <4 x i32> %x, <4 x i32> %y) noinline cold {
  %ax = and <4 x i32> %x, splat (i32 2147483647)
  %ay = and <4 x i32> %y, splat (i32 2147483647)
  %ar = and <4 x i32> %r, splat (i32 2147483647)
  %nx = icmp ugt <4 x i32> %ax, splat (i32 2139095040)
  %ny = icmp ugt <4 x i32> %ay, splat (i32 2139095040)
  %nr = icmp ugt <4 x i32> %ar, splat (i32 2139095040)
  %qx = or <4 x i32> %x, splat (i32 4194304)
  %qy = or <4 x i32> %y, splat (i32 4194304)
  %dy = select <4 x i1> %ny, <4 x i32> %qy, <4 x i32> splat (i32 -4194304)
  %dx = select <4 x i1> %nx, <4 x i32> %qx, <4 x i32> %dy
  %out = select <4 x i1> %nr, <4 x i32> %dx, <4 x i32> %r
  ret <4 x i32> %out
}
"#;

/// A whole module: HEADER, the regions, FOOTER.
pub fn module(regions: &[&Region]) -> String {
    let mut s = String::from(HEADER);
    for r in regions {
        emit(&mut s, r);
    }
    s += FOOTER;
    s
}

/// Select the x87 NaN (runtime sse.rs x87_nan64). Unsigned magnitude
/// orders quiet NaNs above signaling NaNs, then by payload, and both
/// above infinity. On a tie keep the sign only if both signs are set.
/// Invalid arithmetic without a NaN input uses the default negative NaN.
fn x87_nan(body: &mut String, me: &str, a: &str, b: &str) {
    let abs = i64::MAX;
    let inf = f64::INFINITY.to_bits() as i64;
    let quiet = 1i64 << 51;
    let default = i64::MIN | inf | quiet;
    let _ = writeln!(
        body,
        r#"  {me}am = and i64 {a}, {abs}
  {me}bm = and i64 {b}, {abs}
  {me}ag = icmp ugt i64 {me}am, {me}bm
  {me}bg = icmp ugt i64 {me}bm, {me}am
  {me}ab = and i64 {a}, {b}
  {me}t = select i1 {me}bg, i64 {b}, i64 {me}ab
  {me}pick = select i1 {me}ag, i64 {a}, i64 {me}t
  {me}mag = and i64 {me}pick, {abs}
  {me}has = icmp ugt i64 {me}mag, {inf}
  {me}q = or i64 {me}pick, {quiet}
  {me}nan = select i1 {me}has, i64 {me}q, i64 {default}"#
    );
}

/// FIST[P] can read the physical slot under any RC or consume a window's
/// SSA value under its guarded rounding mode.
enum IntInput<'a> {
    Slot,
    Nearest(&'a str),
    Directed(&'a str, x87win::Precision),
}

#[derive(Clone, Copy, Default)]
struct Links<'a> {
    dispatch: Option<u32>,
    foreign_entry: bool,
    /// The function whose entry switch lists its kept entries only.
    narrow: Option<&'a entries::Narrow<'a>>,
    /// Entry count of the original owner before appending sibling entries.
    shared: Option<usize>,
    caller: Option<&'a Region>,
    /// Private helper whose fixed copy is reachable only in serial mode.
    aligned_leaf: Option<u32>,
    /// Direct loop callee whose fixed entry has a private copy.
    loop_primary: Option<u32>,
    sites: Option<&'a indirect::Sites<'a>>,
    profiled: Option<&'a HashMap<u32, String>>,
    /// Shared between the caller and promoted bodies so signatures agree.
    reusable: &'a [u32],
    signatures: Option<&'a HashMap<u32, abi::Signature>>,
    summaries: Option<&'a HashMap<u32, abi::Summary>>,
    dead_returns: Option<&'a std::collections::BTreeSet<u32>>,
    carry_returns: &'a [u32],
    /// `Indirect::returns_flags`.
    returns_flags: Option<&'a std::collections::BTreeSet<u32>>,
    /// Only a linked tc translation can call another LLVM definition.
    by_pc: Option<&'a HashMap<u32, &'a Region>>,
}

struct Lx<'a> {
    r: &'a Region,
    bi: usize,
    body: String,
    /// The label code is being emitted under.
    cur: String,
    /// target block -> (predecessor label, argument operands)
    incoming: HashMap<usize, Vec<(String, Vec<String>)>>,
    late: HashMap<usize, leaf::LateFlags>,
    cold_flags: Vec<usize>,
    /// Loop latch for each call in a chain of private integer callbacks.
    private_callbacks: &'a [Option<B>],
    late_call_flags: &'a [bool],
    n: u32,
    /// Block parameters that may differ from their CPU slots.
    dirty: u32,
    /// Terminal divide registers selected from the CPU on resume.
    resumed: u32,
    /// Use the private register frame during one inlined leaf call.
    private_regs: bool,
    loop_primary: Option<u32>,
    can_forward: bool,
    forward_callbacks: bool,
    forward_arithmetic: bool,
    native_sse: bool,
    native_stores: bool,
    fraction: bool,
    chop: Option<&'a x87win::Chop>,
    native_updates: bool,
    native_pairs: bool,
    native_sqrt: usize,
    native_dot: Option<usize>,
    native_branch_sqrt: bool,
    native_sums: bool,
    /// Short integer leaves often spend more code on flags than on the result.
    integer_leaf: bool,
    /// A checked CDQ/IDIV operand shared by a loop body.
    divisor_source: Option<division::Checked>,
    repeated_divisor: Option<u32>,
    /// A stream index advanced by a prefix or reconstructed on a cold exit.
    index_alias: Option<(u32, &'static str)>,
    /// Internal copies of proven direct leaves.
    leaves: &'a [&'a Region],
    /// Possible targets for a checked indirect call at this block's end.
    indirect: &'a [&'a Region],
    profiled: Option<&'a HashMap<u32, String>>,
    /// Nested calls from promoted callbacks use their ordinary shims.
    callback_body: bool,
    values: Option<abi::Signature>,
    fast_call: Option<abi::Site>,
    summaries: Option<&'a HashMap<u32, abi::Summary>>,
    by_pc: Option<&'a HashMap<u32, &'a Region>>,
    dead_returns: Option<&'a std::collections::BTreeSet<u32>>,
    carry_returns: &'a [u32],
    /// Something may read the flags this function returns with.
    returns_flags: bool,
    guarded_return: bool,
    scalar_saves: bool,
    checked_self: bool,
    private_return: bool,
    /// Entry-relative TOPs of the fixed plan. Checked on every return.
    fixed_tops: &'a [i32],
    extremum: Option<predicate::Extremum>,
    repeat: Option<repeat::Repeat>,
    loop_eax: Option<(usize, V)>,
    /// Guest PCs whose dispatch-cache hits can be reused in this invocation.
    reusable: &'a [u32],
    /// An inlined callback receives the caller's mask to clear on a nested call.
    borrowed_check: bool,
    /// First pure flag operation recomputed under the current cold label.
    copy_flags: Option<V>,
    /// Pair trips of short packed and register-only self loops.
    unroll_pairs: bool,
    exchange: Option<reduce::Exchange>,
    link: Option<ranges::Link>,
    nested_dot: bool,
    move_loop: Option<MoveLoop>,
    lookup_loop: Option<(B, B)>,
    byte_bases: Option<ranges::ByteBases>,
    grow: Option<B>,
    grow_flags: &'a mut HashMap<String, (String, String)>,
    /// Only set on a primary path with exactly one proven self call.
    tail: Option<recurrence::Tail>,
    self_loop: Option<recurrence::SelfLoop>,
    /// Earlier divide blocks whose normal flag input can omit arithmetic bits.
    div_merges: &'a mut std::collections::BTreeSet<usize>,
    /// Base registers checked for non-wrapping guest displacements.
    linear_bases: u32,
    /// Checked row number and byte displacement for an address in a serial loop.
    rows: std::collections::BTreeMap<V, (usize, i32)>,
    loops: &'a [Option<ranges::Loop>],
    frame: Option<ranges::Frame>,
    ebp_frame: Option<ranges::EbpFrame>,
    stack_scope: Option<ranges::StackScope>,
    aligned: Option<(ranges::Aligned, ranges::StackScope)>,
    ordered_leaf: Option<u32>,
    /// tc: the C entry of the function owning a direct call's target, if any.
    tc: Option<&'a dyn Fn(u32) -> Option<String>>,
    /// tc: the C entries called (declared once per module).
    decls: Vec<String>,
    /// tc: the vector and x87 state the function uses (`vec_mask`).
    vmask: u32,
    x87_live: Option<&'a [bool]>,
    /// The CPU owns TOP, FCC and FCW between blocks, including after calls.
    block_x87: bool,
    /// tc: an fldcw records its control word (ir::S_FCWNOTE) for the notice at the exit
    /// (`fcw_note`).
    fcwnote: bool,
    /// SSA definitions in the fast copy get a suffix. Live-outs regain their usual
    /// names at the join with the outlined copy.
    fast: std::ops::Range<usize>,
    /// Distinct SSA names for x87 loop and directed rounding copies.
    fast_suffix: Option<&'static str>,
    /// (x87 read, low dword, high dword) in the serial copy only.
    paired_words: Vec<(usize, V, V)>,
    /// Keep the original guest accesses on a loop with no scheduler check.
    preserve_accesses: bool,
    spill_slow: bool,
    /// The copy of an x87 window that `window` outlines into a function of its own is being
    /// written. It is given the i32 values its operations use (`x87win::inputs`) and nothing
    /// else of the function it is called from (deusex-web issue 3033).
    outlined: bool,
    slow: String,
    /// Shared return buffer for the outlined copies' integer live-outs, in i32s.
    scratch: usize,
}

/// F32ToI32[Near] on its own saturates and maps NaNs to zero. A native
/// conversion instead produces INT_MIN for all invalid inputs. Only fold
/// the complete x86 idiom from Fe::cvt when no other use observes the
/// intermediate saturating result.
fn indefinite_use(ops: &[Op], index: usize, x: V) -> Option<usize> {
    let mut selected = None;
    for (i, op) in ops.iter().enumerate().skip(index + 1) {
        if let Op::Select(c, value, fallback) = *op
            && value as usize == index
            && matches!(ops[fallback as usize], Op::Const(0x8000_0000))
            && let Op::Bin(Bin::LtU, mag, limit) = ops[c as usize]
            && matches!(ops[limit as usize], Op::Const(0x4f00_0000))
            && let Op::Bin(Bin::And, source, mask) = ops[mag as usize]
            && source == x
            && matches!(ops[mask as usize], Op::Const(0x7fff_ffff))
        {
            selected = Some(i);
            continue;
        }
        let mut observed = false;
        x87win::inputs(op, |v| observed |= v as usize == index);
        if observed {
            return None;
        }
    }
    selected
}

/// The CPU belongs to one executing thread. Unordered loads keep the
/// individual width of its nonvolatile GPRs without adding a fence or
/// ordering other accesses. A widened reload can span two separate
/// dword stores from the caller and stall until both reach the cache.
/// Never change the loads from guest memory or a private inline frame.
fn state_load_qualifiers(off: u32, scalar_saves: bool) -> (&'static str, &'static str) {
    if scalar_saves && matches!(off, 12 | 16 | 20 | 28) {
        (" atomic", " unordered")
    } else {
        ("", "")
    }
}

impl Lx<'_> {
    fn val(&self, v: V) -> String {
        self.val_at(self.bi, v)
    }
    fn val_at(&self, bi: usize, v: V) -> String {
        let ops = &self.r.blocks[bi].ops;
        match ops.get(v as usize) {
            Some(Op::Const(c)) => format!("{}", *c as i32),
            // A whole-block fast loop has its own backedge and PHIs.
            Some(Op::Param(k)) if bi == self.bi && self.fast.len() == ops.len() => {
                format!("%b{bi}_p{k}{}", self.fast_suffix.unwrap_or("fast"))
            }
            Some(Op::Param(k)) if bi == self.bi && self.spill_slow => format!("%b{bi}_p{k}slow"),
            Some(Op::Param(k)) => {
                if bi == self.bi
                    && let Some((p, alias)) = self.index_alias
                    && p == *k
                {
                    format!("%b{bi}_{alias}")
                } else {
                    format!("%b{bi}_p{k}")
                }
            }
            _ if bi == self.bi && self.copy_flags.is_some_and(|first| v >= first) => {
                format!("%b{}_v{v}.{}", self.bi, self.cur)
            }
            _ if bi == self.bi && self.fast.contains(&(v as usize)) => {
                format!("%b{bi}_v{v}{}", self.fast_suffix.unwrap_or("fast"))
            }
            _ => format!("%b{bi}_v{v}"),
        }
    }
    fn fresh(&mut self, what: &str) -> String {
        self.n += 1;
        format!("b{}_{what}{}", self.bi, self.n)
    }
    fn label(&mut self, l: String) {
        let _ = writeln!(self.body, "{l}:");
        self.cur = l;
    }
    /// rcpss or rsqrtss of the single's bits `x` (runtime sse.rs): for an input whose result
    /// comes from the table (normal, and positive for rsqrtss; not within two exponents of
    /// the top for rcpss), the lookup and the exponent here, as sse.rs writes them; the
    /// runtime's function for the rest. A call would cost every live vector register a spill.
    fn rt_f32(&mut self, me: &str, f: RtF32, x: &str) {
        let (fast, slow, done) = (self.fresh("rtf"), self.fresh("rts"), self.fresh("rtd"));
        let (name, tab) = match f {
            RtF32::Rcp => ("tcir_rcpss", "tcir_rcp_tab"),
            RtF32::Rsqrt => ("tcir_rsqrtss", "tcir_rsqrt_tab"),
        };
        let _ = writeln!(
            self.body,
            "  {me}e0 = lshr i32 {x}, 23\n  {me}e = and i32 {me}e0, 255"
        );
        match f {
            // Exponents 1 to 252, either sign: index mantissa >> 12, exponent 253 - e.
            RtF32::Rcp => {
                let _ = writeln!(
                    self.body,
                    "  {me}e1 = add i32 {me}e, -1\n  {me}in = icmp ult i32 {me}e1, 252\n  br i1 {me}in, label %{fast}, label %{slow}, !prof !5"
                );
                self.label(fast.clone());
                let _ = writeln!(
                    self.body,
                    "  {me}i0 = lshr i32 {x}, 12\n  {me}i = and i32 {me}i0, 2047\n  {me}sg = and i32 {x}, -2147483648\n  {me}x0 = sub i32 253, {me}e\n  {me}x1 = shl i32 {me}x0, 23\n  {me}hi = or i32 {me}sg, {me}x1"
                );
            }
            // Positive, exponents 1 to 254: index the exponent's parity (even first) and
            // mantissa >> 13, exponent (380 - e) >> 1.
            RtF32::Rsqrt => {
                let _ = writeln!(
                    self.body,
                    "  {me}e1 = add i32 {x}, -8388608\n  {me}in = icmp ult i32 {me}e1, 2130706432\n  br i1 {me}in, label %{fast}, label %{slow}, !prof !5"
                );
                self.label(fast.clone());
                let _ = writeln!(
                    self.body,
                    "  {me}od = and i32 {me}e, 1\n  {me}ev = xor i32 {me}od, 1\n  {me}eh = shl i32 {me}ev, 10\n  {me}i0 = lshr i32 {x}, 13\n  {me}i1 = and i32 {me}i0, 1023\n  {me}i = or i32 {me}eh, {me}i1\n  {me}x0 = sub i32 380, {me}e\n  {me}x2 = lshr i32 {me}x0, 1\n  {me}hi = shl i32 {me}x2, 23"
                );
            }
        }
        let _ = writeln!(
            self.body,
            "  {me}ix = zext i32 {me}i to i64\n  {me}tp = getelementptr inbounds [2048 x i16], ptr @{tab}, i64 0, i64 {me}ix\n  {me}tm = load i16, ptr {me}tp, align 2\n  {me}m = zext i16 {me}tm to i32\n  {me}ms = shl i32 {me}m, 11\n  {me}fv = or i32 {me}hi, {me}ms\n  br label %{done}"
        );
        self.label(slow.clone());
        let _ = writeln!(
            self.body,
            "  {me}sv = call i32 @{name}(i32 {x})\n  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {me}fv, %{fast} ], [ {me}sv, %{slow} ]"
        );
    }
    /// Store `{me}n` (type `t`) at `{me}p` when the i1 `{me}c` holds.
    fn store_on(&mut self, me: &str, t: &str) {
        let (yes, go) = (self.fresh("cxs"), self.fresh("cxg"));
        let _ = writeln!(self.body, "  br i1 {me}c, label %{yes}, label %{go}");
        self.label(yes);
        let _ = writeln!(
            self.body,
            "  store {t} {me}n, ptr {me}p, align 1, !tbaa !4\n  br label %{go}"
        );
        self.label(go);
    }
    /// The pointer and offset a state word is at: `%st`, or in tc functions the locals.
    fn sbase(&self, off: u32) -> (&'static str, u32) {
        if self.private_regs && off <= S_FLAGS {
            return ("%leaf_regs", off);
        }
        if self.vmask & TC_DIRECT_XMM != 0 && (S_XMM..S_MM).contains(&off) {
            return ("%xmmb", off - S_XMM);
        }
        match self.tc {
            Some(_) => tc_base(off),
            None => ("%st", off),
        }
    }
    fn store_state(&mut self, off: u32, val: &str) {
        self.n += 1;
        let p = format!("%b{}_s{}", self.bi, self.n);
        let (base, off) = self.sbase(off);
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr {base}, i64 {off}\n  store i32 {val}, ptr {p}, align 4, !tbaa !2"
        );
    }
    /// A pointer to st(k) in the state struct (`{p}`): st[top + k], st[7] past the end.
    fn st_ptr(&mut self, k: u32, p: &str) {
        let top = self.load_state(S_FTOP);
        let (base, bias) = self.sbase(S_ST);
        let _ = writeln!(
            self.body,
            "  {p}a = add i32 {top}, {k}\n  {p}o = icmp uge i32 {p}a, 8\n  {p}i = select i1 {p}o, i32 7, i32 {p}a\n  {p}x = zext i32 {p}i to i64\n  {p}y = shl i64 {p}x, 3\n  {p}z = add i64 {p}y, {bias}\n  {p} = getelementptr inbounds i8, ptr {base}, i64 {p}z"
        );
    }

    /// Push the double whose bits are `w` (ir::X87): nothing at top 0.
    fn x87_push(&mut self, w: &str, me: &str) {
        let top = self.load_state(S_FTOP);
        let (base, bias) = self.sbase(S_ST);
        let _ = writeln!(
            self.body,
            "  {me}n0 = icmp eq i32 {top}, 0\n  {me}d = sub i32 {top}, 1\n  {me}t = select i1 {me}n0, i32 0, i32 {me}d\n  {me}x = zext i32 {me}t to i64\n  {me}y = shl i64 {me}x, 3\n  {me}z = add i64 {me}y, {bias}\n  {me}p = getelementptr inbounds i8, ptr {base}, i64 {me}z\n  {me}old = load i64, ptr {me}p, align 8\n  {me}w = select i1 {me}n0, i64 {me}old, i64 {w}\n  store i64 {me}w, ptr {me}p, align 8"
        );
        let t = format!("{me}t");
        self.store_state(S_FTOP, &t);
    }

    /// CVTSD2SI uses default host MXCSR, as in runtime fpu.rs nearest_i32
    /// and nearest_i64. Other guest rounding modes start with CVTTSD2SI.
    fn x87_native_int(&mut self, x: X87, me: &str, input: IntInput<'_>) {
        let (ty, suffix, min) = if matches!(x, X87::St0I64Lo | X87::St0I64Hi) {
            ("i64", "64", i64::MIN)
        } else {
            ("i32", "", i32::MIN as i64)
        };
        let val = match input {
            IntInput::Nearest(v) | IntInput::Directed(v, _) => v.to_owned(),
            IntInput::Slot => {
                self.st_ptr(0, &format!("{me}p"));
                let _ = writeln!(self.body, "  {me}d = load double, ptr {me}p, align 8");
                format!("{me}d")
            }
        };
        let dst = if x == X87::St0I32 {
            me.to_owned()
        } else {
            format!("{me}k")
        };
        let rn = if matches!(input, IntInput::Nearest(_)) {
            dst.clone()
        } else {
            format!("{me}rn")
        };
        let _ = writeln!(
            self.body,
            "  {me}vec = insertelement <2 x double> zeroinitializer, double {val}, i32 0"
        );
        if let IntInput::Directed(_, precision) = input {
            let ceil = precision.ceil();
            // Only ceil and chop can reach here. Preserve integer
            // indefinite even on positive overflow.
            let _ = writeln!(
                self.body,
                r#"  {me}tr = call {ty} @llvm.x86.sse2.cvttsd2si{suffix}(<2 x double> {me}vec)
  {me}back = sitofp {ty} {me}tr to double
  {me}above = fcmp ogt double {val}, {me}back
  {me}ok = icmp ne {ty} {me}tr, {min}
  {me}inc = and i1 {ceil}, {me}above
  {me}step = and i1 {me}inc, {me}ok
  {me}add = zext i1 {me}step to {ty}
  {dst} = add {ty} {me}tr, {me}add"#
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {rn} = call {ty} @llvm.x86.sse2.cvtsd2si{suffix}(<2 x double> {me}vec)"
            );
        }
        if matches!(input, IntInput::Slot) {
            // For an in-range conversion the truncated value is exactly
            // representable as a double, even for i64 (the original f64
            // already had no fractional bits above 2^53). Correct by one
            // for floor/ceil. Preserve MIN on invalid input or an exact
            // minimum, and let MAX + 1 wrap to integer indefinite.
            let cw = self.load_state(S_FCW);
            let _ = writeln!(
                self.body,
                r#"  {me}rc = and i32 {cw}, 3072
  {me}near = icmp eq i32 {me}rc, 0
  {me}floor = icmp eq i32 {me}rc, 1024
  {me}ceil = icmp eq i32 {me}rc, 2048
  {me}tr = call {ty} @llvm.x86.sse2.cvttsd2si{suffix}(<2 x double> {me}vec)
  {me}back = sitofp {ty} {me}tr to double
  {me}below = fcmp olt double {val}, {me}back
  {me}above = fcmp ogt double {val}, {me}back
  {me}dec = and i1 {me}floor, {me}below
  {me}inc = and i1 {me}ceil, {me}above
  {me}neg = sext i1 {me}dec to {ty}
  {me}step = select i1 {me}inc, {ty} 1, {ty} {me}neg
  {me}adj = add {ty} {me}tr, {me}step
  {me}invalid = icmp eq {ty} {me}tr, {min}
  {me}dir = select i1 {me}invalid, {ty} {min}, {ty} {me}adj
  {dst} = select i1 {me}near, {ty} {rn}, {ty} {me}dir"#
            );
        }
        if matches!(x, X87::St0I64Lo | X87::St0I64Hi) {
            let sh = if x == X87::St0I64Hi { 32 } else { 0 };
            let _ = writeln!(
                self.body,
                "  {me}h = lshr i64 {me}k, {sh}\n  {me} = trunc i64 {me}h to i32"
            );
        } else if x == X87::St0I16 {
            let _ = writeln!(
                self.body,
                "  {me}bias = add i32 {me}k, 32768\n  {me}in = icmp ult i32 {me}bias, 65536\n  {me} = select i1 {me}in, i32 {me}k, i32 -32768"
            );
        }
    }

    /// fist[p]: round according to RC, then use the
    /// integer indefinite for NaN or an out-of-range result.
    fn x87_int(&mut self, x: X87, me: &str, input: IntInput<'_>) {
        if self.native_sse {
            return self.x87_native_int(x, me, input);
        }
        let (lo, hi, min) = match x {
            X87::St0I16 => (-32768.0f64, 32768.0f64, i16::MIN as i32),
            X87::St0I32 => (-2147483648.0, 2147483648.0, i32::MIN),
            _ => (-9.223372036854775808e18, 9.223372036854775808e18, 0),
        };
        let (lo, hi) = (lo.to_bits(), hi.to_bits());
        if let IntInput::Nearest(v) = input {
            let _ = writeln!(
                self.body,
                "  {me}r = call double @llvm.roundeven.f64(double {v})"
            );
        } else if let IntInput::Directed(v, precision) = input {
            let ceil = precision.ceil();
            let _ = writeln!(
                self.body,
                r#"  {me}up = call double @llvm.ceil.f64(double {v})
  {me}chop = call double @llvm.trunc.f64(double {v})
  {me}r = select i1 {ceil}, double {me}up, double {me}chop"#
            );
        } else {
            self.st_ptr(0, &format!("{me}p"));
            let cw = self.load_state(S_FCW);
            let _ = writeln!(
                self.body,
                "  {me}d = load double, ptr {me}p, align 8\n  {me}rc0 = lshr i32 {cw}, 10\n  {me}rc = and i32 {me}rc0, 3\n  {me}rn = call double @llvm.roundeven.f64(double {me}d)\n  {me}rf = call double @llvm.floor.f64(double {me}d)\n  {me}rk = call double @llvm.ceil.f64(double {me}d)\n  {me}rt = call double @llvm.trunc.f64(double {me}d)\n  {me}c2 = icmp eq i32 {me}rc, 2\n  {me}s2 = select i1 {me}c2, double {me}rk, double {me}rt\n  {me}c1 = icmp eq i32 {me}rc, 1\n  {me}s1 = select i1 {me}c1, double {me}rf, double {me}s2\n  {me}c0 = icmp eq i32 {me}rc, 0\n  {me}r = select i1 {me}c0, double {me}rn, double {me}s1"
            );
        }
        let _ = writeln!(
            self.body,
            "  {me}ge = fcmp oge double {me}r, 0x{lo:016X}\n  {me}lt = fcmp olt double {me}r, 0x{hi:016X}\n  {me}in = and i1 {me}ge, {me}lt"
        );
        if matches!(x, X87::St0I64Lo | X87::St0I64Hi) {
            let sh = if x == X87::St0I64Hi { 32 } else { 0 };
            let _ = writeln!(
                self.body,
                "  {me}k = call i64 @llvm.fptosi.sat.i64.f64(double {me}r)\n  {me}v = select i1 {me}in, i64 {me}k, i64 {}\n  {me}h = lshr i64 {me}v, {sh}\n  {me} = trunc i64 {me}h to i32",
                i64::MIN
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {me}k = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)\n  {me} = select i1 {me}in, i32 {me}k, i32 {min}"
            );
        }
    }

    /// The double (bits) the single `v` widens to, as `{me}w`: fpext, or for a NaN quiet(v)
    /// widened (sign, 0x7ff8.., the payload << 29).
    fn widen32(&mut self, v: &str, me: &str) {
        self.widen32_nan(v, me, 0x7ff8_0000_0000_0000);
    }

    /// widen32 keeping a NaN signalling or quiet (runtime sse.rs widen_raw32): X87::Arith's and
    /// X87::Com's m32 source.
    fn widen_raw32(&mut self, v: &str, me: &str) {
        self.widen32_nan(v, me, 0x7ff0_0000_0000_0000);
    }

    /// A single widened as `{me}w`, a NaN as sign | `nan` | the payload << 29.
    fn widen32_nan(&mut self, v: &str, me: &str, nan: u64) {
        let _ = writeln!(
            self.body,
            "  {me}f = bitcast i32 {v} to float\n  {me}e = fpext float {me}f to double\n  {me}b = bitcast double {me}e to i64\n  {me}m = and i32 {v}, 2147483647\n  {me}nan = icmp ugt i32 {me}m, 2139095040\n  {me}u = zext i32 {v} to i64\n  {me}s = and i64 {me}u, 2147483648\n  {me}s2 = shl i64 {me}s, 32\n  {me}pl = and i64 {me}u, 8388607\n  {me}p2 = shl i64 {me}pl, 29\n  {me}q0 = or i64 {me}s2, {nan}\n  {me}q = or i64 {me}q0, {me}p2\n  {me}w = select i1 {me}nan, i64 {me}q, i64 {me}b"
        );
    }

    /// The double (bits) X87::Arith's or X87::Com's source operand holds, as `{me}y`: st(k), a
    /// single widened (`widen32`), or a double's halves joined.
    fn x87_src(&mut self, src: FSrc, me: &str) {
        match src {
            FSrc::St(k) => {
                let q = format!("{me}q");
                self.st_ptr(k, &q);
                let _ = writeln!(self.body, "  {me}y = load i64, ptr {q}, align 8");
            }
            FSrc::F32(v) => {
                let v = self.val(v);
                self.widen_raw32(&v, &format!("{me}c"));
                let _ = writeln!(self.body, "  {me}y = or i64 {me}cw, 0");
            }
            FSrc::Mem64(a) => {
                let p = self.guest_ptr(a, me, true);
                let _ = writeln!(self.body, "  {me}y = load i64, ptr {p}, align 1, !tbaa !4");
            }
            FSrc::F64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}yh = zext i32 {hi} to i64\n  {me}yh2 = shl i64 {me}yh, 32\n  {me}yl = zext i32 {lo} to i64\n  {me}y = or i64 {me}yh2, {me}yl"
                );
            }
            FSrc::I32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}yi = sitofp i32 {v} to double\n  {me}y = bitcast double {me}yi to i64"
                );
            }
        }
    }

    fn xmm_alignment(&self) -> u32 {
        // Match the word alignment of vec_copy on all supported targets.
        if self.vmask & TC_DIRECT_XMM != 0 {
            4
        } else {
            8
        }
    }

    /// An Sd op's source double (bits) as `{me}y`.
    /// `lane`: 0, or 2 for an xmm source's high double (Sd::ArithHi).
    fn sd_src(&mut self, src: SdSrc, me: &str, lane: u32) {
        match src {
            SdSrc::Xmm(k) => {
                let (base, off) = self.sbase(xmm_off(k, lane));
                let align = self.xmm_alignment();
                let _ = writeln!(
                    self.body,
                    "  {me}yp = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {me}y = load i64, ptr {me}yp, align {align}"
                );
            }
            SdSrc::Mem(lo, hi) => self.x87_src(FSrc::F64(lo, hi), me),
            SdSrc::I32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}yf = sitofp i32 {v} to double\n  {me}y = bitcast double {me}yf to i64"
                );
            }
            // irsimd: cvtss2sd, cvtps2pd.
            SdSrc::F32(v) => {
                let v = self.val(v);
                self.widen32(&v, &format!("{me}c"));
                let _ = writeln!(self.body, "  {me}y = or i64 {me}cw, 0");
            }
        }
    }

    /// Scalar double operations on the XMM registers selected by `sbase`.
    fn sd(&mut self, x: &Sd, me: &str) {
        let (abs, inf, qb, dn) = (
            i64::MAX,
            0x7ff0_0000_0000_0000i64,
            1i64 << 51,
            0xfff8_0000_0000_0000u64 as i64,
        );
        let align = self.xmm_alignment();
        let load_d = |s: &mut Self, d: u32, lane: u32| {
            let (base, off) = s.sbase(xmm_off(d, lane));
            let _ = writeln!(
                s.body,
                "  {me}p = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {me}x = load i64, ptr {me}p, align {align}\n  {me}xf = bitcast i64 {me}x to double"
            );
        };
        match *x {
            Sd::Arith(op, d, src) | Sd::ArithHi(op, d, src) => {
                let lane = if matches!(x, Sd::ArithHi(..)) { 2 } else { 0 };
                load_d(self, d, lane);
                self.sd_src(src, me, lane);
                let _ = writeln!(self.body, "  {me}yd = bitcast i64 {me}y to double");
                match op {
                    SdOp::Add | SdOp::Sub | SdOp::Mul | SdOp::Div => {
                        let ins = match op {
                            SdOp::Add => "fadd",
                            SdOp::Sub => "fsub",
                            SdOp::Mul => "fmul",
                            _ => "fdiv",
                        };
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = {ins} double {me}xf, {me}yd\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}am = and i64 {me}x, {abs}\n  {me}an = icmp ugt i64 {me}am, {inf}\n  {me}bm = and i64 {me}y, {abs}\n  {me}bn = icmp ugt i64 {me}bm, {inf}\n  {me}aq = or i64 {me}x, {qb}\n  {me}bq = or i64 {me}y, {qb}\n  {me}s1 = select i1 {me}bn, i64 {me}bq, i64 {dn}\n  {me}s2 = select i1 {me}an, i64 {me}aq, i64 {me}s1\n  {me}r = select i1 {me}rn, i64 {me}s2, i64 {me}r0"
                        );
                    }
                    SdOp::Min | SdOp::Max => {
                        let c = if op == SdOp::Min { "olt" } else { "ogt" };
                        let _ = writeln!(
                            self.body,
                            "  {me}c = fcmp {c} double {me}xf, {me}yd\n  {me}r = select i1 {me}c, i64 {me}x, i64 {me}y"
                        );
                    }
                    SdOp::Sqrt => {
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = call double @llvm.sqrt.f64(double {me}yd)\n  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}bm = and i64 {me}y, {abs}\n  {me}bn = icmp ugt i64 {me}bm, {inf}\n  {me}bq = or i64 {me}y, {qb}\n  {me}s1 = select i1 {me}bn, i64 {me}bq, i64 {dn}\n  {me}r = select i1 {me}rn, i64 {me}s1, i64 {me}r0"
                        );
                    }
                    SdOp::Mov => {
                        let _ = writeln!(self.body, "  {me}r = or i64 {me}y, 0");
                    }
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {me}p, align {align}");
            }
            Sd::Cmp(d, src) => {
                load_d(self, d, 0);
                self.sd_src(src, me, 0);
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}un = fcmp uno double {me}xf, {me}yd\n  {me}lt = fcmp olt double {me}xf, {me}yd\n  {me}eq = fcmp oeq double {me}xf, {me}yd\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                );
            }
            Sd::ToI32(src, round) => {
                self.sd_src(src, me, 0);
                let f = if round { "roundeven" } else { "trunc" };
                let (lo, hi) = ((-2147483648.0f64).to_bits(), 2147483648.0f64.to_bits());
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}r = call double @llvm.{f}.f64(double {me}yd)\n  {me}ge = fcmp oge double {me}r, 0x{lo:016X}\n  {me}lt = fcmp olt double {me}r, 0x{hi:016X}\n  {me}in = and i1 {me}ge, {me}lt\n  {me}k = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)\n  {me} = select i1 {me}in, i32 {me}k, i32 {}",
                    i32::MIN
                );
            }
            // irsimd: fptrunc, or for a NaN quiet(y) narrowed (sign, 0x7fc00000, the payload's
            // bits 29-50).
            Sd::ToF32(src) => {
                self.sd_src(src, me, 0);
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}f = fptrunc double {me}yd to float\n  {me}b = bitcast float {me}f to i32\n  {me}m = and i64 {me}y, {abs}\n  {me}nan = icmp ugt i64 {me}m, {inf}\n  {me}s = lshr i64 {me}y, 32\n  {me}s1 = trunc i64 {me}s to i32\n  {me}s2 = and i32 {me}s1, -2147483648\n  {me}pl = lshr i64 {me}y, 29\n  {me}p1 = trunc i64 {me}pl to i32\n  {me}p2 = and i32 {me}p1, 4194303\n  {me}q0 = or i32 {me}s2, 2143289344\n  {me}q = or i32 {me}q0, {me}p2\n  {me} = select i1 {me}nan, i32 {me}q, i32 {me}b"
                );
            }
        }
    }

    /// FRNDINT uses the guest rounding direction even with 24-bit
    /// precision selected. Branch before rounding: some targets lower
    /// each intrinsic to a separate library call.
    fn x87_round(&mut self, me: &str) {
        let cw = self.load_state(S_FCW);
        let [nearest, down, up, chop, end] =
            ["nearest", "down", "up", "chop", "rounded"].map(|label| self.fresh(label));
        let _ = writeln!(
            self.body,
            "  {me}xf = bitcast i64 {me}x to double
  {me}rc = and i32 {cw}, 3072
  switch i32 {me}rc, label %{nearest} [ i32 1024, label %{down} i32 2048, label %{up} i32 3072, label %{chop} ]"
        );
        let mut values = Vec::new();
        for (label, op) in [
            (nearest, "roundeven"),
            (down, "floor"),
            (up, "ceil"),
            (chop, "trunc"),
        ] {
            self.label(label.clone());
            let _ = writeln!(
                self.body,
                "  {me}{op} = call double @llvm.{op}.f64(double {me}xf)\n  br label %{end}"
            );
            values.push(format!("[ {me}{op}, %{label} ]"));
        }
        self.label(end);
        // Quiet signalling NaNs without losing the guest's sign or payload.
        let _ = writeln!(
            self.body,
            "  {me}rd = phi double {}
  {me}r0 = bitcast double {me}rd to i64
  {me}xm = and i64 {me}x, {}
  {me}xn = icmp ugt i64 {me}xm, {}
  {me}xq = or i64 {me}x, {}
  {me}r = select i1 {me}xn, i64 {me}xq, i64 {me}r0",
            values.join(", "),
            i64::MAX,
            0x7ff0_0000_0000_0000i64,
            1i64 << 51
        );
    }

    fn x87(&mut self, x: &X87, me: &str) {
        match *x {
            X87::LoadF64(addr) | X87::StoreF64(addr) => {
                let p = self.guest_ptr(addr, me, true);
                let load = matches!(x, X87::LoadF64(_));
                let vol = self.guest_volatile();
                let src = if load { vol } else { "" };
                let from = if load {
                    format!("{p}, align 1, !tbaa !4")
                } else {
                    self.st_ptr(0, &format!("{me}st"));
                    format!("{me}st, align 8")
                };
                // fld and fst m64 quiet signaling NaNs (front.rs quiet_hi).
                let _ = writeln!(
                    self.body,
                    "  {me}v = load {src}i64, ptr {from}\n  {me}abs = and i64 {me}v, 9223372036854775807\n  {me}nan = icmp ugt i64 {me}abs, 9218868437227405312\n  {me}q = or i64 {me}v, 2251799813685248\n  {me}w = select i1 {me}nan, i64 {me}q, i64 {me}v"
                );
                if load {
                    self.x87_push(&format!("{me}w"), &format!("{me}_"));
                } else {
                    let _ = writeln!(
                        self.body,
                        "  store {vol}i64 {me}w, ptr {p}, align 1, !tbaa !4"
                    );
                }
            }
            X87::PushF32(v) => {
                let v = self.val(v);
                self.widen32(&v, me);
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushF64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64\n  {me}h2 = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}w = or i64 {me}h2, {me}l"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushSt(k) => {
                self.st_ptr(k, &format!("{me}p"));
                let _ = writeln!(self.body, "  {me}w = load i64, ptr {me}p, align 8");
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::SetSt(k) => {
                self.st_ptr(0, &format!("{me}s"));
                self.st_ptr(k, &format!("{me}d"));
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}s, align 8\n  store i64 {me}w, ptr {me}d, align 8"
                );
            }
            X87::Patan => {
                let (p0, p1) = (format!("{me}p0"), format!("{me}p1"));
                self.st_ptr(0, &p0);
                self.st_ptr(1, &p1);
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {p0}, align 8\n  {me}y = load double, ptr {p1}, align 8\n  {me}r = call double @atan2(double {me}y, double {me}x)\n  store double {me}r, ptr {p1}, align 8"
                );
            }
            X87::Rt(f) => {
                // The runtime's step (ir::X87Rt): st(0) in, st(1) too for all but f2xm1; the
                // result to st(0), or to st(1) for fyl2x(p1).
                let (p0, p1) = (format!("{me}p0"), format!("{me}p1"));
                self.st_ptr(0, &p0);
                let _ = writeln!(self.body, "  {me}x = load double, ptr {p0}, align 8");
                let (name, dst) = x87win::numeric_helper(f);
                let out = if dst == 0 { &p0 } else { &p1 };
                if f == X87Rt::F2xm1 {
                    let _ = writeln!(self.body, "  {me}r = call double @{name}(double {me}x)");
                } else {
                    self.st_ptr(1, &p1);
                    let _ = writeln!(
                        self.body,
                        "  {me}y = load double, ptr {p1}, align 8\n  {me}r = call double @{name}(double {me}x, double {me}y)"
                    );
                }
                let _ = writeln!(self.body, "  store double {me}r, ptr {out}, align 8");
            }
            // irsimd: fxam (ir::X87::Xam): physical register top & 7 (st[0] when empty), its
            // class by the double's bits: zero C3, finite (a subnormal too: Normal in 80 bits)
            // C2, infinity C2|C0, NaN C0; empty C3|C0; the sign bit to C1.
            X87::Xam => {
                let top = self.load_state(S_FTOP);
                let (base, bias) = self.sbase(S_ST);
                let (abs, inf) = (i64::MAX, 0x7ff0_0000_0000_0000i64);
                let _ = writeln!(
                    self.body,
                    "  {me}t = and i32 {top}, 7\n  {me}tx = zext i32 {me}t to i64\n  {me}ty = shl i64 {me}tx, 3\n  {me}tz = add i64 {me}ty, {bias}\n  {me}p = getelementptr inbounds i8, ptr {base}, i64 {me}tz\n  {me}x = load i64, ptr {me}p, align 8\n  {me}e = icmp eq i32 {top}, 8\n  {me}sg = lshr i64 {me}x, 63\n  {me}s1 = trunc i64 {me}sg to i32\n  {me}s = shl i32 {me}s1, 9\n  {me}a = and i64 {me}x, {abs}\n  {me}z = icmp eq i64 {me}a, 0\n  {me}fin = icmp ult i64 {me}a, {inf}\n  {me}inf = icmp eq i64 {me}a, {inf}\n  {me}k3 = select i1 {me}inf, i32 1280, i32 256\n  {me}k2 = select i1 {me}fin, i32 1024, i32 {me}k3\n  {me}k1 = select i1 {me}z, i32 16384, i32 {me}k2\n  {me}k = select i1 {me}e, i32 16640, i32 {me}k1\n  {me} = or i32 {me}k, {me}s"
                );
            }
            // irsimd: fcomi, fucomi (ir::X87::Comi): st(0) against st(i), as Sd::Cmp's bits.
            X87::Comi(k) => {
                let (p0, pk) = (format!("{me}p0"), format!("{me}pk"));
                self.st_ptr(0, &p0);
                self.st_ptr(k, &pk);
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {p0}, align 8\n  {me}y = load double, ptr {pk}, align 8\n  {me}un = fcmp uno double {me}x, {me}y\n  {me}lt = fcmp olt double {me}x, {me}y\n  {me}eq = fcmp oeq double {me}x, {me}y\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                );
            }
            // irsimd: fcmovcc (ir::X87::Cmov): st(0) = st(i) when the condition holds.
            X87::Cmov(c, k) => {
                let c = self.val(c);
                let (p0, pk) = (format!("{me}p0"), format!("{me}pk"));
                self.st_ptr(0, &p0);
                self.st_ptr(k, &pk);
                let _ = writeln!(
                    self.body,
                    "  {me}x = load i64, ptr {p0}, align 8\n  {me}y = load i64, ptr {pk}, align 8\n  {me}c = icmp ne i32 {c}, 0\n  {me}r = select i1 {me}c, i64 {me}y, i64 {me}x\n  store i64 {me}r, ptr {p0}, align 8"
                );
            }
            // irsimd: fprem, fprem1 (ir::X87::Prem): runtime fpu.rs FPU::remainder through its
            // two externs, st(0) and st(1) in, the remainder to st(0), the condition codes the
            // value.
            X87::Prem(nearest) => {
                let (p0, p1) = (format!("{me}p0"), format!("{me}p1"));
                self.st_ptr(0, &p0);
                self.st_ptr(1, &p1);
                let n = nearest as u32;
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {p0}, align 8\n  {me}y = load double, ptr {p1}, align 8\n  {me}r = call double @tcir_fprem(double {me}x, double {me}y, i32 {n})\n  {me} = call i32 @tcir_fprem_cc(double {me}x, double {me}y, i32 {n})\n  store double {me}r, ptr {p0}, align 8"
                );
            }
            X87::Pop => {
                let top = self.load_state(S_FTOP);
                let _ = writeln!(
                    self.body,
                    "  {me}e = icmp eq i32 {top}, 8\n  {me}i = add i32 {top}, 1\n  {me}t = select i1 {me}e, i32 8, i32 {me}i"
                );
                let t = format!("{me}t");
                self.store_state(S_FTOP, &t);
            }
            // fst m32 rounds by RC (runtime fpu_pc.rs x87_to_f32, deusex-web issue 2463): the
            // nearest single, then, when RC isn't nearest (a branch, so the common control words
            // cost only its test: issue 2550), one single toward zero when it lies beyond st(0)
            // and RC is chop (or floor of a positive, ceil of a negative), or one away from zero
            // when it lies short and RC is floor of a negative or ceil of a positive.
            X87::St0F32 => {
                self.st_ptr(0, &format!("{me}p"));
                let cw = self.load_state(S_FCW);
                let (fix, join) = (self.fresh("f32rc"), self.fresh("f32j"));
                // A PC=24 result normally fits exactly in a single. When
                // it round-trips, neither RC nor NaN payload repair applies.
                let exact = self.tc.is_some().then(|| self.fresh("f32done"));
                let original = self.cur.clone();
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}p, align 8\n  {me}d = bitcast i64 {me}w to double\n  {me}f = fptrunc double {me}d to float\n  {me}b0 = bitcast float {me}f to i32"
                );
                let mut result = me.to_owned();
                if let Some(done) = &exact {
                    result.push_str("adjusted");
                    let round = self.fresh("f32round");
                    let _ = writeln!(
                        self.body,
                        "  {me}back = fpext float {me}f to double\n  {me}exact = fcmp oeq double {me}back, {me}d\n  br i1 {me}exact, label %{done}, label %{round}"
                    );
                    self.label(round);
                }
                let from = self.cur.clone();
                let _ = writeln!(
                    self.body,
                    "  {me}rc0 = lshr i32 {cw}, 10\n  {me}rc = and i32 {me}rc0, 3\n  {me}nz = icmp ne i32 {me}rc, 0\n  br i1 {me}nz, label %{fix}, label %{join}"
                );
                self.label(fix.clone());
                let _ = writeln!(
                    self.body,
                    "  {me}fe = fpext float {me}f to double\n  {me}fa = call double @llvm.fabs.f64(double {me}fe)\n  {me}da = call double @llvm.fabs.f64(double {me}d)\n  {me}ab = fcmp ogt double {me}fa, {me}da\n  {me}be = fcmp olt double {me}fa, {me}da\n  {me}pos = fcmp ogt double {me}d, 0.0\n  {me}ng = fcmp olt double {me}d, 0.0\n  {me}r1 = icmp eq i32 {me}rc, 1\n  {me}r2 = icmp eq i32 {me}rc, 2\n  {me}r3 = icmp eq i32 {me}rc, 3\n  {me}t1 = and i1 {me}r1, {me}pos\n  {me}t2 = and i1 {me}r2, {me}ng\n  {me}t3 = or i1 {me}t1, {me}t2\n  {me}tz = or i1 {me}t3, {me}r3\n  {me}a1 = and i1 {me}r1, {me}ng\n  {me}a2 = and i1 {me}r2, {me}pos\n  {me}aw = or i1 {me}a1, {me}a2\n  {me}dc = and i1 {me}tz, {me}ab\n  {me}ic = and i1 {me}aw, {me}be\n  {me}di = zext i1 {me}dc to i32\n  {me}ii = zext i1 {me}ic to i32\n  {me}b1 = add i32 {me}b0, {me}ii\n  {me}b2 = sub i32 {me}b1, {me}di\n  br label %{join}"
                );
                self.label(join);
                let _ = writeln!(
                    self.body,
                    "  {me}b = phi i32 [ {me}b0, %{from} ], [ {me}b2, %{fix} ]\n  {me}m = and i64 {me}w, 9223372036854775807\n  {me}nan = icmp ugt i64 {me}m, 9218868437227405312\n  {me}h = lshr i64 {me}w, 32\n  {me}h2 = trunc i64 {me}h to i32\n  {me}s = and i32 {me}h2, -2147483648\n  {me}pl = lshr i64 {me}w, 29\n  {me}p2 = trunc i64 {me}pl to i32\n  {me}p3 = and i32 {me}p2, 8388607\n  {me}q0 = or i32 {me}s, 2143289344\n  {me}q = or i32 {me}q0, {me}p3\n  {result} = select i1 {me}nan, i32 {me}q, i32 {me}b"
                );
                if let Some(done) = exact {
                    let _ = writeln!(self.body, "  br label %{done}");
                    let rounded = self.cur.clone();
                    self.label(done);
                    let _ = writeln!(
                        self.body,
                        "  {me} = phi i32 [ {me}b0, %{original} ], [ {result}, %{rounded} ]"
                    );
                }
            }
            X87::St0Lo | X87::St0Hi => {
                self.st_ptr(0, &format!("{me}p"));
                let sh = if *x == X87::St0Hi { 32 } else { 0 };
                let _ = writeln!(
                    self.body,
                    "  {me}w = load i64, ptr {me}p, align 8\n  {me}h = lshr i64 {me}w, {sh}\n  {me} = trunc i64 {me}h to i32"
                );
            }
            X87::PushI32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}d = sitofp i32 {v} to double\n  {me}w = bitcast double {me}d to i64"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushF80(lo, hi, se) => {
                // f80_to_f64: exponent 0x7fff is inf (mantissa << 1 == 0) or the default NaN; a
                // zero mantissa is a signed 0; else sign * (mant as f64) * 2^h * 2^(e - h), h
                // = e / 2, e = exp - 16383 - 63. Clamp the total exponent
                // to [-2044, 2046] so both factors are normal powers of
                // two, exactly the same bits as the two powi calls in
                // that interval. Outside it every nonzero mantissa (in
                // [1, 2^64] after conversion) still scales to signed zero
                // or infinity even at the corresponding endpoint.
                let (lo, hi, se) = (self.val(lo), self.val(hi), self.val(se));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64
  {me}h2 = shl i64 {me}h, 32
  {me}l = zext i32 {lo} to i64
  {me}m = or i64 {me}h2, {me}l
  {me}ex = and i32 {se}, 32767
  {me}sb = and i32 {se}, 32768
  {me}neg = icmp ne i32 {me}sb, 0
  {me}sg = select i1 {me}neg, double -1.0, double 1.0
  {me}raw = sub i32 {me}ex, 16446
  {me}low = icmp slt i32 {me}raw, -2044
  {me}lp = select i1 {me}low, i32 -2044, i32 {me}raw
  {me}high = icmp sgt i32 {me}lp, 2046
  {me}e = select i1 {me}high, i32 2046, i32 {me}lp
  {me}hf = sdiv i32 {me}e, 2
  {me}hr = sub i32 {me}e, {me}hf
  {me}mf = uitofp i64 {me}m to double
  {me}biased1 = add i32 {me}hf, 1023
  {me}exp1 = zext i32 {me}biased1 to i64
  {me}bits1 = shl i64 {me}exp1, 52
  {me}p1 = bitcast i64 {me}bits1 to double
  {me}biased2 = add i32 {me}hr, 1023
  {me}exp2 = zext i32 {me}biased2 to i64
  {me}bits2 = shl i64 {me}exp2, 52
  {me}p2 = bitcast i64 {me}bits2 to double
  {me}v0 = fmul double {me}sg, {me}mf
  {me}v1 = fmul double {me}v0, {me}p1
  {me}v2 = fmul double {me}v1, {me}p2
  {me}vb = bitcast double {me}v2 to i64
  {me}z = icmp eq i64 {me}m, 0
  {me}zs = select i1 {me}neg, i64 -9223372036854775808, i64 0
  {me}vz = select i1 {me}z, i64 {me}zs, i64 {me}vb
  {me}m1 = shl i64 {me}m, 1
  {me}inf = icmp eq i64 {me}m1, 0
  {me}is = select i1 {me}neg, i64 -4503599627370496, i64 9218868437227405312
  {me}iv = select i1 {me}inf, i64 {me}is, i64 9221120237041090560
  {me}top = icmp eq i32 {me}ex, 32767
  {me}w = select i1 {me}top, i64 {me}iv, i64 {me}vz"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushI64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64\n  {me}h2 = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}i = or i64 {me}h2, {me}l\n  {me}d = sitofp i64 {me}i to double\n  {me}w = bitcast double {me}d to i64"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::Xch(k) => {
                self.st_ptr(0, &format!("{me}a"));
                self.st_ptr(k, &format!("{me}b"));
                let _ = writeln!(
                    self.body,
                    "  {me}x = load i64, ptr {me}a, align 8\n  {me}y = load i64, ptr {me}b, align 8\n  store i64 {me}x, ptr {me}b, align 8\n  store i64 {me}y, ptr {me}a, align 8"
                );
            }
            X87::St0I16 | X87::St0I32 | X87::St0I64Lo | X87::St0I64Hi => {
                self.x87_int(*x, me, IntInput::Slot);
            }
            X87::Arith(op, d, src) => {
                // x = st(d), y = the source, (a, b) the interpreter's operands (reversed for
                // fsubr/fdivr), r = a op b with a NaN fixed to x86's bits (ir::X87::Arith).
                let p = format!("{me}p");
                self.st_ptr(d, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                self.x87_src(src, me);
                let (a, b) = if matches!(op, FOp::SubR | FOp::DivR) {
                    (format!("{me}y"), format!("{me}x"))
                } else {
                    (format!("{me}x"), format!("{me}y"))
                };
                let ins = match op {
                    FOp::Add => "fadd",
                    FOp::Sub | FOp::SubR => "fsub",
                    FOp::Mul => "fmul",
                    FOp::Div | FOp::DivR => "fdiv",
                };
                // tc: under the control word (`x87_pc`).
                let rf = if self.tc.is_some() { "rq" } else { "rf" };
                let _ = writeln!(
                    self.body,
                    "  {me}af = bitcast i64 {a} to double\n  {me}bf = bitcast i64 {b} to double\n  {me}{rf} = {ins} double {me}af, {me}bf"
                );
                if self.tc.is_some() {
                    let op = match op {
                        FOp::Add => TC_X87_ADD,
                        FOp::Sub | FOp::SubR => TC_X87_SUB,
                        FOp::Mul => TC_X87_MUL,
                        FOp::Div | FOp::DivR => TC_X87_DIV,
                    };
                    self.x87_pc(me, op, &format!("{me}af"), &format!("{me}bf"));
                }
                let _ = writeln!(self.body, "  {me}r0 = bitcast double {me}rf to i64");
                if self.tc.is_some() {
                    // Keep payload selection off the non-NaN path and
                    // share the cold helper across this module's arithmetic.
                    let from = self.cur.clone();
                    let nan = self.fresh("x87nan");
                    let end = self.fresh("x87ok");
                    let _ = writeln!(
                        self.body,
                        "  {me}ordered = fcmp ord double {me}rf, {me}rf\n  br i1 {me}ordered, label %{end}, label %{nan}"
                    );
                    self.label(nan.clone());
                    let _ = writeln!(
                        self.body,
                        "  {me}fix = call i64 @tcir_x87_nan(i64 {a}, i64 {b})\n  br label %{end}"
                    );
                    self.label(end);
                    let _ = writeln!(
                        self.body,
                        "  {me}r = phi i64 [ {me}r0, %{from} ], [ {me}fix, %{nan} ]"
                    );
                } else {
                    x87_nan(&mut self.body, &format!("{me}fix"), &a, &b);
                    let _ = writeln!(
                        self.body,
                        "  {me}rm = and i64 {me}r0, {}\n  {me}rn = icmp ugt i64 {me}rm, {}\n  {me}r = select i1 {me}rn, i64 {me}fixnan, i64 {me}r0",
                        i64::MAX,
                        0x7ff0_0000_0000_0000i64
                    );
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {p}, align 8");
            }
            X87::Un(op) => {
                // st(0) = op st(0), a sqrt NaN fixed to x86's bits (ir::X87::Un).
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                match op {
                    FUn::Chs => {
                        let _ = writeln!(self.body, "  {me}r = xor i64 {me}x, {}", i64::MIN);
                    }
                    FUn::Abs => {
                        let _ = writeln!(self.body, "  {me}r = and i64 {me}x, {}", i64::MAX);
                    }
                    FUn::Sqrt => {
                        let (abs, inf, qb, dn) = (
                            i64::MAX,
                            0x7ff0_0000_0000_0000i64,
                            1i64 << 51,
                            0xfff8_0000_0000_0000u64 as i64,
                        );
                        let rf = if self.tc.is_some() { "rq" } else { "rf" };
                        let _ = writeln!(
                            self.body,
                            "  {me}xf = bitcast i64 {me}x to double\n  {me}{rf} = call double @llvm.sqrt.f64(double {me}xf)"
                        );
                        if self.tc.is_some() {
                            self.x87_pc(me, TC_X87_SQRT, &format!("{me}xf"), "0.0");
                        }
                        let _ = writeln!(
                            self.body,
                            "  {me}r0 = bitcast double {me}rf to i64\n  {me}rm = and i64 {me}r0, {abs}\n  {me}rn = icmp ugt i64 {me}rm, {inf}\n  {me}xm = and i64 {me}x, {abs}\n  {me}xn = icmp ugt i64 {me}xm, {inf}\n  {me}xq = or i64 {me}x, {qb}\n  {me}s1 = select i1 {me}xn, i64 {me}xq, i64 {dn}\n  {me}r = select i1 {me}rn, i64 {me}s1, i64 {me}r0"
                        );
                    }
                    FUn::Round => self.x87_round(me),
                    FUn::Sin | FUn::Cos | FUn::Tan => {
                        let f = x87win::trig_function(op);
                        let _ = writeln!(
                            self.body,
                            "  {me}xf = bitcast i64 {me}x to double\n  {me}rf = call double @{f}(double {me}xf)\n  {me}r = bitcast double {me}rf to i64"
                        );
                    }
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {p}, align 8");
            }
            X87::Com(src) => {
                // x = st(0), y = the source; st(0) < y ? C0 : == ? C3 : > ? 0 : C3|C2|C0
                // (unordered; runtime fpu.rs FPU::compared).
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}x = load i64, ptr {p}, align 8");
                self.x87_src(src, me);
                let _ = writeln!(
                    self.body,
                    "  {me}af = bitcast i64 {me}x to double\n  {me}bf = bitcast i64 {me}y to double\n  {me}lt = fcmp olt double {me}af, {me}bf\n  {me}eq = fcmp oeq double {me}af, {me}bf\n  {me}gt = fcmp ogt double {me}af, {me}bf\n  {me}c2 = select i1 {me}gt, i32 0, i32 17664\n  {me}c1 = select i1 {me}eq, i32 16384, i32 {me}c2\n  {me} = select i1 {me}lt, i32 256, i32 {me}c1"
                );
            }
        }
    }

    fn load_state(&mut self, off: u32) -> String {
        self.n += 1;
        let (p, v) = (
            format!("%b{}_s{}", self.bi, self.n),
            format!("%b{}_l{}", self.bi, self.n),
        );
        let (base, off) = self.sbase(off);
        let (atomic, order) = state_load_qualifiers(off, self.scalar_saves && base == "%st");
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {v} = load{atomic} i32, ptr {p}{order}, align 4, !tbaa !2"
        );
        v
    }
    /// tc: return `(kind << 32) | pc`.
    /// tc, out of the function (an exit, or before a call): the last control word its fldcw
    /// loaded with PC other than 53 bits (ir::S_FCWNOTE; 0: none) to runtime note_control
    /// (`tcir_fcw_note`), and cleared, as the JIT's xmm_out does: the notice of what the x87
    /// model approximates under it, which Rust mode's fldcw gives through FPU::set_control
    /// (deusex-web issues 2552, 2568). The control word itself goes back by `vec_copy`.
    fn fcw_note(&mut self) {
        if !self.fcwnote {
            return;
        }
        let (t, d) = (self.fresh("fcwn"), self.fresh("fcwd"));
        let _ = writeln!(
            self.body,
            "  %{t}v = load i32, ptr %fcwn, align 4\n  %{t}z = icmp ne i32 %{t}v, 0\n  br i1 %{t}z, label %{t}, label %{d}"
        );
        self.label(t.clone());
        let _ = writeln!(
            self.body,
            "  call void @tcir_fcw_note(i32 %{t}v)\n  store i32 0, ptr %fcwn, align 4\n  br label %{d}"
        );
        self.label(d);
    }
    /// X87::Arith's and fsqrt's precision and rounding control (deusex-web issues 2463, 2568):
    /// in a tc function the double `{me}rq` (rounded to nearest, 53 bits) becomes `{me}rf`,
    /// replaced by the runtime's x87_add .. x87_sqrt of `a` and `b` (`tcir_x87`, the helpers
    /// Rust mode's codegen/fpu.rs calls) when the control word isn't plain (runtime
    /// x87_cw_plain: ((cw | x87_pc_force) & 0xf00) - 0x100 >= 0x300 unsigned); off the common
    /// path. The force is read at run time (`@tcir_x87_pc_force`, runtime fpu_pc.rs PC_FORCE:
    /// 0x200 while PC = 24 is ignored, the default; 0 with THESEUS_X87_PC=1), so PC = 24 takes
    /// the inline path by default, as in Rust mode. A NaN result is fixed to x86's bits after
    /// this, as on the fast path. Not tc: `{me}rf` is the op's.
    fn x87_pc(&mut self, me: &str, op: i32, a: &str, b: &str) {
        let cw = self.load_state(S_FCW);
        let (slow, join) = (self.fresh("x87s"), self.fresh("x87j"));
        let from = self.cur.clone();
        let _ = writeln!(
            self.body,
            "  {me}x87f = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2\n  {me}x87g = zext i16 {me}x87f to i32\n  {me}x87o = or i32 {cw}, {me}x87g\n  {me}x87m = and i32 {me}x87o, 3840\n  {me}x87s = sub i32 {me}x87m, 256\n  {me}x87n = icmp uge i32 {me}x87s, 768\n  br i1 {me}x87n, label %{slow}, label %{join}"
        );
        self.label(slow.clone());
        let _ = writeln!(
            self.body,
            "  {me}x87r = call double @tcir_x87(i32 {op}, i32 {cw}, double {a}, double {b})\n  br label %{join}"
        );
        self.label(join);
        let _ = writeln!(
            self.body,
            "  {me}rf = phi double [ {me}rq, %{from} ], [ {me}x87r, %{slow} ]"
        );
    }
    fn ret_tc(&mut self, kind: u32, pc: &str) {
        let r = self.fresh("rk");
        let _ = writeln!(
            self.body,
            "  %{r}z = zext i32 {pc} to i64\n  %{r} = or i64 %{r}z, {}\n  ret i64 %{r}",
            (kind as u64) << 32
        );
    }
    fn commit_state(&mut self, state: &[V; NP]) {
        self.commit_masked(state, u32::MAX);
    }

    fn commit_masked(&mut self, state: &[V; NP], mask: u32) {
        let writes = if let Some(sig) = self.values {
            // Some paths pass a result through unchanged. The caller
            // need not have written its incoming value to the CPU.
            sig.outputs & !sig.local()
        } else {
            self.dirty | (changed_args(&self.r.blocks[self.bi], state) & !self.resumed)
        } & mask;
        for (k, &v) in state.iter().enumerate() {
            if writes & (1 << k) != 0 {
                let s = self.val(v);
                self.store_state(param_off(k as u32), &s);
            }
        }
    }

    fn exit(&mut self, x: &Exit) {
        if let Some(plan) = self.self_loop {
            plan.resume(self, x);
        }
        let flags = x.state[P_FLAGS as usize];
        let merged = self.late.get(&self.bi).is_some_and(|p| p.returning);
        if x.kind == EXIT_RET && !self.returns_flags {
            self.commit_masked(&x.state, !(1 << P_FLAGS));
        } else if self.guarded_return
            && x.kind == EXIT_RET
            && (merged
                || self.private_return
                || !matches!(
                    self.r.blocks[self.bi].ops[flags as usize],
                    Op::Const(_) | Op::Param(_)
                ))
        {
            // The caller can discard arithmetic flags only on the edge back
            // to its own continuation. Keep DF and every untracked bit.
            self.commit_masked(&x.state, !(1 << P_FLAGS));
            let (cold, join) = (self.fresh("full_flags"), self.fresh("exit_flags"));
            let tag = self.fresh("test_return");
            let word = if merged {
                format!("%b{}_preserved", self.bi)
            } else {
                self.val(flags)
            };
            let pc = self.val(x.pc);
            let keep = self.return_flags_mask();
            let _ = writeln!(
                self.body,
                "  %{tag}pc = zext i32 {pc} to i64\n  %{tag}ok = icmp eq i64 %{tag}pc, %dead_return\n  %{tag}base = and i32 {word}, {keep}\n  br i1 %{tag}ok, label %{join}, label %{cold}, !prof !5"
            );
            let prev = self.cur.clone();
            self.label(cold.clone());
            let word = if merged {
                let value = format!("%b{}_cold{}_p{P_FLAGS}", self.bi, self.cold_flags.len());
                self.cold_flags.push(self.body.len());
                value
            } else {
                word
            };
            let _ = writeln!(self.body, "  br label %{join}");
            self.label(join);
            let _ = writeln!(
                self.body,
                "  %{tag}word = phi i32 [ %{tag}base, %{prev} ], [ {word}, %{cold} ]"
            );
            self.store_state(S_FLAGS, &format!("%{tag}word"));
        } else {
            self.commit_state(&x.state);
        }
        if let Some(sig) = self.values {
            return self.return_values(sig, x);
        }
        if self.tc.is_some() {
            let pc = self.val(x.pc);
            self.fcw_note();
            let tag = self.fresh("vo");
            vec_copy(&mut self.body, self.vmask, false, &tag);
            if x.kind == EXIT_TRAP {
                // The interpreter's step in place (runtime tcir_trap): its report and panic,
                // or the exit to take after the instruction it ran.
                let r = self.fresh("tr");
                let _ = writeln!(
                    self.body,
                    "  %{r} = call i64 @tcir_trap(ptr %st, i32 {pc})\n  ret i64 %{r}"
                );
            } else {
                self.ret_tc(x.kind, &pc);
            }
            return;
        }
        for (off, val) in [
            (S_KIND, x.kind),
            (S_AT, x.at),
            (S_COUNT, x.count),
            (S_FRAME, x.frame),
            (S_NEXT, x.next),
        ] {
            self.store_state(off, &format!("{}", val as i32));
        }
        let pc = self.val(x.pc);
        let _ = writeln!(self.body, "  ret i32 {pc}");
    }
    fn edge(&mut self, to: B, mut args: Vec<String>) {
        if self
            .exchange
            .is_some_and(|p| p.preheader == self.bi && p.head == to as usize)
        {
            // Seed both PHIs. Leaving the first word undefined lets the
            // previous outer iteration's value stay live across the reset.
            self.body += "  %exchange_mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %exchange_serial = icmp eq i8 %exchange_mode, 0
  store i32 0, ptr %exchange_slot, align 4
  store i1 false, ptr %exchange_valid, align 1\n";
        }
        if let Some(repeat) = self.repeat {
            repeat.guard(self, to, &mut args);
        }
        if let Some(plan) = self.tail.filter(|p| p.block == to) {
            plan.prepare(self, &mut args);
        }
        // A pair exposes independent reads without a long scalar tail
        // for a dot product or many copies of a conditional exchange.
        let pair = if to as usize == self.bi {
            self.unroll_pairs
                || self.tc.is_some() && reduce::load_product(&self.r.blocks[self.bi], to)
        } else {
            self.tc.is_some()
                && (to as usize) < self.bi
                && reduce::conditional_pair(self.r, self.bi, to)
        };
        let unroll = self
            .loops
            .get(self.bi)
            .and_then(Option::as_ref)
            .and_then(|p| p.unroll);
        // Pack adjacent elements inside the unrolled body. Vectorizing
        // across trips instead would require strided loads and shuffles.
        let hint = if to as usize == self.bi && self.divide_streams() {
            ", !llvm.loop !26"
        } else if self.nested_dot && to as usize == self.bi {
            ", !llvm.loop !16, !tc.nested.dot !{}"
        } else if self.lookup_loop == Some((self.bi as B, to))
            || self.native_sse
                && to as usize == self.bi
                && unroll == Some(ranges::Unroll::Accumulator)
        {
            ", !llvm.loop !16"
        } else if pair {
            ", !llvm.loop !6"
        } else if self.tc.is_some()
            && to as usize == self.bi
            && self.guest_volatile().is_empty()
            && reduce::descending_add(&self.r.blocks[self.bi].ops, to)
        {
            ", !llvm.loop !24"
        } else if let Some(plan) = self.move_loop
            && (plan.head, plan.latch) == (to, self.bi as B)
        {
            if plan.reduction {
                ", !llvm.loop !10, !tc.move.reduction !{}"
            } else {
                ", !llvm.loop !12"
            }
        } else if to as usize == self.bi
            && (unroll == Some(ranges::Unroll::Bytes)
                || !self.fixed_tops.is_empty() && reduce::x87_dot(&self.r.blocks[self.bi].ops, to)
                // In a private byte scan the next address is independent
                // of the carried multiply. Keep the test after each load.
                || self.integer_leaf
                    && self.leaves.iter().any(|l| l.pc == self.r.pc)
                    && ranges::byte_product(&self.r.blocks[self.bi], to))
        {
            ", !llvm.loop !10"
        } else {
            ""
        };
        let _ = writeln!(self.body, "  br label %b{to}{hint}");
        self.incoming
            .entry(to as usize)
            .or_default()
            .push((self.cur.clone(), args));
    }
    fn target(&mut self, t: &Target, taken_fcc: Option<predicate::Status>) {
        match t {
            Target::Out(x) => self.exit(x),
            Target::Block(e) => {
                if let Some(p) = &e.poll {
                    self.n += 1;
                    let c = format!("%b{}_poll{}", self.bi, self.n);
                    let (px, go) = (self.fresh("px"), self.fresh("go"));
                    let _ = writeln!(
                        self.body,
                        "  {c}r = call i32 @jit_poll(ptr %st)\n  {c} = icmp ne i32 {c}r, 0\n  br i1 {c}, label %{px}, label %{go}"
                    );
                    self.label(px);
                    self.exit(p);
                    self.label(go);
                }
                self.check_loop_entry(e);
                let mut args: Vec<_> = e.args.iter().map(|&a| self.val(a)).collect();
                if let Some(fcc) = taken_fcc {
                    self.apply_status(&mut args[0], fcc);
                }
                self.scan_prefix(e.to, &mut args);
                self.reduce_prefix(e.to, &mut args);
                self.check_byte_bases(e.to, &args);
                self.delay_flags(e, &args);
                self.edge(e.to, args);
            }
        }
    }

    /// A guest jump table becomes a chain of comparisons against the
    /// *loaded* target. SimplifyCFG splits long chains into several
    /// switches. Keep one switch so the backend can index the complete
    /// range, including holes that take the ordinary dynamic exit.
    fn target_table(&mut self) -> Option<()> {
        let b = &self.r.blocks[self.bi];
        if b.ops.len() < 128 * 3 || self.tc.is_none() || self.r.blocks.len() > 1024 {
            return None;
        }
        let [ops @ .., Op::Br(default @ Target::Out(exit))] = b.ops.as_slice() else {
            return None;
        };
        if !matches!(ops[exit.pc as usize], Op::Load { size: 4, .. }) {
            return None;
        }
        // Keep the prefix, including any pending flag calculations.
        // After the first branch only hoist pure masks. A comparison
        // that also supplies an edge operand must survive.
        let next = ops.iter().position(|op| matches!(op, Op::BrIf(..)))?;
        let compared =
            |&v: &V| v as usize >= next && matches!(ops[v as usize], Op::Bin(Bin::Eq, ..));
        if ops[..next].iter().any(|op| matches!(op, Op::X87(_))) || exit.state.iter().any(compared)
        {
            return None;
        }
        let mut cases = Vec::new();
        let mut masks = Vec::new();
        for (i, op) in ops.iter().enumerate().skip(next) {
            let Op::BrIf(cond, target @ Target::Block(e)) = op else {
                match op {
                    Op::Param(_) | Op::Const(_) | Op::Bin(Bin::Eq, ..) => {}
                    Op::Bin(Bin::And, a, b) if !compared(a) && !compared(b) => masks.push(i),
                    _ => return None,
                }
                continue;
            };
            let Op::Bin(Bin::Eq, value, k) = ops[*cond as usize] else {
                return None;
            };
            let Op::Const(pc) = ops[k as usize] else {
                return None;
            };
            if value != exit.pc
                || e.poll.is_some()
                || e.args.iter().any(compared)
                || pc != self.r.blocks[e.to as usize].pc
                || cases.last().is_some_and(|&(_, prev, _)| pc <= prev)
            {
                return None;
            }
            cases.push((i, pc, target));
        }
        if !(128..=256).contains(&cases.len()) {
            return None;
        }
        let width = u64::from(cases.last()?.1 - cases[0].1) + 1;
        if width > 8192 || width > 50 * cases.len() as u64 {
            return None;
        }
        // llc's density threshold applies to the public entry switch
        // too. Bound its potential table ranges, omitting gaps too large
        // for a single table. Leave multiple large dispatchers alone.
        let mut entries: Vec<_> = self.r.entries.iter().map(|&(pc, _)| pc).collect();
        entries.sort_unstable();
        let slots = entries.windows(2).fold(1u64, |n, w| {
            let gap = w[1] - w[0];
            n + if gap >= 8192 { 1 } else { u64::from(gap) }
        });
        if slots > 12288
            || self.r.blocks.iter().enumerate().any(|(i, b)| {
                i != self.bi && b.ops.iter().filter(|op| matches!(op, Op::BrIf(..))).count() >= 64
            })
        {
            return None;
        }

        self.ops(0..next, None);
        for i in masks {
            self.ops(i..i + 1, None);
        }
        let unknown = self.fresh("unknown");
        let pc = self.val(exit.pc);
        let _ = writeln!(self.body, "  switch i32 {pc}, label %{unknown} [");
        for &(i, addr, _) in &cases {
            let _ = writeln!(self.body, "    i32 {addr}, label %b{}_case{i}", self.bi);
        }
        self.body.push_str("  ], !tc.bounded.switch !{}\n");
        for (i, _, target) in cases {
            self.label(format!("b{}_case{i}", self.bi));
            self.target(target, None);
        }
        self.label(unknown);
        self.target(default, None);
        Some(())
    }

    fn branch_if(&mut self, cond: &str, t: &Target, taken_fcc: Option<predicate::Status>) {
        let (yes, no) = (self.fresh("t"), self.fresh("f"));
        let hint = if matches!(t, Target::Block(e) if self.grow == Some(e.to)) {
            ", !prof !18"
        } else if let Some(plan) = self.self_loop {
            plan.branch_hint(self.bi, t)
        } else {
            ""
        };
        let _ = writeln!(self.body, "  br i1 {cond}, label %{yes}, label %{no}{hint}");
        self.label(yes);
        self.target(t, taken_fcc);
        self.label(no);
    }

    /// A register can carry a recurring copy size across a call. Only
    /// try a size observed in this same register at another MOVSD in
    /// the function. The runtime guard checks ECX again at every site.
    fn movsd_count(&self, value: V) -> Option<u32> {
        let ops = &self.r.blocks[self.bi].ops;
        let k = match ops[value as usize] {
            Op::Const(n @ 1..=16) => return Some(n),
            Op::Param(k @ (3..=5 | 7)) => k as usize,
            _ => return None,
        };
        let mut hint = None;
        for b in &self.r.blocks {
            for op in &b.ops {
                if let Op::RepStr {
                    movs: true,
                    size: 4,
                    seg: 3,
                    state,
                } = op
                    && let Op::Const(n @ 1..=16) = b.ops[state[1] as usize]
                    && matches!(b.ops[state[k] as usize], Op::Const(x) if x == n)
                {
                    if hint.is_some_and(|old| old != n) {
                        return None;
                    }
                    hint = Some(n);
                }
            }
        }
        hint
    }

    fn ops(&mut self, range: std::ops::Range<usize>, mut stack: Option<&mut x87win::Stack>) {
        let b = &self.r.blocks[self.bi];
        let start = range.start;
        let end = range.end;
        let mut merged_until = 0;
        let mut converted = None;
        let mut lane_stored: Vec<usize> = Vec::new();
        let mut fist_high = None;
        let mask = self.native_sse.then(|| reduce::word_mask(&b.ops)).flatten();
        for v in range {
            let op = &b.ops[v];
            if v < merged_until && matches!(op, Op::Select(..)) {
                continue;
            }
            let me = self.val(v as V);
            match op {
                Op::Param(_) | Op::Const(_) => {}
                Op::LoadState(off) => {
                    let l = self.load_state(*off);
                    let _ = writeln!(self.body, "  {me} = add i32 {l}, 0");
                }
                Op::StoreState(..) if lane_stored.contains(&v) => {}
                Op::StoreState(off, x) => {
                    // A whole packed result into its register: one store of the vector, so
                    // that LLVM keeps the register a vector across blocks (four dword stores
                    // become four scalars, which it then joins two by two). The vector is a
                    // value of the function its operation is in, never of a window's outlined
                    // copy (they are barriers): that copy stores the four dwords it is given.
                    if !self.outlined
                        && let Some(rest) = packed_store(&b.ops[..end], v, *off, *x)
                    {
                        lane_stored.extend(rest);
                        self.n += 1;
                        let p = format!("%b{}_s{}", self.bi, self.n);
                        let (base, o) = self.sbase(*off);
                        let _ = writeln!(
                            self.body,
                            "  {p} = getelementptr inbounds i8, ptr {base}, i64 {o}\n  store <4 x i32> %b{}_v{x}v, ptr {p}, align 4, !tbaa !2",
                            self.bi
                        );
                        continue;
                    }
                    let s = self.val(*x);
                    self.store_state(*off, &s);
                }
                Op::InRanges(x, ranges) => {
                    // Same wrapping comparisons as the short form in front::code_hit.
                    let x = self.val(*x);
                    let mut any = "false".to_string();
                    for (i, &(lo, n)) in ranges.iter().enumerate() {
                        let _ = writeln!(
                            self.body,
                            "  {me}d{i} = sub i32 {x}, {lo}\n  {me}c{i} = icmp ult i32 {me}d{i}, {n}\n  {me}a{i} = or i1 {any}, {me}c{i}"
                        );
                        any = format!("{me}a{i}");
                    }
                    let _ = writeln!(self.body, "  {me} = zext i1 {any} to i32");
                }
                Op::Bin(bo, x, y) => {
                    if *bo == Bin::Mul && self.zero_product(v as V, &me).is_some() {
                        continue;
                    }
                    if let Some((m, index)) = mask
                        && v == m as usize
                    {
                        let bit = self.val(index);
                        let _ = writeln!(
                            self.body,
                            r#"  {me} = call i32 asm "btsl $2, $0", "=r,0,r,~{{flags}}"(i32 0, i32 {bit}) willreturn memory(none)"#
                        );
                        continue;
                    }
                    // Compare element counts before shifting both byte spans.
                    // Equal SARs, like equal SHRs, order the high bits as
                    // unsigned integers in this test. Set the low bits of
                    // the left span to accept the entire equal-count bucket.
                    // Keep the actual shifts for live results and CMP flags.
                    if *bo == Bin::GeU
                        && self.grow.is_some()
                        && start == 0
                        && self.fast.is_empty()
                        && self.copy_flags.is_none()
                        && let Op::Bin(shift @ (Bin::ShrS | Bin::ShrU), a, s) = b.ops[*x as usize]
                        && let Op::Bin(other, z, t) = b.ops[*y as usize]
                        && shift == other
                        && let Op::Const(n @ 1..=31) = b.ops[s as usize]
                        && matches!(b.ops[t as usize], Op::Const(k) if k == n)
                    {
                        let (a, z, mask) = (self.val(a), self.val(z), (1u32 << n) - 1);
                        let _ = writeln!(
                            self.body,
                            "  {me}span = or i32 {a}, {mask}\n  {me}c = icmp uge i32 {me}span, {z}\n  {me} = zext i1 {me}c to i32"
                        );
                        continue;
                    }
                    // A promoted callback has to preserve the whole flags
                    // word across the next cache probe and possible miss.
                    if self.callback_body
                        && self.integer_leaf
                        && *bo == Bin::Or
                        && start == 0
                        && self.fast.is_empty()
                        && self.copy_flags.is_none()
                        && let Some(byte) = leaf::byte_flags(&b.ops, *x, *y)
                    {
                        let byte = self.val(byte);
                        let _ = writeln!(
                            self.body,
                            "  {me}idx = zext i32 {byte} to i64\n  {me}ptr = getelementptr inbounds i8, ptr @tcir_byte_flags, i64 {me}idx\n  {me}bits = load i8, ptr {me}ptr, align 1\n  {me} = zext i8 {me}bits to i32"
                        );
                        continue;
                    }
                    if self.integer_leaf
                        && *bo == Bin::Ne
                        && let Some((kind, a, b)) = leaf::overflow(&b.ops, *x, *y)
                    {
                        let (a, b) = (self.val(a), self.val(b));
                        let _ = writeln!(
                            self.body,
                            "  {me}ov = call {{i32, i1}} @llvm.{kind}.with.overflow.i32(i32 {a}, i32 {b})\n  {me}c = extractvalue {{i32, i1}} {me}ov, 1\n  {me} = zext i1 {me}c to i32"
                        );
                        continue;
                    }
                    if *bo == Bin::Or
                        && self.tc.is_some()
                        && self.fast.is_empty()
                        && self.copy_flags.is_none()
                        // The checked return already sinks arithmetic flags. Do
                        // not introduce an earlier branch for the same work.
                        && !self.guarded_return
                        && self.stack_add_flags(&me, *x, *y, start).is_some()
                    {
                        continue;
                    }
                    // FNSTSW only replaces AX. Using the invariant high
                    // word lets LLVM sink status packing past the loop.
                    let high_eax = *bo == Bin::And
                        && (self.loop_eax.is_some()
                            || self.extremum.is_some_and(|plan| plan.high_eax))
                        && matches!(b.ops[*x as usize], Op::Param(0))
                        && matches!(b.ops[*y as usize], Op::Const(0xffff_0000));
                    let y = if *bo == Bin::Or && stack.is_some() && self.fast.is_empty() {
                        self.flag_update(v, *x, *y).unwrap_or_else(|| self.val(*y))
                    } else {
                        self.val(*y)
                    };
                    if self.grow.is_some()
                        && *bo == Bin::Or
                        && self.fast.is_empty()
                        && self.copy_flags.is_none()
                        && let Op::Bin(Bin::And, raw, mask) = b.ops[*x as usize]
                        && matches!(b.ops[raw as usize], Op::Param(P_FLAGS))
                        && matches!(b.ops[mask as usize], Op::Const(m) if m == !division::ARITHMETIC_FLAGS)
                    {
                        self.grow_flags
                            .insert(me.clone(), (self.val(raw), y.clone()));
                    }
                    let x = if high_eax {
                        self.loop_eax
                            .map_or_else(|| "%e0".to_owned(), |(bi, v)| self.val_at(bi, v))
                    } else {
                        self.val(*x)
                    };
                    let cmp = match bo {
                        Bin::Eq => Some("eq"),
                        Bin::Ne => Some("ne"),
                        Bin::LtU => Some("ult"),
                        Bin::LtS => Some("slt"),
                        Bin::LeU => Some("ule"),
                        Bin::LeS => Some("sle"),
                        Bin::GtU => Some("ugt"),
                        Bin::GtS => Some("sgt"),
                        Bin::GeU => Some("uge"),
                        Bin::GeS => Some("sge"),
                        _ => None,
                    };
                    let fcmp = match bo {
                        Bin::FEq => Some("oeq"),
                        Bin::FLt => Some("olt"),
                        Bin::FLe => Some("ole"),
                        Bin::FUno => Some("uno"),
                        _ => None,
                    };
                    if let Some(p) = fcmp {
                        let _ = writeln!(
                            self.body,
                            "  {me}fx = bitcast i32 {x} to float\n  {me}fy = bitcast i32 {y} to float\n  {me}c = fcmp {p} float {me}fx, {me}fy\n  {me} = zext i1 {me}c to i32"
                        );
                    } else if let Some(f) = match bo {
                        Bin::FAdd => Some("fadd"),
                        Bin::FSub => Some("fsub"),
                        Bin::FMul => Some("fmul"),
                        // irsimd: divss, divps.
                        Bin::FDiv => Some("fdiv"),
                        _ => None,
                    } {
                        if self.native_sse {
                            let _ = writeln!(
                                self.body,
                                "  {me}fx = bitcast i32 {x} to float\n  {me}fy = bitcast i32 {y} to float"
                            );
                            sse_op(
                                &mut self.body,
                                &me,
                                &f[1..],
                                false,
                                &format!("{me}fx"),
                                &format!("{me}fy"),
                            );
                            continue;
                        }
                        if self.tc.is_some() {
                            let _ = writeln!(
                                self.body,
                                "  {me}fx = bitcast i32 {x} to float\n  {me}fy = bitcast i32 {y} to float\n  {me}fr = {f} float {me}fx, {me}fy\n  {me} = call i32 @tcir_result32(float {me}fr, i32 {x}, i32 {y})"
                            );
                            continue;
                        }
                        // ir::Bin::FAdd: x86's NaN when the result is one (LLVM leaves it open).
                        let nan = |v: &str, n: &str| {
                            format!(
                                "  {me}{n}a = and i32 {v}, 2147483647\n  {me}{n} = icmp ugt i32 {me}{n}a, 2139095040\n"
                            )
                        };
                        let _ = write!(
                            self.body,
                            "  {me}fx = bitcast i32 {x} to float\n  {me}fy = bitcast i32 {y} to float\n  {me}fr = {f} float {me}fx, {me}fy\n  {me}r = bitcast float {me}fr to i32\n{}{}{}  {me}qx = or i32 {x}, 4194304\n  {me}qy = or i32 {y}, 4194304\n  {me}dy = select i1 {me}ny, i32 {me}qy, i32 -4194304\n  {me}dx = select i1 {me}nx, i32 {me}qx, i32 {me}dy\n  {me} = select i1 {me}nr, i32 {me}dx, i32 {me}r\n",
                            nan(&x, "nx"),
                            nan(&y, "ny"),
                            nan(&format!("{me}r"), "nr"),
                        );
                    } else if *bo == Bin::MulHU {
                        let _ = writeln!(
                            self.body,
                            "  {me}x = zext i32 {x} to i64\n  {me}y = zext i32 {y} to i64\n  {me}p = mul i64 {me}x, {me}y\n  {me}h = lshr i64 {me}p, 32\n  {me} = trunc i64 {me}h to i32"
                        );
                    } else if *bo == Bin::MulHS {
                        let _ = writeln!(
                            self.body,
                            "  {me}x = sext i32 {x} to i64\n  {me}y = sext i32 {y} to i64\n  {me}p = mul i64 {me}x, {me}y\n  {me}h = ashr i64 {me}p, 32\n  {me} = trunc i64 {me}h to i32"
                        );
                    } else if let Some(c) = cmp {
                        let _ = writeln!(
                            self.body,
                            "  {me}c = icmp {c} i32 {x}, {y}\n  {me} = zext i1 {me}c to i32"
                        );
                    } else {
                        let o = match bo {
                            Bin::Add => "add",
                            Bin::Sub => "sub",
                            Bin::And => "and",
                            Bin::Or => "or",
                            Bin::Xor => "xor",
                            Bin::Shl => "shl",
                            Bin::ShrU => "lshr",
                            Bin::Mul => "mul",
                            _ => "ashr",
                        };
                        let _ = writeln!(self.body, "  {me} = {o} i32 {x}, {y}");
                    }
                }
                Op::Eqz(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp eq i32 {x}, 0\n  {me} = zext i1 {me}c to i32"
                    );
                }
                Op::F32ToI32(x) | Op::F32ToI32Near(x) => {
                    if self.native_sse
                        && let Some(i) = indefinite_use(&b.ops, v, *x)
                    {
                        converted = Some(i);
                        // cvttss2si, cvtss2si themselves: the host's MXCSR is never changed, so
                        // the second rounds to nearest even, and both give the integer indefinite
                        // for a NaN or a value out of range. The same bits as the portable forms
                        // below for every input the front end's range select lets through.
                        let t = if matches!(op, Op::F32ToI32(_)) {
                            "t"
                        } else {
                            ""
                        };
                        let x = self.val(*x);
                        let _ = writeln!(
                            self.body,
                            "  {me}f = bitcast i32 {x} to float\n  {me}w = insertelement <4 x float> zeroinitializer, float {me}f, i32 0\n  {me} = call i32 @llvm.x86.sse.cvt{t}ss2si(<4 x float> {me}w)"
                        );
                    } else if matches!(op, Op::F32ToI32(_)) {
                        let x = self.val(*x);
                        let _ = writeln!(
                            self.body,
                            "  {me}f = bitcast i32 {x} to float\n  {me} = call i32 @llvm.fptosi.sat.i32.f32(float {me}f)"
                        );
                    } else {
                        let x = self.val(*x);
                        let _ = writeln!(
                            self.body,
                            "  {me}f = bitcast i32 {x} to float\n  {me}d = fpext float {me}f to double\n  {me}r = call double @llvm.roundeven.f64(double {me}d)\n  {me} = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)"
                        );
                    }
                }
                Op::Count(n) => {
                    // The runtime's counters (ircount.rs): [inline, helper, ..].
                    for (j, &k) in n.iter().enumerate().filter(|(_, k)| **k > 0) {
                        let _ = writeln!(
                            self.body,
                            "  {me}c{j} = atomicrmw add ptr getelementptr inbounds ([5 x i64], ptr @tcir_count, i64 0, i64 {j}), i64 {k} monotonic"
                        );
                    }
                }
                Op::Fence => {
                    let _ = writeln!(self.body, "  fence seq_cst");
                }
                Op::Swap { size, addr, val } => {
                    let (a, v) = (self.val(*addr), self.val(*val));
                    let _ = writeln!(
                        self.body,
                        "  {me} = call i32 @tcir_xchg(ptr %st, i32 {size}, i32 {a}, i32 {v})"
                    );
                }
                Op::PortIn(p) => {
                    let p = self.val(*p);
                    let _ = writeln!(self.body, "  {me} = call i32 @tcir_port_in(i32 {p})");
                }
                // irops: a lock-prefixed read-modify-write (runtime tcir.rs tcir_locked).
                Op::Locked {
                    op,
                    size,
                    addr,
                    val,
                } => {
                    let (a, v) = (self.val(*addr), self.val(*val));
                    let _ = writeln!(
                        self.body,
                        "  {me} = call i32 @tcir_locked(ptr %st, i32 {op}, i32 {size}, i32 {a}, i32 {v})"
                    );
                }
                // irops: cmpxchg and cmpxchg8b with memory (runtime tcir.rs tcir_cmpxchg,
                // tcir_cmpxchg8b); without a lock the store runs on a match only.
                Op::CmpXchg {
                    locked,
                    size,
                    addr,
                    expect,
                    new,
                } => {
                    let (a, e, n) = (self.val(*addr), self.val(*expect), self.val(*new));
                    if *locked {
                        let _ = writeln!(
                            self.body,
                            "  {me} = call i32 @tcir_cmpxchg(ptr %st, i32 {size}, i32 {a}, i32 {e}, i32 {n})"
                        );
                    } else {
                        let t = ["", "i8", "i16", "", "i32"][*size as usize];
                        let (new, old) = if *size == 4 {
                            (
                                format!("  {me}n = add i32 {n}, 0"),
                                format!("  {me} = add i32 {me}l, 0"),
                            )
                        } else {
                            (
                                format!("  {me}n = trunc i32 {n} to {t}"),
                                format!("  {me} = zext {t} {me}l to i32"),
                            )
                        };
                        let _ = writeln!(
                            self.body,
                            "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a\n  {me}l = load {t}, ptr {me}p, align 1, !tbaa !4\n{old}\n{new}\n  {me}c = icmp eq i32 {me}, {e}"
                        );
                        self.store_on(&me, t);
                    }
                }
                Op::CmpXchg8 {
                    locked,
                    addr,
                    expect,
                    new,
                } => {
                    let a = self.val(*addr);
                    for (s, [lo, hi]) in [("e", expect), ("n", new)] {
                        let (lo, hi) = (self.val(*lo), self.val(*hi));
                        let _ = writeln!(
                            self.body,
                            "  {me}{s}l = zext i32 {lo} to i64\n  {me}{s}h = zext i32 {hi} to i64\n  {me}{s}s = shl i64 {me}{s}h, 32\n  {me}{s} = or i64 {me}{s}s, {me}{s}l"
                        );
                    }
                    if *locked {
                        let _ = writeln!(
                            self.body,
                            "  {me}t = call i64 @tcir_cmpxchg8b(ptr %st, i32 {a}, i64 {me}e, i64 {me}n)"
                        );
                    } else {
                        let _ = writeln!(
                            self.body,
                            "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a\n  {me}t = load i64, ptr {me}p, align 1, !tbaa !4\n  {me}c = icmp eq i64 {me}t, {me}e"
                        );
                        self.store_on(&me, "i64");
                    }
                    let _ = writeln!(self.body, "  {me} = trunc i64 {me}t to i32");
                }
                Op::CmpXchg8Hi(x) => {
                    // The old value (`CmpXchg8`'s `t`): verify checks it is one.
                    let _ = writeln!(
                        self.body,
                        "  {me}s = lshr i64 %b{}_v{x}t, 32\n  {me} = trunc i64 {me}s to i32",
                        self.bi
                    );
                }
                Op::I32ToF32(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(
                        self.body,
                        "  {me}f = sitofp i32 {x} to float\n  {me} = bitcast float {me}f to i32"
                    );
                }
                Op::Popcnt(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(self.body, "  {me} = call i32 @llvm.ctpop.i32(i32 {x})");
                }
                Op::Store { .. } | Op::X87(X87::StoreF64(_)) if self.redundant_store(v) => {}
                Op::X87(x) => match stack.as_deref_mut() {
                    Some(st) => self.fast_x87(st, *x, &me, v),
                    None => self.x87(x, &me),
                },
                Op::Sd(x) => self.sd(x, &me),
                Op::Select(_, a, _) if converted == Some(v) => {
                    let _ = writeln!(self.body, "  {me} = add i32 {}, 0", self.val(*a));
                }
                Op::Select(c, a, bb) => {
                    let (c, a, bb) = (self.val(*c), self.val(*a), self.val(*bb));
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp ne i32 {c}, 0\n  {me} = select i1 {me}c, i32 {a}, i32 {bb}"
                    );
                }
                Op::Div {
                    signed,
                    part,
                    hi,
                    lo,
                    d,
                } => {
                    if self.tc.is_some()
                        && *signed
                        && let Op::Bin(Bin::ShrS, x, shift) = b.ops[*hi as usize]
                        && x == *lo
                        && matches!(b.ops[shift as usize], Op::Const(31))
                    {
                        self.signed_div32(&me, v as V, *part, *lo, *d);
                        continue;
                    }
                    // A divisor that can't trap (0, and -1 when signed: x / -1 is -x, which
                    // wraps where the quotient doesn't fit, as `Ok` says); LLVM folds the parts'
                    // common code.
                    let (hi, lo, d) = (self.val(*hi), self.val(*lo), self.val(*d));
                    let _ = writeln!(
                        self.body,
                        "  {me}h = zext i32 {hi} to i64\n  {me}s = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}x = or i64 {me}s, {me}l"
                    );
                    let w = match (signed, part) {
                        (false, DivPart::Ok) => format!(
                            "  {me}k = icmp ult i32 {hi}, {d}\n  {me} = zext i1 {me}k to i32"
                        ),
                        (false, _) => format!(
                            "  {me}z = icmp eq i32 {d}, 0\n  {me}e = zext i32 {d} to i64\n  {me}y = select i1 {me}z, i64 1, i64 {me}e\n  {me}q = {} i64 {me}x, {me}y\n  {me} = trunc i64 {me}q to i32",
                            if *part == DivPart::Quot {
                                "udiv"
                            } else {
                                "urem"
                            }
                        ),
                        (true, _) => {
                            let common = format!(
                                "  {me}d1 = add i32 {d}, 1\n  {me}z = icmp ult i32 {me}d1, 2\n  {me}e = sext i32 {d} to i64\n  {me}y = select i1 {me}z, i64 1, i64 {me}e\n  {me}r = srem i64 {me}x, {me}y\n  {me}v = sdiv i64 {me}x, {me}y\n  {me}n = sub i64 0, {me}x\n  {me}m = icmp eq i32 {d}, -1\n  {me}q = select i1 {me}m, i64 {me}n, i64 {me}v\n"
                            );
                            match part {
                                DivPart::Quot => format!("{common}  {me} = trunc i64 {me}q to i32"),
                                DivPart::Rem => format!("{common}  {me} = trunc i64 {me}r to i32"),
                                DivPart::Ok => format!(
                                    "{common}  {me}t = trunc i64 {me}q to i32\n  {me}b = sext i32 {me}t to i64\n  {me}f = icmp eq i64 {me}b, {me}q\n  {me}nz = icmp ne i32 {d}, 0\n  {me}k = and i1 {me}f, {me}nz\n  {me} = zext i1 {me}k to i32"
                                ),
                            }
                        }
                    };
                    let _ = writeln!(self.body, "{w}");
                }
                Op::Load128(addr) | Op::Store128(addr, _) => {
                    let a = self.val(*addr);
                    let vol = self.guest_volatile();
                    let _ = writeln!(
                        self.body,
                        "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a"
                    );
                    if let Op::Store128(_, lanes) = op {
                        let values = lanes.map(|v| self.val(v));
                        let vec = pack_lanes(&mut self.body, &format!("{me}lane"), &values);
                        let _ = writeln!(
                            self.body,
                            "  store {vol}<4 x i32> {vec}, ptr {me}p, align 1, !tbaa !4"
                        );
                    } else {
                        let _ = writeln!(
                            self.body,
                            "  {me}v = load {vol}<4 x i32>, ptr {me}p, align 1, !tbaa !4\n  {me} = extractelement <4 x i32> {me}v, i32 0"
                        );
                    }
                }
                Op::Store64(addr, lanes) => {
                    let a = self.val(*addr);
                    let vol = self.guest_volatile();
                    let values = lanes.map(|v| self.val(v));
                    let vec = pack_lanes(&mut self.body, &format!("{me}lane"), &values);
                    let _ = writeln!(
                        self.body,
                        "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a\n  store {vol}<2 x i32> {vec}, ptr {me}p, align 1, !tbaa !4"
                    );
                }
                Op::Load64(addr) => {
                    let a = self.val(*addr);
                    let vol = self.guest_volatile();
                    let _ = writeln!(
                        self.body,
                        "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a\n  {me}v = load {vol}<2 x i32>, ptr {me}p, align 1, !tbaa !4\n  {me} = extractelement <2 x i32> {me}v, i32 0"
                    );
                }
                Op::Load { size, signed, addr } => {
                    if let Some(sig) = self.values
                        && self.bi == sig.entry
                        && let Some(arg) = sig.words.iter().position(|&op| op == Some(v))
                    {
                        self.load_argument(&me, *addr, *size, arg);
                        continue;
                    }
                    if let Some(value) = self.forwarded_load(v) {
                        let _ = writeln!(self.body, "  {me} = add i32 {value}, 0");
                        continue;
                    }
                    let t = ["", "i8", "i16", "", "i32"][*size as usize];
                    let p = self.guest_ptr(*addr, &me, false);
                    let vol = self.guest_volatile();
                    let alias = self.stack_alias(*addr, *size);
                    let _ = writeln!(
                        self.body,
                        "  {me}l = load {vol}{t}, ptr {p}, align 1, !tbaa !4{alias}"
                    );
                    if self
                        .exchange
                        .is_some_and(|p| p.head == self.bi && p.load == v)
                    {
                        // Keep the first load and every parallel load. The
                        // separate invariant select lets LLVM unswitch the
                        // loop without changing either guest store.
                        let _ = writeln!(
                            self.body,
                            "  %have_word = load i1, ptr %exchange_valid, align 1
  %last_word = load i32, ptr %exchange_slot, align 4
  %next_word = select i1 %have_word, i32 %last_word, i32 {me}l
  {me} = select i1 %exchange_serial, i32 %next_word, i32 {me}l, !tc.exchange !{{}}"
                        );
                    } else if self.fast.is_empty()
                        && let Some(link) = self.link.filter(|l| l.load == v)
                    {
                        self.predict_link(&me, link);
                    } else if *size == 4 {
                        let _ = writeln!(self.body, "  {me} = add i32 {me}l, 0");
                    } else {
                        let e = if *signed { "sext" } else { "zext" };
                        let _ = writeln!(self.body, "  {me} = {e} {t} {me}l to i32");
                    }
                }
                Op::Store { .. } if fist_high == Some(v) => {}
                Op::Store { size, addr, val } => {
                    let t = ["", "i8", "i16", "", "i32"][*size as usize];
                    let x = self.val(*val);
                    let p = self.guest_ptr(*addr, &me, false);
                    let vol = self.guest_volatile();
                    if self.native_sse
                        && vol.is_empty()
                        && let Some((frame, _)) = self.aligned
                        && let Some(hi) = frame.paired_fist(&b.ops[..end], self.bi, v)
                    {
                        let alias = self.stack_alias(*addr, 8);
                        let hi = self.val(hi);
                        let _ = writeln!(
                            self.body,
                            "  {me}low = zext i32 {x} to i64
  {me}high = zext i32 {hi} to i64
  {me}shift = shl i64 {me}high, 32
  {me}fist = or i64 {me}low, {me}shift
  store i64 {me}fist, ptr {p}, align 8, !tbaa !4{alias}"
                        );
                        fist_high = Some(v + 3);
                        continue;
                    }
                    let alias = self.stack_alias(*addr, *size);
                    if *size == 4 {
                        let _ = writeln!(
                            self.body,
                            "  store {vol}i32 {x}, ptr {p}, align 1, !tbaa !4{alias}"
                        );
                        if self.fast.is_empty()
                            && self.link.and_then(ranges::Link::store) == Some(v)
                        {
                            let _ = writeln!(
                                self.body,
                                "  store i32 {x}, ptr %b{}_link, align 4",
                                self.bi
                            );
                        }
                    } else {
                        let _ = writeln!(
                            self.body,
                            "  {me}t = trunc i32 {x} to {t}\n  store {vol}{t} {me}t, ptr {p}, align 1, !tbaa !4{alias}"
                        );
                    }
                }
                Op::Spin(true) => {
                    let _ = writeln!(self.body, "  call void @tcir_spin()");
                }
                Op::Barrier => {
                    // Rust mode's `runtime::loop_barrier()`: compiler_fence, then one relaxed
                    // load and a cold call that returns. Nothing is spilled for it: the hook
                    // reads no guest CPU state (winapi gil.rs safepoint), as in Rust mode.
                    let (go, sp) = (self.fresh("bag"), self.fresh("bas"));
                    let _ = writeln!(
                        self.body,
                        "  fence syncscope(\"singlethread\") seq_cst\n  {me}q = load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4\n  {me}z = icmp eq i32 {me}q, 0\n  br i1 {me}z, label %{go}, label %{sp}, !prof !5"
                    );
                    self.label(sp);
                    let _ = writeln!(self.body, "  call void @tcir_safepoint()\n  br label %{go}");
                    self.label(go);
                }
                Op::Rdtsc => {
                    let _ = writeln!(
                        self.body,
                        "  {me}t = call i64 @tcir_rdtsc()\n  {me} = trunc i64 {me}t to i32"
                    );
                }
                Op::RdtscHi(x) => {
                    // The reading's helper value (`Rdtsc`'s `t`): verify checks it is one.
                    let _ = writeln!(
                        self.body,
                        "  {me}s = lshr i64 %b{}_v{x}t, 32\n  {me} = trunc i64 {me}s to i32",
                        self.bi
                    );
                }
                // irops: the decimal adjusts' helper; its flags are the high half.
                Op::Bcd { op, eax, flags, at } => {
                    let (eax, flags, at) = (self.val(*eax), self.val(*flags), *at as i32);
                    let _ = writeln!(
                        self.body,
                        "  {me}t = call i64 @tcir_bcd(i32 {op}, i32 {eax}, i32 {flags}, i32 {at})\n  {me} = trunc i64 {me}t to i32"
                    );
                }
                Op::BcdHi(x) => {
                    // The call's value (`Bcd`'s `t`): verify checks it is one.
                    let _ = writeln!(
                        self.body,
                        "  {me}s = lshr i64 %b{}_v{x}t, 32\n  {me} = trunc i64 {me}s to i32",
                        self.bi
                    );
                }
                // irsimd: sqrtss, sqrtps: x86's NaN when the result is one (ir::Op::F32Sqrt).
                Op::F32Sqrt(x) => {
                    let x = self.val(*x);
                    if self.native_sse {
                        let _ = writeln!(self.body, "  {me}f = bitcast i32 {x} to float");
                        sse_op(&mut self.body, &me, "sqrt", false, "", &format!("{me}f"));
                        continue;
                    }
                    if self.tc.is_some() {
                        let _ = writeln!(
                            self.body,
                            "  {me}f = bitcast i32 {x} to float\n  {me}q = call float @llvm.sqrt.f32(float {me}f)\n  {me} = call i32 @tcir_result32(float {me}q, i32 {x}, i32 0)"
                        );
                        continue;
                    }
                    let _ = writeln!(
                        self.body,
                        "  {me}f = bitcast i32 {x} to float\n  {me}q = call float @llvm.sqrt.f32(float {me}f)\n  {me}r = bitcast float {me}q to i32\n  {me}ra = and i32 {me}r, 2147483647\n  {me}rn = icmp ugt i32 {me}ra, 2139095040\n  {me}xa = and i32 {x}, 2147483647\n  {me}xn = icmp ugt i32 {me}xa, 2139095040\n  {me}xq = or i32 {x}, 4194304\n  {me}d = select i1 {me}xn, i32 {me}xq, i32 -4194304\n  {me} = select i1 {me}rn, i32 {me}d, i32 {me}r"
                    );
                }
                // irsimd: maskmovq, maskmovdqu.
                Op::MaskMov { addr, val, mask } => {
                    let (a, v, m) = (self.val(*addr), self.val(*val), self.val(*mask));
                    let _ = writeln!(
                        self.body,
                        "  call void @tcir_maskmov(ptr %st, i32 {a}, i32 {v}, i32 {m})"
                    );
                }
                // irsimd: ldmxcsr.
                Op::Ldmxcsr(x) => {
                    let x = self.val(*x);
                    let _ = writeln!(self.body, "  call void @tcir_ldmxcsr(i32 {x})");
                }
                Op::RtF32(f, x) => {
                    let x = self.val(*x);
                    self.rt_f32(&me, *f, &x);
                }
                // irsimd: the packed byte and word forms, on LLVM vectors.
                Op::Packed { op, wide, a, b } => {
                    let a = a.map(|x| self.val(x));
                    let b = b.map(|x| self.val(x));
                    packed(&mut self.body, &me, *op, *wide, &a, &b, self.native_sse);
                }
                Op::PackedLane { of, lane } => {
                    // The result vector `packed` named after its op: verify checks it is one.
                    let n = match self.r.blocks[self.bi].ops.get(*of as usize) {
                        Some(Op::Packed { wide: true, .. } | Op::Load128(_)) => 4,
                        _ => 2,
                    };
                    let _ = writeln!(
                        self.body,
                        "  {me} = extractelement <{n} x i32> %b{}_v{of}v, i32 {lane}",
                        self.bi
                    );
                }
                Op::FCmp64(bo, v) => {
                    let p = match bo {
                        Bin::FEq => "oeq",
                        Bin::FLt => "olt",
                        Bin::FLe => "ole",
                        _ => "uno",
                    };
                    let [al, ah, bl, bh] = v.map(|x| self.val(x));
                    for (n, lo, hi) in [("a", al, ah), ("b", bl, bh)] {
                        let _ = writeln!(
                            self.body,
                            "  {me}{n}l = zext i32 {lo} to i64\n  {me}{n}h = zext i32 {hi} to i64\n  {me}{n}s = shl i64 {me}{n}h, 32\n  {me}{n}i = or i64 {me}{n}s, {me}{n}l\n  {me}{n}f = bitcast i64 {me}{n}i to double"
                        );
                    }
                    let _ = writeln!(
                        self.body,
                        "  {me}c = fcmp {p} double {me}af, {me}bf\n  {me} = zext i1 {me}c to i32"
                    );
                }
                Op::FpuImage(k, a) => {
                    // As around a call: the x87 locals to the runtime CPU and back (the image
                    // operations touch nothing else of it).
                    let a = self.val(*a);
                    let tag = &me[1..];
                    // irsimd: fxsave and fxrstor's image holds the MMX and xmm registers too.
                    // fnsave/fsave read the MMX registers (an empty slot's register is the
                    // aliasing mm, runtime fpu.rs image_reg) and frstor writes all eight
                    // (load_stack): the mm locals (bits 8-15) go and come back (issue 2881).
                    let x87 = match k {
                        FpuImage::FxSave | FpuImage::FxRstor => self.vmask,
                        FpuImage::Save(_) | FpuImage::Rstor(_) => {
                            self.vmask & (TC_X87 | TC_DEPTH_MASK | 0xff00)
                        }
                        _ => self.vmask & (TC_X87 | TC_DEPTH_MASK),
                    };
                    vec_copy(&mut self.body, x87, false, &format!("{tag}fo"));
                    let _ = writeln!(
                        self.body,
                        "  call void @tcir_fpu_image(ptr %st, i32 {}, i32 {a})",
                        k.code()
                    );
                    vec_copy(&mut self.body, x87, true, &format!("{tag}fi"));
                }
                Op::DivError {
                    bad,
                    y,
                    op,
                    at,
                    next,
                    state,
                } => {
                    // Rust mode's divide-error path (tc func.rs func_divide_error): the state
                    // and the vector locals to the runtime CPU, Context::divide_error
                    // (`tcir_divide_error`), then on at `next` with the runtime CPU's vector
                    // state (the front end selects its registers and flags), or out unwinding.
                    let normal = self.cur.clone();
                    let (b, y) = (self.val(*bad), self.val(*y));
                    let (de, unw, back, go) = (
                        self.fresh("de"),
                        self.fresh("deu"),
                        self.fresh("deb"),
                        self.fresh("deg"),
                    );
                    let _ = writeln!(
                        self.body,
                        "  {me}c = icmp ne i32 {b}, 0\n  br i1 {me}c, label %{de}, label %{go}"
                    );
                    self.label(de);
                    self.invalidate_indirect();
                    self.commit_state(state);
                    let private = self.private_regs;
                    if private {
                        debug_assert_eq!(self.vmask, 0);
                        self.dispatch_state(false, "divide_out");
                    }
                    // A notice an fldcw before it owes goes first, as before a call.
                    self.fcw_note();
                    let tag = &me[1..];
                    vec_copy(&mut self.body, self.vmask, false, &format!("{tag}do"));
                    // Mark only the exceptional call site cold. This keeps
                    // the common declaration and its cache keys unchanged.
                    let (at, next) = (*at as i32, *next as i32);
                    let _ = writeln!(
                        self.body,
                        "  {me}r = call i32 @tcir_divide_error(ptr %st, i32 {at}, i32 {next}, i32 {y}, i32 {op}) cold"
                    );
                    if private {
                        self.dispatch_state(true, "divide_in");
                    }
                    let _ = writeln!(
                        self.body,
                        "  {me}u = icmp ne i32 {me}r, {next}\n  br i1 {me}u, label %{unw}, label %{back}"
                    );
                    // Unwinding: the runtime holds the state at the instruction (issue 2433).
                    self.label(unw);
                    self.ret_tc(EXIT_UNWIND, &format!("{me}r"));
                    self.label(back);
                    vec_copy(&mut self.body, self.vmask, true, &format!("{tag}di"));
                    // after_divide_error selects the resumed CPU's registers
                    // over the normal results. Load those on the resume path
                    // alone and merge with phis. Require adjacent load/select
                    // pairs and a normal value that dominates this branch.
                    // Keep the original loads for any other users (usually
                    // none, so LLVM drops them).
                    let mut phis = String::new();
                    let ops = &self.r.blocks[self.bi].ops[..end];
                    merged_until = v + 1;
                    while let [Op::LoadState(off), Op::Select(c, loaded, value), ..] =
                        &ops[merged_until..]
                    {
                        if c != bad || *loaded as usize != merged_until || *value as usize >= v {
                            break;
                        }
                        let old = if *off == S_FLAGS
                            && self.tc.is_some()
                            && division::masked_flags(
                                &self.r.blocks[self.bi].ops,
                                (merged_until + 1) as V,
                            ) {
                            if self.vmask == 0 && matches!(ops[*value as usize], Op::Param(P_FLAGS))
                            {
                                self.div_merges.insert(self.bi);
                                format!("%b{}_preserved", self.bi)
                            } else {
                                // Do not keep flag packing live on a successful divide
                                // solely for this PHI. The handler gets the full word.
                                self.val(division::preserved_part(ops, *value).unwrap_or(*value))
                            }
                        } else {
                            self.val(*value)
                        };
                        let resumed = self.load_state(*off);
                        let dst = self.val((merged_until + 1) as V);
                        let _ = writeln!(
                            phis,
                            "  {dst} = phi i32 [ {old}, %{normal} ], [ {resumed}, %{} ]",
                            self.cur
                        );
                        merged_until += 2;
                    }
                    let _ = writeln!(self.body, "  br label %{go}");
                    self.label(go);
                    self.body.push_str(&phis);
                }
                Op::RepStr {
                    movs,
                    size,
                    seg,
                    state,
                } => {
                    // Back-to-back string operations often set up a byte tail.
                    // REP leaves all slots except ECX, ESI and EDI committed.
                    // Reuse only identical SSA values, with no intervening
                    // effects or control flow. Faults still see the whole CPU.
                    let previous = b.ops[start..v].iter().rev().find(|op| {
                        !matches!(
                            op,
                            Op::Param(_)
                                | Op::Const(_)
                                | Op::LoadState(_)
                                | Op::Bin(..)
                                | Op::Eqz(_)
                                | Op::Popcnt(_)
                        )
                    });
                    for (j, &x) in state.iter().enumerate() {
                        if !matches!(j, 1 | 4 | 5)
                            && matches!(previous, Some(Op::RepStr { state: prev, .. }) if prev[j] == x)
                        {
                            continue;
                        }
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    if *movs
                        && *size == 4
                        && *seg == 3
                        && self.tc.is_some()
                        && let Some(count) = self.movsd_count(state[1])
                    {
                        self.declare(format!("declare void @tcir_movsd_{count}(ptr)"));
                        let _ = writeln!(self.body, "  call void @tcir_movsd_{count}(ptr %st)");
                        continue;
                    }
                    let _ = if *movs {
                        writeln!(
                            self.body,
                            "  call void @tcir_rep_movs(ptr %st, i32 {size}, i32 {seg})"
                        )
                    } else {
                        writeln!(self.body, "  call void @tcir_rep_stos(ptr %st, i32 {size})")
                    };
                }
                Op::Spin(false) => {
                    let (go, sp) = (self.fresh("spg"), self.fresh("sps"));
                    let _ = writeln!(
                        self.body,
                        "  {me}c = load i32, ptr %spins, align 4\n  {me}n = add i32 {me}c, 1\n  store i32 {me}n, ptr %spins, align 4\n  {me}m = and i32 {me}n, 4095\n  {me}z = icmp eq i32 {me}m, 0\n  br i1 {me}z, label %{sp}, label %{go}"
                    );
                    self.label(sp);
                    let private = self.private_regs;
                    if private {
                        self.dispatch_state(false, "spin_out");
                    }
                    self.body += "  call void @tcir_spin()\n";
                    if private {
                        self.dispatch_state(true, "spin_in");
                    }
                    let _ = writeln!(self.body, "  br label %{go}");
                    self.label(go);
                }
                Op::LoadSlot(s) => {
                    let _ = writeln!(self.body, "  {me} = load i32, ptr %slot{s}, align 4");
                }
                Op::StoreSlot(s, x) => {
                    let x = self.val(*x);
                    let _ = writeln!(self.body, "  store i32 {x}, ptr %slot{s}, align 4");
                }
                Op::Fallback {
                    k,
                    count,
                    frame,
                    state,
                } => {
                    for (j, &x) in state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let (stop, go) = (self.fresh("stop"), self.fresh("go"));
                    let _ = writeln!(
                        self.body,
                        "  {me}f = call i32 @jit_fallback(ptr %st, i32 {k})\n  {me}c = icmp ne i32 {me}f, 0\n  br i1 {me}c, label %{stop}, label %{go}"
                    );
                    self.label(stop);
                    self.store_state(S_COUNT, &format!("{count}"));
                    self.store_state(S_FRAME, &format!("{frame}"));
                    self.store_state(S_KIND, &format!("{EXIT_FLOW}"));
                    let _ = writeln!(self.body, "  ret i32 0");
                    self.label(go);
                }
                Op::Ext { target, state } => {
                    for (j, &x) in state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let t = self.val(*target);
                    let _ = writeln!(self.body, "  {me} = call i32 @jit_ext(ptr %st, i32 {t})");
                }
                Op::BrIf(c, t) => {
                    let c = self.val(*c);
                    let _ = writeln!(self.body, "  {me}c = icmp ne i32 {c}, 0");
                    if let Some(p) = self.exchange.filter(|p| p.head == self.bi) {
                        let _ = writeln!(
                            self.body,
                            "  %exchange_word = select i1 {me}c, i32 {}, i32 {}
  store i32 %exchange_word, ptr %exchange_slot, align 4
  store i1 true, ptr %exchange_valid, align 1",
                            self.val(p.unchanged),
                            self.val(p.stored)
                        );
                    }
                    self.branch_if(&format!("{me}c"), t, None);
                }
                Op::Br(t) => self.target(t, None),
                Op::Call(c) => {
                    if self.tc.is_some() {
                        self.call_tc(c, &me);
                        continue;
                    }
                    let Some(cont) = c.cont else {
                        self.exit(&c.exit);
                        continue;
                    };
                    for (j, &x) in c.exit.state.iter().enumerate() {
                        let s = self.val(x);
                        self.store_state(param_off(j as u32), &s);
                    }
                    let t = self.val(c.exit.pc);
                    let next = c.exit.next as i32;
                    let (stop, go) = (self.fresh("unwind"), self.fresh("ret"));
                    let _ = writeln!(
                        self.body,
                        "  {me}r = call i32 @jit_call(ptr %st, ptr %mem, i32 {t}, i32 {next})\n  {me}c = icmp ne i32 {me}r, {next}\n  br i1 {me}c, label %{stop}, label %{go}"
                    );
                    // Returned elsewhere: leave with that address, the state as the callee left it.
                    self.label(stop);
                    self.store_state(S_KIND, &format!("{EXIT_RET}"));
                    let _ = writeln!(self.body, "  ret i32 {me}r");
                    self.label(go);
                    let args = (0..NP as u32)
                        .map(|k| self.load_state(param_off(k)))
                        .collect();
                    self.edge(cont, args);
                }
            }
        }
    }

    fn declare(&mut self, d: String) {
        if !self.decls.contains(&d) {
            self.decls.push(d);
        }
    }

    /// A private callback shared by dead and carry-only users keeps CF
    /// on both. Only the latter can observe it. Apply the same mask on
    /// edges into a merged RET as on a local flag result.
    fn return_flags_mask(&self) -> i32 {
        !division::ARITHMETIC_FLAGS as i32 | i32::from(self.carry_returns.contains(&self.r.pc))
    }

    fn dead_return(&self, c: &Call, pc: u32) -> Option<u32> {
        let dead = c.flags_dead && self.dead_returns.is_some_and(|s| s.contains(&pc));
        let carry = self.private_regs && c.flags_carry_only && self.carry_returns.contains(&pc);
        (c.cont.is_some() && (dead || carry)).then_some(c.exit.next)
    }

    /// tc's call: the state to `%st`, the return address pushed, the callee run on `%st`; back
    /// at the return address, on in `cont` (or out at it), anywhere else out with that address.
    fn call_tc(&mut self, c: &Call, me: &str) {
        let target = match self.r.blocks[self.bi].ops.get(c.exit.pc as usize) {
            Some(Op::Const(k)) => Some(*k),
            _ => None,
        };
        if let Some(plan) = self.self_loop
            && target == Some(self.r.pc)
        {
            return plan.descend(self, c, me);
        }
        // The guarded helper skips a frame, so its nested call must
        // materialize that depth. A wrapper chain counts each frame on
        // entry and can use the next inlined target directly.
        // Neither kind of guarded helper may inline another helper:
        // mutual calls would introduce a cycle of alwaysinline bodies.
        let guarded = self.callback_body
            || self.leaves.iter().any(|r| r.pc == self.r.pc) && leaf::guarded_body(self.r, true);
        let nested = guarded && leaf::guarded(self.r);
        let inline = target
            .filter(|_| !guarded && self.tail.is_none())
            .and_then(|pc| self.leaves.iter().copied().find(|r| r.pc == pc));
        // Only bypass the C entry when it is the wrapper for the exact
        // non-split primary definition in this translation. Resume PCs,
        // counters, skipped frames and unresolved entries keep their shims.
        let primary = target
            .filter(|_| !guarded && self.tail.is_none() && inline.is_none())
            .and_then(|pc| self.by_pc?.get(&pc).copied())
            .filter(|r| {
                !r.split
                    && r.entries.iter().any(|&(p, _)| p == r.pc)
                    && self.tc.and_then(|resolve| resolve(r.pc)) == Some(format!("tcc_{:x}", r.pc))
                    && !r
                        .blocks
                        .iter()
                        .flat_map(|b| &b.ops)
                        .any(|op| matches!(op, Op::Count(_)))
            });
        let summary = primary
            .filter(|_| c.cont.is_some())
            .and_then(|r| self.summaries?.get(&r.pc).copied());
        let overwritten = summary.map_or(0, abi::Summary::overwritten);
        let preserved = summary.map_or(0, abi::Summary::preserved);
        // A return-only integer leaf cannot observe or change vector or
        // x87 state. Keep it local across the call. Any exit before the
        // continuation must still write the caller's pending values.
        // A guarded helper may call out, even when its own mask is zero.
        let returns = inline.is_some_and(leaf::inline_return);
        let integer = c.cont.is_some() && returns && inline.is_some_and(|r| vec_mask(r) == 0);
        let callback = self.forward_callbacks
            && !self.indirect.is_empty()
            && c.cont.is_some()
            && !nested
            && target.is_none()
            && self.tail.is_none();
        let arithmetic = self.forward_arithmetic
            && c.cont.is_some()
            && inline.is_some_and(|l| {
                if self.vmask == TC_X87 {
                    !self.block_x87 && self.x87_live.is_none() && leaf::accumulator(l)
                } else {
                    // Only a fixed caller has checked the control word and
                    // holds TOP. A block that left the state in the CPU
                    // (`x87_components`) has nothing to pass on.
                    self.vmask & TC_CHECK_CW != 0
                        && leaf::eligible(l)
                        && (x87win::arithmetic_leaf(l) || x87win::popping_leaf(l))
                }
            });
        let fast = primary.and_then(|r| self.fast_call.filter(|s| s.signature.pc == r.pc));
        // Inactive integer continuations use the CPU's x87 state. At a
        // boundary, flush only the active caller or reload only the active
        // continuation. A redirect always leaves the callee's state intact.
        let live = |i: usize| self.x87_live.is_none_or(|mask| mask[i]);
        let send = live(self.bi);
        let receive = !self.block_x87 && c.cont.is_none_or(|to| live(to as usize));
        let defer = send
            && receive
            && self.vmask != 0
            && (integer || callback || arithmetic || fast.is_some());
        // By the whole function, as `forwardable` and `dirty_params` go: a block without vector
        // state has `vmask` 0 in any function.
        let conditional = vec_mask(self.r) == 0
            && c.cont.is_some()
            && inline.is_some_and(|r| leaf::guarded_regs(r, self.leaves));
        let loop_leaf = primary.is_some_and(|r| self.loop_primary == Some(r.pc));
        let forward =
            (self.can_forward && (integer || conditional || loop_leaf)) || callback || arithmetic;
        if forward {
            self.private_regs = true;
            for (k, &v) in c.exit.state.iter().enumerate() {
                if k != 6 && k != P_FLAGS as usize {
                    self.store_state(param_off(k as u32), &self.val(v));
                }
            }
        } else if fast.is_some() {
            // The depth failure edge will commit the original registers.
        } else if inline.is_some()
            || primary.is_some()
            || self.copy_flags.is_some()
            || self.delayed_indirect()
        {
            // A primary entry clears flags. Only a rejected call or
            // dispatch fallback needs the guest flags at CALL.
            self.commit_masked(&c.exit.state, !(1 << P_FLAGS | overwritten));
        } else {
            self.commit_state(&c.exit.state);
        }
        let next = c.exit.next as i32;
        let esp = self.val(c.exit.state[6]);
        let _ = writeln!(
            self.body,
            "  {me}sp = sub i32 {esp}, 4\n  {me}spz = zext i32 {me}sp to i64\n  {me}spp = getelementptr i8, ptr %mem, i64 {me}spz\n  store i32 {next}, ptr {me}spp, align 1, !tbaa !4"
        );
        if fast.is_none() {
            self.store_state(param_off(6), &format!("{me}sp"));
        }
        self.fcw_note();
        if send && !defer {
            vec_copy(
                &mut self.body,
                self.vmask,
                false,
                &format!("{}vo", &me[1..]),
            );
        }
        let t = self.val(c.exit.pc);
        let mut direct_values = None;
        if let Some(sig) = fast {
            direct_values = Some(self.call_values(me, c, sig));
        } else if let Some(leaf) = inline {
            if !self.reusable.is_empty() && !returns {
                self.invalidate_indirect();
            }
            let expected = self.dead_return(c, leaf.pc);
            self.call_primary(me, leaf.pc, c, returns || leaf::guarded(leaf), expected, 0);
        } else if let Some(r) = primary {
            self.invalidate_indirect();
            let expected = self.dead_return(c, r.pc);
            if r.pc != self.r.pc {
                self.declare(if expected.is_some() {
                    format!("declare i64 @t_{:x}_ret(ptr, ptr, i32, i64)", r.pc)
                } else {
                    format!("declare i64 @t_{:x}(ptr, ptr, i32)", r.pc)
                });
            }
            self.call_primary(
                me,
                r.pc,
                c,
                summary.is_some() || leaf::eligible(r),
                expected,
                overwritten,
            );
        } else if !nested && target.is_none() && self.tail.is_none() && !self.indirect.is_empty() {
            self.call_indirect(me, &t, self.indirect, c);
        } else {
            self.invalidate_indirect();
            let direct = match target {
                Some(k) => self.tc.and_then(|f| f(k)),
                None if !nested && self.tail.is_none() && c.cont.is_some() => {
                    self.profiled.and_then(|m| m.get(&c.exit.at)).cloned()
                }
                None => None,
            };
            let foreign =
                target.is_none() && direct.as_ref().is_some_and(|s| s.starts_with("tcipa_"));
            let callee = match direct {
                Some(sym) if foreign => {
                    // A separately translated DLL can lack this hint, or
                    // the predicted address may be cold or not code. Its
                    // checked Rust entry overrides this weak fallback.
                    // The two definitions intentionally differ (no ODR).
                    self.declare(format!(
                        "define weak i32 @{sym}(ptr %st, ptr %mem, i32 %pc, i64 %next) {{\n  %r = tail call i32 @tcir_dispatch(ptr %st, i32 %pc)\n  ret i32 %r\n}}"
                    ));
                    sym
                }
                Some(sym) => {
                    self.declare(format!("declare i32 @{sym}(ptr, i32)"));
                    sym
                }
                None => "tcir_dispatch".to_string(),
            };
            // The slow call must see a real Context, including the
            // pushed return address. Copy back even on redirects.
            let private = self.private_regs;
            if private {
                self.dispatch_state(false, "nested_out");
            }
            if nested {
                let _ = writeln!(
                    self.body,
                    "  {me}r = call i32 @tcir_call_nested(ptr %st, i32 {t}, i32 {next}, ptr @{callee})"
                );
            } else if self.tail.is_some() {
                let _ = writeln!(
                    self.body,
                    "  {me}r = call i32 @tcir_call_skipped(ptr %st, i32 {t}, i32 %skip, ptr @{callee})"
                );
            } else if foreign {
                let expected = if c.flags_dead {
                    i64::from(c.exit.next)
                } else {
                    -1
                };
                let _ = writeln!(
                    self.body,
                    "  {me}r = call i32 @{callee}(ptr %st, ptr %mem, i32 {t}, i64 {expected})"
                );
            } else {
                let _ = writeln!(self.body, "  {me}r = call i32 @{callee}(ptr %st, i32 {t})");
            }
            if private {
                self.dispatch_state(true, "nested_in");
            }
        }
        let forwarded = direct_values.or_else(|| {
            forward.then(|| {
                let args: Vec<_> = (0..NP as u32)
                    .map(|k| self.load_state(param_off(k)))
                    .collect();
                self.private_regs = false;
                args
            })
        });
        let (stop, go) = (self.fresh("unwind"), self.fresh("ret"));
        let _ = writeln!(
            self.body,
            "  {me}c = icmp ne i32 {me}r, {next}\n  br i1 {me}c, label %{stop}, label %{go}"
        );
        // On unwind leave the callee's state intact, committing only
        // deferred caller state. EXIT_UNWIND marks the Context (issue 2433).
        self.label(stop);
        if let Some(args) = &forwarded {
            self.flush_call(c, fast, inline, args);
        }
        if defer {
            vec_copy(
                &mut self.body,
                self.vmask,
                false,
                &format!("{}vo", &me[1..]),
            );
        }
        if let Some(plan) = self.self_loop {
            plan.leaf_redirect(self, me);
        }
        self.ret_tc(EXIT_UNWIND, &format!("{me}r"));
        self.label(go);
        if receive && !defer {
            // A CPU-only integer caller has no local mask. Its active
            // continuation still needs the callee's x87 state.
            let mask = if send { self.vmask } else { TC_X87 };
            vec_copy(&mut self.body, mask, true, &format!("{}vi", &me[1..]));
        }
        match c.cont {
            Some(cont) => {
                // Recheck TOP and, for arithmetic, the control word before
                // continuing a fixed plan. An integer epilogue preserves
                // the callee's actual vector state on its way out.
                if self.vmask & (TC_CHECK_CW | TC_TOP_ONLY) != 0
                    && !leaf::integer_epilogue(self.r, cont as usize)
                {
                    let top = self.load_state(S_FTOP);
                    // Private arithmetic leaves cannot change the caller's
                    // control word. copy_cc_cw imports only FCC on return,
                    // and PC_FORCE is set before guest entry. A popping
                    // leaf still needs the usual TOP check.
                    let cw = (self.vmask & TC_CHECK_CW != 0 && !arithmetic)
                        .then(|| self.load_state(S_FCW));
                    let (ready, resume) = (self.fresh("ready"), self.fresh("resume"));
                    let expected = 8 + self.fixed_tops[cont as usize];
                    let check = if expected == 8 { "empty" } else { "result_top" };
                    let _ = writeln!(self.body, "  {me}{check} = icmp eq i32 {top}, {expected}");
                    let guard = if let Some(cw) = cw {
                        let required = if self.chop.is_some() { 3584 } else { 512 };
                        let _ = writeln!(
                            self.body,
                            "  {me}pf = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2\n  {me}pg = zext i16 {me}pf to i32\n  {me}cwf = or i32 {cw}, {me}pg\n  {me}pc_rc = and i32 {me}cwf, 3584\n  {me}plain = icmp eq i32 {me}pc_rc, {required}\n  {me}fixed = and i1 {me}{check}, {me}plain"
                        );
                        "fixed"
                    } else {
                        check
                    };
                    let _ = writeln!(
                        self.body,
                        "  br i1 {me}{guard}, label %{ready}, label %{resume}, !prof !5"
                    );
                    self.label(resume);
                    if let Some(args) = &forwarded {
                        self.flush_call(c, fast, inline, args);
                    }
                    if defer {
                        self.resume_vectors(&format!("{}resume", &me[1..]));
                    }
                    let _ = writeln!(
                        self.body,
                        "  {me}rest = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 {next})\n  ret i64 {me}rest",
                        self.r.pc
                    );
                    self.label(ready);
                }
                let mut args: Vec<_> = forwarded.unwrap_or_else(|| {
                    (0..NP as u32)
                        .map(|k| {
                            if preserved & (1 << k) != 0 {
                                self.val(c.exit.state[k as usize])
                            } else {
                                self.load_state(param_off(k))
                            }
                        })
                        .collect()
                });
                if self.tail.is_some() {
                    // Only the normal return reaches here. The outer epilogue
                    // will compute its flags from its own pre-cleanup ESP.
                    let _ = writeln!(self.body, "  %outer_sp = add i32 {}, %bytes", args[6]);
                    args[6] = "%outer_sp".into();
                }
                // A continuation can skip the optional scan/reduction
                // prefixes, but a required loop bound must never be skipped.
                assert!(self.loops.get(cont as usize).is_none_or(Option::is_none));
                self.edge(cont, args);
            }
            None => self.ret_tc(c.after, &format!("{next}")),
        }
    }
}

pub fn emit(out: &mut String, r: &Region) {
    emit_with(
        out,
        r,
        None,
        &mut Vec::new(),
        EntryMode::Exact,
        false,
        &[],
        Links::default(),
    );
}

/// tc: `name` (with its `%`) = the address of the call depth (`Context::depth`), a u32 at a
/// fixed offset from the state pointer (`runtime::exit_kind::DEPTH_OFF`), as one line of IR.
/// Its loads and stores carry `!tbaa !9`.
pub(crate) fn depth_slot(name: &str) -> String {
    format!(
        "  {name} = getelementptr i8, ptr %st, i64 {}\n",
        runtime::exit_kind::DEPTH_OFF
    )
}

/// The state words a tc function may touch: the block parameters' (in `%st`, the runtime CPU),
/// xmm0-7, mm0-7 and the x87 stack, condition codes and control word, and the control word
/// fldcw recorded for the notice (S_FCWNOTE, `fcw_note`).
/// Also `fs_base` (S_FS, read for `fs:` operands): the runtime CPU's own Regs::fs_base, in `%st`;
/// and the segment registers' words (TC_SREGS), Regs' own too.
fn tc_offset_ok(off: u32) -> bool {
    (0..NP as u32).any(|k| param_off(k) == off)
        || off == S_FS
        || [TC_SREGS, TC_SREGS + 4, TC_SREGS + 8].contains(&off)
        || (S_XMM..S_MM + 64).contains(&off)
        || off == S_FTOP
        || off == S_FCC
        || off == S_FCW
        || off == S_FCWNOTE
        || (S_ST..S_ST + 64).contains(&off)
}

/// The runtime asserts this layout. The condition codes follow the
/// pointer-sized TOP, then the two-byte control word. A pointer GEP
/// uses the build target's width even when tc runs on a different host.
pub const TC_FPU_ST: u32 = 56;
pub const TC_FPU_TOP: u32 = 120;

/// The guest and x86-64 have identical SSE NaN semantics. Tie the first
/// input to the destination so even commutative ops keep the first NaN's
/// payload. The asm has no memory effects and touches no integer flags.
/// A scalar result exposes only the low lane of the physical XMM register.
fn sse_op(s: &mut String, me: &str, op: &str, packed: bool, a: &str, b: &str) {
    let (t, suffix) = if packed {
        ("<4 x float>", "ps")
    } else {
        ("float", "ss")
    };
    if op == "sqrt" {
        let _ = writeln!(
            s,
            r#"  {me}r = call {t} asm "sqrt{suffix} $1, $0", "=x,x"({t} {b})"#
        );
    } else {
        let _ = writeln!(
            s,
            r#"  {me}r = call {t} asm "{op}{suffix} $2, $0", "=x,0,x"({t} {a}, {t} {b})"#
        );
    }
    if packed {
        let _ = writeln!(
            s,
            "  {me}v = bitcast {t} {me}r to <4 x i32>\n  {me} = extractelement <4 x i32> {me}v, i32 0"
        );
    } else {
        let _ = writeln!(s, "  {me} = bitcast float {me}r to i32");
    }
}

fn pack_lanes(s: &mut String, name: &str, lanes: &[String]) -> String {
    let n = lanes.len();
    let mut prev = "poison".to_string();
    for (l, v) in lanes.iter().enumerate() {
        let _ = writeln!(
            s,
            "  {name}{l} = insertelement <{n} x i32> {prev}, i32 {v}, i32 {l}"
        );
        prev = format!("{name}{l}");
    }
    prev
}

/// Whether the store at `at` of `x` to state offset `off` begins a whole packed result's (or
/// 16-byte load's) four dwords into one XMM register: `x` is the result's dword 0, `off` the
/// register's first dword, and the other three dwords' stores follow with nothing between
/// them but the result's `PackedLane`s. Their indices, to skip.
fn packed_store(ops: &[Op], at: usize, off: u32, x: V) -> Option<[usize; 3]> {
    if !(S_XMM..S_MM).contains(&off) || (off - S_XMM) % 16 != 0 {
        return None;
    }
    if !matches!(
        ops.get(x as usize),
        Some(Op::Packed { wide: true, .. } | Op::Load128(_))
    ) {
        return None;
    }
    let mut rest = [0usize; 3];
    let mut lane = 1u32;
    for (i, op) in ops.iter().enumerate().skip(at + 1) {
        match op {
            Op::PackedLane { of, .. } if *of == x => {}
            Op::StoreState(o, y)
                if *o == off + 4 * lane
                    && matches!(ops.get(*y as usize), Some(Op::PackedLane { of, lane: l }) if *of == x && *l as u32 == lane) =>
            {
                rest[lane as usize - 1] = i;
                lane += 1;
                if lane == 4 {
                    return Some(rest);
                }
            }
            _ => return None,
        }
    }
    None
}

/// `ir::Op::Packed`: the operands' dwords in vectors, the operation on their lanes, its
/// result as dwords in `{me}v` and dword 0 in `{me}` (`PackedLane` reads the rest). LLVM keeps a
/// chain of these in vector registers: an insert of every extracted lane folds away.
fn packed(
    s: &mut String,
    me: &str,
    op: Packed,
    wide: bool,
    a: &[String; 4],
    b: &[String; 4],
    native_sse: bool,
) {
    use crate::ir::Packed::*;
    let n = if wide { 4usize } else { 2 };
    let dv = format!("<{n} x i32>");
    // Lanes: bytes, words or singles.
    let (m, e) = match op {
        AddPs | SubPs | MulPs | DivPs | SqrtPs | CmpPs(_) | MinPs | MaxPs | CvtDq2Ps
        | CvtPs2Dq(_) => (n, "float"),
        And | Or | Xor | AndN | AddD | SubD | ShlD | ShrD | SarD | PackSD | EqD | GtD => (n, "i32"),
        ShlQ | ShrQ | AddQ | SubQ => (n / 2, "i64"),
        AddUW | AvgW | EqW | GtW | PackSS | PackUS | MaddW | UnpackW(_) | MulLW | MulHW
        | MulHUW | AddW | SubW | AddSW | SubSW | SubUW | MaxSW | MinSW | ShlW | ShrW | SarW => {
            (2 * n, "i16")
        }
        AddB | SubB | AddSB | SubSB | AddUB | SubUB | AvgB | MinUB | MaxUB | EqB | GtB
        | UnpackB(_) | SadB => (4 * n, "i8"),
    };
    let t = format!("<{m} x {e}>");
    for (name, x) in [("a", a), ("b", b)] {
        let prev = pack_lanes(s, &format!("{me}{name}"), &x[..n]);
        let _ = writeln!(s, "  {me}{name}t = bitcast {dv} {prev} to {t}");
    }
    let (p, q) = (format!("{me}at"), format!("{me}bt"));
    let splat = |k: usize, ty: &str, v: i32| -> String {
        format!("<{}>", vec![format!("{ty} {v}"); k].join(", "))
    };
    // Shuffle mask of lanes `f(0..k)`.
    let mask = |k: usize, f: &dyn Fn(usize) -> usize| -> String {
        let v: Vec<String> = (0..k).map(|i| format!("i32 {}", f(i))).collect();
        format!("<{k} x i32> <{}>", v.join(", "))
    };
    // The result, of type `rt`.
    let mut rt = t.clone();
    match op {
        AddPs | SubPs | MulPs | DivPs | SqrtPs => {
            let f = match op {
                AddPs => "add",
                SubPs => "sub",
                MulPs => "mul",
                DivPs => "div",
                _ => "sqrt",
            };
            if native_sse {
                sse_op(s, me, f, true, &p, &q);
                return;
            }
            let args = if op == SqrtPs {
                let _ = writeln!(s, "  {me}r = call {t} @llvm.sqrt.v4f32({t} {q})");
                format!("{dv} {me}b3, {dv} zeroinitializer")
            } else {
                let _ = writeln!(s, "  {me}r = f{f} {t} {p}, {q}");
                format!("{dv} {me}a3, {dv} {me}b3")
            };
            let _ = writeln!(
                s,
                "  {me}v = call {dv} @tcir_result4({t} {me}r, {args})\n  {me} = extractelement {dv} {me}v, i32 0"
            );
            return;
        }
        CmpPs(pred) => {
            let c = ["oeq", "olt", "ole", "uno", "une", "uge", "ugt", "ord"][pred as usize & 7];
            let _ = writeln!(
                s,
                "  {me}c = fcmp {c} {t} {p}, {q}\n  {me}r = sext <{m} x i1> {me}c to {dv}"
            );
            rt = dv.clone();
        }
        MinPs | MaxPs => {
            let (x, y) = if op == MinPs { (&p, &q) } else { (&q, &p) };
            let _ = writeln!(
                s,
                "  {me}c = fcmp olt {t} {x}, {y}\n  {me}r = select <{m} x i1> {me}c, {t} {p}, {t} {q}"
            );
        }
        // The instruction itself on x86-64 (the host's MXCSR is never changed, so cvtps2dq
        // rounds to nearest even; both give the integer indefinite out of range, as the scalar
        // forms above). Elsewhere the scalar forms' own steps on four lanes.
        CvtPs2Dq(near) if native_sse => {
            let f = if near { "cvtps2dq" } else { "cvttps2dq" };
            let _ = writeln!(s, "  {me}r = call {dv} @llvm.x86.sse2.{f}({t} {q})");
            rt = dv.clone();
        }
        CvtPs2Dq(near) => {
            if near {
                let _ = writeln!(
                    s,
                    "  {me}d = fpext {t} {q} to <4 x double>\n  {me}e = call <4 x double> @llvm.roundeven.v4f64(<4 x double> {me}d)\n  {me}k = call {dv} @llvm.fptosi.sat.v4i32.v4f64(<4 x double> {me}e)"
                );
            } else {
                let _ = writeln!(
                    s,
                    "  {me}k = call {dv} @llvm.fptosi.sat.v4i32.v4f32({t} {q})"
                );
            }
            let _ = writeln!(
                s,
                "  {me}m = and {dv} {me}b3, {}\n  {me}o = icmp ult {dv} {me}m, {}\n  {me}r = select <4 x i1> {me}o, {dv} {me}k, {dv} {}",
                splat(4, "i32", 0x7fff_ffff),
                splat(4, "i32", 0x4f00_0000),
                splat(4, "i32", i32::MIN)
            );
            rt = dv.clone();
        }
        CvtDq2Ps => {
            let _ = writeln!(s, "  {me}r = sitofp {dv} {me}b3 to {t}");
        }
        MulLW => {
            let _ = writeln!(s, "  {me}r = mul {t} {p}, {q}");
        }
        MulHW | MulHUW => {
            let x = if op == MulHW { "sext" } else { "zext" };
            let w = format!("<{m} x i32>");
            let _ = writeln!(
                s,
                "  {me}i = {x} {t} {p} to {w}\n  {me}j = {x} {t} {q} to {w}\n  {me}k = mul {w} {me}i, {me}j\n  {me}h = lshr {w} {me}k, {}\n  {me}r = trunc {w} {me}h to {t}",
                splat(m, "i32", 16)
            );
        }
        UnpackB(hi) | UnpackW(hi) => {
            let base = if hi { m / 2 } else { 0 };
            let sel = mask(m, &|i| base + i / 2 + (i % 2) * m);
            let _ = writeln!(s, "  {me}r = shufflevector {t} {p}, {t} {q}, {sel}");
        }
        ShlQ | ShrQ => {
            // PSLLQ and PSRLQ use one full 64-bit count for both lanes.
            // A count outside the LLVM shift range makes the shift poison,
            // which select discards in favor of the architectural zero.
            let shift = if matches!(op, ShlQ) { "shl" } else { "lshr" };
            let _ = writeln!(
                s,
                "  {me}count = extractelement {t} {q}, i32 0
  {me}ok = icmp ult i64 {me}count, 64
  {me}counts = shufflevector {t} {q}, {t} poison, <{m} x i32> zeroinitializer
  {me}shift = {shift} {t} {p}, {me}counts
  {me}r = select i1 {me}ok, {t} {me}shift, {t} zeroinitializer"
            );
        }
        And | Or | Xor | AddD | SubD => {
            let o = match op {
                And => "and",
                Or => "or",
                Xor => "xor",
                AddD => "add",
                _ => "sub",
            };
            let _ = writeln!(s, "  {me}r = {o} {t} {p}, {q}");
        }
        AndN => {
            let ones = splat(m, e, -1);
            let _ = writeln!(
                s,
                "  {me}n = xor {t} {p}, {ones}\n  {me}r = and {t} {me}n, {q}"
            );
        }
        AddB | SubB | AddW | SubW | AddQ | SubQ => {
            let o = if matches!(op, AddB | AddW | AddQ) {
                "add"
            } else {
                "sub"
            };
            let _ = writeln!(s, "  {me}r = {o} {t} {p}, {q}");
        }
        // The count is b's low qword, whole: one out of range gives what the instruction
        // does, where LLVM's shift would be poison (which the select discards).
        ShlW | ShrW | SarW | ShlD | ShrD | SarD => {
            let bits = if e == "i16" { 16 } else { 32 };
            let qv = format!("<{} x i64>", n / 2);
            let _ = writeln!(
                s,
                "  {me}cq = bitcast {dv} {me}b{} to {qv}\n  {me}count = extractelement {qv} {me}cq, i32 0\n  {me}ok = icmp ult i64 {me}count, {bits}",
                n - 1
            );
            let splat_count = |s: &mut String, c: &str| {
                let _ = writeln!(
                    s,
                    "  {me}ct = trunc i64 {c} to {e}\n  {me}ci = insertelement {t} poison, {e} {me}ct, i32 0\n  {me}counts = shufflevector {t} {me}ci, {t} poison, <{m} x i32> zeroinitializer"
                );
            };
            if matches!(op, SarW | SarD) {
                let _ = writeln!(
                    s,
                    "  {me}cl = select i1 {me}ok, i64 {me}count, i64 {}",
                    bits - 1
                );
                splat_count(s, &format!("{me}cl"));
                let _ = writeln!(s, "  {me}r = ashr {t} {p}, {me}counts");
            } else {
                let shift = if matches!(op, ShlW | ShlD) {
                    "shl"
                } else {
                    "lshr"
                };
                splat_count(s, &format!("{me}count"));
                let _ = writeln!(
                    s,
                    "  {me}shift = {shift} {t} {p}, {me}counts\n  {me}r = select i1 {me}ok, {t} {me}shift, {t} zeroinitializer"
                );
            }
        }
        AddSB | SubSB | AddUB | SubUB | AddUW | MinUB | MaxUB | AddSW | SubSW | SubUW | MaxSW
        | MinSW => {
            let f = match op {
                AddSB | AddSW => "sadd.sat",
                SubSB | SubSW => "ssub.sat",
                AddUB | AddUW => "uadd.sat",
                SubUB | SubUW => "usub.sat",
                MinUB => "umin",
                MaxUB => "umax",
                MaxSW => "smax",
                _ => "smin",
            };
            let _ = writeln!(s, "  {me}r = call {t} @llvm.{f}.v{m}{e}({t} {p}, {t} {q})");
        }
        AvgB | AvgW => {
            let we = if op == AvgB { "i16" } else { "i32" };
            let w = format!("<{m} x {we}>");
            let one = splat(m, we, 1);
            let _ = writeln!(
                s,
                "  {me}wa = zext {t} {p} to {w}\n  {me}wb = zext {t} {q} to {w}\n  {me}ws = add {w} {me}wa, {me}wb\n  {me}w1 = add {w} {me}ws, {one}\n  {me}wr = lshr {w} {me}w1, {one}\n  {me}r = trunc {w} {me}wr to {t}"
            );
        }
        EqB | EqW | EqD | GtB | GtW | GtD => {
            let c = if matches!(op, EqB | EqW | EqD) {
                "eq"
            } else {
                "sgt"
            };
            let _ = writeln!(
                s,
                "  {me}c = icmp {c} {t} {p}, {q}\n  {me}r = sext <{m} x i1> {me}c to {t}"
            );
        }
        PackSS | PackUS | PackSD => {
            // Both operands' lanes in one vector, clamped, then each lane's low half.
            let (lo, hi, half) = match op {
                PackSS => (-128, 127, "i8"),
                PackUS => (0, 255, "i8"),
                _ => (-0x8000, 0x7fff, "i16"),
            };
            let w = format!("<{} x {e}>", 2 * m);
            let (lo, hi) = (splat(2 * m, e, lo), splat(2 * m, e, hi));
            rt = format!("<{} x {half}>", 2 * m);
            let all = mask(2 * m, &|i| i);
            let k = 2 * m;
            let _ = writeln!(
                s,
                "  {me}w = shufflevector {t} {p}, {t} {q}, {all}\n  {me}x = call {w} @llvm.smin.v{k}{e}({w} {me}w, {w} {hi})\n  {me}y = call {w} @llvm.smax.v{k}{e}({w} {me}x, {w} {lo})\n  {me}r = trunc {w} {me}y to {rt}"
            );
        }
        MaddW => {
            let w = format!("<{m} x i32>");
            let (ev, od) = (mask(n, &|i| 2 * i), mask(n, &|i| 2 * i + 1));
            rt = dv.clone();
            let _ = writeln!(
                s,
                "  {me}wa = sext {t} {p} to {w}\n  {me}wb = sext {t} {q} to {w}\n  {me}wm = mul {w} {me}wa, {me}wb\n  {me}we = shufflevector {w} {me}wm, {w} poison, {ev}\n  {me}wo = shufflevector {w} {me}wm, {w} poison, {od}\n  {me}r = add {rt} {me}we, {me}wo"
            );
        }
        SadB => {
            rt = dv.clone();
            let mut prev = "zeroinitializer".to_string();
            for g in 0..n / 2 {
                let sel = mask(8, &|i| 8 * g + i);
                let _ = writeln!(
                    s,
                    "  {me}p{g} = shufflevector {t} {p}, {t} poison, {sel}\n  {me}q{g} = shufflevector {t} {q}, {t} poison, {sel}\n  {me}i{g} = zext <8 x i8> {me}p{g} to <8 x i32>\n  {me}j{g} = zext <8 x i8> {me}q{g} to <8 x i32>\n  {me}d{g} = sub nsw <8 x i32> {me}i{g}, {me}j{g}\n  {me}k{g} = call <8 x i32> @llvm.abs.v8i32(<8 x i32> {me}d{g}, i1 true)\n  {me}s{g} = call i32 @llvm.vector.reduce.add.v8i32(<8 x i32> {me}k{g})\n  {me}n{g} = insertelement {rt} {prev}, i32 {me}s{g}, i32 {}",
                    2 * g
                );
                prev = format!("{me}n{g}");
            }
            let _ = writeln!(s, "  {me}r = bitcast {rt} {prev} to {rt}");
        }
    }
    let _ = writeln!(
        s,
        "  {me}v = bitcast {rt} {me}r to {dv}\n  {me} = extractelement {dv} {me}v, i32 0"
    );
}

/// `vec_mask`'s bit for the x87 state (bit r < 8: xmm r; bit 8 + r: mm r).
pub const TC_X87: u32 = 1 << 16;
/// `tcir_x87`'s operations (runtime tcir.rs: x87_add .. x87_sqrt).
pub const TC_X87_ADD: i32 = 0;
pub const TC_X87_SUB: i32 = 1;
pub const TC_X87_MUL: i32 = 2;
pub const TC_X87_DIV: i32 = 3;
pub const TC_X87_SQRT: i32 = 4;
/// `vec_mask`'s bits for mm0-7.
const TC_MM: u32 = 0xff00;

/// Fixed arithmetic requires TOP and control-word checks after calls.
const TC_CHECK_CW: u32 = 1 << 17;
/// Only fixed-depth plans with a nonzero local depth use a local st[0..8]
/// for promotion. Other plans point at the CPU slots directly.
const TC_DEPTH: u32 = 18;
const TC_DEPTH_MASK: u32 = 15 << TC_DEPTH;
/// Fixed slots in the CPU for calls surrounded by transfers and comparisons.
const TC_TOP_ONLY: u32 = 1 << 22;
/// Use the CPU's XMM slots (`%xmmb`) directly. An outlined window can
/// borrow them from a caller with locals, or a whole routine can use them.
const TC_DIRECT_XMM: u32 = 1 << 23;

/// `%st` for the GPRs and flags, `%vst` for st[0..8], `%vs` for the rest.
fn tc_base(off: u32) -> (&'static str, u32) {
    if (S_ST..S_ST + 64).contains(&off) {
        ("%vst", off - S_ST)
    } else if (S_XMM..S_MM).contains(&off) {
        // Their own allocation: `%vs` escapes to the outlined x87 windows,
        // and LLVM only keeps in registers what never does.
        ("%vx", off - S_XMM)
    } else if off >= S_XMM {
        ("%vs", off)
    } else {
        ("%st", off)
    }
}

/// The vector and x87 state a tc function uses: bit r for xmm r, 8 + r for mm r, TC_X87 for
/// the x87 stack.
pub fn vec_mask(r: &Region) -> u32 {
    ops_mask(r.blocks.iter().flat_map(|b| &b.ops))
}

/// `vec_mask` of these operations alone.
pub(crate) fn ops_mask<'a>(ops: impl Iterator<Item = &'a Op>) -> u32 {
    let mut m = 0;
    for op in ops {
        match op {
            Op::LoadState(o) | Op::StoreState(o, _) if (S_XMM..S_MM).contains(o) => {
                m |= 1 << ((o - S_XMM) / 16)
            }
            Op::LoadState(o) | Op::StoreState(o, _) if (S_MM..S_MM + 64).contains(o) => {
                m |= 1 << (8 + (o - S_MM) / 8)
            }
            Op::LoadState(o) | Op::StoreState(o, _) if *o >= S_FTOP => m |= TC_X87,
            Op::X87(_) | Op::FpuImage(..) => m |= TC_X87,
            // The XMM registers Sd ops read and write in place (`sd`), not through
            // LoadState/StoreState.
            Op::Sd(x) => {
                let (d, src) = match *x {
                    Sd::Arith(_, d, s) | Sd::ArithHi(_, d, s) | Sd::Cmp(d, s) => (Some(d), s),
                    // irsimd: + ToF32.
                    Sd::ToI32(s, _) | Sd::ToF32(s) => (None, s),
                };
                for r in d.into_iter().chain(match src {
                    SdSrc::Xmm(k) => Some(k),
                    _ => None,
                }) {
                    m |= 1 << r;
                }
            }
            _ => {}
        }
    }
    m
}

/// A tc function's vector and x87 state (`mask`) between the runtime and its locals: `into`
/// the locals (entry, after a call), or back (before a call or exit). `tag` names the values.
fn vec_copy(out: &mut String, mask: u32, into: bool, tag: &str) {
    vec_copy_frame(out, mask, into, tag, false);
}

// The runtime asserts that the two u16s are adjacent after the pointer-sized
// TOP on little-endian hosts (runtime/src/tcir.rs). Transfer them as one word.
// Otherwise LLVM can widen just the load, preventing store forwarding across
// calls. The local state still has two separate zero-extended i32 slots.
fn copy_cc_cw(out: &mut String, mask: u32, into: bool, tag: &str, private: bool) {
    let pair = if private { "%leaf_fcc" } else { "%fccb" };
    let x = format!("%{tag}_fp");
    let _ = writeln!(
        out,
        "  {x}cc = getelementptr inbounds i8, ptr %vs, i64 {S_FCC}"
    );
    // Private leaves cannot execute FLDCW (leaf::eligible). In particular,
    // never import a specialized scratch control word into the caller.
    if !private || !into {
        let _ = writeln!(
            out,
            "  {x}cw = getelementptr inbounds i8, ptr %vs, i64 {S_FCW}"
        );
    }
    if into {
        let _ = writeln!(
            out,
            "  {x} = load i32, ptr {pair}, align 4, !tbaa !2
  {x}lo = and i32 {x}, 65535
  store i32 {x}lo, ptr {x}cc, align 4, !tbaa !2"
        );
        if !private {
            let _ = writeln!(
                out,
                "  {x}hi = lshr i32 {x}, 16
  store i32 {x}hi, ptr {x}cw, align 4, !tbaa !2"
            );
        }
    } else {
        let _ = writeln!(
            out,
            "  {x}a = load i32, ptr {x}cc, align 4, !tbaa !2
  {x}lo = and i32 {x}a, 65535
  {x}b = load i32, ptr {x}cw, align 4, !tbaa !2"
        );
        // Specialize the checked bits after packing. LLVM loses the
        // upper bound on FCC through long runs of loop PHIs. Keeping
        // the mask here lets it fold the inlined leaf's second guard.
        let _ = writeln!(out, "  {x}hi = shl i32 {x}b, 16");
        if private && mask & TC_CHECK_CW != 0 {
            let keep = !(0x0e00i32 << 16);
            let nearest = 0x0200i32 << 16;
            let _ = writeln!(
                out,
                "  {x}packed = or i32 {x}hi, {x}lo
  {x}mask = and i32 {x}packed, {keep}
  {x} = or i32 {x}mask, {nearest}"
            );
        } else {
            let _ = writeln!(out, "  {x} = or i32 {x}hi, {x}lo");
        }
        let _ = writeln!(out, "  store i32 {x}, ptr {pair}, align 4, !tbaa !2");
    }
}

fn vec_copy_frame(out: &mut String, mask: u32, into: bool, tag: &str, private: bool) {
    let cpu = if private { "%leaf_regs" } else { "%st" };
    // (runtime base, runtime offset, local, local offset, runtime type)
    let mut words: Vec<(String, u32, &str, u32, &str)> = Vec::new();
    if mask & TC_X87 != 0 {
        words.push((cpu.into(), TC_FPU_TOP, "%vs", S_FTOP, "i32"));
        copy_cc_cw(out, mask, into, tag, private);
    }
    if mask & TC_DEPTH_MASK != 0 {
        let depth = (mask & TC_DEPTH_MASK) >> TC_DEPTH;
        for k in 8 - depth..8 {
            words.push((cpu.into(), TC_FPU_ST + 8 * k, "%vst", 8 * k, "i64"));
        }
    }
    for r in (0..8).filter(|r| mask & 1 << r != 0) {
        for l in 0..4 {
            let o = 16 * r + 4 * l;
            words.push(("%xmmb".into(), o, "%vx", o, "i32"));
        }
    }
    // mm r: the low 8 bytes of its M64 (`%mmb<r>`, the prologue's).
    for r in (0..8).filter(|r| mask & 1 << (8 + r) != 0) {
        for l in 0..2 {
            words.push((
                format!("%mmb{r}"),
                4 * l,
                "%vs",
                S_MM + 8 * r + 4 * l,
                "i32",
            ));
        }
    }
    for (n, (rb, ro, lb, lo, ty)) in words.into_iter().enumerate() {
        let (rp, lp, v) = (
            format!("%{tag}_r{n}"),
            format!("%{tag}_l{n}"),
            format!("%{tag}_v{n}"),
        );
        let _ = writeln!(
            out,
            "  {rp} = getelementptr inbounds i8, ptr {rb}, i64 {ro}\n  {lp} = getelementptr inbounds i8, ptr {lb}, i64 {lo}"
        );
        let al = if ty == "i32" { 4 } else { 8 };
        let (src, from, dst, to) = if into {
            (rp, al, lp, 4)
        } else {
            (lp, 4, rp, al)
        };
        let _ = writeln!(
            out,
            "  {v} = load {ty}, ptr {src}, align {from}, !tbaa !2
  store {ty} {v}, ptr {dst}, align {to}, !tbaa !2"
        );
    }
}

/// Whether tc's flavour can take the region: no fallbacks, host calls or polls, and no state
/// words beyond those accepted by `tc_offset_ok`.
pub fn tc_check(r: &Region) -> Result<(), String> {
    for (bi, b) in r.blocks.iter().enumerate() {
        for (i, op) in b.ops.iter().enumerate() {
            let polls = |t: &Target| matches!(t, Target::Block(e) if e.poll.is_some());
            let bad = match op {
                Op::Fallback { .. } | Op::Ext { .. } => true,
                Op::LoadState(o) | Op::StoreState(o, _) => !tc_offset_ok(*o),
                Op::BrIf(_, t) | Op::Br(t) => polls(t),
                _ => false,
            };
            if bad {
                return Err(format!("block {bi} op {i}: {op:?}"));
            }
        }
    }
    Ok(())
}

/// A module of tc functions (each region with `entries`); `resolve(target)` names the C entry
/// (`i32 (ptr st, i32 entry)`) a direct call to `target` calls, None for `tcir_dispatch`.
pub fn module_tc(regions: &[&Region], resolve: &dyn Fn(u32) -> Option<String>) -> String {
    module_tc_x87(regions, resolve, false)
}

/// As module_tc, optionally retaining the per-operation x86 NaN rules for conformance tests.
pub fn module_tc_x87(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    exact: bool,
) -> String {
    module_tc_target(regions, resolve, exact, false)
}

/// A target-specific variant can use SSE for f32 arithmetic and x87 fist[p].
/// Use the build target, never the architecture of the host running tc.
pub fn module_tc_target(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    exact: bool,
    native_sse: bool,
) -> String {
    check::module(module_tc_inner(
        regions,
        resolve,
        exact,
        native_sse,
        &[],
        Links::default(),
    ))
}

/// The primary entry needs no exit dispatch or observable depth frame.
/// The same proof is used by the inliner and the public Rust wrapper.
pub fn tc_return_leaf(r: &Region) -> bool {
    leaf::eligible(r)
}

/// A tc module with one public function, optional internal leaves and
/// at most one hidden function shared by a group of sibling entries.
/// Both variants include the same dependencies for the object cache.
pub fn module_tc_linked(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    exact: bool,
    plan: &Indirect<'_>,
) -> (String, Option<String>) {
    let own = plan.kept.as_ref().and_then(|k| k.get(&r.pc));
    let shared = (!exact)
        .then(|| plan.shared.wrapper(r, by_pc, own))
        .flatten();
    let (r, wrapper) = match shared {
        None => (r, None),
        Some((stub, None)) => return (check::module(stub), None),
        Some((stub, Some(body))) => (body, Some((stub, r.entries.len()))),
    };
    let mut regions = leaf::select(r, by_pc, resolve, exact);
    let sites = plan.sites.get(&r.pc);
    if let Some(sites) = sites {
        for &body in sites.values().flatten() {
            if !regions.iter().any(|r| r.pc == body.pc) {
                regions.push(body);
            }
        }
    }
    regions.insert(0, r);
    let counted = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .any(|op| matches!(op, Op::Count(_)));
    // These are private copies in this module only. Keep the public
    // entry and all calls through the dispatch cache on the full ABI.
    let mut carry_returns = Vec::new();
    if !counted
        && let Some(sites) = sites
        && vec_mask(r) == 0
    {
        for (&i, bodies) in sites {
            if matches!(r.blocks[i].ops.last(), Some(Op::Call(c)) if c.flags_carry_only) {
                carry_returns.extend(
                    bodies
                        .iter()
                        .filter(|l| leaf::eligible(l) && vec_mask(l) == 0)
                        .map(|l| l.pc),
                );
            }
        }
    }
    let reusable = sites
        .map(|s| indirect::reusable(r, s, &regions[1..]))
        .unwrap_or_default();
    let links = Links {
        dispatch: plan.dispatch_entry(r.pc).then_some(r.pc),
        foreign_entry: plan.foreign_entry(r.pc),
        narrow: None,
        shared: wrapper.as_ref().map(|(_, n)| *n),
        reusable: &reusable,
        caller: (!counted).then_some(r),
        aligned_leaf: None,
        loop_primary: None,
        sites,
        profiled: (!plan.profiled.is_empty()).then_some(&plan.profiled),
        summaries: (!counted).then_some(&plan.summaries),
        signatures: (!counted).then_some(&plan.signatures),
        carry_returns: &carry_returns,
        by_pc: (!counted).then_some(by_pc),
        dead_returns: (!counted).then_some(&plan.dead_returns),
        returns_flags: plan.returns_flags.as_ref(),
    };
    let emit = |native| {
        let mut enter = plan.entries_of(r, wrapper.is_some());
        let mut ll = loop {
            let narrow = enter.as_ref().map(|enter| entries::Narrow {
                pc: r.pc,
                enter,
                cases: Default::default(),
            });
            let links = Links {
                narrow: narrow.as_ref(),
                ..links
            };
            let ll = module_tc_inner(&regions, resolve, exact, native, &regions[1..], links);
            let more = narrow.map(|n| n.missing(r, &ll)).unwrap_or_default();
            match &mut enter {
                Some(enter) if !more.is_empty() => enter.extend(more),
                _ => break ll,
            }
        };
        if let Some((stub, _)) = &wrapper {
            ll += stub;
        }
        #[cfg(test)]
        crate::tests_tcgeneric::written(native, &ll);
        check::module(ll)
    };
    let ll = emit(false);
    // An inlined body can introduce FIST even if the caller has none.
    let fist = !exact
        && regions
            .iter()
            .flat_map(|r| &r.blocks)
            .flat_map(|b| &b.ops)
            .any(|op| {
                use X87::*;
                matches!(op, Op::X87(St0I16 | St0I32 | St0I64Lo | St0I64Hi))
            });
    // cvt(t)ss2si, cvt(t)ps2dq and cvt(t)ps2pi: the instructions themselves on x86-64.
    let cvt = regions
        .iter()
        .flat_map(|r| &r.blocks)
        .flat_map(|b| &b.ops)
        .any(|op| {
            matches!(
                op,
                Op::F32ToI32(_)
                    | Op::F32ToI32Near(_)
                    | Op::Packed {
                        op: Packed::CvtPs2Dq(_),
                        ..
                    }
            )
        });
    // Reserve an additional native module for repeated intermediate
    // stores, square roots or a carried dot product. Keep nested
    // reductions in ordinary IR for vectorization across columns.
    let nested = ll.contains("!tc.nested.dot ");
    let balanced = ll.contains("_x87loop") || ll.contains("_div_fast");
    let chain = !exact
        && regions.iter().any(|r| {
            x87win::branch_sqrt(r)
                || r.blocks.iter().enumerate().any(|(i, b)| {
                    x87win::store_chain(&b.ops, i)
                        || x87win::scaled_updates(&b.ops, i)
                        || x87win::paired_outputs(&b.ops, i, balanced)
                        || x87win::sqrt_prefix(&b.ops, i) != 0
                        || x87win::sum_loop(&b.ops, i)
                        || !nested && reduce::dot_tail(&b.ops, i).is_some()
                        || x87win::parallel_sums(&b.ops, i)
                })
        });
    let masks = regions
        .iter()
        .flat_map(|r| &r.blocks)
        .any(|b| reduce::word_mask(&b.ops).is_some());
    let native = (fist
        || cvt
        || chain
        || masks
        || regions
            .iter()
            .any(|r| division::repeated_divisor(r).is_some())
        || ll.contains("@tcir_result32(")
        || ll.contains("@tcir_result4("))
    .then(|| emit(true));
    (ll, native)
}

fn module_tc_inner(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    exact: bool,
    native_sse: bool,
    leaves: &[&Region],
    links: Links<'_>,
) -> String {
    let sites = links.sites;
    let mut s = String::from(HEADER);
    let mut decls = Vec::new();
    if regions.iter().any(|r| vec_mask(r) & 0xff != 0) {
        s += "@tcir_xmm_off = external global i64\n";
    }
    if regions.iter().any(|r| vec_mask(r) & TC_MM != 0) {
        s += "@tcir_mmx_off = external global i64\n@tcir_mmx_stride = external global i64\n";
    }
    if let Some(sites) = sites {
        for pc in sites
            .values()
            .flatten()
            .map(|r| r.pc)
            .collect::<std::collections::BTreeSet<_>>()
        {
            // The cache probe only reads the resolved entry. It neither
            // fills the cache nor invokes guest code. A miss still calls
            // tcir_dispatch, which can change the entire Context.
            let _ = writeln!(s, "declare i32 @tcic_{pc:x}(ptr) nounwind memory(read)");
        }
    }
    if let Some(&sig) = links.signatures.and_then(|m| m.get(&regions[0].pc)) {
        emit_with(
            &mut s,
            regions[0],
            Some(resolve),
            &mut decls,
            EntryMode::Values(sig),
            native_sse,
            &[],
            Links {
                dead_returns: links.dead_returns,
                returns_flags: links.returns_flags,
                ..Links::default()
            },
        );
    }
    let mut links = links;
    let mut local = None;
    let (dead_returns, returns_flags) = (links.dead_returns, links.returns_flags);
    let emit_local = |out: &mut String, decls: &mut Vec<String>, r: &Region, plan: &_| {
        let expanded = leaf::split_returns(r);
        emit_with(
            out,
            expanded.as_ref().unwrap_or(r),
            Some(resolve),
            decls,
            EntryMode::Fixed(plan, r.blocks.len()),
            native_sse,
            &[],
            Links {
                loop_primary: Some(r.pc),
                dead_returns,
                returns_flags,
                ..Links::default()
            },
        );
    };
    for r in regions {
        let primary = primary_entry(r, leaves)
            .or_else(|| {
                let sites = sites.filter(|_| r.pc == regions[0].pc)?;
                indirect::callback_entry(r, sites, leaves)
            })
            .or_else(|| {
                (!exact
                    && sites.is_none()
                    && !leaves.iter().any(|l| l.pc == r.pc)
                    && mixed_xmm_primary(r))
                .then_some(0)
            });
        let mode = if links.shared.is_some() {
            EntryMode::Windows
        } else if let Some(entry) = primary {
            if !exact && links.caller.is_some_and(|c| c.pc == r.pc) {
                // Only the callee's own module has its general body. A copy
                // that would resume there can't be used.
                local = leaf::loop_primary(links, leaves, resolve).filter(|(r, plan)| {
                    let mut copy = String::new();
                    emit_local(&mut copy, &mut Vec::new(), r, plan);
                    !copy.contains(&format!("@t_{:x}_windows(", r.pc))
                });
                links.loop_primary = local.as_ref().map(|(r, _)| r.pc);
            }
            emit_with(
                &mut s,
                r,
                Some(resolve),
                &mut decls,
                EntryMode::Primary(entry),
                native_sse,
                leaves,
                links,
            );
            EntryMode::OtherEntry { preserve: false }
        } else if exact || vec_mask(r) & TC_X87 == 0 {
            EntryMode::Exact
        } else if let Some(mut plan) = x87win::fixed_stack(r, leaves) {
            if sites.is_none() && leaves.is_empty() {
                plan.chop = x87win::Chop::plan(r, &plan);
            }
            // Test the scheduler once in the caller. Only its fixed
            // body can reach the scoped helper. The ordinary caller
            // uses the helper's ordinary entry directly, including
            // on resume or in parallel.
            if links.caller.is_some_and(|c| c.pc == r.pc)
                && sites.is_none()
                && vec_mask(r) == TC_X87
                && !plan.relative()
                && !plan.directed
                && !plan.transfer_call
                && let [l] = leaves
                && leaf::eligible(l)
                && x87win::popping_leaf(l)
                && ranges::Aligned::plan(l).is_some()
                && !leaf::forwardable(r, leaves, true, true).is_empty()
            {
                links.aligned_leaf = Some(l.pc);
                // A chop copy uses the ordinary helper entry, with the
                // original FCW. Keep private nearest-mode register
                // forwarding confined to EntryMode::Fixed.
                plan.chop = x87win::Chop::plan(r, &plan);
            }
            let expanded = links
                .dead_returns
                .filter(|pcs| pcs.contains(&r.pc))
                .and_then(|_| leaf::split_returns(r));
            emit_with(
                &mut s,
                expanded.as_ref().unwrap_or(r),
                Some(resolve),
                &mut decls,
                EntryMode::Fixed(&plan, r.blocks.len()),
                native_sse,
                leaves,
                links,
            );
            if plan.chop.is_some() {
                emit_with(
                    &mut s,
                    expanded.as_ref().unwrap_or(r),
                    Some(resolve),
                    &mut decls,
                    EntryMode::Chop(&plan, r.blocks.len()),
                    native_sse,
                    leaves,
                    links,
                );
            }
            if plan.fraction {
                emit_with(
                    &mut s,
                    expanded.as_ref().unwrap_or(r),
                    Some(resolve),
                    &mut decls,
                    EntryMode::Fraction(&plan, r.blocks.len()),
                    native_sse,
                    leaves,
                    links,
                );
            }
            if plan.directed {
                for precision in [x87win::Precision::Double, x87win::Precision::Single] {
                    emit_with(
                        &mut s,
                        r,
                        Some(resolve),
                        &mut decls,
                        EntryMode::Directed(&plan, precision),
                        native_sse,
                        leaves,
                        links,
                    );
                }
            }
            EntryMode::OtherEntry {
                preserve: plan.serial_only() || links.aligned_leaf == Some(r.pc),
            }
        } else {
            EntryMode::Windows
        };
        emit_with(
            &mut s,
            r,
            Some(resolve),
            &mut decls,
            mode,
            native_sse,
            leaves,
            links,
        );
    }
    if let Some((r, plan)) = local
        && s.contains(&format!("call i64 @tcip_{:x}(", r.pc))
    {
        emit_local(&mut s, &mut decls, r, &plan);
    }
    if let Some(pc) = links.dispatch {
        indirect::emit_dispatch_entry(&mut s, pc, links.foreign_entry);
        let finish = "declare i32 @tcir_finish(ptr, i32, i64) cold".to_string();
        if !decls.contains(&finish) {
            decls.push(finish);
        }
    }
    for d in decls {
        let _ = writeln!(s, "{d}");
    }
    if s.contains("@llvm.cttz.i32") {
        s += "declare i32 @llvm.cttz.i32(i32, i1 immarg)\n";
    }
    for kind in ["sadd", "ssub", "smul"] {
        let name = format!("@llvm.{kind}.with.overflow.i32");
        if s.contains(&name) {
            let _ = writeln!(s, "declare {{i32, i1}} {name}(i32, i32)");
        }
    }
    if s.contains("ptr @tcir_byte_flags,") {
        s += "@tcir_byte_flags = private unnamed_addr constant [256 x i8] c\"";
        for b in 0u8..=255 {
            let flags =
                (b & 128) | (u8::from(b == 0) << 6) | (u8::from(b.count_ones() % 2 == 0) << 2);
            let _ = write!(s, "\\{flags:02x}");
        }
        s += "\", align 16\n";
    }
    // rt_f32's tables: one copy a program, whichever modules hold them.
    for (k, tab) in ["tcir_rcp_tab", "tcir_rsqrt_tab"].into_iter().enumerate() {
        if s.contains(&format!("ptr @{tab},")) {
            let v: Vec<String> = runtime::rcp_tables()[k]
                .iter()
                .map(|m| format!("i16 {m}"))
                .collect();
            s += &format!(
                "@{tab} = linkonce_odr hidden unnamed_addr constant [2048 x i16] [{}], align 2\n",
                v.join(", ")
            );
        }
    }
    for (name, sig) in [
        (
            "llvm.x86.sse2.cvtps2dq",
            "<4 x i32> @llvm.x86.sse2.cvtps2dq(<4 x float>)",
        ),
        (
            "llvm.x86.sse2.cvttps2dq",
            "<4 x i32> @llvm.x86.sse2.cvttps2dq(<4 x float>)",
        ),
        (
            "llvm.roundeven.v4f64",
            "<4 x double> @llvm.roundeven.v4f64(<4 x double>)",
        ),
        (
            "llvm.fptosi.sat.v4i32.v4f64",
            "<4 x i32> @llvm.fptosi.sat.v4i32.v4f64(<4 x double>)",
        ),
        (
            "llvm.fptosi.sat.v4i32.v4f32",
            "<4 x i32> @llvm.fptosi.sat.v4i32.v4f32(<4 x float>)",
        ),
    ] {
        if s.contains(&format!("@{name}(")) {
            s += &format!("declare {sig}\n");
        }
    }
    // `packed`'s word and dword forms (HEADER declares the byte ones).
    for (f, lanes) in [
        ("sadd.sat", "i16"),
        ("ssub.sat", "i16"),
        ("usub.sat", "i16"),
        ("smax", "i16"),
        ("smin", "i16"),
        ("smax", "i32"),
        ("smin", "i32"),
    ] {
        for k in [4, 8] {
            // v8i16's smax and smin are HEADER's.
            let name = format!("@llvm.{f}.v{k}{lanes}(");
            if s.contains(&name) && !HEADER.contains(&name) {
                let t = format!("<{k} x {lanes}>");
                s += &format!("declare {t} {name}{t}, {t})\n");
            }
        }
    }
    if s.contains("@llvm.sqrt.v4f32(") {
        s += "declare <4 x float> @llvm.sqrt.v4f32(<4 x float>)\n";
    }
    if s.contains("@llvm.x86.sse2.cvttsd2si(") {
        s += "declare i32 @llvm.x86.sse2.cvttsd2si(<2 x double>)\n";
    }
    if s.contains("@llvm.x86.sse2.cvttsd2si64(") {
        s += "declare i64 @llvm.x86.sse2.cvttsd2si64(<2 x double>)\n";
    }
    if s.contains("@llvm.x86.sse.cvttss2si(") {
        s += "declare i32 @llvm.x86.sse.cvttss2si(<4 x float>)\n";
    }
    if s.contains("@llvm.x86.sse.cvtss2si(") {
        s += "declare i32 @llvm.x86.sse.cvtss2si(<4 x float>)\n";
    }
    if s.contains("@llvm.x86.sse2.cvtsd2si(") {
        s += "declare i32 @llvm.x86.sse2.cvtsd2si(<2 x double>)\n";
    }
    if s.contains("@llvm.x86.sse2.cvtsd2si64(") {
        s += "declare i64 @llvm.x86.sse2.cvtsd2si64(<2 x double>)\n";
    }
    if s.contains("@tcir_result4(") {
        s += F32X4_RESULT;
    }
    if s.contains("@tcir_result32(") {
        s += F32_RESULT;
    }
    if s.contains("!llvm.loop !6") {
        s += "!6 = distinct !{!6, !7}\n!7 = !{!\"llvm.loop.unroll.count\", i32 2}\n";
    }
    if s.contains("!llvm.loop !26") {
        s += "!26 = distinct !{!26, !27}\n!27 = !{!\"llvm.loop.vectorize.enable\", i1 false}\n";
    }
    if s.contains("!llvm.loop !24") {
        s += "!24 = distinct !{!24, !25}\n!25 = !{!\"llvm.loop.interleave.count\", i32 8}\n";
    }
    if s.contains("!llvm.loop !16") {
        s += "!16 = distinct !{!16, !17}\n!17 = !{!\"llvm.loop.unroll.full\"}\n";
    }
    if s.contains("!llvm.loop !10") {
        s += "!10 = distinct !{!10, !11}\n!11 = !{!\"llvm.loop.unroll.count\", i32 8}\n";
    }
    if s.contains("!llvm.loop !12") {
        // The scalar epilogue also handles the entire range when input
        // and output alias. Hint only that path, so unrolling does not
        // preempt LLVM's vectorizer on independent ranges.
        s += "!12 = distinct !{!12, !13}\n!13 = !{!\"llvm.loop.vectorize.followup_epilogue\", !14}\n!14 = !{!\"llvm.loop.unroll.count\", i32 4}\n";
    }
    if s.contains("@tcir_safepoint_requests") {
        // ir::Op::Barrier: the runtime's request word (interrupt.rs SAFEPOINT_REQUESTS) and
        // its hook's entry (runtime tcir.rs).
        s += "@tcir_safepoint_requests = external hidden global i32\ndeclare void @tcir_safepoint() cold\n";
    }
    // The object cache keys the entire module text. Unused branch weights
    // would invalidate unrelated functions when switching x87 modes.
    if s.contains("call i32 @tcir_call_nested(") {
        s += "declare i32 @tcir_call_nested(ptr, i32, i32, ptr)\n";
    }
    if s.contains("call i32 @tcir_call_skipped(") {
        s += "declare i32 @tcir_call_skipped(ptr, i32, i32, ptr)\n";
    }
    if s.contains("@llvm.experimental.noalias.scope.decl") {
        s += "declare void @llvm.experimental.noalias.scope.decl(metadata)\n";
    }
    if s.contains("@tcir_parallel") {
        s += "@tcir_parallel = external hidden global i8\n";
    }
    let limit = s.contains("@tcir_max_depth");
    if limit || links.dispatch.is_some() {
        if limit {
            // The runtime and the generated objects are linked into the
            // same image. Bind the atomic without an indirect pointer.
            s += "@tcir_max_depth = external hidden global i32\n";
        }
        s += "!8 = !{!\"depth\", !0, i64 0}\n!9 = !{!8, !8, i64 0}\n";
    }
    if s.contains("call i32 @tcir_recursion_room(") {
        s += "declare i32 @tcir_recursion_room(ptr)\n";
    }
    if s.contains("@tcir_x87_nan(") {
        s += "define internal i64 @tcir_x87_nan(i64 %a, i64 %b) noinline cold {\n";
        x87_nan(&mut s, "%n", "%a", "%b");
        s += "  ret i64 %nnan\n}\n";
    }
    if s.contains("!prof !18") {
        s += "!18 = !{!\"branch_weights\", i32 1, i32 16}\n";
    }
    if s.contains("!prof !5") {
        s += "!5 = !{!\"branch_weights\", i32 2000, i32 1}\n";
    }
    if regions.iter().any(|r| load_branch_chain(r)) {
        s += "!tc.load.branch.chain = !{}\n";
    }
    s += FOOTER;
    s
}

/// Consecutive tests of memory in an unrolled integer loop. Both arms
/// rejoin at the next test, sometimes with a store sunk into the join.
/// Mark these for llc's block placement without duplicating guest IR.
fn load_branch_chain(r: &Region) -> bool {
    if r.blocks.len() < 9 || vec_mask(r) != 0 {
        return false;
    }
    let next = |i: usize| {
        let [
            body @ ..,
            Op::BrIf(_, Target::Block(a)),
            Op::Br(Target::Block(b)),
        ] = &r.blocks[i].ops[..]
        else {
            return None;
        };
        let mut loads = body.iter().filter(|op| matches!(op, Op::Load { .. }));
        if !matches!(loads.next(), Some(Op::Load { size: 4, .. }))
            || loads.next().is_some()
            || !body
                .iter()
                .any(|op| matches!(op, Op::Bin(Bin::Eq | Bin::Ne, ..)))
        {
            return None;
        }
        if a.to as usize <= i || b.to as usize <= i || a.to == b.to {
            return None;
        }
        let arm = |to: B| match &r.blocks[to as usize].ops[..] {
            [.., Op::BrIf(..), Op::Br(_)] => None,
            [.., Op::Br(Target::Block(e))] => Some(e.to),
            _ => None,
        };
        let join = if arm(a.to) == Some(b.to) {
            b.to
        } else if arm(b.to) == Some(a.to) {
            a.to
        } else {
            arm(a.to).filter(|j| Some(*j) == arm(b.to))?
        };
        (join as usize > i).then_some(join as usize)
    };
    (0..r.blocks.len()).any(|i| (0..4).try_fold(i, |b, _| next(b)).is_some())
}

/// A dynamic array append often branches twice to the grow-and-insert
/// helper, first for a null data pointer and then for a full buffer. The
/// in-place arm stores one element, then writes the advanced cursor. Keep
/// the loop's working registers live on that arm. The hint affects cost
/// estimates only, so both tests and the full call path remain intact.
fn append_guards(r: &Region) -> HashMap<usize, B> {
    let mut guards = HashMap::new();
    for (i, first) in r.blocks.iter().enumerate() {
        let [
            ..,
            Op::BrIf(test, Target::Block(grow)),
            Op::Br(Target::Block(check)),
        ] = &first.ops[..]
        else {
            continue;
        };
        let null = match first.ops[*test as usize] {
            Op::Eqz(_) => true,
            Op::Bin(Bin::Eq, _, v) => matches!(first.ops[v as usize], Op::Const(0)),
            _ => false,
        };
        if !null {
            continue;
        }
        let call = &r.blocks[grow.to as usize].ops;
        let second = &r.blocks[check.to as usize].ops;
        let [
            ..,
            Op::BrIf(full, Target::Block(slow)),
            Op::Br(Target::Block(inline)),
        ] = &second[..]
        else {
            continue;
        };
        if slow.to != grow.to || !matches!(second[*full as usize], Op::Bin(Bin::GeU, ..)) {
            continue;
        }
        let body = &r.blocks[inline.to as usize].ops;
        if let Some(Op::Call(c)) = call.last()
            && matches!(call[c.exit.pc as usize], Op::Const(_))
            && let Some(cont) = c.cont
            && let Some(Op::Br(Target::Block(join))) = body.last()
            && let Some(Op::Br(Target::Block(next))) = r.blocks[cont as usize].ops.last()
            && join.to == next.to
            && r.blocks[join.to as usize]
                .ops
                .iter()
                .any(|op| matches!(op, Op::BrIf(_, Target::Block(back)) if back.to as usize <= i))
            && advances_cursor(body)
        {
            guards.insert(i, grow.to);
            guards.insert(check.to as usize, grow.to);
        }
    }
    guards
}

/// Both capacity failures can pack EFLAGS for the same call. LLVM
/// hoists the common mask onto the successful path. Merge the unmasked
/// word and the new bits separately, then pack them at the slow join.
/// Every incoming SSA name must have the same proven decomposition.
fn grow_flag_phi(
    out: &mut String,
    bi: usize,
    inc: &[(String, Vec<String>)],
    parts: &HashMap<String, (String, String)>,
) -> Option<()> {
    let mut saved = Vec::new();
    let mut bits = Vec::new();
    for (label, args) in inc {
        let (raw, set) = parts.get(&args[P_FLAGS as usize])?;
        saved.push(format!("[ {raw}, %{label} ]"));
        bits.push(format!("[ {set}, %{label} ]"));
    }
    let _ = writeln!(
        out,
        "  %b{bi}_old = phi i32 {}\n  %b{bi}_bits = phi i32 {}\n  %b{bi}_keep = and i32 %b{bi}_old, {}\n  %b{bi}_p{P_FLAGS} = or i32 %b{bi}_keep, %b{bi}_bits",
        saved.join(", "),
        bits.join(", "),
        !division::ARITHMETIC_FLAGS as i32
    );
    Some(())
}

fn advances_cursor(ops: &[Op]) -> bool {
    let mut cursor = None;
    for op in ops {
        let (addr, width) = match *op {
            Op::Store { size: 4, val, .. }
                if cursor.is_some() && ranges::displacement(ops, val) == cursor =>
            {
                return true;
            }
            Op::Store { size, addr, .. } => (addr, i32::from(size)),
            Op::X87(X87::StoreF64(addr)) => (addr, 8),
            _ => continue,
        };
        cursor =
            ranges::displacement(ops, addr).map(|(reg, offset)| (reg, offset.wrapping_add(width)));
    }
    false
}

#[derive(Clone, Copy)]
struct MoveLoop {
    head: B,
    latch: B,
    reduction: bool,
}

/// A conditional reduction reads and updates one address each trip.
/// LLVM often leaves it scalar, so an epilogue-only hint never fires.
/// Unroll the loop itself without assuming its inputs are disjoint.
fn move_reduction(head: &Block, latch: &Block, changed: u32) -> bool {
    // Keep the larger unroll factor for short integer loops.
    if head.ops.len() + latch.ops.len() > 128
        || head.ops.iter().chain(&latch.ops).any(|op| {
            !matches!(
                op,
                Op::Param(_)
                    | Op::Const(_)
                    | Op::Bin(..)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::Load { size: 4, .. }
                    | Op::Store { size: 4, .. }
                    | Op::BrIf(..)
                    | Op::Br(_)
            )
        })
    {
        return false;
    }
    let mut stores = latch.ops.iter().filter(|op| matches!(op, Op::Store { .. }));
    let Some(Op::Store { size: 4, addr, .. }) = stores.next() else {
        return false;
    };
    let Op::Param(p) = latch.ops[*addr as usize] else {
        return false;
    };
    stores.next().is_none()
        && changed & (1 << p) == 0
        && head.ops.iter().any(|op| {
            matches!(op, Op::Load { size: 4, addr, .. }
                if matches!(head.ops[*addr as usize], Op::Param(q) if q == p))
        })
}

/// Look for a branch around a register move, followed by a loop latch.
/// With arbitrary entries into the move and latch LLVM cannot fold the
/// branch to a select. This only guides cloning. LLVM still has to prove
/// the select and check memory dependencies before vectorizing the loop.
fn conditional_move_loop(r: &Region) -> Option<MoveLoop> {
    r.blocks.iter().enumerate().find_map(|(i, block)| {
        let [.., Op::BrIf(_, Target::Block(a)), Op::Br(Target::Block(b))] = &block.ops[..] else {
            return None;
        };
        for (via, join) in [(a, b), (b, a)] {
            let [moves @ .., Op::Br(Target::Block(next))] = &r.blocks[via.to as usize].ops[..]
            else {
                continue;
            };
            if next.to != join.to
                || !moves
                    .iter()
                    .all(|op| matches!(op, Op::Param(_) | Op::Const(_)))
            {
                continue;
            }
            let latch = &r.blocks[join.to as usize];
            for op in &latch.ops {
                if let Op::BrIf(_, Target::Block(back)) = op
                    && back.to as usize == i
                {
                    let changed = changed_args(block, &via.args)
                        | changed_args(block, &join.args)
                        | changed_args(&r.blocks[via.to as usize], &next.args)
                        | changed_args(latch, &back.args);
                    return Some(MoveLoop {
                        head: i as B,
                        latch: join.to,
                        reduction: back.poll.is_none() && move_reduction(block, latch, changed),
                    });
                }
            }
        }
        None
    })
}

/// Repeated byte lookups through partial registers. A cold entry can
/// supply arbitrary upper bits. In the primary copy LLVM sees the
/// original index initialization and can remove the masks and merges
/// on each successive lookup. This is a cost hint only.
fn byte_index_loop(r: &Region) -> Option<usize> {
    for (i, b) in r.blocks.iter().enumerate() {
        let partial = |index: V| {
            matches!(b.ops[index as usize], Op::Bin(Bin::Or, keep, _)
                if matches!(b.ops[keep as usize], Op::Bin(Bin::And, _, mask)
                    if matches!(b.ops[mask as usize], Op::Const(0xffff_ff00 | 0xffff_00ff))))
        };
        let mut lookups = 0;
        for op in &b.ops {
            match *op {
                Op::Load { size: 1, addr, .. } => {
                    if let Op::Bin(Bin::Add, base, index) = b.ops[addr as usize]
                        && (partial(index) || partial(base))
                    {
                        lookups += 1;
                    }
                }
                Op::BrIf(_, Target::Block(ref edge)) if edge.to as usize <= i && lookups >= 4 => {
                    return Some(i);
                }
                _ => {}
            }
        }
    }
    None
}

/// The dispatch switch supplies arbitrary input registers to every loop
/// header, hiding constant trip counts and pointer relationships. Keep a
/// single-entry version for selected loops and direct recursion. Bound
/// cloning to short functions, leaving large dispatchers alone.
fn primary_entry(r: &Region, leaves: &[&Region]) -> Option<usize> {
    if r.entries.len() < 2 || r.blocks.len() > 32 {
        return None;
    }
    let mask = vec_mask(r);
    if mask & TC_X87 != 0 {
        return None;
    }
    let entry = r.entries.iter().find(|&&(pc, _)| pc == r.pc)?.1 as usize;
    let ops = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
    // Allow a few extra blocks for short integer loops with indexed lookups
    // or branches around moves, with a tighter limit on total operations.
    if mask == 0
        && !r.split
        && ops <= 1024
        && (conditional_move_loop(r).is_some()
            || ranges::lookup_loop(r, entry).is_some()
            || reduce::Exchange::find(r, entry).is_some()
            || byte_index_loop(r).is_some())
        && r.blocks
            .iter()
            .all(|b| !matches!(b.ops.last(), Some(Op::Call(_))))
    {
        return Some(entry);
    }
    // As with a chain of conditional moves, allow a few extra blocks
    // when the entire decision tree folds into a register-carrying loop.
    let recursion_limit = if r.blocks.len() > 24 { 1024 } else { 2048 };
    if !r.split
        && mask == 0
        && ops <= recursion_limit
        && recurrence::self_loop(r, entry, leaves).is_some()
    {
        return Some(entry);
    }
    if r.blocks.len() > 24 {
        return None;
    }
    if !r.split
        && r.blocks.len() == 2
        && ops <= 384
        && mask == 0
        && matches!(r.blocks[entry].ops.last(), Some(Op::Call(c)) if c.cont.is_some()
             && matches!(r.blocks[entry].ops[c.exit.pc as usize], Op::Const(t) if t != r.pc))
        // In a private copy, use the same wrapping i32 displacements
        // as the caller. Widening before the offset hides matching stores.
        && !leaves.iter().any(|l| l.pc == r.pc)
        && ranges::stack_frame(&r.blocks[entry])
    {
        return Some(entry);
    }
    // Integer division helpers split a wide quotient across two divs.
    // Their fault edges and register reloads inflate the IR. Give these
    // leaves a little more room so the common path need not load every
    // alternate entry's arguments and jump through a dispatch table.
    if !r.split
        && ops <= 1024
        && r.blocks.iter().any(|b| {
            b.ops
                .iter()
                .filter(|op| matches!(op, Op::DivError { op: 4, .. }))
                .nth(1)
                .is_some()
        })
        && r.blocks
            .iter()
            .all(|b| !matches!(b.ops.last(), Some(Op::Call(_))))
    {
        return Some(entry);
    }
    let short = r.blocks.len() <= 8 && ops <= 512;
    if !short && (r.split || ops > 2048) {
        return None;
    }
    let (mut packed, mut back, mut calls) = (false, false, 0);
    let mut nested = false;
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => {
                    back |= e.to as usize <= i
                }
                Op::Packed { wide: true, .. } => packed = true,
                Op::Call(c) => {
                    if short && matches!(b.ops[c.exit.pc as usize], Op::Const(t) if t == r.pc) {
                        return Some(entry);
                    }
                    if mask == 0
                        && let Op::Const(t) = b.ops[c.exit.pc as usize]
                        && let Some(l) = leaves.iter().find(|l| l.pc == t)
                    {
                        nested |= short && leaf::guarded(l)
                            || ops <= 1024
                                && leaf::inline_return(l)
                                && vec_mask(l) == 0
                                && l.blocks
                                    .iter()
                                    .enumerate()
                                    .any(|(i, b)| ranges::byte_product(b, i as B));
                    }
                    calls += 1;
                }
                _ => {}
            }
        }
    }
    // A guarded helper has its own slow call. A byte scan may similarly
    // feed an outer search loop. Keep the resume inputs out of both
    // loops when the only call is one of these inlined helpers.
    if back && !r.split && nested && calls == 1 {
        return Some(entry);
    }
    // Keep entry dispatch out of loops with several calls. A normal
    // return goes straight to its continuation. Only trampoline re-entry
    // needs the arbitrary-PC path and its independent register inputs.
    (back && ((short && packed) || (!r.split && (2..=8).contains(&calls)))).then_some(entry)
}

enum EntryMode<'a> {
    Exact,
    Windows,
    /// Original blocks use the x87 plan. Added epilogues are pure integer code.
    Fixed(&'a x87win::Fixed, usize),
    Directed(&'a x87win::Fixed, x87win::Precision),
    /// Bounded, truncating conversion followed by its exact residual.
    Fraction(&'a x87win::Fixed, usize),
    /// Bounded products under PC53 and RC=chop, with in-place NaN repair.
    Chop(&'a x87win::Fixed, usize),
    Primary(usize),
    Values(abi::Signature),
    /// General dispatch when the primary entry guard fails.
    OtherEntry {
        preserve: bool,
    },
}

/// Parameters passed through in the same slot retain their incoming
/// dirty bit. A new value (including a copy of a different slot) sets it.
fn changed_args(block: &Block, args: &[V; NP]) -> u32 {
    let mut changed = 0;
    for (k, &v) in args.iter().enumerate() {
        if !matches!(block.ops[v as usize], Op::Param(n) if n as usize == k) {
            changed |= 1 << k;
        }
    }
    changed
}

#[derive(Clone, Copy, Default)]
struct RegisterWrites {
    pending: u32,
    resumed: u32,
}

/// External entries and ordinary call continuations load from the CPU.
/// Internal edges and private leaf continuations can carry unsaved values.
/// Invalidate a whole block if it can modify the CPU behind our back.
fn dirty_params(
    r: &Region,
    forwarded: &[u32],
    callbacks: bool,
    calls: &[Option<abi::Site>],
    summaries: Option<&HashMap<u32, abi::Summary>>,
) -> Vec<RegisterWrites> {
    let mut writes = vec![RegisterWrites::default(); r.blocks.len()];
    let mut edges = vec![Vec::new(); r.blocks.len()];
    let mut work = Vec::new();
    for (i, block) in r.blocks.iter().enumerate() {
        for (index, op) in block.ops.iter().enumerate() {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    let to = e.to as usize;
                    edges[i].push(to);
                    writes[to].pending |= changed_args(block, &e.args);
                }
                Op::Call(c) if calls.get(i).is_some_and(Option::is_some) => {
                    let sig = calls[i].unwrap().signature;
                    let to = c.cont.unwrap() as usize;
                    // A typed return carries the caller's pending writes,
                    // a new result register and the computed outgoing ESP.
                    edges[i].push(to);
                    writes[to].pending |= changed_args(block, &c.exit.state) | sig.local();
                }
                Op::Call(c) if !forwarded.is_empty() => {
                    let Some(to) = c.cont.map(|to| to as usize) else {
                        continue;
                    };
                    match block.ops[c.exit.pc as usize] {
                        Op::Const(pc) if forwarded.contains(&pc) => {
                            // A private leaf leaves its outputs in SSA. Propagate
                            // pending caller writes, including through loops.
                            // As on the unwind edge, only a proven untouched
                            // GPR can stay clean. CALL changes ESP and flags.
                            if let Some(s) = summaries.and_then(|m| m.get(&pc)) {
                                edges[i].push(to);
                                writes[to].pending |=
                                    changed_args(block, &c.exit.state) | !s.preserved();
                            } else {
                                writes[to].pending = u32::MAX;
                            }
                        }
                        Op::Const(_) => {}
                        _ if callbacks => writes[to].pending = u32::MAX,
                        _ => {}
                    }
                }
                Op::StoreState(off, _) if (0..NP as u32).any(|k| param_off(k) == *off) => {
                    writes[i].pending = u32::MAX;
                }
                Op::DivError { .. } if writes[i].pending != u32::MAX => {
                    writes[i].resumed = division::resumed_registers(block, index);
                    writes[i].pending |= !writes[i].resumed;
                }
                Op::Fallback { .. } | Op::Ext { .. } => writes[i].pending = u32::MAX,
                _ if op.is_helper() => writes[i].pending = u32::MAX,
                _ => {}
            }
        }
    }
    work.extend((0..writes.len()).rev().filter(|&i| writes[i].pending != 0));
    while let Some(i) = work.pop() {
        for &to in &edges[i] {
            if writes[i].pending & !writes[to].pending != 0 {
                writes[to].pending |= writes[i].pending;
                work.push(to);
            }
        }
    }
    writes
}

struct XmmPaths {
    live: Vec<u32>,
    acyclic: bool,
}

/// A mixed scalar/SIMD function can choose between disjoint implementations.
/// Keep each local XMM register only along paths that reach an access or
/// could still carry its value. A call on a clean path into a shared join
/// must also reload the CPU's value: a different incoming edge can make
/// that join write the local copy back.
fn xmm_paths(r: &Region) -> XmmPaths {
    let mut next = vec![Vec::new(); r.blocks.len()];
    let mut prev = next.clone();
    let mut mask = Vec::with_capacity(r.blocks.len());
    for (i, b) in r.blocks.iter().enumerate() {
        mask.push(ops_mask(b.ops.iter()) & 0xff);
        for op in &b.ops {
            let Some(to) = (match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => Some(e.to),
                Op::Call(c) => c.cont,
                _ => None,
            }) else {
                continue;
            };
            let to = to as usize;
            next[i].push(to);
            prev[to].push(i);
        }
    }
    for edges in [&next, &prev] {
        let mut work: Vec<_> = (0..mask.len()).filter(|&i| mask[i] != 0).collect();
        while let Some(i) = work.pop() {
            for &to in &edges[i] {
                if mask[i] & !mask[to] != 0 {
                    mask[to] |= mask[i];
                    work.push(to);
                }
            }
        }
    }
    // A backwards branch to a shared exit need not be a loop.
    let mut degree: Vec<_> = prev.iter().map(Vec::len).collect();
    let mut ready: Vec<_> = (0..degree.len()).filter(|&i| degree[i] == 0).collect();
    while let Some(i) = ready.pop() {
        for &to in &next[i] {
            degree[to] -= 1;
            if degree[to] == 0 {
                ready.push(to);
            }
        }
    }
    XmmPaths {
        live: mask,
        acyclic: degree.iter().all(|&n| n == 0),
    }
}

/// Acyclic XMM helpers can branch to a separate x87 implementation.
/// Keep its entry switch, calls and register inputs out of the primary
/// XMM path. The latter only transfers values onto the x87 stack.
fn mixed_xmm_primary(r: &Region) -> bool {
    if r.split
        || !(12..=64).contains(&r.blocks.len())
        || r.slots != 0
        || r.entries.len() != r.blocks.len()
        || r.entries[0] != (r.pc, 0)
        || r.blocks
            .iter()
            .enumerate()
            .any(|(i, b)| r.entries[i] != (b.pc, i as B))
    {
        return false;
    }
    let mask = vec_mask(r);
    if mask & TC_MM != 0 || mask & TC_X87 == 0 || mask & 0xff == 0 {
        return false;
    }
    let paths = xmm_paths(r);
    let mut size = 0;
    let mut blocks = 0;
    let mut side = false;
    for (i, b) in r.blocks.iter().enumerate() {
        if paths.live[i] == 0 {
            continue;
        }
        blocks += 1;
        size += b.ops.len();
        for op in &b.ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    side |= paths.live[e.to as usize] == 0;
                }
                Op::X87(X87::LoadF64(_) | X87::PushF64(..) | X87::PushF32(_)) => {}
                // No pending control-word notification at a scalar re-entry.
                Op::StoreState(S_FCWNOTE, _) | Op::X87(_) | Op::FpuImage(..) | Op::Count(_) => {
                    return false;
                }
                _ => {}
            }
        }
    }
    paths.acyclic
        && side
        && paths.live[0] != 0
        && blocks <= 24
        && size <= 1536
        && r.blocks.len() - blocks >= 8
}

/// Only a call that receives the flag parameter unchanged can
/// reconstruct it exclusively on the depth or dispatch failure.
fn call_flag_only(ops: &[Op], c: &Call) -> bool {
    if !matches!(
        ops[c.exit.state[P_FLAGS as usize] as usize],
        Op::Param(P_FLAGS)
    ) {
        return false;
    }
    // An earlier branch can feed another delayed flag PHI directly
    // from this block's incoming flag word.
    let mut uses = 0;
    for op in ops {
        if matches!(op, Op::BrIf(..) | Op::Br(_)) {
            return false;
        }
        x87win::inputs(op, |v| {
            if matches!(ops[v as usize], Op::Param(P_FLAGS)) {
                uses += 1;
            }
        });
    }
    uses == 1
}

fn emit_with<'a>(
    out: &mut String,
    r: &'a Region,
    tc: Option<&'a dyn Fn(u32) -> Option<String>>,
    decls: &mut Vec<String>,
    mode: EntryMode<'_>,
    native_sse: bool,
    leaves: &[&Region],
    links: Links<'_>,
) {
    let sites = links.sites;
    let mut slow = String::new();
    let mut scratch = 0;
    let mut bodies = Vec::new();
    let mut incoming: HashMap<usize, Vec<(String, Vec<String>)>> = HashMap::new();
    // Entry: the parameters from the state struct.
    let mut entry = String::new();
    let mut checked_entry = None;
    // The ordinary symbol passes -1, which cannot match a zero-extended
    // guest PC. Resumes, other entries and recursive slow paths can
    // always return a complete flag word.
    let guarded_return = (links
        .dead_returns
        .is_some_and(|targets| targets.contains(&r.pc))
        || links.carry_returns.contains(&r.pc)
        || (links.foreign_entry && links.dispatch == Some(r.pc)))
        && !matches!(mode, EntryMode::Directed(..) | EntryMode::OtherEntry { .. });
    let callback_body = sites.is_some_and(|m| m.values().flatten().any(|b| b.pc == r.pc));
    // Keep large callback copies out of the cold resume dispatcher.
    let sites = sites.filter(|s| {
        !leaves.iter().any(|l| l.pc == r.pc)
            && (!matches!(mode, EntryMode::OtherEntry { .. })
                || s.values()
                    .flatten()
                    .all(|l| leaf::eligible(l) || leaf::guarded(l)))
    });
    let transfer = sites.is_some()
        && matches!(mode, EntryMode::Fixed(plan, _) if plan.transfer_call)
        && vec_mask(r) == TC_X87;
    // Only fixed arithmetic callers may specialize a leaf's control word.
    // A windowed caller can also forward a loop accumulator, passing the
    // actual control word and all eight slots to the leaf's own guard.
    let fixed_caller = sites.is_none()
        && matches!(mode, EntryMode::Fixed(plan, _) if !plan.relative() && !plan.transfer_call)
        && vec_mask(r) == TC_X87;
    let popping = fixed_caller
        && leaves
            .iter()
            .any(|l| leaf::eligible(l) && x87win::popping_leaf(l));
    let arithmetic = popping
        || sites.is_none()
            && matches!(mode, EntryMode::Windows)
            && vec_mask(r) == TC_X87
            && leaves.iter().any(|l| leaf::accumulator(l))
        || fixed_caller
            && leaves
                .iter()
                .any(|l| leaf::eligible(l) && x87win::arithmetic_leaf(l));
    // Integer callbacks with a conditional nested call already publish
    // their private registers at that boundary. Use the existing proof
    // for divide-fault reloads on paths leading to these callbacks.
    let guarded_compare = vec_mask(r) == 0
        && sites.is_some_and(|s| s.values().flatten().any(|l| leaf::guarded_regs(l, leaves)));
    let mut forwarded = leaf::forwardable(
        r,
        leaves,
        transfer || arithmetic,
        popping || guarded_compare,
    );
    // An integer caller already carrying a private leaf frame can also
    // keep GPRs in SSA through its local fixed x87 entry. Include that
    // continuation in dirty_params so later exits publish all outputs.
    let loop_primary = links.loop_primary.filter(|_| {
        matches!(mode, EntryMode::Primary(_)) && links.caller.is_some_and(|c| c.pc == r.pc)
    });
    if !forwarded.is_empty()
        && let Some(pc) = loop_primary
    {
        forwarded.push(pc);
    }
    let resumed = if tc.is_some()
        && sites.is_none()
        && matches!(mode, EntryMode::Windows | EntryMode::Exact)
        && vec_mask(r) & !TC_X87 == 0
    {
        leaf::split_call_entries(r, leaves, &forwarded)
    } else {
        None
    };
    let r = resumed.as_ref().unwrap_or(r);
    let arithmetic = arithmetic && !forwarded.is_empty();
    let callbacks = transfer
        && !forwarded.is_empty()
        && sites.is_some_and(|s| s.values().flatten().all(|l| forwarded.contains(&l.pc)));
    // A pure integer callback can use the same private frame as a direct
    // integer leaf. Check each site independently: a destructor elsewhere
    // in this caller may need to run a nested call on the real Context.
    let integer_sites = sites.filter(|_| vec_mask(r) == 0);
    let mut private_callbacks = Vec::new();
    let mut guarded_sites = Vec::new();
    let mut late_call_flags = Vec::new();
    if let Some(sites) = integer_sites {
        let callbacks = indirect::callback_loops(r, sites, leaves, &forwarded);
        private_callbacks = callbacks.private;
        guarded_sites = callbacks.guarded;
        late_call_flags = callbacks.late;
    } else if arithmetic || !forwarded.is_empty() && vec_mask(r) == 0 {
        // Private integer and x87 leaves clear the flags on entry.
        // A direct call needs the incoming word only on rejection.
        late_call_flags = r
            .blocks
            .iter()
            .map(|b| {
                let Some(Op::Call(c)) = b.ops.last() else {
                    return false;
                };
                c.cont.is_some()
                    && matches!(b.ops[c.exit.pc as usize], Op::Const(t) if forwarded.contains(&t))
                    && call_flag_only(&b.ops, c)
            })
            .collect();
    }
    if callbacks || arithmetic {
        // Match the runtime layout for the complete x87 state. TOP is
        // pointer-sized on the target, with FCC and FCW immediately after.
        let _ = writeln!(
            entry,
            "  %leaf_regs = alloca [{} x i8], align 8
  %leaf_top = getelementptr inbounds i8, ptr %leaf_regs, i64 {TC_FPU_TOP}
  %leaf_fcc = getelementptr inbounds ptr, ptr %leaf_top, i32 1",
            leaf::FRAME_SIZE
        );
    } else if !forwarded.is_empty() {
        let _ = writeln!(
            entry,
            "  %leaf_regs = alloca [{} x i8], align 4",
            S_FLAGS + 4
        );
    }
    let reusable = match sites {
        Some(_) if !matches!(mode, EntryMode::OtherEntry { .. }) => links.reusable,
        _ => &[],
    };
    if !reusable.is_empty() {
        entry += "  %checked = alloca i32, align 4\n  store i32 0, ptr %checked, align 4\n";
    }
    let values = match mode {
        EntryMode::Values(sig) => Some(sig),
        _ => None,
    };
    let guarded_regs = links.loop_primary == Some(r.pc)
        || leaves.iter().any(|l| l.pc == r.pc) && leaf::guarded_regs(r, leaves);
    let borrowed_check =
        links.reusable.contains(&r.pc) && (guarded_regs || callback_body && !leaf::eligible(r));
    let (params, regs) = if borrowed_check && !guarded_regs {
        ("ptr %st, ptr %checked", "%st")
    } else if borrowed_check {
        ("ptr %st, ptr %leaf_regs, ptr %checked", "%leaf_regs")
    } else if guarded_regs {
        ("ptr %st, ptr %leaf_regs", "%leaf_regs")
    } else {
        ("ptr %st", "%st")
    };
    // Direct-call x87 transfer loops and large dispatchers tend to
    // carry addresses in the saved registers across calls. Preserve
    // packed loads for inlined copies and arithmetic kernels.
    const LARGE_X87_ENTRIES: usize = 24;
    let scalar_saves = guarded_return
        && !guarded_regs
        && !callback_body
        && links.loop_primary != Some(r.pc)
        && !leaves.iter().any(|l| l.pc == r.pc)
        && match mode {
            EntryMode::Fixed(plan, _) => plan.transfer_call,
            EntryMode::Windows => r.entries.len() >= LARGE_X87_ENTRIES,
            _ => false,
        }
        && vec_mask(r) == TC_X87
        && r.blocks.first().is_some_and(|b| leaf::saves_pair(b, true));
    let mut eargs = Vec::new();
    for k in 0..NP as u32 {
        if let Some(sig) = values {
            eargs.push(if sig.inputs & (1 << k) != 0 {
                format!("%e{k}")
            } else {
                "0".into()
            });
            continue;
        }
        let off = param_off(k);
        let (atomic, order) = state_load_qualifiers(off, scalar_saves);
        let _ = writeln!(
            entry,
            "  %e_p{k} = getelementptr inbounds i8, ptr {regs}, i64 {off}\n  %e{k} = load{atomic} i32, ptr %e_p{k}{order}, align 4, !tbaa !2"
        );
        eargs.push(format!("%e{k}"));
    }
    for s in 0..r.slots {
        let _ = writeln!(entry, "  %slot{s} = alloca i32, align 4");
    }
    // The spin checks' count (ir::Op::Spin), from 0 at every entry.
    if r.blocks
        .iter()
        .any(|b| b.ops.iter().any(|o| matches!(o, Op::Spin(false))))
    {
        let _ = writeln!(
            entry,
            "  %spins = alloca i32, align 4\n  store i32 0, ptr %spins, align 4"
        );
    }
    let aligned = if matches!(mode, EntryMode::Fixed(..)) && links.aligned_leaf == Some(r.pc) {
        ranges::Aligned::begin(r, &mut entry, decls)
    } else {
        None
    };
    let truncate = match mode {
        EntryMode::Fixed(plan, _) if aligned.is_some() && native_sse && plan.fraction => {
            trunc::plan(r, plan.entry)
        }
        _ => None,
    };
    let ordered_leaf = links
        .aligned_leaf
        .filter(|&leaf| leaf != r.pc && matches!(mode, EntryMode::OtherEntry { .. }));
    let mut vmask = if tc.is_some() { vec_mask(r) } else { 0 };
    if let EntryMode::Fixed(plan, _) | EntryMode::Chop(plan, _) | EntryMode::Directed(plan, _) =
        mode
        && !plan.relative()
    {
        vmask |= if plan.transfer_call {
            TC_TOP_ONLY
        } else if arithmetic && popping {
            // The callee consumes a live operand and can use a deeper
            // temporary. Keep all eight slots local, even stale slots
            // inspected by a divide handler or a redirected return.
            TC_CHECK_CW | (8 << TC_DEPTH)
        } else if arithmetic {
            // The leaf can touch slots below the caller's local depth,
            // including stale popped values. Use the complete CPU stack.
            TC_CHECK_CW
        } else {
            TC_CHECK_CW | (plan.local_depth() << TC_DEPTH)
        };
    }
    let xmm = (vmask & TC_X87 != 0
        && vmask & 0xff != 0
        && matches!(
            mode,
            EntryMode::Windows
                | EntryMode::OtherEntry { .. }
                | EntryMode::Exact
                | EntryMode::Primary(_)
        ))
    .then(|| xmm_paths(r));
    let split_xmm = r.entries.len() > 1
        && r.entries[0] == (r.pc, 0)
        && !matches!(mode, EntryMode::OtherEntry { .. })
        && xmm.as_ref().is_some_and(|paths| paths.live.contains(&0));
    // Acyclic helpers can take the scalar path without loading any XMM
    // register. Keep the private allocation on loops so LLVM can promote
    // their arithmetic across repeated guest memory operations.
    let direct_xmm = split_xmm && xmm.as_ref().is_some_and(|paths| paths.acyclic);
    let integer_leaf = tc.is_some() && vmask == 0 && leaf::eligible(r);
    let fcwnote = tc.is_some()
        && r.blocks.iter().any(|b| {
            b.ops
                .iter()
                .any(|o| matches!(o, Op::StoreState(S_FCWNOTE, _)))
        });
    let big_switch = tc.is_some()
        && !r.split
        && !matches!(mode, EntryMode::OtherEntry { .. })
        && r.entries.len() >= 128
        && r.entries[0] == (r.pc, 0)
        && r.blocks.iter().any(|b| {
            b.ops
                .iter()
                .filter(|op| matches!(op, Op::BrIf(_, Target::Block(_))))
                .nth(31)
                .is_some()
        });
    // A switch can have hundreds of integer arms but only a few
    // that need x87. If every floating-point block ends in an exit
    // or a call, no ordinary branch can carry local x87 state. Load
    // it at each use and let calls and exits commit it as usual.
    let block_x87 = big_switch
        && matches!(mode, EntryMode::Windows | EntryMode::Exact)
        && vmask == TC_X87
        && !fcwnote
        && r.blocks.iter().all(|b| {
            ops_mask(b.ops.iter()) == 0
                || !b.ops.iter().any(|op| {
                    matches!(op, Op::Br(Target::Block(_)) | Op::BrIf(_, Target::Block(_)))
                })
        });
    // An integer primary can reach floating-point blocks only through
    // calls if its whole branch-connected component is integer-only.
    // Restore the callee's state on those returns and initialize all
    // locals on trampoline resumes. Skip divide loops whose blocks can
    // be cloned after this point.
    let x87_components = (!block_x87
        && vmask == TC_X87
        && !fcwnote
        && !r.split
        && matches!(mode, EntryMode::Windows | EntryMode::Exact)
        && r.entries.len() >= LARGE_X87_ENTRIES
        && r.entries[0] == (r.pc, 0)
        && !r
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::DivError { .. })))
    .then(|| x87win::call_state(r, true))
    .filter(|local| !local[0]);
    if vmask != 0 {
        let _ = writeln!(entry, "  %vs = alloca [{STATE_SIZE} x i8], align 16");
        if vmask & TC_X87 != 0 && vmask & TC_DEPTH_MASK == 0 {
            let _ = writeln!(
                entry,
                "  %vst = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_ST}"
            );
        } else {
            let _ = writeln!(entry, "  %vst = alloca [64 x i8], align 8");
        }
        if vmask & 0xff != 0 {
            if direct_xmm {
                vmask = (vmask & !0xff) | TC_DIRECT_XMM;
            } else {
                let _ = writeln!(entry, "  %vx = alloca [128 x i8], align 16");
            }
            let _ = writeln!(
                entry,
                "  %xmmo = load i64, ptr @tcir_xmm_off, align 8\n  %xmmb = getelementptr inbounds i8, ptr %st, i64 %xmmo"
            );
        }
        if vmask & TC_MM != 0 {
            let _ = writeln!(
                entry,
                "  %mmo = load i64, ptr @tcir_mmx_off, align 8\n  %mms = load i64, ptr @tcir_mmx_stride, align 8"
            );
            for r in (0..8).filter(|r| vmask & 1 << (8 + r) != 0) {
                let _ = writeln!(
                    entry,
                    "  %mmk{r} = mul i64 %mms, {r}\n  %mmq{r} = add i64 %mmo, %mmk{r}\n  %mmb{r} = getelementptr inbounds i8, ptr %st, i64 %mmq{r}"
                );
            }
        }
        if vmask & TC_X87 != 0 {
            let _ = writeln!(
                entry,
                "  %topb = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_TOP}\n  %fccb = getelementptr inbounds ptr, ptr %topb, i32 1"
            );
        }
        if !block_x87 && x87_components.is_none() {
            vec_copy(&mut entry, vmask, true, "vin");
        }
        // None recorded yet (the JIT's host clears its slot's at each exit).
        if fcwnote {
            let _ = writeln!(
                entry,
                "  %fcwn = getelementptr inbounds i8, ptr %vs, i64 {S_FCWNOTE}\n  store i32 0, ptr %fcwn, align 4"
            );
        }
    }
    if let Some(sig) = values {
        if sig.words[0].is_some() {
            entry += "  %parallel_args = load atomic i8, ptr @tcir_parallel monotonic, align 1\n  %serial_args = icmp eq i8 %parallel_args, 0\n";
        }
        let _ = writeln!(entry, "  br label %b{}", sig.entry);
        incoming
            .entry(sig.entry)
            .or_default()
            .push(("entry".into(), eargs));
    } else if let EntryMode::Primary(b) = mode {
        let _ = writeln!(
            entry,
            "  %primary = icmp eq i32 %pc_in, {}\n  br i1 %primary, label %b{b}, label %other, !prof !5\nother:\n  %ret = tail call i64 @t_{:x}_windows({params}, ptr %mem, i32 %pc_in)\n  ret i64 %ret",
            r.pc as i32, r.pc
        );
        incoming.entry(b).or_default().push(("entry".into(), eargs));
    } else if let EntryMode::Chop(plan, _) = mode {
        let b = plan.entry;
        let _ = writeln!(entry, "  br label %b{b}");
        incoming.entry(b).or_default().push(("entry".into(), eargs));
    } else if let EntryMode::Fraction(plan, _) = mode {
        let b = plan.entry;
        let _ = writeln!(
            entry,
            "  %top_p = getelementptr i8, ptr %vs, i64 {S_FTOP}\n  %top = load i32, ptr %top_p, align 4\n  %slot = zext i32 %top to i64\n  %origin = getelementptr double, ptr %vst, i64 %slot\n  br label %b{b}"
        );
        incoming.entry(b).or_default().push(("entry".into(), eargs));
    } else if let EntryMode::Directed(plan, _) = mode {
        let b = plan.entry;
        // Only the guarded primary entry reaches this copy. A failed math
        // check discards its locals and restarts the original function.
        let _ = writeln!(
            entry,
            "  %cw_p = getelementptr i8, ptr %vs, i64 {S_FCW}\n  %cw = load i32, ptr %cw_p, align 4\n  %rc = and i32 %cw, 1024\n  %ceil = icmp eq i32 %rc, 0\n  br label %b{b}\ngeneral:\n  %ret = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 %pc_in)\n  ret i64 %ret",
            r.pc
        );
        incoming.entry(b).or_default().push(("entry".into(), eargs));
    } else if let EntryMode::Fixed(plan, _) = mode {
        // The loop's windows' guard, hoisted: the control word with the runtime's PC force ORed
        // in (as llvm_x87.rs window and x87_pc) must be PC 53/64 with RC nearest.
        let b = plan.entry;
        let pc = r.pc as i32;
        let guard = plan.guard(
            links.aligned_leaf.is_some_and(|leaf| leaf != r.pc),
            native_sse,
        );
        let control = if plan.comparison || plan.transfer_call {
            "  %fixed = and i1 %primary, %valid_top".into()
        } else {
            // The runtime's PC_FORCE is 0 or 0x200 (fpu_pc.rs).
            // It cannot change RC. An inline leaf whose scratch CW
            // already sets bit 9 can therefore drop its cold call.
            let range = if plan.relative() && leaves.iter().any(|l| l.pc == r.pc) {
                ", !range !{i16 0, i16 1, i16 512, i16 513}"
            } else {
                ""
            };
            format!(
                "  %cw_p = getelementptr i8, ptr %vs, i64 {S_FCW}\n  %cw = load i32, ptr %cw_p, align 4\n  %pcf = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2{range}\n  %pcg = zext i16 %pcf to i32\n  %cwf = or i32 %cw, %pcg\n  %pc_rc = and i32 %cwf, 3584\n  %plain = icmp eq i32 %pc_rc, 512\n  %initial = and i1 %primary, %valid_top\n  %fixed = and i1 %initial, %plain"
            )
        };
        let mut directed = String::new();
        if plan.chop.is_some() {
            let dead = if guarded_return { "%dead_return" } else { "-1" };
            let _ = writeln!(
                directed,
                r#"  %chop = icmp eq i32 %pc_rc, 3584
  %eligible = and i1 %initial, %chop
  br i1 %eligible, label %truncating, label %windows
truncating:
  %result = tail call i64 @t_{:x}_chop({params}, ptr %mem, i32 %pc_in, i64 {dead})
  ret i64 %result
windows:"#,
                r.pc
            );
        }
        if plan.fraction && links.loop_primary != Some(r.pc) {
            // Keep arbitrary dispatch and invalid TOP away from %origin.
            // Check the value before the first guest access. This copy
            // commits stores and cannot restart on an arithmetic miss.
            let dead = if guarded_return { "%dead_return" } else { "-1" };
            let _ = writeln!(
                directed,
                r#"  %chop = icmp eq i32 %pc_rc, 3584
  %eligible = and i1 %initial, %chop
  br i1 %eligible, label %bound, label %windows
bound:
  %input = load double, ptr %origin, align 8, !tbaa !2
  %magnitude = call double @llvm.fabs.f64(double %input)
  %small = fcmp olt double %magnitude, 0x4330000000000000
  %fraction_parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %serial = icmp eq i8 %fraction_parallel, 0
  %use = and i1 %small, %serial
  br i1 %use, label %fraction, label %windows, !prof !5
fraction:
  %result = tail call i64 @t_{:x}_fraction({params}, ptr %mem, i32 %pc_in, i64 {dead})
  ret i64 %result
windows:"#,
                r.pc
            );
        }
        if plan.directed {
            // The control-free comparison and transfer entries do not
            // define the %cw and %initial operands consumed below.
            assert!(!plan.comparison && !plan.transfer_call);
            // Test both precision and direction after applying the runtime force.
            // Keep reserved PC=01 and any side entry on the ordinary window path.
            let _ = writeln!(
                directed,
                r#"  %mode = and i32 %cwf, 2816
  %wide = icmp uge i32 %mode, 2560
  %use53 = and i1 %initial, %wide
  br i1 %use53, label %double, label %try24
double:
  %result53 = tail call i64 @t_{0:x}_pc53(ptr %st, ptr %mem, i32 %pc_in)
  ret i64 %result53
try24:
  %directed = icmp eq i32 %mode, 2048
  %valid = and i1 %initial, %directed
  br i1 %valid, label %single, label %windows
single:
  %result = tail call i64 @t_{0:x}_pc24(ptr %st, ptr %mem, i32 %pc_in)
  ret i64 %result
windows:"#,
                r.pc
            );
        }
        // The private entry has not run guest code at the guard. A miss
        // can call the ordinary checked symbol with the original arguments.
        let fallback = if links.loop_primary == Some(r.pc) {
            leaf::loop_fallback(r.pc)
        } else {
            format!(
                "  %ret = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 %pc_in)",
                r.pc
            )
        };
        // Only a primary guard hit can enter the private body. Fixed
        // excludes CW writes, PC_FORCE is set before guest execution,
        // and call_tc checks TOP and CW again after calls that could
        // change them. The unchecked integer epilogues cannot recurse.
        // A truncating copy has a separate entry and still calls the
        // dispatcher on recursion. Only the nearest body can bypass it.
        let split_guard = plan.balanced_self
            && guarded_return
            && fixed_caller
            && !callback_body
            && !guarded_regs
            && !plan.serial_only()
            && (directed.is_empty() || plan.chop.is_some())
            && vmask == (TC_X87 | TC_CHECK_CW)
            && links.aligned_leaf.is_none()
            && links.loop_primary.is_none()
            && !leaves.iter().any(|l| l.pc == r.pc);
        let wrapper = if split_guard {
            checked_entry.insert(entry.clone())
        } else {
            &mut entry
        };
        let _ = writeln!(
            wrapper,
            "  %primary = icmp eq i32 %pc_in, {pc}\n  %top_p = getelementptr i8, ptr %vs, i64 {S_FTOP}\n  %top = load i32, ptr %top_p, align 4\n  {guard}\n{control}\n  br i1 %fixed, label %b{b}, label %other, !prof !5\nother:\n{directed}{fallback}\n  ret i64 %ret"
        );
        if split_guard {
            let _ = writeln!(
                wrapper,
                "b{b}:\n  %nearest = tail call i64 @t_{0:x}_recur(ptr %st, ptr %mem, i64 %dead_return)\n  ret i64 %nearest\n}}\ndefine internal i64 @t_{0:x}_recur(ptr %st, ptr %mem, i64 %dead_return) noinline {{",
                r.pc
            );
            let _ = writeln!(entry, "  br label %b{b}");
        }
        incoming.entry(b).or_default().push(("entry".into(), eargs));
    } else if r.entries.is_empty() {
        let _ = writeln!(entry, "  br label %b0");
        incoming.entry(0).or_default().push(("entry".into(), eargs));
    } else {
        // A large jump table otherwise needs two dispatches on every
        // ordinary call: a sparse search for the initial guest PC, then
        // the actual switch. Leave the full search to trampoline resumes.
        // Mixed scalar and SIMD paths similarly bypass XMM/GPR shuffles.
        let mut entries = r.entries.as_slice();
        let narrow = links.narrow.filter(|n| n.pc == r.pc);
        let dispatch = if split_xmm || big_switch || x87_components.is_some() {
            let _ = writeln!(
                entry,
                "  %primary = icmp eq i32 %pc_in, {}\n  br i1 %primary, label %b0, label %resume, !prof !5\nresume:",
                r.pc as i32
            );
            incoming
                .entry(0)
                .or_default()
                .push(("entry".into(), eargs.clone()));
            if x87_components.is_some() {
                vec_copy(&mut entry, vmask, true, "vin");
            }
            entries = &entries[1..];
            "resume"
        } else {
            "entry"
        };
        // With their places in the whole list.
        let entries: Vec<(usize, u32, B)> = match narrow {
            Some(n) => n.select(r, entries, out),
            None => {
                let first = r.entries.len() - entries.len();
                let all = entries.iter().enumerate();
                all.map(|(i, &(pc, b))| (first + i, pc, b)).collect()
            }
        };
        let cases: Vec<String> = entries
            .iter()
            .map(|&(_, pc, b)| format!("i32 {}, label %b{b}", pc as i32))
            .collect();
        let _ = write!(
            entry,
            "  switch i32 %pc_in, label %noentry [ {} ]",
            cases.join(" ")
        );
        // A sparse switch can put several comparisons before every
        // ordinary call. Prefer the primary PC when the switch also
        // has several resume PCs. Skip inlined copies, which already
        // have a constant PC. The first weight belongs to the default.
        if tc.is_some()
            && !r.split
            && matches!(mode, EntryMode::Windows | EntryMode::Exact)
            && entries.len() >= 4
            && entries[0] == (0, r.pc, 0)
            && !leaves.iter().any(|l| l.pc == r.pc)
        {
            entry.push_str(", !prof !{!\"branch_weights\", i32 1");
            for &(i, ..) in &entries {
                let weight = match links.shared {
                    Some(n) if i == 0 || i >= n => 128,
                    None if i == 0 => 2000,
                    _ => 1,
                };
                let _ = write!(entry, ", i32 {weight}");
            }
            entry.push('}');
        }
        entry.push('\n');
        for &(_, _, b) in &entries {
            incoming
                .entry(b as usize)
                .or_default()
                .push((dispatch.into(), eargs.clone()));
        }
        // An entry none of the blocks is.
        let _ = writeln!(entry, "noentry:");
        if tc.is_some() {
            let _ = writeln!(
                entry,
                "  %ne = zext i32 %pc_in to i64\n  %ner = or i64 %ne, {}\n  ret i64 %ner",
                (EXIT_ENTRY as u64) << 32
            );
        } else {
            let _ = writeln!(
                entry,
                "  %ne_p = getelementptr inbounds i8, ptr %st, i64 {S_KIND}\n  store i32 {EXIT_ENTRY}, ptr %ne_p, align 4, !tbaa !2\n  ret i32 %pc_in"
            );
        }
    }
    let (recurrence, tail) = match mode {
        // Only a whole function's entry is guaranteed to clear flags
        // on each recursive call (runtime::tcir::enter).
        EntryMode::Primary(entry) if !r.split => {
            let plans = (recurrence::plan(r, entry), recurrence::tail(r, entry));
            // Asking the resolver about a function can request a C entry for it.
            if (plans.0.is_some() || plans.1.is_some())
                && tc.and_then(|resolve| resolve(r.pc)) == Some(format!("tcc_{:x}", r.pc))
            {
                plans
            } else {
                (None, None)
            }
        }
        _ => (None, None),
    };
    let self_loop = match mode {
        EntryMode::Primary(i)
            if !r.split
                && tail.is_none()
                && recurrence.is_none()
                && links.by_pc.is_some_and(|m| m.contains_key(&r.pc)) =>
        {
            recurrence::self_loop(r, i, leaves)
                .filter(|_| tc.and_then(|resolve| resolve(r.pc)) == Some(format!("tcc_{:x}", r.pc)))
        }
        _ => None,
    };
    let deferred = self_loop.and_then(|plan| plan.deferred(r));
    let r = deferred.as_ref().unwrap_or(r);
    let floating = if matches!(mode, EntryMode::Windows) {
        recurrence::floating(r)
            .filter(|_| tc.and_then(|f| f(r.pc)) == Some(format!("tcc_{:x}", r.pc)))
    } else {
        None
    };
    let (loops, ordinary) = match mode {
        EntryMode::Fixed(plan, _) => ranges::loops(r, plan, decls, native_sse),
        _ => (Vec::new(), None),
    };
    // Only Fixed has a single guarded entry. General dispatch can enter
    // a loop without traversing the predecessor that proves its bounds.
    assert!(loops.is_empty() || matches!(mode, EntryMode::Fixed(..)));
    let remainder = match mode {
        EntryMode::Fixed(plan, _) if loops.iter().flatten().any(ranges::Loop::counted_dot) => {
            // Every arm would check the entry of a planned loop after it.
            plan.dot_remainder(r)
                .filter(|suffix| loops[suffix.end()].is_none())
        }
        _ => None,
    };
    let expanded = remainder.as_ref().map(|suffix| suffix.expand(r));
    let r = expanded.as_ref().unwrap_or(r);
    let frames = match mode {
        EntryMode::Fixed(plan, _) => ranges::frames(
            r,
            plan.entry,
            &loops,
            decls,
            leaves.iter().any(|l| l.pc == r.pc),
        ),
        _ => Vec::new(),
    };
    let divided = match mode {
        EntryMode::Windows | EntryMode::Exact if tc.is_some() => division::loop_copy(r),
        _ => None,
    };
    let r = divided.as_ref().map_or(r, |(_, copy)| copy);
    let calls: Vec<_> = if let Some(abis) = links.signatures
        && !abis.is_empty()
        && self_loop.is_none()
        && tail.is_none()
        && !leaves.iter().any(|l| l.pc == r.pc)
        && leaf::independent(r, true)
    {
        r.blocks
            .iter()
            .map(|b| {
                let pc = abi::candidate(b)?;
                if leaves.iter().any(|l| l.pc == pc) {
                    return None;
                }
                abis.get(&pc)?.site(b, links.by_pc?.get(&pc)?)
            })
            .collect()
    } else {
        Vec::new()
    };
    let writes = tc.filter(|_| self_loop.is_none()).map(|_| {
        dirty_params(
            r,
            &forwarded,
            callbacks
                || private_callbacks.iter().any(Option::is_some)
                || guarded_sites.contains(&true),
            &calls,
            links.summaries,
        )
    });
    let copy = match mode {
        EntryMode::Primary(_) if vmask == 0 => division::return_copy(r),
        _ => None,
    };
    let repeated_divisor = native_sse.then(|| division::repeated_divisor(r)).flatten();
    let lookup_loop = match mode {
        EntryMode::Primary(entry) if vmask == 0 => ranges::lookup_loop(r, entry),
        _ => None,
    };
    // A primary integer lookup can contain several already-unrolled
    // accesses per pointer. Check the displacements once at the header.
    let byte_latch = match mode {
        EntryMode::Primary(_)
            if vmask == 0
                && !guarded_regs
                && !borrowed_check
                && !r.split
                && r.blocks
                    .iter()
                    .all(|b| !matches!(b.ops.last(), Some(Op::Call(_)))) =>
        {
            byte_index_loop(r)
        }
        _ => None,
    };
    let byte_bases = lookup_loop
        .filter(|_| !guarded_regs && !borrowed_check)
        .and_then(|edge| ranges::ByteBases::find(r, edge));
    let move_loop = match mode {
        EntryMode::Primary(_) if vmask == 0 => conditional_move_loop(r),
        _ => None,
    };
    let exchange = match mode {
        EntryMode::Primary(entry) if vmask == 0 && self_loop.is_none() => {
            reduce::Exchange::find(r, entry)
        }
        _ => None,
    };
    let mut grow_flags = HashMap::new();
    let append = match mode {
        EntryMode::Fixed(..) | EntryMode::Primary(_) => append_guards(r),
        _ => HashMap::new(),
    };
    let mut late = HashMap::new();
    let mut div_merges = std::collections::BTreeSet::new();
    // Cloned integer returns end here. Later copies of loop blocks
    // must still use the fixed stack of their original block.
    let epilogue_end = r.blocks.len();
    let native_branch_sqrt =
        native_sse && matches!(mode, EntryMode::Fixed(..)) && x87win::branch_sqrt(r);
    // The remainder was planned on the region before this copy. The two can't meet: a remainder
    // needs a counted loop, and ranges::loops plans those only where it makes no copy.
    assert!(ordinary.is_none() || remainder.is_none());
    let r = ordinary.as_ref().unwrap_or(r);
    let plain_stack = match mode {
        EntryMode::Fixed(plan, _)
            if ordinary.is_none()
                && loops.iter().all(Option::is_none)
                && frames.iter().all(Option::is_none) =>
        {
            Some(plan)
        }
        _ => None,
    };
    let original_count = r.blocks.len();
    let r = copy.as_ref().map_or(r, |(_, copy)| copy);
    let ebp_frames = match mode {
        EntryMode::Fixed(plan, end) if loops.iter().flatten().any(ranges::Loop::counted_dot) => {
            ranges::ebp_frames(r, plan, end, &loops)
        }
        _ => Vec::new(),
    };
    // Repeated two-limb divides can fault, so they need the actual CPU
    // even when inlined. Avoid round trips through the x87 locals in
    // integer stretches. Fixed and private plans keep their own protocol.
    let x87_live = (vmask == TC_X87
        && !block_x87
        && x87_components.is_none()
        && !fcwnote
        && matches!(
            mode,
            EntryMode::Windows | EntryMode::Exact | EntryMode::OtherEntry { .. }
        )
        && leaves.iter().any(|leaf| division::inline_pair(leaf)))
    .then(|| x87win::call_state(r, false));
    let primary_xmm = xmm
        .as_ref()
        .filter(|_| matches!(mode, EntryMode::Primary(_)));
    let xmm = xmm
        .as_ref()
        .filter(|_| !direct_xmm && divided.is_none() && floating.is_none());
    let mut link_slots = Vec::new();
    let predict =
        tc.is_some() && vmask == 0 && matches!(mode, EntryMode::Windows | EntryMode::Exact);
    for bi in 0..r.blocks.len() {
        let link = predict.then(|| ranges::link(r, bi)).flatten();
        if link.and_then(ranges::Link::store).is_some() {
            link_slots.push(bi);
        }
        let vmask = xmm.as_ref().map_or(vmask, |m| (vmask & !0xff) | m.live[bi]);
        let copied_return = copy
            .as_ref()
            .and_then(|(source, _)| (*source == bi).then_some(original_count as B));
        let ops = &r.blocks[bi].ops;
        // LLVM's cost model treats the opaque SSE instructions as expensive.
        // Pair trips of short, single-block packed loops to amortise the
        // pointer updates and branch. Leave multi-block loops to LLVM.
        let unroll_packed = native_sse
            && matches!(mode, EntryMode::Primary(_))
            && ops.len() <= 192
            && ops
                .iter()
                .any(|op| matches!(op, Op::Packed { wide: true, .. }))
            && !ops
                .iter()
                .any(|op| op.is_helper() || matches!(op, Op::Call(_) | Op::Spin(_)));
        // A periodic handoff looks costly to LLVM, even in an otherwise
        // register-only loop. Pair iterations to expose short recurrences.
        // Each original handoff test still runs at its original position.
        let unroll_spin = tc.is_some() && reduce::register_spin(ops);
        // Extra return blocks have a synthetic predecessor. Commit
        // every register there and let LLVM remove redundant stores.
        let write = writes
            .as_ref()
            .and_then(|w| w.get(bi))
            .copied()
            .unwrap_or(RegisterWrites {
                pending: u32::MAX,
                resumed: 0,
            });
        let mut lx = Lx {
            index_alias: None,
            integer_leaf,
            repeated_divisor,
            divisor_source: divided.as_ref().and_then(|(source, copy)| {
                (bi + 1 == copy.blocks.len()).then_some(division::Checked::Copy(*source))
            }),
            reusable,
            borrowed_check,
            copy_flags: None,
            private_regs: guarded_regs,
            loop_primary,
            can_forward: !forwarded.is_empty(),
            by_pc: links.by_pc,
            summaries: links.summaries,
            values,
            fast_call: calls.get(bi).copied().flatten(),
            dead_returns: links.dead_returns,
            carry_returns: links.carry_returns,
            // A private register frame and a returned value are the caller's to interpret.
            returns_flags: guarded_regs
                || values.is_some()
                || links.returns_flags.is_none_or(|m| m.contains(&r.pc)),
            guarded_return,
            scalar_saves,
            checked_self: checked_entry.is_some(),
            private_return: matches!(mode,
                EntryMode::Fixed(_, n) | EntryMode::Fraction(_, n) | EntryMode::Chop(_, n) if (n..epilogue_end).contains(&bi)),
            repeat: plain_stack.and_then(|plan| repeat::find(r, plan, bi)),
            loop_eax: match mode {
                EntryMode::Fixed(plan, _) => plan.loop_eax(r, bi),
                _ => None,
            },
            extremum: match mode {
                EntryMode::Fixed(plan, _) => plan.extrema.get(bi).copied().flatten(),
                _ => None,
            },
            fixed_tops: match mode {
                EntryMode::Fixed(plan, _) | EntryMode::Chop(plan, _) => &plan.tops,
                _ => &[],
            },
            forward_callbacks: callbacks
                || private_callbacks.get(bi).is_some_and(Option::is_some)
                || guarded_sites.get(bi) == Some(&true),
            cold_flags: Vec::new(),
            private_callbacks: &private_callbacks,
            late_call_flags: &late_call_flags,
            forward_arithmetic: arithmetic,
            callback_body,
            indirect: sites.and_then(|m| m.get(&bi)).map_or(&[], Vec::as_slice),
            profiled: links.profiled,
            leaves,
            unroll_pairs: unroll_packed || unroll_spin,
            exchange,
            link,
            nested_dot: matches!(mode, EntryMode::Fixed(plan, _) if plan.nested_dot == Some(bi)),
            move_loop,
            lookup_loop,
            byte_bases,
            grow: append.get(&bi).copied(),
            grow_flags: &mut grow_flags,
            tail,
            self_loop,
            div_merges: &mut div_merges,
            linear_bases: 0,
            rows: Default::default(),
            loops: &loops,
            frame: frames.get(bi).copied().flatten(),
            ebp_frame: ebp_frames.get(bi).copied().flatten(),
            aligned,
            ordered_leaf,
            stack_scope: loops.get(bi).and_then(Option::as_ref).and_then(|l| l.scope),
            native_sse,
            native_sums: native_sse && x87win::parallel_sums(ops, bi),
            fraction: matches!(mode, EntryMode::Fraction(..)),
            chop: match mode {
                EntryMode::Chop(plan, _) => plan.chop.as_ref(),
                _ => None,
            },
            native_stores: native_sse && x87win::store_chain(ops, bi),
            native_pairs: false,
            native_updates: native_sse
                && matches!(mode, EntryMode::Fixed(..))
                && x87win::scaled_updates(ops, bi),
            native_branch_sqrt,
            native_dot: if native_sse
                && matches!(mode, EntryMode::Fixed(plan, _) if plan.nested_dot.is_none())
            {
                reduce::dot_tail(ops, bi)
            } else {
                None
            },
            native_sqrt: if native_sse {
                x87win::sqrt_prefix(ops, bi)
            } else {
                0
            },
            dirty: write.pending,
            resumed: write.resumed,
            r,
            bi,
            body: String::new(),
            cur: format!("b{bi}"),
            incoming: HashMap::new(),
            late,
            n: 0,
            tc,
            decls: std::mem::take(decls),
            vmask,
            x87_live: x87_components.as_deref().or(x87_live.as_deref()),
            block_x87,
            fcwnote,
            fast: 0..0,
            fast_suffix: None,
            paired_words: Vec::new(),
            preserve_accesses: matches!(mode, EntryMode::OtherEntry { preserve: true })
                || tc.is_some()
                    && (reduce::fill(&r.blocks[bi], bi as B).is_some()
                        || reduce::descending(&r.blocks[bi], bi as B).is_some()),
            spill_slow: false,
            outlined: false,
            slow,
            scratch,
        };
        if x87_components.as_ref().is_some_and(|local| !local[bi]) {
            // What reads `vmask == 0` takes the block for one of an integer function (a
            // divide's masked flags, the flag suffix, llvm_indirect's late flags and callback
            // latch). That is right for an x87 function's block only as x87_components has it.
            debug_assert!(
                matches!(mode, EntryMode::Windows | EntryMode::Exact)
                    && !ops.iter().any(|op| matches!(op, Op::DivError { .. }))
            );
            lx.vmask = 0;
        }
        if block_x87 {
            lx.vmask = ops_mask(ops.iter());
            if lx.vmask != 0 {
                vec_copy(&mut lx.body, lx.vmask, true, &format!("b{bi}_vin"));
            }
        }
        if byte_latch == Some(bi)
            || (matches!(mode, EntryMode::Primary(i) if i == bi)
                && r.blocks.len() == 2
                && lx.vmask == 0
                && lx.tail.is_none()
                && recurrence.is_none()
                // A wrap can resume the multi-entry copy only at native
                // depth. It cannot abandon pending local continuations.
                && self_loop.is_none()
                && ranges::stack_frame(&r.blocks[bi]))
        {
            lx.check_displacements();
        }
        match mode {
            // All scalar-side blocks are public entries. Commit their
            // incoming state and resume before executing the first op.
            _ if primary_xmm.is_some_and(|p| p.live[bi] == 0) => {
                lx.resume_block(&format!("b{bi}"), &format!("xmmside{bi}"))
            }
            EntryMode::Primary(_) if lx.vmask == 0 && lx.pair_divide(copied_return).is_some() => {}
            EntryMode::Primary(_) if recurrence.as_ref().is_some_and(|p| p.first == bi) => {
                let Some(Op::Call(c)) = ops.last() else {
                    unreachable!()
                };
                lx.ops(0..ops.len() - 1, None);
                recurrence.as_ref().unwrap().emit(&mut lx, c);
                lx.ops(ops.len() - 1..ops.len(), None);
            }
            _ if lx.private_return => lx.ops(0..ops.len(), None),
            EntryMode::Fixed(plan, _) | EntryMode::Fraction(plan, _) | EntryMode::Chop(plan, _) => {
                if let Some(suffix) = &remainder {
                    suffix.prepare(&mut lx);
                }
                lx.fixed_block(plan, None, remainder.as_ref())
            }
            EntryMode::Directed(plan, precision) => lx.fixed_block(plan, Some(precision), None),
            EntryMode::Exact
                if lx.vmask == 0 && links.caller.and_then(|c| lx.product_loop(c)).is_some() => {}
            EntryMode::Windows if lx.balanced_loop().is_some() => {}
            EntryMode::Windows | EntryMode::OtherEntry { .. }
                if ops.iter().any(|op| matches!(op, Op::X87(_))) =>
            {
                lx.windowed_block(floating.as_ref().filter(|p| p.first == bi))
            }
            _ if lx.target_table().is_some() => {}
            _ => {
                if tc.is_some() && lx.vmask & 0xff != 0 && lx.body.is_empty() {
                    lx.copy_vector_prefix(ops);
                }
                if lx.vmask == 0
                    && let Some((first, c)) = lx.flag_suffix(ops)
                {
                    lx.ops(0..first, None);
                    let name = lx.val((ops.len() - 1) as V);
                    lx.copy_flags = Some(first as V);
                    lx.call_tc(c, &name);
                } else {
                    lx.ops(0..ops.len(), None);
                }
            }
        }
        if bi + 1 == r.blocks.len()
            && let Some(plan) = self_loop
        {
            plan.finish(
                &mut lx,
                incoming.remove(&r.blocks.len()).unwrap_or_default(),
            );
        }
        slow = lx.slow;
        scratch = lx.scratch;
        *decls = lx.decls;
        late = lx.late;
        for (k, mut v) in lx.incoming {
            if truncate.as_ref().is_some_and(|p| p.sources.contains(&bi)) {
                for (_, args) in &mut v {
                    args[0] = "%trunc_lo".into();
                    args[2] = "%trunc_hi".into();
                }
            }
            incoming.entry(k).or_default().extend(v);
        }
        bodies.push((lx.body, lx.cold_flags));
    }
    let head = match (tc.is_some(), &mode) {
        (true, _) if values.is_some() => values.unwrap().head(true),
        (true, EntryMode::Chop(..)) => format!(
            "define internal i64 @t_{:x}_chop({params}, ptr %mem, i32 %pc_in, i64 %dead_return) noinline {{",
            r.pc
        ),
        (true, EntryMode::Fraction(..)) => format!(
            "define internal i64 @t_{:x}_fraction({params}, ptr %mem, i32 %pc_in, i64 %dead_return) noinline {{",
            r.pc
        ),
        (true, EntryMode::Directed(_, precision)) => format!(
            "define internal i64 @t_{:x}_pc{}(ptr %st, ptr %mem, i32 %pc_in) {{",
            r.pc,
            precision.bits()
        ),
        (true, EntryMode::OtherEntry { .. })
            if links.sites.is_none()
                && links
                    .caller
                    .is_some_and(|c| c.pc != r.pc && vec_mask(c) == TC_X87)
                && leaves.iter().any(|l| l.pc == r.pc)
                && leaf::accumulator(r) =>
        {
            assert_eq!(params, "ptr %st");
            leaf::isolated_windows(r.pc)
        }
        (true, EntryMode::OtherEntry { .. }) => format!(
            "define internal i64 @t_{:x}_windows({params}, ptr %mem, i32 %pc_in) noinline cold {{",
            r.pc
        ),
        (true, _) if links.loop_primary == Some(r.pc) => format!(
            "define internal i64 @tcip_{:x}({params}, ptr %mem, i32 %pc_in, i64 %dead_return) alwaysinline {{",
            r.pc
        ),
        (true, _) if links.shared.is_some() => format!(
            "define hidden i64 @t_{:x}_shared(ptr %st, ptr %mem, i32 %pc_in) {{",
            r.pc
        ),
        (true, _) if guarded_return => {
            let (link, attr) =
                if links.dispatch == Some(r.pc) || leaves.iter().any(|l| l.pc == r.pc) {
                    ("internal ", " alwaysinline")
                } else {
                    ("", "")
                };
            format!(
                "define {link}i64 @t_{0:x}({params}, ptr %mem, i32 %pc_in){attr} {{\n  %r = tail call i64 @t_{0:x}_ret({params}, ptr %mem, i32 %pc_in, i64 -1)\n  ret i64 %r\n}}\ndefine {link}i64 @t_{0:x}_ret({params}, ptr %mem, i32 %pc_in, i64 %dead_return){attr} {{",
                r.pc
            )
        }
        (true, _) if links.dispatch == Some(r.pc) || leaves.iter().any(|l| l.pc == r.pc) => {
            format!(
                "define internal i64 @t_{:x}({params}, ptr %mem, i32 %pc_in) alwaysinline {{",
                r.pc
            )
        }
        (true, _) => format!("define i64 @t_{:x}(ptr %st, ptr %mem, i32 %pc_in) {{", r.pc),
        (false, _) if r.entries.is_empty() => format!(
            "define i32 @r_{:x}(ptr noalias %st, ptr %mem) nounwind {{",
            r.pc
        ),
        (false, _) => format!(
            "define i32 @r_{:x}(ptr noalias %st, ptr %mem, i32 %pc_in) nounwind {{",
            r.pc
        ),
    };
    let _ = writeln!(out, "{head}\nentry:");
    if let Some(wrapper) = checked_entry {
        let _ = writeln!(out, "{wrapper}entry:");
    }
    for bi in link_slots {
        let _ = writeln!(
            out,
            "  %b{bi}_link = alloca i32, align 4\n  store i32 0, ptr %b{bi}_link, align 4"
        );
    }
    if exchange.is_some() {
        *out += "  %exchange_slot = alloca i32, align 4\n  %exchange_valid = alloca i1, align 1\n";
    }
    if scratch != 0 {
        let _ = writeln!(out, "  %x87out = alloca [{scratch} x i32], align 4");
    }
    if let Some(plan) = self_loop {
        plan.init(out);
    }
    let _ = writeln!(out, "{entry}");
    for (bi, (body, cold_flags)) in bodies.iter().enumerate() {
        let _ = writeln!(out, "b{bi}:");
        if let Some(Some(plan)) = loops.get(bi) {
            plan.stream_phi(out, bi);
        }
        let inc = incoming.get(&bi).map_or(&[][..], |v| &v[..]);
        let wide = tc.and_then(|_| reduce::WideSum::find(&r.blocks[bi].ops, bi, inc));
        for k in 0..NP {
            if wide.as_ref().is_some_and(|w| w.replaces(k)) {
                continue;
            }
            if k == P_FLAGS as usize
                && let Some(plan) = late.get(&bi)
            {
                plan.emit(out, bi, inc, cold_flags.is_empty());
                continue;
            }
            if k == P_FLAGS as usize
                && wide.is_none()
                && inc.len() > 1
                && !grow_flags.is_empty()
                && grow_flag_phi(out, bi, inc, &grow_flags).is_some()
            {
                continue;
            }
            if inc.is_empty() {
                // Unreachable block: its parameters are undefined.
                let _ = writeln!(out, "  %b{bi}_p{k} = add i32 0, 0");
                continue;
            }
            let list: Vec<String> = inc
                .iter()
                .map(|(l, a)| format!("[ {}, %{l} ]", a[k]))
                .collect();
            let _ = writeln!(out, "  %b{bi}_p{k} = phi i32 {}", list.join(", "));
        }
        if let Some(wide) = wide {
            wide.emit(out, bi, inc);
        }
        if div_merges.contains(&bi) && !late.contains_key(&bi) {
            let _ = writeln!(out, "  %b{bi}_preserved = add i32 %b{bi}_p{P_FLAGS}, 0");
        }
        if truncate.as_ref().is_some_and(|p| p.entry == bi) {
            *out += "  %trunc_value = load double, ptr %origin, align 8, !tbaa !2
  %trunc_vec = insertelement <2 x double> zeroinitializer, double %trunc_value, i32 0
  %trunc_result = call i64 @llvm.x86.sse2.cvttsd2si64(<2 x double> %trunc_vec)
  %trunc_lo = trunc i64 %trunc_result to i32
  %trunc_shift = lshr i64 %trunc_result, 32
  %trunc_hi = trunc i64 %trunc_shift to i32
";
        }
        let mut start = 0;
        for (i, &at) in cold_flags.iter().enumerate() {
            out.push_str(&body[start..at]);
            start = at;
            if let Some(plan) = late.get(&bi) {
                plan.cold_copy(out, r, i);
            } else {
                let _ = writeln!(
                    out,
                    "  %b{bi}_cold{i}_p{P_FLAGS} = add i32 %b{bi}_p{P_FLAGS}, 0"
                );
            }
        }
        out.push_str(&body[start..]);
    }
    let _ = writeln!(out, "}}\n");
    out.push_str(&slow);
}
