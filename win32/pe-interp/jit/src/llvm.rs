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
//! %vx and %vs hold XMM and MMX. TOP, CC and CW use their CPU fields directly. With tc's stack plan, st(i) is local f[depth - i - 1]. Internal edges keep
//! these values local. CPU boundaries transfer only the mapped values.

use std::collections::HashMap;
use std::fmt::Write;

use crate::ir::*;

#[path = "llvm_indirect.rs"]
mod indirect;
pub use body::{
    BodyFacts, compute_cycle_cuts, intra_frame_ret_blocks_with, prove_closed_callees,
    prove_normal_returns, prove_setjmp, prove_stack_switch, prove_unread_ret_addr,
};
pub use indirect::{Callbacks, Indirect};

#[path = "llvm_abi.rs"]
mod abi;
#[path = "llvm_args.rs"]
mod args;
#[path = "llvm_body.rs"]
mod body;
#[path = "llvm_check.rs"]
pub(crate) mod check;
#[path = "llvm_chunk.rs"]
mod chunk;
pub use chunk::PLAIN_VARIANT;
#[path = "llvm_div.rs"]
mod division;
#[path = "llvm_dos.rs"]
mod dos;
#[path = "llvm_entries.rs"]
mod entries;
#[path = "llvm_frame.rs"]
mod frame;
#[path = "llvm_real.rs"]
mod real;
#[cfg_attr(not(test), allow(unused_imports))]
pub use entries::handed;
pub use scan::bounded_copy_back_edges;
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
#[path = "llvm_scan.rs"]
mod scan;
#[path = "llvm_tso.rs"]
mod tso;
#[path = "llvm_vec.rs"]
mod vec_state;

/// tc's TC_DATAFLOW_STATS report (refused.tsv): (analysis, reason) for what refuses `r`.
pub fn refusals(r: &Region) -> Vec<(&'static str, &'static str)> {
    abi::refusals(r)
}

pub const HEADER: &str = "declare i32 @jit_fallback(ptr, i32)\ndeclare i32 @jit_ext(ptr, i32)\ndeclare i32 @jit_poll(ptr)\ndeclare i32 @jit_call(ptr, ptr, i32, i32)\ndeclare i32 @tcir_dispatch(ptr, i32)\ndeclare void @tcir_spin()\ndeclare i64 @tcir_rdtsc()\ndeclare i32 @tcir_rcpss(i32)\ndeclare i32 @tcir_rsqrtss(i32)\ndeclare double @tcir_f2xm1(double)\ndeclare double @tcir_fscale(double, double)\ndeclare double @tcir_fyl2x(double, double)\ndeclare double @tcir_fyl2xp1(double, double)\ndeclare void @tcir_fpu_image(ptr, i32, i32)\ndeclare double @tcir_x87(i32, i32, double, double)\ndeclare i32 @tcir_divide_error(ptr, i32, i32, i32, i32)\ndeclare i64 @tcir_trap(ptr, i32)\n@tcir_count = external global [5 x i64]\ndeclare i64 @tcir_fist(i32, i32, double)\ndeclare i32 @tcir_xchg(ptr, i32, i32, i32)\ndeclare i32 @llvm.ctpop.i32(i32)\ndeclare i32 @llvm.fptosi.sat.i32.f32(float)\ndeclare double @llvm.roundeven.f64(double)\ndeclare double @llvm.floor.f64(double)\ndeclare double @llvm.ceil.f64(double)\ndeclare double @llvm.trunc.f64(double)\ndeclare double @llvm.fabs.f64(double)\ndeclare i32 @llvm.fptosi.sat.i32.f64(double)\ndeclare i64 @llvm.fptosi.sat.i64.f64(double)\ndeclare double @llvm.sqrt.f64(double)\ndeclare double @llvm.sin.f64(double)\ndeclare double @llvm.powi.f64.i32(double, i32)\ndeclare double @llvm.cos.f64(double)\ndeclare double @tan(double)\ndeclare double @atan2(double, double)\ndeclare i64 @tcir_bcd(i32, i32, i32, i32)\ndeclare i32 @tcir_locked(ptr, i32, i32, i32, i32)\ndeclare i32 @tcir_port_in(i32)\ndeclare float @llvm.sqrt.f32(float)\ndeclare double @tcir_fprem(double, double, i32)\ndeclare i32 @tcir_fprem_cc(double, double, i32)\ndeclare void @tcir_ldmxcsr(ptr, i32)\ndeclare i32 @tcir_stmxcsr(ptr)\ndeclare void @tcir_maskmov(ptr, i32, i32, i32)\ndeclare <8 x i8> @llvm.sadd.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.sadd.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.ssub.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.ssub.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.uadd.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.uadd.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <4 x i16> @llvm.uadd.sat.v4i16(<4 x i16>, <4 x i16>)\ndeclare <8 x i16> @llvm.uadd.sat.v8i16(<8 x i16>, <8 x i16>)\ndeclare <8 x i8> @llvm.usub.sat.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.usub.sat.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.umin.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.umin.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i8> @llvm.umax.v8i8(<8 x i8>, <8 x i8>)\ndeclare <16 x i8> @llvm.umax.v16i8(<16 x i8>, <16 x i8>)\ndeclare <8 x i16> @llvm.smin.v8i16(<8 x i16>, <8 x i16>)\ndeclare <16 x i16> @llvm.smin.v16i16(<16 x i16>, <16 x i16>)\ndeclare <8 x i16> @llvm.smax.v8i16(<8 x i16>, <8 x i16>)\ndeclare <16 x i16> @llvm.smax.v16i16(<16 x i16>, <16 x i16>)\ndeclare <8 x i32> @llvm.abs.v8i32(<8 x i32>, i1)\ndeclare i32 @llvm.vector.reduce.add.v8i32(<8 x i32>)\ndeclare i32 @tcir_cmpxchg(ptr, i32, i32, i32, i32)\ndeclare i64 @tcir_cmpxchg8b(ptr, i32, i64, i64)\ndeclare void @tcir_rep_movs(ptr, i32, i32)\ndeclare void @tcir_rep_stos(ptr, i32)\n";
pub const FOOTER: &str = "!0 = !{!\"jit tbaa\"}\n!1 = !{!\"state\", !0, i64 0}\n!2 = !{!1, !1, i64 0}\n!3 = !{!\"guest\", !0, i64 0}\n!4 = !{!3, !3, i64 0}\n";

/// A whole module: HEADER, the regions, FOOTER.
pub fn module(regions: &[&Region]) -> String {
    let mut s = String::from(HEADER);
    cov_decls(&mut s, regions, None);
    for r in regions {
        emit(&mut s, r);
    }
    s += FOOTER;
    s
}

/// Emit coverage global / tick declarations only when at least one region contains `Op::Cov`.
fn cov_decls(s: &mut String, regions: &[&Region], cov_sym: Option<&str>) {
    let mut has_cov = false;
    let mut has_tick = false;
    for r in regions {
        for op in r.blocks.iter().flat_map(|b| &b.ops) {
            if let Op::Cov { tick, .. } = op {
                has_cov = true;
                if *tick > 0 {
                    has_tick = true;
                }
            }
        }
    }
    if has_cov {
        let sym = cov_sym.unwrap_or("tcir_cov");
        let _ = writeln!(s, "@{sym} = external global [0 x i8]");
        if has_tick {
            *s += "declare void @tcir_cov_tick(i64)\n";
        }
    }
}

/// FYL2X and FYL2XP1 have a separate Pop in the IR.
fn numeric_helper(f: X87Rt) -> (&'static str, u32) {
    match f {
        X87Rt::F2xm1 => ("tcir_f2xm1", 0),
        X87Rt::Scale => ("tcir_fscale", 0),
        X87Rt::Yl2x => ("tcir_fyl2x", 1),
        X87Rt::Yl2xp1 => ("tcir_fyl2xp1", 1),
    }
}

fn trig_function(op: FUn) -> &'static str {
    match op {
        FUn::Sin => "llvm.sin.f64",
        FUn::Cos => "llvm.cos.f64",
        FUn::Tan => "tan",
        _ => unreachable!(),
    }
}

fn inputs(op: &Op, mut use_v: impl FnMut(V)) {
    let exit = |x: &Exit, f: &mut dyn FnMut(V)| {
        f(x.pc);
        x.state.iter().copied().for_each(f);
    };
    match op {
        Op::Param(_)
        | Op::Const(_)
        | Op::LoadState(_)
        | Op::LoadSlot(_)
        | Op::Spin(_)
        | Op::Barrier
        | Op::Fence
        | Op::Count(_)
        | Op::Cov { .. }
        | Op::DosDue
        | Op::Rdtsc
        | Op::Stmxcsr => {}
        Op::StoreState(_, v)
        | Op::StoreSlot(_, v)
        | Op::Eqz(v)
        | Op::Popcnt(v)
        | Op::F32ToI32(v)
        | Op::F32ToI32Near(v)
        | Op::I32ToF32(v)
        | Op::F32Sqrt(v)
        | Op::RtF32(_, v)
        | Op::FpuImage(_, v)
        | Op::Ldmxcsr(v)
        | Op::PortIn(v)
        | Op::SegBase(v)
        | Op::RdtscHi(v)
        | Op::BcdHi(v)
        | Op::CmpXchg8Hi(v)
        | Op::Load128(v)
        | Op::Load64(v)
        | Op::PackedLane { of: v, .. }
        | Op::InRanges(v, _)
        | Op::Load { addr: v, .. } => use_v(*v),
        Op::Bin(_, a, b)
        | Op::Swap {
            addr: a, val: b, ..
        }
        | Op::Locked {
            addr: a, val: b, ..
        }
        | Op::Store {
            addr: a, val: b, ..
        }
        | Op::Bcd {
            eax: a, flags: b, ..
        } => {
            use_v(*a);
            use_v(*b);
        }
        Op::Select(a, b, c)
        | Op::MaskMov {
            addr: a,
            val: b,
            mask: c,
        }
        | Op::CmpXchg {
            addr: a,
            expect: b,
            new: c,
            ..
        }
        | Op::Div {
            hi: a, lo: b, d: c, ..
        } => {
            use_v(*a);
            use_v(*b);
            use_v(*c);
        }
        Op::CmpXchg8 {
            addr, expect, new, ..
        } => {
            use_v(*addr);
            expect.iter().chain(new).copied().for_each(use_v);
        }
        Op::FCmp64(_, vs) => vs.iter().copied().for_each(use_v),
        Op::Store64(addr, lanes) => {
            use_v(*addr);
            lanes.iter().copied().for_each(use_v);
        }
        Op::Store128(addr, lanes) => {
            use_v(*addr);
            lanes.iter().copied().for_each(use_v);
        }
        Op::Packed { a, b, .. } => a.iter().chain(b).copied().for_each(use_v),
        Op::X87(x) => match *x {
            X87::PushF32(v)
            | X87::PushI32(v)
            | X87::Cmov(v, _)
            | X87::LoadF64(v)
            | X87::StoreF64(v) => use_v(v),
            X87::PushF64(a, b) | X87::PushI64(a, b) => {
                use_v(a);
                use_v(b);
            }
            X87::PushF80(a, b, c) => {
                use_v(a);
                use_v(b);
                use_v(c);
            }
            X87::Arith(_, _, src) | X87::Com(src) => match src {
                FSrc::St(_) => {}
                FSrc::F64(a, b) => {
                    use_v(a);
                    use_v(b);
                }
                FSrc::F32(v) | FSrc::I32(v) | FSrc::Mem64(v) => use_v(v),
            },
            _ => {}
        },
        Op::Sd(
            Sd::Arith(_, _, s)
            | Sd::ArithHi(_, _, s)
            | Sd::Cmp(_, s)
            | Sd::ToI32(s, _)
            | Sd::ToF32(s),
        ) => match *s {
            SdSrc::Xmm(_) => {}
            SdSrc::Mem(a, b) => {
                use_v(a);
                use_v(b);
            }
            SdSrc::I32(v) | SdSrc::F32(v) => use_v(v),
        },
        Op::DivError { state, bad, y, .. } => {
            use_v(*bad);
            use_v(*y);
            state.iter().copied().for_each(use_v);
        }
        Op::Dos { a, b, state, .. } => {
            use_v(*a);
            use_v(*b);
            state.iter().flat_map(|s| s.iter()).copied().for_each(use_v);
        }
        Op::RepStr { state, .. } | Op::Fallback { state, .. } | Op::Ext { state, .. } => {
            if let Op::Ext { target, .. } = op {
                use_v(*target);
            }
            state.iter().copied().for_each(use_v);
        }
        Op::BrIf(_, t) | Op::Br(t) => {
            if let Op::BrIf(c, _) = op {
                use_v(*c);
            }
            match t {
                Target::Block(e) => {
                    e.args.iter().copied().for_each(&mut use_v);
                    if let Some(x) = &e.poll {
                        exit(x, &mut use_v);
                    }
                }
                Target::Out(x) => exit(x, &mut use_v),
            }
        }
        Op::Call(c) => exit(&c.exit, &mut use_v),
    }
}

/// How a guest address `r + c`, c a small constant, reaches the host
/// (ranges::guest_ptr). The guest computes it modulo 2^32.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Addresses {
    /// `%mem + zext(r + c mod 2^32)`: exact for every r and c.
    #[default]
    Wrapping,
    /// `%mem + zext(r) + c`. The same address unless `r + c` leaves the
    /// 32-bit range, where this one reaches the runtime's reserve before
    /// or after the guest's 4 GiB.
    Flat,
    /// Flat, after comparing it with Wrapping: a difference traps.
    Checked,
    /// `guest-fold` (`TC_FOLD_LOW=1`, runtime `FOLD_MASK = 0x1fff_ffff`):
    /// every guest effective address is masked modulo 512 MiB (`& 0x1fff_ffff`)
    /// before indexing `%mem`. Constant bases and proven fold-safe loop/bounded
    /// ranges fold at compile time or at a preheader guard without crossing a
    /// 512 MiB boundary.
    Folded,
}

impl Addresses {
    /// True for `Flat` and `Checked`, where a small constant displacement `c`
    /// may be added outside the 32-bit guest sum without folding.
    pub fn is_flat(self) -> bool {
        matches!(self, Self::Flat | Self::Checked)
    }

    /// True for `Folded` (`guest-fold`, 512 MiB mask `0x1fff_ffff`).
    pub fn is_folded(self) -> bool {
        matches!(self, Self::Folded)
    }
}

/// Deduplicated module-level declarations preserving insertion order.
#[derive(Default)]
pub(super) struct Decls {
    pub(super) lines: Vec<String>,
    seen: std::collections::HashSet<String>,
}

impl Decls {
    pub(super) fn push(&mut self, d: String) {
        if self.seen.insert(d.clone()) {
            self.lines.push(d);
        }
    }

    pub(super) fn retain(&mut self, mut f: impl FnMut(&str) -> bool) {
        self.lines.retain(|d| {
            let keep = f(d);
            if !keep {
                self.seen.remove(d);
            }
            keep
        });
    }
}

/// One emitted LLVM IR module together with the constant guest PCs it hands out to dispatch or
/// its caller (checked against `Kept` in tc without re-scanning the module text).
pub struct Emitted {
    pub ll: String,
    pub handed: std::collections::BTreeSet<u32>,
}

#[derive(Clone, Copy, Default)]
struct Links<'a> {
    depths: Option<&'a HashMap<u32, HashMap<u32, usize>>>,
    /// The function whose entry switch lists its kept entries only.
    narrow: Option<&'a entries::Narrow<'a>>,
    caller: Option<&'a Region>,
    sites: Option<&'a indirect::Sites<'a>>,
    profiled: Option<&'a HashMap<u32, String>>,
    /// In the body form: the targets predicted at each call through a pointer
    /// (`Indirect::predictions`), by call instruction.
    predicted: Option<&'a HashMap<u32, Vec<u32>>>,
    /// Statically resolved IAT call sites (`Indirect::iat_calls`): call PC -> (expected_pc, idx).
    iat_calls: Option<&'a HashMap<u32, (u32, u32)>>,
    /// Shared between the caller and promoted bodies so signatures agree.
    reusable: &'a [u32],
    signatures: Option<&'a HashMap<u32, abi::Signature>>,
    summaries: Option<&'a HashMap<u32, abi::Summary>>,
    dead_returns: Option<&'a std::collections::BTreeSet<u32>>,
    carry_returns: &'a [u32],
    /// `Indirect::returns_flags`.
    returns_flags: Option<&'a std::collections::BTreeSet<u32>>,
    /// `Indirect::pointer_flag_calls`.
    pointer_flag_calls: Option<&'a std::collections::BTreeSet<u32>>,
    /// `Indirect::pointer_flag_resumes`.
    pointer_flag_resumes: Option<&'a std::collections::BTreeMap<u32, u32>>,
    /// `Indirect::pointer_returns_flags`.
    pointer_returns_flags: Option<&'a std::collections::BTreeSet<u32>>,
    /// Only a linked tc translation can call another LLVM definition.
    by_pc: Option<&'a HashMap<u32, &'a Region>>,
    /// Registers travel in host registers between the functions (llvm_body.rs), as calls are
    /// made on this target; None: in the state.
    row: Option<&'static crate::calls::Row>,
    /// The functions that read the flags they are entered with; None: every one may.
    reads_flags: Option<&'a std::collections::BTreeSet<u32>>,
    /// `Indirect::words`.
    words: Option<&'a std::collections::BTreeMap<u32, crate::facts::words::Words>>,
    /// `Indirect::frames`; in the body form only.
    frames: Option<&'a std::collections::BTreeMap<u32, crate::facts::frame::Frame>>,
    /// The module's function has an instruction that writes the direction flag.
    writes_direction: bool,
    /// The body for the middle takes the function's start too.
    mid_start: bool,
    /// On a target without external `tm_X` (wasm32), the primary body checks `%pc_in == r.pc`
    /// and tail-calls an internal `@tm_X` for middle entries.
    wasm_mid_dispatch: bool,
    /// Emit `tm_X` with `internal` linkage (paired with `wasm_mid_dispatch`).
    internal_mid: bool,
    facts: Option<&'a BodyFacts>,
    /// Cached known stack-pop amounts for direct callees (H322), shared by both portable and
    /// register-form lowering.
    ret_pops: Option<&'a std::collections::BTreeMap<u32, i32>>,
    addresses: Addresses,
    /// Provably immutable PE read-only section ranges (`Indirect::ro_ranges`).
    ro_ranges: &'a [std::ops::Range<u32>],
    /// The text is for wasm alone (`Indirect::wasm`).
    wasm: bool,
    /// Emit software TSO memory ordering on escaped guest accesses (`Indirect::tso`).
    tso: bool,
    /// Per-function TSO lowering mode selected for the current emitted body.
    tso_mode: tso::TsoMode,
    /// Optional internal clone suffix (`"st"` or `"tso"`) for split call-free TSO bodies.
    tso_suffix: Option<&'static str>,
    /// Flat-DOS Mode X (`tc --vga-planar`, issue #2852): guard guest memory accesses against
    /// `0xA0000..0xB0000` when `@tcir_vga_planar_active != 0`.
    vga_planar: bool,
    /// A chunk of a split function enters its siblings by tail calls (llvm_chunk.rs): only in
    /// the text for a target that has them.
    chunk_tail: bool,
    /// Module coverage byte array symbol name (`tcir_cov_<hash>`) when `TC_COVERAGE` is active.
    cov_sym: Option<&'a str>,
}

impl Links<'_> {
    pub(super) fn ret_pop(&self, t: u32) -> Option<i32> {
        self.facts
            .and_then(|f| f.ret_pop.get(&t).copied())
            .or_else(|| self.ret_pops.and_then(|m| m.get(&t).copied()))
    }
}

/// A word of the runtime that compiled code reads and another thread may write. Nothing else is
/// synchronized by any of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Shared {
    /// `tcir_max_depth`: the bound on nested calls, 0 while an interrupt is requested. Read
    /// before a call, which keeps the read in a loop. Where the callee was inlined, and neither
    /// it nor the loop stores or calls, the read may happen once for the loop: the interrupt
    /// then waits for the loop's end. It has one: a loop that waits for memory to change has a
    /// call of its own (Op::Spin, Op::Barrier).
    MaxDepth,
    /// `tcir_safepoint_requests`: threads asked to stop at their next loop head (Op::Barrier).
    /// The one word a loop must read again each time round: a loop only another thread ends
    /// would never see the request. The barrier's call of `tcir_safepoint` is in the loop and
    /// may write anything, so no compiler can move the read out. A built module is checked for
    /// it (web/wasm_requests.py).
    Requests,
    /// `tcir_parallel`: guest threads run in parallel. Set before guest code starts and fixed
    /// from then on (runtime interrupt.rs ATOMIC_LOCKED), and no loop waits for it to change: a
    /// read before the loop is as good as one in it.
    Parallel,
    /// `tcir_vga_planar_active`: Mode X planar video memory is active (runtime vga_planar.rs
    /// `ACTIVE`). Checked only on the cold path when a flat-DOS `--vga-planar` access falls
    /// inside `0xA0000..0xB0000`.
    VgaPlanarActive,
}

/// The load of a shared word: its instruction, up to the metadata.
///
/// Relaxed atomic in general. For wasm a plain load, which reads an aligned word whole there
/// too: wasm has no relaxed atomic, and Safari compiles its (sequentially consistent) atomic
/// load as an atomic add of 0, some 20 times the price. Volatile, so that LLVM keeps the load
/// where it is written. That binds LLVM only: Safari's optimising compiler moves a plain load
/// out of a loop that neither stores nor calls, so each word says above why that does no harm
/// or can't happen.
pub(crate) fn shared_load(word: Shared, wasm: bool) -> &'static str {
    match (word, wasm) {
        (Shared::MaxDepth, false) => {
            "load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4"
        }
        (Shared::MaxDepth, true) => "load volatile i32, ptr @tcir_max_depth, align 4",
        (Shared::Requests, false) => {
            "load atomic i32, ptr @tcir_safepoint_requests monotonic, align 4"
        }
        (Shared::Requests, true) => "load volatile i32, ptr @tcir_safepoint_requests, align 4",
        (Shared::Parallel, false) => "load atomic i8, ptr @tcir_parallel monotonic, align 1",
        (Shared::Parallel, true) => "load volatile i8, ptr @tcir_parallel, align 1",
        (Shared::VgaPlanarActive, false) => {
            "load atomic i8, ptr @tcir_vga_planar_active monotonic, align 1"
        }
        (Shared::VgaPlanarActive, true) => "load volatile i8, ptr @tcir_vga_planar_active, align 1",
    }
}

struct Lx<'a> {
    /// The text is for wasm alone (`Indirect::wasm`).
    wasm: bool,
    /// Flat-DOS Mode X (`--vga-planar`, issue #2852): guard guest memory accesses overlapping
    /// `0xA0000..0xB0000`. Always false for Win32 and non-planar DOS modules.
    vga_planar: bool,
    /// Module coverage array symbol name (`tcir_cov_<hash>` or default `tcir_cov`).
    cov_sym: &'a str,
    depths: Option<&'a HashMap<u32, usize>>,
    depth: Option<usize>,
    bad_depth: bool,
    f32_plan: Option<&'a X87F32Plan>,
    local_fcc: bool,
    live_lo16: &'a [u8],
    /// Block-local FP compare operands `(llvm_type, lhs, rhs)` keyed by op index,
    /// for fusing status-word branches/selects directly to `fcmp`.
    fp_cmps: HashMap<usize, (&'static str, String, String)>,
    ops_start: usize,
    modes: &'a HashMap<(usize, usize), Option<u32>>,
    rc: Option<u32>,
    r: &'a Region,
    bi: usize,
    body: String,
    /// The label code is being emitted under.
    cur: String,
    /// target block -> (predecessor label, argument operands)
    incoming: HashMap<usize, Vec<(String, Vec<String>)>>,
    /// Parallel zero-extended i64 operands for GPRs with `phi i64` representatives.
    incoming_z: HashMap<usize, Vec<(String, [Option<String>; 8])>>,
    /// Per-block bitmask of GPR params (0..8) that get a `phi i64` representative.
    zext_phis: &'a [u8],
    /// Block-local SSA ops that emit `{me}z = zext i32 {me} to i64` at definition.
    zext_defs: &'a std::collections::HashSet<V>,
    /// Per-block interning cache for normalized address computations.
    addr_cache: ranges::AddrCache,
    /// False while emitting inside a conditional sub-branch that does not dominate later ops.
    cache_write: bool,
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
    can_forward: bool,
    forward_callbacks: bool,
    /// The form of a guest address with a small constant, and the block's
    /// addresses that keep the wrapping one.
    addresses: Addresses,
    ro_ranges: &'a [std::ops::Range<u32>],
    apart: ranges::Apart,
    /// What the block's accesses are to the function's frame.
    frame: frame::Tags,
    native_sse: bool,
    /// Short integer leaves often spend more code on flags than on the result.
    integer_leaf: bool,
    /// A checked CDQ/IDIV operand shared by a loop body.
    divisor_source: Option<usize>,
    repeated_divisor: Option<u32>,
    /// A stream index advanced by a prefix or reconstructed on a cold exit.
    index_alias: Option<(u32, &'static str)>,
    /// Internal copies of proven direct leaves.
    leaves: &'a [&'a Region],
    /// Possible targets for a checked indirect call at this block's end.
    indirect: &'a [&'a Region],
    profiled: Option<&'a HashMap<u32, String>>,
    /// `Links::predicted`.
    predicted: Option<&'a HashMap<u32, Vec<u32>>>,
    iat_calls: Option<&'a HashMap<u32, (u32, u32)>>,
    /// Nested calls from promoted callbacks use their ordinary shims.
    callback_body: bool,
    values: Option<abi::Signature>,
    fast_call: Option<abi::Site>,
    summaries: Option<&'a HashMap<u32, abi::Summary>>,
    by_pc: Option<&'a HashMap<u32, &'a Region>>,
    /// This body may leave for a sibling chunk by a tail call (llvm_chunk.rs).
    chunk_tail: bool,
    dead_returns: Option<&'a std::collections::BTreeSet<u32>>,
    carry_returns: &'a [u32],
    /// Something may read the flags this function returns with.
    returns_flags: bool,
    /// This function may return flags through a pointer/table call and must stamp
    /// `Context::ret_flags_esp` with its post-`ret` ESP at `ret`.
    pointer_returns_flags: bool,
    /// Indirect (table) call PCs whose returned flags are read by this caller.
    pointer_flag_calls: Option<&'a std::collections::BTreeSet<u32>>,
    /// As in `Links`.
    row: Option<&'static crate::calls::Row>,
    reads_flags: Option<&'a std::collections::BTreeSet<u32>>,
    writes_direction: bool,
    flag_returns: Option<&'a std::collections::BTreeSet<u32>>,
    /// This is the body for the middle: %esp isn't what it was at the function's start.
    mid: bool,
    /// Primary `!mid_apart` body dispatching middle entries to its paired `internal @tm_X`.
    wasm_mid_dispatch: bool,
    /// Separate internal middle body paired with a promoted `!mid_apart` primary body.
    internal_mid: bool,
    /// This block has an `EXIT_RET` whose `ESP` may be `<= entry_esp` (intra-frame `push; ret`).
    intra_ret: bool,
    /// Shared cold materialization blocks for promoted local frame slots.
    leave_spills: &'a mut body::SpillGroups,
    facts: Option<&'a BodyFacts>,
    ret_pops: Option<&'a std::collections::BTreeMap<u32, i32>>,
    fallback_facts: &'a body::FallbackFacts,
    narrow: Option<&'a entries::Narrow<'a>>,
    guarded_return: bool,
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
    move_loop: Option<MoveLoop>,
    lookup_loop: Option<(B, B)>,
    byte_bases: Option<ranges::ByteBases>,
    loop_bases: &'a ranges::LoopBases,
    fold: ranges::FoldPlan,
    grow: Option<B>,
    grow_flags: &'a mut HashMap<String, (String, String)>,
    /// Only set on a primary path with exactly one proven self call.
    tail: Option<recurrence::Tail>,
    self_loop: Option<recurrence::SelfLoop>,
    /// Earlier divide blocks whose normal flag input can omit arithmetic bits.
    div_merges: &'a mut std::collections::BTreeSet<usize>,
    /// Blocks with an attention poll at entry (excluded from `late` flags and `div_merges`).
    polled: &'a std::collections::BTreeSet<usize>,
    /// Base registers checked for non-wrapping guest displacements.
    linear_bases: u32,
    /// tc: the C entry of the function owning a direct call's target, if any.
    tc: Option<&'a dyn Fn(u32) -> Option<String>>,
    /// tc: the C entries called (declared once per module).
    decls: Decls,
    /// Per-function staged verification record (dropped on `bad_depth` retry).
    fn_rec: &'a mut check::FnRecord,
    /// tc: the vector and x87 state the function uses (`vec_mask`).
    vmask: u32,
    /// Where xmm and mm registers are copied from and to the runtime CPU.
    vec: Option<&'a vec_state::Flow>,
    /// The operation being emitted.
    at: usize,
    /// SSA definitions in the fast copy get a suffix. Live-outs regain their usual
    /// names at the join with the outlined copy.
    fast: std::ops::Range<usize>,
    fast_suffix: Option<&'static str>,
    /// Keep the original guest accesses on a loop with no scheduler check.
    preserve_accesses: bool,
    /// Software TSO lowering mode for this body (`llvm_tso.rs`).
    tso_mode: tso::TsoMode,
    /// Internal clone suffix (`"st"` or `"tso"`) for split call-free bodies, so self-calls stay
    /// inside the same variant.
    tso_suffix: Option<&'static str>,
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
        inputs(op, |v| observed |= v as usize == index);
        if observed {
            return None;
        }
    }
    selected
}

impl Lx<'_> {
    pub(super) fn ret_pop(&self, t: u32) -> Option<i32> {
        self.facts
            .and_then(|f| f.ret_pop.get(&t).copied())
            .or_else(|| self.ret_pops.and_then(|m| m.get(&t).copied()))
    }

    /// `shared_load` for this module's target.
    pub(super) fn shared_load(&self, word: Shared) -> &'static str {
        shared_load(word, self.wasm)
    }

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
    fn store_on(&mut self, op_idx: usize, addr: V, me: &str, t: &str, size: u8) {
        let (yes, go) = (self.fresh("cxs"), self.fresh("cxg"));
        let _ = writeln!(self.body, "  br i1 {me}c, label %{yes}, label %{go}");
        self.label(yes);
        self.emit_guest_store(
            op_idx,
            addr,
            &format!("{me}p"),
            t,
            &format!("{me}n"),
            size,
            "",
            "",
        );
        let _ = writeln!(self.body, "  br label %{go}");
        self.label(go);
    }
    /// The pointer and offset a state word is at: `%st`, or in tc functions the locals.
    fn sbase(&self, off: u32) -> (&'static str, u32) {
        if self.private_regs && off <= S_FLAGS {
            return ("%leaf_regs", off);
        }
        match self.tc {
            Some(_) => tc_base(off),
            None => ("%st", off),
        }
    }
    fn store_state(&mut self, off: u32, val: &str) {
        self.n += 1;
        let p = format!("%b{}_s{}", self.bi, self.n);
        if self.local_fcc && off == S_FCC {
            let _ = writeln!(
                self.body,
                "  {p}w = trunc i32 {val} to i16\n  store i16 {p}w, ptr %fcc, align 2"
            );
            return;
        }
        let short = self.tc.is_some() && matches!(off, S_FCW | S_FCC);
        let (base, off) = self.sbase(off);
        if short {
            let _ = writeln!(
                self.body,
                "  {p} = getelementptr i8, ptr {base}, i64 {off}\n  {p}w = trunc i32 {val} to i16\n  store i16 {p}w, ptr {p}, align 2, !tbaa !2"
            );
            return;
        }
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr {base}, i64 {off}\n  store i32 {val}, ptr {p}, align 4, !tbaa !2"
        );
    }
    /// A pointer to st(k) in the state struct (`{p}`): st[top + k], st[7] past the end.
    fn st_ptr(&mut self, k: u32, p: &str) {
        if let Some(d) = self.depth {
            self.bad_depth |= k as usize >= d;
            let i = d.saturating_sub(1 + k as usize);
            let _ = writeln!(self.body, "  {p} = getelementptr double, ptr %f{i}, i32 0");
            return;
        }
        let top = self.load_state(S_FTOP);
        let (base, bias) = self.sbase(S_ST);
        let _ = writeln!(
            self.body,
            "  {p}a = add i32 {top}, {k}\n  {p}o = icmp uge i32 {p}a, 8\n  {p}i = select i1 {p}o, i32 7, i32 {p}a\n  {p}x = zext i32 {p}i to i64\n  {p}y = shl i64 {p}x, 3\n  {p}z = add i64 {p}y, {bias}\n  {p} = getelementptr inbounds i8, ptr {base}, i64 {p}z"
        );
    }

    /// Push the double `w` (ir::X87): nothing at top 0.
    fn x87_push(&mut self, w: &str, me: &str) {
        if let Some(d) = self.depth {
            self.bad_depth |= d >= 8;
            let _ = writeln!(self.body, "  store double {w}, ptr %f{d}, align 8");
            self.depth = Some(d + 1);
            return;
        }
        let top = self.load_state(S_FTOP);
        let (base, bias) = self.sbase(S_ST);
        let _ = writeln!(
            self.body,
            "  {me}n0 = icmp eq i32 {top}, 0\n  {me}d = sub i32 {top}, 1\n  {me}t = select i1 {me}n0, i32 0, i32 {me}d\n  {me}x = zext i32 {me}t to i64\n  {me}y = shl i64 {me}x, 3\n  {me}z = add i64 {me}y, {bias}\n  {me}p = getelementptr inbounds i8, ptr {base}, i64 {me}z\n  {me}old = load double, ptr {me}p, align 8\n  {me}w = select i1 {me}n0, double {me}old, double {w}\n  store double {me}w, ptr {me}p, align 8"
        );
        let t = format!("{me}t");
        self.store_state(S_FTOP, &t);
    }

    fn round_op(&self) -> &'static str {
        match self.rc.unwrap_or(0) {
            0 => "roundeven",
            1024 => "floor",
            2048 => "ceil",
            _ => "trunc",
        }
    }

    fn helper(&mut self, dst: &str, op: i32, a: &str, b: &str) {
        let cw = self
            .rc
            .map_or_else(|| self.load_state(S_FCW), |rc| rc.to_string());
        let _ = writeln!(
            self.body,
            "  {dst} = call double @tcir_x87(i32 {op}, i32 {cw}, double {a}, double {b})"
        );
    }

    // Branch only for an inherited or otherwise unknown RC. LLVM can
    // forward the test through successive conversions of the same word.
    fn conversion(
        &mut self,
        dst: &str,
        width: u32,
        input: &str,
        emit: impl FnOnce(&mut Self, &str),
    ) {
        if self.rc.is_some() {
            return emit(self, dst);
        }
        let cw = self.load_state(S_FCW);
        let tag = self.fresh("rc");
        let (fast, cold, end) = (
            format!("{tag}nearest"),
            format!("{tag}directed"),
            format!("{tag}end"),
        );
        let _ = writeln!(
            self.body,
            "  %{tag}bits = and i32 {cw}, 3072
  %{tag}ok = icmp eq i32 %{tag}bits, 0
  br i1 %{tag}ok, label %{fast}, label %{cold}, !prof !{{!\"branch_weights\", i32 2000, i32 1}}"
        );
        self.label(fast.clone());
        emit(self, &format!("{dst}fast"));
        let _ = writeln!(self.body, "  br label %{end}");
        self.label(cold.clone());
        let ty = if width == 0 {
            let _ = writeln!(
                self.body,
                "  {dst}slow = call double @tcir_x87(i32 6, i32 {cw}, double {input}, double 0.0)"
            );
            "double"
        } else {
            let _ = writeln!(
                self.body,
                "  {dst}raw = call i64 @tcir_fist(i32 {width}, i32 {cw}, double {input})"
            );
            if width == 64 {
                "i64"
            } else {
                let _ = writeln!(self.body, "  {dst}slow = trunc i64 {dst}raw to i32");
                "i32"
            }
        };
        let slow = if width == 64 { "raw" } else { "slow" };
        let _ = writeln!(self.body, "  br label %{end}");
        self.label(end);
        let _ = writeln!(
            self.body,
            "  {dst} = phi {ty} [ {dst}fast, %{fast} ], [ {dst}{slow}, %{cold} ]"
        );
    }

    fn x87_int(&mut self, x: X87, me: &str) {
        let wide = matches!(x, X87::St0I64Lo | X87::St0I64Hi);
        let width = if wide {
            64
        } else if x == X87::St0I16 {
            16
        } else {
            32
        };
        let (ty, suffix) = if wide { ("i64", "64") } else { ("i32", "") };
        let dst = if width == 32 {
            me.to_owned()
        } else {
            format!("{me}k")
        };
        self.st_ptr(0, &format!("{me}p"));
        let _ = writeln!(self.body, "  {me}d = load double, ptr {me}p, align 8");
        let emit = |lx: &mut Self, dst: &str| {
            if lx.native_sse {
                let t = if lx.rc.unwrap_or(0) == 0 { "" } else { "t" };
                let src = if matches!(lx.rc, Some(1024 | 2048)) {
                    let op = lx.round_op();
                    let _ = writeln!(
                        lx.body,
                        "  {me}r = call double @llvm.{op}.f64(double {me}d)"
                    );
                    "r"
                } else {
                    "d"
                };
                let _ = writeln!(
                    lx.body,
                    "  {me}vec = insertelement <2 x double> zeroinitializer, double {me}{src}, i32 0\n  {dst} = call {ty} @llvm.x86.sse2.cvt{t}sd2si{suffix}(<2 x double> {me}vec)"
                );
            } else {
                // Wasm's saturating conversion differs from the integer indefinite on overflow.
                let op = lx.round_op();
                let min = if wide { i64::MIN } else { i32::MIN as i64 };
                let (lo, hi) = ((min as f64).to_bits(), (-(min as f64)).to_bits());
                let _ = writeln!(
                    lx.body,
                    "  {me}r = call double @llvm.{op}.f64(double {me}d)
  {me}ge = fcmp oge double {me}r, 0x{lo:016X}
  {me}lt = fcmp olt double {me}r, 0x{hi:016X}
  {me}ok = and i1 {me}ge, {me}lt
  {me}v = call {ty} @llvm.fptosi.sat.{ty}.f64(double {me}r)
  {dst} = select i1 {me}ok, {ty} {me}v, {ty} {min}"
                );
            }
        };
        self.conversion(&dst, width, &format!("{me}d"), emit);
        if wide {
            let sh = if x == X87::St0I64Hi { 32 } else { 0 };
            let _ = writeln!(
                self.body,
                "  {me}h = lshr i64 {dst}, {sh}\n  {me} = trunc i64 {me}h to i32"
            );
        } else if width == 16 {
            let _ = writeln!(
                self.body,
                "  {me}bias = add i32 {dst}, 32768\n  {me}in = icmp ult i32 {me}bias, 65536\n  {me} = select i1 {me}in, i32 {dst}, i32 -32768"
            );
        }
    }

    /// The double (bits) the single `v` widens to, as `{me}w`: fpext, or for a NaN quiet(v)
    /// widened (sign, 0x7ff8.., the payload << 29).
    fn widen32(&mut self, v: &str, me: &str) {
        self.widen32_nan(v, me, 0x7ff8_0000_0000_0000);
    }

    /// The single whose bits are `v`, widened: the double `{me}e`.
    fn extend32(&mut self, v: &str, me: &str) {
        let _ = writeln!(
            self.body,
            "  {me}f = bitcast i32 {v} to float\n  {me}e = fpext float {me}f to double"
        );
    }

    /// A single widened as `{me}w`, a NaN as sign | `nan` | the payload << 29.
    fn widen32_nan(&mut self, v: &str, me: &str, nan: u64) {
        let _ = writeln!(
            self.body,
            "  {me}f = bitcast i32 {v} to float\n  {me}e = fpext float {me}f to double\n  {me}b = bitcast double {me}e to i64\n  {me}m = and i32 {v}, 2147483647\n  {me}nan = icmp ugt i32 {me}m, 2139095040\n  {me}u = zext i32 {v} to i64\n  {me}s = and i64 {me}u, 2147483648\n  {me}s2 = shl i64 {me}s, 32\n  {me}pl = and i64 {me}u, 8388607\n  {me}p2 = shl i64 {me}pl, 29\n  {me}q0 = or i64 {me}s2, {nan}\n  {me}q = or i64 {me}q0, {me}p2\n  {me}w = select i1 {me}nan, i64 {me}q, i64 {me}b"
        );
    }

    /// The double X87::Arith's or X87::Com's source operand holds, by its name: st(k), a single
    /// widened, a double in memory or a double's halves joined.
    fn x87_src(&mut self, src: FSrc, me: &str) -> String {
        match src {
            FSrc::St(k) => {
                let q = format!("{me}q");
                self.st_ptr(k, &q);
                let _ = writeln!(self.body, "  {me}y = load double, ptr {q}, align 8");
            }
            FSrc::F32(v) => {
                if let Some(&li) = self.fold.f32_loads.get(&(self.at, v)) {
                    self.emit_folded_f32(li, &format!("{me}cf"));
                    let _ = writeln!(self.body, "  {me}ce = fpext float {me}cf to double");
                } else {
                    let v = self.val(v);
                    self.extend32(&v, &format!("{me}c"));
                }
                return format!("{me}ce");
            }
            FSrc::Mem64(a) => {
                if let Some(slot) = self.frame.promoted(self.at) {
                    let _ = writeln!(
                        self.body,
                        "  {me}yw = load i64, ptr %fslot_{}, align 8\n  {me}y = bitcast i64 {me}yw to double",
                        slot.id
                    );
                } else if self.vga_may_hit(a, 8) {
                    let tag = self.frame.of(self.at);
                    let ro = self.ro_load_tag(a, 8);
                    self.vga_load_i64(a, me, &format!("{me}yw"), false, "", &tag, &ro);
                    let _ = writeln!(self.body, "  {me}y = bitcast i64 {me}yw to double");
                } else {
                    let p = self.guest_ptr(a, me, true);
                    let tag = self.frame.of(self.at);
                    let ro = self.ro_load_tag(a, 8);
                    self.emit_guest_load(
                        self.at,
                        a,
                        &p,
                        "double",
                        8,
                        "",
                        &tag,
                        ro,
                        &format!("{me}y"),
                    );
                }
            }
            FSrc::F64(lo, hi) => {
                if let Some(&spec) = self.fold.f64_loads.get(&self.at) {
                    self.emit_folded_f64(spec, &format!("{me}y"));
                } else {
                    self.join64(lo, hi, me);
                    let _ = writeln!(self.body, "  {me}y = bitcast i64 {me}yw to double");
                }
            }
            FSrc::I32(v) => {
                let v = self.val(v);
                let _ = writeln!(self.body, "  {me}y = sitofp i32 {v} to double");
            }
        }
        format!("{me}y")
    }

    /// The double whose halves are `lo` and `hi`, as the bits `{me}yw`.
    fn join64(&mut self, lo: V, hi: V, me: &str) {
        let (lo, hi) = (self.val(lo), self.val(hi));
        let _ = writeln!(
            self.body,
            "  {me}yh = zext i32 {hi} to i64\n  {me}yh2 = shl i64 {me}yh, 32\n  {me}yl = zext i32 {lo} to i64\n  {me}yw = or i64 {me}yh2, {me}yl"
        );
    }

    /// An Sd op's source double (bits) as `{me}y`.
    /// `lane`: 0, or 2 for an xmm source's high double (Sd::ArithHi).
    fn sd_src(&mut self, src: SdSrc, me: &str, lane: u32) {
        match src {
            SdSrc::Xmm(k) => {
                let (base, off) = self.sbase(xmm_off(k, lane));
                let _ = writeln!(
                    self.body,
                    "  {me}yp = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {me}y = load i64, ptr {me}yp, align 8"
                );
            }
            SdSrc::Mem(lo, hi) => {
                if let Some(&spec) = self.fold.f64_loads.get(&self.at) {
                    self.emit_folded_f64(spec, &format!("{me}yf"));
                    let _ = writeln!(self.body, "  {me}y = bitcast double {me}yf to i64");
                } else {
                    self.join64(lo, hi, me);
                    let _ = writeln!(self.body, "  {me}y = or i64 {me}yw, 0");
                }
            }
            SdSrc::I32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}yf = sitofp i32 {v} to double\n  {me}y = bitcast double {me}yf to i64"
                );
            }
            // irsimd: cvtss2sd, cvtps2pd.
            SdSrc::F32(v) => {
                if let Some(&li) = self.fold.f32_loads.get(&(self.at, v)) {
                    self.emit_folded_f32(li, &format!("{me}cf"));
                    let _ = writeln!(
                        self.body,
                        "  {me}ce = fpext float {me}cf to double\n  {me}y = bitcast double {me}ce to i64"
                    );
                } else {
                    let v = self.val(v);
                    let _ = writeln!(
                        self.body,
                        "  {me}cf = bitcast i32 {v} to float\n  {me}ce = fpext float {me}cf to double\n  {me}y = bitcast double {me}ce to i64"
                    );
                }
            }
        }
    }

    /// Scalar double operations on the XMM registers selected by `sbase`.
    fn sd(&mut self, x: &Sd, me: &str) {
        let load_d = |s: &mut Self, d: u32, lane: u32| {
            let (base, off) = s.sbase(xmm_off(d, lane));
            let _ = writeln!(
                s.body,
                "  {me}p = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {me}x = load i64, ptr {me}p, align 8\n  {me}xf = bitcast i64 {me}x to double"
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
                            "  {me}rf = {ins} double {me}xf, {me}yd\n  {me}r = bitcast double {me}rf to i64"
                        );
                    }
                    // A select of the doubles, not of their bits: the form that is one minsd or
                    // maxsd where the target has x86's (the source for a NaN or two zeros).
                    SdOp::Min | SdOp::Max => {
                        let c = if op == SdOp::Min { "olt" } else { "ogt" };
                        let _ = writeln!(
                            self.body,
                            "  {me}c = fcmp {c} double {me}xf, {me}yd\n  {me}rf = select i1 {me}c, double {me}xf, double {me}yd\n  {me}r = bitcast double {me}rf to i64"
                        );
                    }
                    SdOp::Sqrt => {
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = call double @llvm.sqrt.f64(double {me}yd)\n  {me}r = bitcast double {me}rf to i64"
                        );
                    }
                    SdOp::Mov => {
                        let _ = writeln!(self.body, "  {me}r = or i64 {me}y, 0");
                    }
                }
                let _ = writeln!(self.body, "  store i64 {me}r, ptr {me}p, align 8");
            }
            Sd::Cmp(d, src) => {
                load_d(self, d, 0);
                self.sd_src(src, me, 0);
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}un = fcmp uno double {me}xf, {me}yd\n  {me}lt = fcmp olt double {me}xf, {me}yd\n  {me}eq = fcmp oeq double {me}xf, {me}yd\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                );
                self.fp_cmps
                    .insert(self.at, ("double", format!("{me}xf"), format!("{me}yd")));
            }
            // cvttsd2si, cvtsd2si and a lane of cvt(t)pd2dq. On x86-64 the instruction itself:
            // the host's MXCSR is never changed, so the second rounds to nearest even, and
            // both give the integer indefinite for a NaN or a value out of range. Elsewhere a
            // saturating conversion, with the indefinite for what x86 calls invalid and
            // saturation doesn't already turn into it: a NaN (0 saturated) and a rounded
            // value of 2^31 or more (0x7fffffff saturated). Below -2^31 both give 0x80000000.
            Sd::ToI32(src, round) => {
                self.sd_src(src, me, 0);
                let _ = writeln!(self.body, "  {me}yd = bitcast i64 {me}y to double");
                if self.native_sse {
                    let t = if round { "" } else { "t" };
                    let _ = writeln!(
                        self.body,
                        "  {me}w = insertelement <2 x double> zeroinitializer, double {me}yd, i32 0\n  {me} = call i32 @llvm.x86.sse2.cvt{t}sd2si(<2 x double> {me}w)"
                    );
                } else {
                    // Truncation doesn't move a value across 2^31, so the unrounded one is
                    // compared; the saturating conversion truncates by itself.
                    let r = if round {
                        let _ = writeln!(
                            self.body,
                            "  {me}r = call double @llvm.roundeven.f64(double {me}yd)"
                        );
                        format!("{me}r")
                    } else {
                        format!("{me}yd")
                    };
                    let _ = writeln!(
                        self.body,
                        "  {me}lt = fcmp olt double {r}, 0x{:016X}\n  {me}k = call i32 @llvm.fptosi.sat.i32.f64(double {r})\n  {me} = select i1 {me}lt, i32 {me}k, i32 {}",
                        2147483648.0f64.to_bits(),
                        i32::MIN
                    );
                }
            }
            // irsimd: cvtsd2ss, cvtpd2ps.
            Sd::ToF32(src) => {
                self.sd_src(src, me, 0);
                let _ = writeln!(
                    self.body,
                    "  {me}yd = bitcast i64 {me}y to double\n  {me}f = fptrunc double {me}yd to float\n  {me} = bitcast float {me}f to i32"
                );
            }
        }
    }

    fn x87_is_f32(&self) -> bool {
        self.f32_plan.is_some_and(|p| p.is_f32(self.bi, self.at))
    }

    fn x87_src_f32(&mut self, src: FSrc, me: &str) -> String {
        match src {
            FSrc::St(k) => {
                let d = self.depth.unwrap();
                self.bad_depth |= k as usize >= d;
                let s = d.saturating_sub(1 + k as usize);
                let _ = writeln!(self.body, "  {me}y = load float, ptr %fs{s}, align 4");
                format!("{me}y")
            }
            FSrc::F32(v) => {
                if let Some(&li) = self.fold.f32_loads.get(&(self.at, v)) {
                    self.emit_folded_f32(li, &format!("{me}cf"));
                } else {
                    let v = self.val(v);
                    let _ = writeln!(self.body, "  {me}cf = bitcast i32 {v} to float");
                }
                format!("{me}cf")
            }
            FSrc::F64(lo, hi) => {
                let bits = exact_f32_const(&self.r.blocks[self.bi].ops, lo, hi)
                    .expect("f32 plan constant");
                format!("0x{bits:016X}")
            }
            FSrc::Mem64(_) | FSrc::I32(_) => unreachable!("non-f32 source in f32 plan"),
        }
    }

    fn emit_cond_i1(&mut self, cond: V, me: &str) {
        let ops = &self.r.blocks[self.bi].ops;
        if let Some((cmp, pred)) = predicate::find_fp_predicate(ops, self.ops_start, cond)
            && let Some(&(ty, ref a, ref b)) = self.fp_cmps.get(&cmp)
        {
            let _ = writeln!(self.body, "  {me}c = fcmp {pred} {ty} {a}, {b}");
            return;
        }
        let c = self.val(cond);
        let _ = writeln!(self.body, "  {me}c = icmp ne i32 {c}, 0");
    }

    fn x87(&mut self, x: &X87, me: &str) {
        match *x {
            X87::LoadF64(addr) | X87::StoreF64(addr) => {
                let load = matches!(x, X87::LoadF64(_));
                if let Some(slot) = self.frame.promoted(self.at) {
                    if load {
                        let _ = writeln!(
                            self.body,
                            "  {me}dw = load i64, ptr %fslot_{}, align 8\n  {me}d = bitcast i64 {me}dw to double",
                            slot.id
                        );
                        if let Some(d) = self.depth {
                            self.bad_depth |= d >= 8;
                            let _ = writeln!(self.body, "  store double {me}d, ptr %f{d}, align 8");
                            self.depth = Some(d + 1);
                        } else {
                            self.x87_push(&format!("{me}d"), &format!("{me}_"));
                        }
                    } else {
                        self.st_ptr(0, &format!("{me}st"));
                        let _ = writeln!(
                            self.body,
                            "  {me}d = load double, ptr {me}st, align 8\n  {me}dw = bitcast double {me}d to i64\n  store i64 {me}dw, ptr %fslot_{}, align 8",
                            slot.id
                        );
                        if slot.needs_init_flag {
                            let _ = writeln!(
                                self.body,
                                "  store i1 true, ptr %finit_{}, align 1",
                                slot.id
                            );
                        }
                    }
                    return;
                }
                let vol = self.guest_volatile();
                let tag = self.frame.of(self.at);
                if self.vga_may_hit(addr, 8) {
                    if load {
                        let ro = self.ro_load_tag(addr, 8);
                        self.vga_load_i64(addr, me, &format!("{me}dw"), false, vol, &tag, &ro);
                        let _ = writeln!(self.body, "  {me}d = bitcast i64 {me}dw to double");
                        if let Some(d) = self.depth {
                            self.bad_depth |= d >= 8;
                            let _ = writeln!(self.body, "  store double {me}d, ptr %f{d}, align 8");
                            self.depth = Some(d + 1);
                        } else {
                            self.x87_push(&format!("{me}d"), &format!("{me}_"));
                        }
                    } else {
                        self.st_ptr(0, &format!("{me}st"));
                        let _ = writeln!(
                            self.body,
                            "  {me}d = load double, ptr {me}st, align 8\n  {me}dw = bitcast double {me}d to i64"
                        );
                        self.vga_store_i64(addr, &format!("{me}dw"), me, false, vol, &tag);
                    }
                    return;
                }
                let p = self.guest_ptr(addr, me, true);
                let ro = if load { self.ro_load_tag(addr, 8) } else { "" };
                if load {
                    self.emit_guest_load(
                        self.at,
                        addr,
                        &p,
                        "double",
                        8,
                        vol,
                        &tag,
                        ro,
                        &format!("{me}d"),
                    );
                    if let Some(d) = self.depth {
                        self.bad_depth |= d >= 8;
                        let _ = writeln!(self.body, "  store double {me}d, ptr %f{d}, align 8");
                        self.depth = Some(d + 1);
                    } else {
                        self.x87_push(&format!("{me}d"), &format!("{me}_"));
                    }
                } else {
                    self.st_ptr(0, &format!("{me}st"));
                    let _ = writeln!(self.body, "  {me}d = load double, ptr {me}st, align 8");
                    self.emit_guest_store(
                        self.at,
                        addr,
                        &p,
                        "double",
                        &format!("{me}d"),
                        8,
                        vol,
                        &tag,
                    );
                }
            }
            X87::PushF32(v) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d >= 8;
                    if let Some(&li) = self.fold.f32_loads.get(&(self.at, v)) {
                        self.emit_folded_f32(li, &format!("{me}f"));
                    } else {
                        let v = self.val(v);
                        let _ = writeln!(self.body, "  {me}f = bitcast i32 {v} to float");
                    }
                    let _ = writeln!(self.body, "  store float {me}f, ptr %fs{d}, align 4");
                    self.depth = Some(d + 1);
                    return;
                }
                if let Some(&li) = self.fold.f32_loads.get(&(self.at, v)) {
                    self.emit_folded_f32(li, &format!("{me}f"));
                    let _ = writeln!(self.body, "  {me}e = fpext float {me}f to double");
                } else {
                    let v = self.val(v);
                    self.extend32(&v, me);
                }
                self.x87_push(&format!("{me}e"), &format!("{me}_"));
            }
            X87::PushF64(lo, hi) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d >= 8;
                    let bits = exact_f32_const(&self.r.blocks[self.bi].ops, lo, hi)
                        .expect("f32 plan constant");
                    let _ = writeln!(
                        self.body,
                        "  store float 0x{bits:016X}, ptr %fs{d}, align 4"
                    );
                    self.depth = Some(d + 1);
                    return;
                }
                if let Some(&spec) = self.fold.f64_loads.get(&self.at) {
                    self.emit_folded_f64(spec, &format!("{me}w"));
                } else {
                    self.join64(lo, hi, me);
                    let _ = writeln!(self.body, "  {me}w = bitcast i64 {me}yw to double");
                }
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushSt(k) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d >= 8 || k as usize >= d;
                    let s = d.saturating_sub(1 + k as usize);
                    let _ = writeln!(
                        self.body,
                        "  {me}w = load float, ptr %fs{s}, align 4\n  store float {me}w, ptr %fs{d}, align 4"
                    );
                    self.depth = Some(d + 1);
                    return;
                }
                self.st_ptr(k, &format!("{me}p"));
                let _ = writeln!(self.body, "  {me}w = load double, ptr {me}p, align 8");
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::SetSt(k) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d == 0 || k as usize >= d;
                    let s = d.saturating_sub(1);
                    let dst = d.saturating_sub(1 + k as usize);
                    let _ = writeln!(
                        self.body,
                        "  {me}w = load float, ptr %fs{s}, align 4\n  store float {me}w, ptr %fs{dst}, align 4"
                    );
                    return;
                }
                self.st_ptr(0, &format!("{me}s"));
                self.st_ptr(k, &format!("{me}d"));
                let _ = writeln!(
                    self.body,
                    "  {me}w = load double, ptr {me}s, align 8\n  store double {me}w, ptr {me}d, align 8"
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
                let (name, dst) = numeric_helper(f);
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
                let top = self
                    .depth
                    .map_or_else(|| self.load_state(S_FTOP), |d| (8 - d.min(8)).to_string());
                let (base, bias) = self.sbase(S_ST);
                let (abs, inf) = (i64::MAX, 0x7ff0_0000_0000_0000i64);
                if self.depth.is_some_and(|d| d > 0) {
                    self.st_ptr(0, &format!("{me}p"));
                } else {
                    let _ = writeln!(
                        self.body,
                        "  {me}t = and i32 {top}, 7\n  {me}tx = zext i32 {me}t to i64\n  {me}ty = shl i64 {me}tx, 3\n  {me}tz = add i64 {me}ty, {bias}\n  {me}p = getelementptr inbounds i8, ptr {base}, i64 {me}tz"
                    );
                }
                let _ = writeln!(
                    self.body,
                    "  {me}xd = load double, ptr {me}p, align 8\n  {me}x = bitcast double {me}xd to i64\n  {me}e = icmp eq i32 {top}, 8\n  {me}sg = lshr i64 {me}x, 63\n  {me}s1 = trunc i64 {me}sg to i32\n  {me}s = shl i32 {me}s1, 9\n  {me}a = and i64 {me}x, {abs}\n  {me}z = icmp eq i64 {me}a, 0\n  {me}fin = icmp ult i64 {me}a, {inf}\n  {me}inf = icmp eq i64 {me}a, {inf}\n  {me}k3 = select i1 {me}inf, i32 1280, i32 256\n  {me}k2 = select i1 {me}fin, i32 1024, i32 {me}k3\n  {me}k1 = select i1 {me}z, i32 16384, i32 {me}k2\n  {me}k = select i1 {me}e, i32 16640, i32 {me}k1\n  {me} = or i32 {me}k, {me}s"
                );
            }
            // irsimd: fcomi, fucomi (ir::X87::Comi): st(0) against st(i), as Sd::Cmp's bits.
            X87::Comi(k) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d == 0 || k as usize >= d;
                    let (s0, sk) = (d.saturating_sub(1), d.saturating_sub(1 + k as usize));
                    let _ = writeln!(
                        self.body,
                        "  {me}x = load float, ptr %fs{s0}, align 4\n  {me}y = load float, ptr %fs{sk}, align 4\n  {me}un = fcmp uno float {me}x, {me}y\n  {me}lt = fcmp olt float {me}x, {me}y\n  {me}eq = fcmp oeq float {me}x, {me}y\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                    );
                    self.fp_cmps
                        .insert(self.at, ("float", format!("{me}x"), format!("{me}y")));
                    return;
                }
                let (p0, pk) = (format!("{me}p0"), format!("{me}pk"));
                self.st_ptr(0, &p0);
                self.st_ptr(k, &pk);
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {p0}, align 8\n  {me}y = load double, ptr {pk}, align 8\n  {me}un = fcmp uno double {me}x, {me}y\n  {me}lt = fcmp olt double {me}x, {me}y\n  {me}eq = fcmp oeq double {me}x, {me}y\n  {me}c0 = select i1 {me}eq, i32 64, i32 0\n  {me}c1 = select i1 {me}lt, i32 1, i32 {me}c0\n  {me} = select i1 {me}un, i32 69, i32 {me}c1"
                );
                self.fp_cmps
                    .insert(self.at, ("double", format!("{me}x"), format!("{me}y")));
            }
            // irsimd: fcmovcc (ir::X87::Cmov): st(0) = st(i) when the condition holds.
            X87::Cmov(c, k) => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d == 0 || k as usize >= d;
                    let (s0, sk) = (d.saturating_sub(1), d.saturating_sub(1 + k as usize));
                    let _ = writeln!(
                        self.body,
                        "  {me}x = load float, ptr %fs{s0}, align 4\n  {me}y = load float, ptr %fs{sk}, align 4"
                    );
                    self.emit_cond_i1(c, me);
                    let _ = writeln!(
                        self.body,
                        "  {me}r = select i1 {me}c, float {me}y, float {me}x\n  store float {me}r, ptr %fs{s0}, align 4"
                    );
                    return;
                }
                let (p0, pk) = (format!("{me}p0"), format!("{me}pk"));
                self.st_ptr(0, &p0);
                self.st_ptr(k, &pk);
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {p0}, align 8\n  {me}y = load double, ptr {pk}, align 8"
                );
                self.emit_cond_i1(c, me);
                let _ = writeln!(
                    self.body,
                    "  {me}r = select i1 {me}c, double {me}y, double {me}x\n  store double {me}r, ptr {p0}, align 8"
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
                if let Some(d) = self.depth {
                    self.bad_depth |= d == 0;
                    self.depth = Some(d.saturating_sub(1));
                    return;
                }
                let top = self.load_state(S_FTOP);
                let _ = writeln!(
                    self.body,
                    "  {me}e = icmp eq i32 {top}, 8\n  {me}i = add i32 {top}, 1\n  {me}t = select i1 {me}e, i32 8, i32 {me}i"
                );
                let t = format!("{me}t");
                self.store_state(S_FTOP, &t);
            }
            X87::St0F32 => {
                if self.x87_is_f32() {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d == 0;
                    let s = d.saturating_sub(1);
                    let _ = writeln!(
                        self.body,
                        "  {me}f = load float, ptr %fs{s}, align 4\n  {me} = bitcast float {me}f to i32"
                    );
                    return;
                }
                self.st_ptr(0, &format!("{me}p"));
                let _ = writeln!(self.body, "  {me}d = load double, ptr {me}p, align 8");
                let src = if self.rc == Some(0) {
                    "d"
                } else {
                    self.helper(&format!("{me}n"), 5, &format!("{me}d"), "0.0");
                    "n"
                };
                let _ = writeln!(
                    self.body,
                    "  {me}f = fptrunc double {me}{src} to float\n  {me} = bitcast float {me}f to i32"
                );
            }
            X87::St0Lo | X87::St0Hi => {
                self.st_ptr(0, &format!("{me}p"));
                let sh = if *x == X87::St0Hi { 32 } else { 0 };
                let _ = writeln!(
                    self.body,
                    "  {me}d = load double, ptr {me}p, align 8\n  {me}w = bitcast double {me}d to i64\n  {me}h = lshr i64 {me}w, {sh}\n  {me} = trunc i64 {me}h to i32"
                );
            }
            X87::PushI32(v) => {
                let v = self.val(v);
                let _ = writeln!(self.body, "  {me}d = sitofp i32 {v} to double");
                self.x87_push(&format!("{me}d"), &format!("{me}_"));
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
  {me}wi = select i1 {me}top, i64 {me}iv, i64 {me}vz
  {me}w = bitcast i64 {me}wi to double"
                );
                self.x87_push(&format!("{me}w"), &format!("{me}_"));
            }
            X87::PushI64(lo, hi) => {
                let (lo, hi) = (self.val(lo), self.val(hi));
                let _ = writeln!(
                    self.body,
                    "  {me}h = zext i32 {hi} to i64\n  {me}h2 = shl i64 {me}h, 32\n  {me}l = zext i32 {lo} to i64\n  {me}i = or i64 {me}h2, {me}l\n  {me}d = sitofp i64 {me}i to double"
                );
                self.x87_push(&format!("{me}d"), &format!("{me}_"));
            }
            X87::Xch(k) => {
                if let Some((f0, fk)) = self.f32_plan.and_then(|p| p.xch_f32(self.bi, self.at))
                    && (f0 || fk)
                {
                    let d = self.depth.unwrap();
                    self.bad_depth |= d == 0 || k as usize >= d;
                    let (s0, sk) = (d.saturating_sub(1), d.saturating_sub(1 + k as usize));
                    let (t0, p0, a0) = if f0 {
                        ("float", "fs", 4)
                    } else {
                        ("double", "f", 8)
                    };
                    let (tk, pk, ak) = if fk {
                        ("float", "fs", 4)
                    } else {
                        ("double", "f", 8)
                    };
                    let _ = writeln!(
                        self.body,
                        "  {me}x = load {t0}, ptr %{p0}{s0}, align {a0}\n  {me}y = load {tk}, ptr %{pk}{sk}, align {ak}\n  store {t0} {me}x, ptr %{p0}{sk}, align {a0}\n  store {tk} {me}y, ptr %{pk}{s0}, align {ak}"
                    );
                    return;
                }
                self.st_ptr(0, &format!("{me}a"));
                self.st_ptr(k, &format!("{me}b"));
                let _ = writeln!(
                    self.body,
                    "  {me}x = load double, ptr {me}a, align 8\n  {me}y = load double, ptr {me}b, align 8\n  store double {me}x, ptr {me}b, align 8\n  store double {me}y, ptr {me}a, align 8"
                );
            }
            X87::St0I16 | X87::St0I32 | X87::St0I64Lo | X87::St0I64Hi => {
                self.x87_int(*x, me);
            }
            X87::Arith(op, d, src) => {
                if self.x87_is_f32() {
                    let depth = self.depth.unwrap();
                    self.bad_depth |= d as usize >= depth;
                    let dst = depth.saturating_sub(1 + d as usize);
                    let _ = writeln!(self.body, "  {me}x = load float, ptr %fs{dst}, align 4");
                    let y = self.x87_src_f32(src, me);
                    let x = format!("{me}x");
                    let (a, b) = if matches!(op, FOp::SubR | FOp::DivR) {
                        (y, x)
                    } else {
                        (x, y)
                    };
                    let ins = match op {
                        FOp::Add => "fadd",
                        FOp::Sub | FOp::SubR => "fsub",
                        FOp::Mul => "fmul",
                        FOp::Div | FOp::DivR => "fdiv",
                    };
                    let _ = writeln!(
                        self.body,
                        "  {me}rf = {ins} float {a}, {b}\n  store float {me}rf, ptr %fs{dst}, align 4"
                    );
                    return;
                }
                // x = st(d), y = the source, (a, b) the interpreter's operands (reversed for
                // fsubr/fdivr), r = a op b.
                let p = format!("{me}p");
                self.st_ptr(d, &p);
                let _ = writeln!(self.body, "  {me}x = load double, ptr {p}, align 8");
                let y = self.x87_src(src, me);
                let x = format!("{me}x");
                let (a, b) = if matches!(op, FOp::SubR | FOp::DivR) {
                    (y, x)
                } else {
                    (x, y)
                };
                let ins = match op {
                    FOp::Add => "fadd",
                    FOp::Sub | FOp::SubR => "fsub",
                    FOp::Mul => "fmul",
                    FOp::Div | FOp::DivR => "fdiv",
                };
                if self.rc == Some(0) {
                    let _ = writeln!(self.body, "  {me}rf = {ins} double {a}, {b}");
                } else {
                    let op = match op {
                        FOp::Add => TC_X87_ADD,
                        FOp::Sub | FOp::SubR => TC_X87_SUB,
                        FOp::Mul => TC_X87_MUL,
                        FOp::Div | FOp::DivR => TC_X87_DIV,
                    };
                    self.helper(&format!("{me}rf"), op, &a, &b);
                }
                let _ = writeln!(self.body, "  store double {me}rf, ptr {p}, align 8");
            }
            X87::Un(op) => {
                if self.x87_is_f32() {
                    let depth = self.depth.unwrap();
                    self.bad_depth |= depth == 0;
                    let s = depth.saturating_sub(1);
                    let _ = writeln!(self.body, "  {me}xf = load float, ptr %fs{s}, align 4");
                    match op {
                        FUn::Chs => {
                            let _ = writeln!(self.body, "  {me}rf = fneg float {me}xf");
                        }
                        FUn::Abs => {
                            let _ = writeln!(
                                self.body,
                                "  {me}rf = call float @llvm.fabs.f32(float {me}xf)"
                            );
                        }
                        FUn::Sqrt => {
                            let _ = writeln!(
                                self.body,
                                "  {me}rf = call float @llvm.sqrt.f32(float {me}xf)"
                            );
                        }
                        _ => unreachable!("non-f32 unary op in f32 plan"),
                    }
                    let _ = writeln!(self.body, "  store float {me}rf, ptr %fs{s}, align 4");
                    return;
                }
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}xf = load double, ptr {p}, align 8");
                match op {
                    FUn::Chs => {
                        let _ = writeln!(self.body, "  {me}rf = fneg double {me}xf");
                    }
                    FUn::Abs => {
                        let _ = writeln!(
                            self.body,
                            "  {me}rf = call double @llvm.fabs.f64(double {me}xf)"
                        );
                    }
                    FUn::Sqrt | FUn::Round => {
                        let sqrt = matches!(op, FUn::Sqrt);
                        let (dst, src) = (format!("{me}rf"), format!("{me}xf"));
                        if sqrt && self.rc != Some(0) {
                            self.helper(&dst, TC_X87_SQRT, &src, "0.0");
                        } else {
                            let f = if sqrt { "sqrt" } else { self.round_op() };
                            self.conversion(&dst, 0, &src, |lx, out| {
                                let _ = writeln!(
                                    lx.body,
                                    "  {out} = call double @llvm.{f}.f64(double {src})"
                                );
                            });
                        }
                    }
                    FUn::Sin | FUn::Cos | FUn::Tan => {
                        let f = trig_function(op);
                        let _ = writeln!(self.body, "  {me}rf = call double @{f}(double {me}xf)");
                    }
                }
                let _ = writeln!(self.body, "  store double {me}rf, ptr {p}, align 8");
            }
            X87::Com(src) => {
                if self.x87_is_f32() {
                    let depth = self.depth.unwrap();
                    self.bad_depth |= depth == 0;
                    let s = depth.saturating_sub(1);
                    let _ = writeln!(self.body, "  {me}af = load float, ptr %fs{s}, align 4");
                    let b = self.x87_src_f32(src, me);
                    let _ = writeln!(
                        self.body,
                        "  {me}un = fcmp uno float {me}af, {b}\n  {me}lt = fcmp ult float {me}af, {b}\n  {me}eq = fcmp ueq float {me}af, {b}\n  {me}c0 = select i1 {me}eq, i32 16384, i32 0\n  {me}c1 = select i1 {me}lt, i32 256, i32 {me}c0\n  {me} = select i1 {me}un, i32 17664, i32 {me}c1"
                    );
                    self.fp_cmps
                        .insert(self.at, ("float", format!("{me}af"), b));
                    return;
                }
                // x = st(0), y = the source; st(0) < y ? C0 : == ? C3 : > ? 0 : C3|C2|C0
                // (unordered; runtime fpu.rs FPU::compared).
                let p = format!("{me}p");
                self.st_ptr(0, &p);
                let _ = writeln!(self.body, "  {me}af = load double, ptr {p}, align 8");
                let b = self.x87_src(src, me);
                let _ = writeln!(
                    self.body,
                    "  {me}un = fcmp uno double {me}af, {b}\n  {me}lt = fcmp ult double {me}af, {b}\n  {me}eq = fcmp ueq double {me}af, {b}\n  {me}c0 = select i1 {me}eq, i32 16384, i32 0\n  {me}c1 = select i1 {me}lt, i32 256, i32 {me}c0\n  {me} = select i1 {me}un, i32 17664, i32 {me}c1"
                );
                self.fp_cmps
                    .insert(self.at, ("double", format!("{me}af"), b));
            }
        }
    }

    fn load_state(&mut self, off: u32) -> String {
        self.n += 1;
        let (p, v) = (
            format!("%b{}_s{}", self.bi, self.n),
            format!("%b{}_l{}", self.bi, self.n),
        );
        if self.local_fcc && off == S_FCC {
            let _ = writeln!(
                self.body,
                "  {p}w = load i16, ptr %fcc, align 2\n  {v} = zext i16 {p}w to i32"
            );
            return v;
        }
        let short = self.tc.is_some() && matches!(off, S_FCW | S_FCC);
        let (base, off) = self.sbase(off);
        if short {
            let _ = writeln!(
                self.body,
                "  {p} = getelementptr i8, ptr {base}, i64 {off}\n  {p}w = load i16, ptr {p}, align 2, !tbaa !2\n  {v} = zext i16 {p}w to i32"
            );
            return v;
        }
        let _ = writeln!(
            self.body,
            "  {p} = getelementptr inbounds i8, ptr {base}, i64 {off}\n  {v} = load i32, ptr {p}, align 4, !tbaa !2"
        );
        v
    }
    /// tc: return `(kind << 32) | pc`.
    fn ret_tc(&mut self, kind: u32, pc: &str) {
        // A jump to a sibling chunk that isn't made as a tail call (llvm_chunk.rs) returns the
        // address to the trampoline: no function ever returns EXIT_CHUNK.
        let kind = if kind == EXIT_CHUNK { EXIT_RET } else { kind };
        if matches!(kind, EXIT_JUMP | EXIT_NEXT | EXIT_UNWIND) {
            self.fn_rec.hand_str(pc);
        }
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

    fn spill_fpu(&mut self, tag: &str) {
        if let Some(d) = self.depth {
            exchange(&mut self.body, d, false, tag);
        }
        if self.local_fcc {
            let _ = writeln!(
                self.body,
                "  %{tag}_fcc = load i16, ptr %fcc, align 2\n  store i16 %{tag}_fcc, ptr %fccb, align 2, !tbaa !2"
            );
        }
    }

    fn reload_fcc(&mut self, tag: &str) {
        if self.local_fcc {
            let _ = writeln!(
                self.body,
                "  %{tag}_fcc = load i16, ptr %fccb, align 2, !tbaa !2\n  store i16 %{tag}_fcc, ptr %fcc, align 2"
            );
        }
    }

    fn exit(&mut self, x: &Exit) {
        if self.row.is_some() {
            return self.exit_body(x);
        }
        if let Some(plan) = self.self_loop {
            plan.resume(self, x);
        }
        let flags = x.state[P_FLAGS as usize];
        let merged = self.late.get(&self.bi).is_some_and(|p| p.returning);
        let intra_ret_portable = self.tc.is_some()
            && self.values.is_none()
            && x.kind == EXIT_RET
            && self.intra_ret
            && !self.r.split;
        let mut intra_needs_flags = false;
        let wild_ret_flags_portable = self.tc.is_some()
            && self.values.is_none()
            && x.kind == EXIT_RET
            && !self.returns_flags
            && self.r.drop_ret_flags
            && !self.writes_direction
            && !self.pointer_returns_flags
            && x.flags != 0
            && !intra_ret_portable
            && !self.r.split;
        if (x.flags == 0
            && !self.writes_direction
            && !(x.kind == EXIT_RET && self.pointer_returns_flags))
            || (x.kind == EXIT_RET
                && !self.returns_flags
                && (!self.r.drop_ret_flags
                    || x.flags == 0
                    || intra_ret_portable
                    || wild_ret_flags_portable))
        {
            self.commit_masked(&x.state, !(1 << P_FLAGS));
            intra_needs_flags = true;
        } else if self.guarded_return
            && x.kind == EXIT_RET
            && (merged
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
            // LLVM can sink the flags from one update, but masking
            // a second OR can leave its full arithmetic live. Use the
            // proven preserved bits on the matching edge.
            let ops = &self.r.blocks[self.bi].ops;
            let base = if !merged
                && keep == !division::ARITHMETIC_FLAGS as i32
                && let Some(v) = division::preserved_part(ops, flags)
                && let Op::Bin(Bin::And, prior, _) = ops[v as usize]
                && !matches!(ops[prior as usize], Op::Param(_) | Op::Const(_))
            {
                self.val(v)
            } else {
                word.clone()
            };
            let _ = writeln!(
                self.body,
                "  %{tag}pc = zext i32 {pc} to i64\n  %{tag}ok = icmp eq i64 %{tag}pc, %dead_return\n  %{tag}base = and i32 {base}, {keep}\n  br i1 %{tag}ok, label %{join}, label %{cold}, !prof !5"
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
        if x.kind == EXIT_RET
            && self.pointer_returns_flags
            && self.values.is_none()
            && !self.is_sibling_ret(x)
        {
            let esp = self.val(x.state[P_ESP as usize]);
            self.store_ret_flags_esp(&esp);
        }
        if let Some(sig) = self.values {
            return self.return_values(sig, x);
        }
        if self.tc.is_some() {
            let pc = self.val(x.pc);
            let tag = self.fresh("vo");
            self.spill_fpu(&tag);
            self.vec_leave();
            if x.kind == EXIT_TRAP {
                // The interpreter's step in place (runtime tcir_trap): its report and panic,
                // or the exit to take after the instruction it ran.
                let r = self.fresh("tr");
                let _ = writeln!(
                    self.body,
                    "  %{r} = call i64 @tcir_trap(ptr %st, i32 {pc})\n  ret i64 %{r}"
                );
            } else if x.kind == EXIT_CHUNK
                && x.frame == 0
                && let Op::Const(to) = self.r.blocks[self.bi].ops[x.pc as usize]
                && let Some(chunk) = self.chunk_target(to)
            {
                self.chunk_jump(chunk, to);
            } else if intra_ret_portable {
                let esp = self.val(x.state[P_ESP as usize]);
                let tag = self.fresh("ret_intra");
                let (jump_lbl, ret_lbl) = (self.fresh("retjump"), self.fresh("retok"));
                // H284: also compare `pc != %entry_ret` so helpers like `_chkstk` / `alloca`
                // (`sub esp, N; mov eax, [esp+N]; mov [esp], eax; ret`) return normally instead
                // of dispatching the caller's continuation nested inside the helper.
                let _ = writeln!(
                    self.body,
                    "  %{tag}st = icmp eq i32 %pc_in, {}\n  %{tag}df = sub i32 %e6, {esp}\n  %{tag}lo = icmp ule i32 %{tag}df, 1048576\n  %{tag}ne = icmp ne i32 {pc}, %entry_ret\n  %{tag}nz = icmp ne i32 {pc}, 0\n  %{tag}a = and i1 %{tag}st, %{tag}lo\n  %{tag}c = and i1 %{tag}ne, %{tag}nz\n  %{tag}ok = and i1 %{tag}a, %{tag}c\n  br i1 %{tag}ok, label %{jump_lbl}, label %{ret_lbl}, !prof !{{!\"branch_weights\", i32 1, i32 2000}}",
                    self.r.pc as i32
                );
                self.label(jump_lbl);
                if intra_needs_flags {
                    let f = self.val(flags);
                    self.store_state(S_FLAGS, &f);
                }
                let private = self.private_regs;
                if private {
                    self.dispatch_state(false);
                }
                self.fn_rec.hand_str(&pc);
                let _ = writeln!(
                    self.body,
                    "  %{tag}w = call i64 @tcir_ret_dispatch(ptr %st, i32 {pc})\n  %{tag}k = lshr i64 %{tag}w, 32\n  %{tag}j = icmp eq i64 %{tag}k, {EXIT_JUMP}\n  %{tag}b = and i64 %{tag}w, 4294967295\n  %{tag}up = or i64 %{tag}b, {}\n  %{tag}r = select i1 %{tag}j, i64 %{tag}up, i64 %{tag}w",
                    u64::from(EXIT_UNWIND) << 32
                );
                if private {
                    self.dispatch_state(true);
                }
                let _ = writeln!(self.body, "  ret i64 %{tag}r");
                self.label(ret_lbl);
                self.ret_tc(x.kind, &pc);
            } else {
                if wild_ret_flags_portable {
                    // H366 scope cut: in portable form too, store live flags ONLY when the popped
                    // return address differs from `%entry_ret`, never on normal return.
                    let ft = self.fresh("retfl");
                    let (fw_bb, fd_bb) = (self.fresh("retfl_store"), self.fresh("retfl_done"));
                    let f = self.val(flags);
                    let _ = writeln!(
                        self.body,
                        "  %{ft}ne = icmp ne i32 {pc}, %entry_ret\n  br i1 %{ft}ne, label %{fw_bb}, label %{fd_bb}, !prof !{{!\"branch_weights\", i32 1, i32 2000}}"
                    );
                    self.label(fw_bb);
                    self.store_state(S_FLAGS, &f);
                    let _ = writeln!(self.body, "  br label %{fd_bb}");
                    self.label(fd_bb);
                }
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
            let load = self.shared_load(Shared::Parallel);
            let _ = writeln!(self.body, "  %exchange_mode = {load}");
            self.body += "\
  %exchange_serial = icmp eq i8 %exchange_mode, 0
  store i32 0, ptr %exchange_slot, align 4
  store i1 false, ptr %exchange_valid, align 1\n";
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
        let hint = if self.lookup_loop == Some((self.bi as B, to)) {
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
            && (
                // In a private byte scan the next address is independent
                // of the carried multiply. Keep the test after each load.
                self.integer_leaf
                    && self.leaves.iter().any(|l| l.pc == self.r.pc)
                    && ranges::byte_product(&self.r.blocks[self.bi], to)
            )
        {
            ", !llvm.loop !10"
        } else {
            ""
        };
        self.vec_edge(to as usize);
        let mut zargs: [Option<String>; 8] = Default::default();
        let mask = self.zext_phis.get(to as usize).copied().unwrap_or(0);
        for k in 0..8 {
            if mask & (1 << k) == 0 {
                continue;
            }
            let a = &args[k];
            if let Ok(n) = a.parse::<i32>() {
                zargs[k] = Some(u64::from(n as u32).to_string());
            } else if self.can_read_addr_cache()
                && let Some(z) = self.addr_cache.zexts.get(a)
            {
                zargs[k] = Some(z.clone());
            } else {
                let z = format!("%{}", self.fresh("ez"));
                let _ = writeln!(self.body, "  {z} = zext i32 {a} to i64");
                zargs[k] = Some(z);
            }
        }
        let _ = writeln!(self.body, "  br label %b{to}{hint}");
        self.incoming
            .entry(to as usize)
            .or_default()
            .push((self.cur.clone(), args));
        self.incoming_z
            .entry(to as usize)
            .or_default()
            .push((self.cur.clone(), zargs));
    }
    fn target(&mut self, t: &Target) {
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
                let mut args: Vec<_> = e.args.iter().map(|&a| self.val(a)).collect();
                self.scan_prefix(e.to, &mut args);
                self.reduce_prefix(e.to, &mut args);
                self.check_byte_bases(e.to, &args);
                self.check_loop_bases(e.to, &args);
                self.delay_flags(e, &args);
                if self.tc.is_some()
                    && self.row.is_none()
                    && self.values.is_none()
                    && self.self_loop.is_none()
                    && self.tail.is_none()
                    && let Some(&hi_only) = self.live_lo16.get(e.to as usize)
                {
                    let ops = &self.r.blocks[self.bi].ops;
                    for k in 0..8usize {
                        if hi_only & (1 << k) != 0
                            && let Some(prev) = lo16_overwrite(ops, e.args[k])
                            && !self.fold.skip.contains(&(prev as usize))
                        {
                            args[k] = self.val(prev);
                        }
                    }
                }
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

        self.ops(0..next);
        for i in masks {
            self.ops(i..i + 1);
        }
        let unknown = self.fresh("unknown");
        let pc = self.val(exit.pc);
        let _ = writeln!(self.body, "  switch i32 {pc}, label %{unknown} [");
        for &(i, addr, _) in &cases {
            let _ = writeln!(self.body, "    i32 {addr}, label %b{}_case{i}", self.bi);
        }
        self.body.push_str("  ], !tc.bounded.switch !{}\n");
        let prev_cache = self.cache_write;
        self.cache_write = false;
        for (i, _, target) in cases {
            self.label(format!("b{}_case{i}", self.bi));
            self.at = i;
            self.target(target);
        }
        self.label(unknown);
        self.at = ops.len();
        self.target(default);
        self.cache_write = prev_cache;
        Some(())
    }

    fn branch_if(&mut self, cond: &str, t: &Target) {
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
        let prev_cache = self.cache_write;
        self.cache_write = false;
        self.target(t);
        self.cache_write = prev_cache;
        self.label(no);
    }

    fn maybe_emit_def_zext(&mut self, v: V, me: &str) {
        if self.can_write_addr_cache() && self.zext_defs.contains(&v) {
            let z = format!("{me}z");
            let _ = writeln!(self.body, "  {z} = zext i32 {me} to i64");
            self.addr_cache.zexts.insert(me.to_string(), z);
        }
    }

    fn ops(&mut self, range: std::ops::Range<usize>) {
        let b = &self.r.blocks[self.bi];
        let start = range.start;
        let end = range.end;
        self.ops_start = start;
        let mut merged_until = 0;
        let mut converted = None;
        let mut lane_stored: Vec<usize> = Vec::new();
        let mut lane_loaded: Option<(usize, String)> = None;
        let mut used = vec![false; b.ops.len()];
        for op in &b.ops {
            inputs(op, |u| used[u as usize] = true);
        }
        let mut products = None;
        let mask = self.native_sse.then(|| reduce::word_mask(&b.ops)).flatten();
        let saved_fold = std::mem::take(&mut self.fold);
        if self.can_write_addr_cache() && self.guest_volatile().is_empty() && !self.vga_planar {
            let mut blocked = std::collections::HashSet::new();
            if let Some(sig) = self.values
                && self.bi == sig.entry
            {
                blocked.extend(sig.words.iter().flatten().copied());
            }
            if let Some(p) = self.exchange
                && p.head == self.bi
            {
                blocked.insert(p.load);
            }
            if let Some(l) = self.link {
                blocked.insert(l.load);
            }
            for idx in range.clone() {
                if self.frame.promoted(idx).is_some() {
                    blocked.insert(idx);
                }
            }
            self.fold = ranges::FoldPlan::analyze(
                &b.ops,
                range.clone(),
                self.addresses,
                &self.apart,
                &self.frame,
                self.zext_defs,
                &blocked,
            );
        }
        for v in range {
            let op = &b.ops[v];
            self.at = v;
            self.vec_read();
            self.rc = self
                .modes
                .get(&(self.bi, v))
                .copied()
                .unwrap_or_else(|| (!predicate::conversion(op)).then_some(0));
            if self.fold.skip.contains(&v) {
                continue;
            }
            if v < merged_until && matches!(op, Op::Select(..)) {
                continue;
            }
            let me = self.val(v as V);
            'op: {
                match op {
                    Op::Param(_) | Op::Const(_) => {}
                    Op::LoadState(S_FTOP) if self.depth.is_some() => {
                        let top = self.load_state(S_FTOP);
                        let _ =
                            writeln!(self.body, "  {me} = sub i32 {top}, {}", self.depth.unwrap());
                    }
                    Op::StoreState(S_FTOP, x) if self.depth.is_some() => {
                        self.bad_depth |= !matches!(b.ops[*x as usize], Op::Const(8));
                        self.depth = Some(0);
                        self.store_state(S_FTOP, "8");
                    }
                    Op::LoadState(off) => {
                        if let Some((at_v, vec_name)) = lane_loaded.take()
                            && at_v == v
                        {
                            let _ = writeln!(
                                self.body,
                                "  {me} = extractelement <2 x i32> {vec_name}, i32 1"
                            );
                            break 'op;
                        }
                        if self.tc.is_some()
                            && used[v]
                            && (S_MM..S_MM + 64).contains(off)
                            && (*off - S_MM) % 8 == 0
                            && v + 1 < end
                            && used[v + 1]
                            && matches!(b.ops[v + 1], Op::LoadState(o2) if o2 == *off + 4)
                        {
                            self.n += 1;
                            let p = format!("%b{}_s{}", self.bi, self.n);
                            let (base, o) = self.sbase(*off);
                            let _ = writeln!(
                                self.body,
                                "  {p} = getelementptr inbounds i8, ptr {base}, i64 {o}\n  {me}v = load <2 x i32>, ptr {p}, align 4, !tbaa !2\n  {me} = extractelement <2 x i32> {me}v, i32 0"
                            );
                            lane_loaded = Some((v + 1, format!("{me}v")));
                            break 'op;
                        }
                        let l = self.load_state(*off);
                        let _ = writeln!(self.body, "  {me} = add i32 {l}, 0");
                    }
                    Op::StoreState(..) if lane_stored.contains(&v) => {}
                    Op::StoreState(off, x) => {
                        // A whole packed result into its XMM or MMX register: one store of the
                        // vector, so LLVM keeps the register a vector across blocks instead of
                        // splitting into scalar dword stores.
                        if let Some((nlanes, rest)) = packed_store(&b.ops[..end], v, *off, *x) {
                            lane_stored.extend_from_slice(&rest[..nlanes - 1]);
                            self.n += 1;
                            let p = format!("%b{}_s{}", self.bi, self.n);
                            let (base, o) = self.sbase(*off);
                            let _ = writeln!(
                                self.body,
                                "  {p} = getelementptr inbounds i8, ptr {base}, i64 {o}\n  store <{nlanes} x i32> %b{}_v{x}v, ptr {p}, align 4, !tbaa !2",
                                self.bi
                            );
                            break 'op;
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
                        let has_folded = self.fold.i32_loads.contains_key(&(v, *x))
                            || self.fold.i32_loads.contains_key(&(v, *y));
                        // Stay in one SSA scope. An outlined suffix may have
                        // the incremented index as an input but not its base.
                        if !has_folded
                            && *bo == Bin::Mul
                            && start == 0
                            && self.tc.is_some()
                            && self.fast.is_empty()
                            && self.copy_flags.is_none()
                            && let Some((base, stride, op)) =
                                reduce::neighbor_product(&b.ops[..end], &mut products, *x, *y)
                            && !self.fold.skip.contains(&(base as usize))
                            && !self.fold.skip.contains(&(stride as usize))
                        {
                            let (base, stride) = (self.val(base), self.val(stride));
                            let _ = writeln!(
                                self.body,
                                "  {me}row = mul i32 {base}, {stride}\n  {me} = {op} i32 {me}row, {stride}"
                            );
                            break 'op;
                        }
                        if !has_folded
                            && let Some((m, index)) = mask
                            && v == m as usize
                            && !self.fold.skip.contains(&(index as usize))
                        {
                            let bit = self.val(index);
                            let _ = writeln!(
                                self.body,
                                r#"  {me} = call i32 asm "btsl $2, $0", "=r,0,r,~{{flags}}"(i32 0, i32 {bit}) willreturn memory(none)"#
                            );
                            break 'op;
                        }
                        // Compare element counts before shifting both byte spans.
                        // Equal SARs, like equal SHRs, order the high bits as
                        // unsigned integers in this test. Set the low bits of
                        // the left span to accept the entire equal-count bucket.
                        // Keep the actual shifts for live results and CMP flags.
                        if !has_folded
                            && *bo == Bin::GeU
                            && self.grow.is_some()
                            && start == 0
                            && self.fast.is_empty()
                            && self.copy_flags.is_none()
                            && let Op::Bin(shift @ (Bin::ShrS | Bin::ShrU), a, s) =
                                b.ops[*x as usize]
                            && let Op::Bin(other, z, t) = b.ops[*y as usize]
                            && shift == other
                            && let Op::Const(n @ 1..=31) = b.ops[s as usize]
                            && matches!(b.ops[t as usize], Op::Const(k) if k == n)
                            && !self.fold.skip.contains(&(a as usize))
                            && !self.fold.skip.contains(&(z as usize))
                        {
                            let (a, z, mask) = (self.val(a), self.val(z), (1u32 << n) - 1);
                            let _ = writeln!(
                                self.body,
                                "  {me}span = or i32 {a}, {mask}\n  {me}c = icmp uge i32 {me}span, {z}\n  {me} = zext i1 {me}c to i32"
                            );
                            break 'op;
                        }
                        // A promoted callback has to preserve the whole flags
                        // word across the next cache probe and possible miss.
                        if !has_folded
                            && self.callback_body
                            && self.integer_leaf
                            && *bo == Bin::Or
                            && start == 0
                            && self.fast.is_empty()
                            && self.copy_flags.is_none()
                            && let Some(byte) = leaf::byte_flags(&b.ops, *x, *y)
                            && !self.fold.skip.contains(&(byte as usize))
                        {
                            let byte = self.val(byte);
                            let _ = writeln!(
                                self.body,
                                "  {me}idx = zext i32 {byte} to i64\n  {me}ptr = getelementptr inbounds i8, ptr @tcir_byte_flags, i64 {me}idx\n  {me}bits = load i8, ptr {me}ptr, align 1\n  {me} = zext i8 {me}bits to i32"
                            );
                            break 'op;
                        }
                        if !has_folded
                            && self.integer_leaf
                            && *bo == Bin::Ne
                            && let Some((kind, a, b)) = leaf::overflow(&b.ops, *x, *y)
                            && !self.fold.skip.contains(&(a as usize))
                            && !self.fold.skip.contains(&(b as usize))
                        {
                            let (a, b) = (self.val(a), self.val(b));
                            let _ = writeln!(
                                self.body,
                                "  {me}ov = call {{i32, i1}} @llvm.{kind}.with.overflow.i32(i32 {a}, i32 {b})\n  {me}c = extractvalue {{i32, i1}} {me}ov, 1\n  {me} = zext i1 {me}c to i32"
                            );
                            break 'op;
                        }
                        if !has_folded
                            && *bo == Bin::Or
                            && self.tc.is_some()
                            && self.fast.is_empty()
                            && self.copy_flags.is_none()
                            // The checked return already sinks arithmetic flags. Do
                            // not introduce an earlier branch for the same work.
                            && !self.guarded_return
                            && self.stack_add_flags(&me, *x, *y, start).is_some()
                        {
                            break 'op;
                        }
                        let (xv, yv) = (*x, *y);
                        let y = self.val(yv);
                        if !has_folded
                            && self.grow.is_some()
                            && *bo == Bin::Or
                            && self.fast.is_empty()
                            && self.copy_flags.is_none()
                            && let Op::Bin(Bin::And, raw, mask) = b.ops[xv as usize]
                            && matches!(b.ops[raw as usize], Op::Param(P_FLAGS))
                            && matches!(b.ops[mask as usize], Op::Const(m) if m == !division::ARITHMETIC_FLAGS)
                        {
                            self.grow_flags
                                .insert(me.clone(), (self.val(raw), y.clone()));
                        }
                        let x = self.val(xv);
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
                            if let Some(&li) = self.fold.f32_loads.get(&(v, xv)) {
                                self.emit_folded_f32(li, &format!("{me}fx"));
                            } else {
                                let _ = writeln!(self.body, "  {me}fx = bitcast i32 {x} to float");
                            }
                            if let Some(&li) = self.fold.f32_loads.get(&(v, yv)) {
                                self.emit_folded_f32(li, &format!("{me}fy"));
                            } else {
                                let _ = writeln!(self.body, "  {me}fy = bitcast i32 {y} to float");
                            }
                            let _ = writeln!(
                                self.body,
                                "  {me}c = fcmp {p} float {me}fx, {me}fy\n  {me} = zext i1 {me}c to i32"
                            );
                        } else if let Some(f) = match bo {
                            Bin::FAdd => Some("fadd"),
                            Bin::FSub => Some("fsub"),
                            Bin::FMul => Some("fmul"),
                            // irsimd: divss, divps.
                            Bin::FDiv => Some("fdiv"),
                            _ => None,
                        } {
                            if let Some(&li) = self.fold.f32_loads.get(&(v, xv)) {
                                self.emit_folded_f32(li, &format!("{me}fx"));
                            } else {
                                let _ = writeln!(self.body, "  {me}fx = bitcast i32 {x} to float");
                            }
                            if let Some(&li) = self.fold.f32_loads.get(&(v, yv)) {
                                self.emit_folded_f32(li, &format!("{me}fy"));
                            } else {
                                let _ = writeln!(self.body, "  {me}fy = bitcast i32 {y} to float");
                            }
                            let _ = writeln!(
                                self.body,
                                "  {me}fr = {f} float {me}fx, {me}fy\n  {me} = bitcast float {me}fr to i32"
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
                            if x == y {
                                let k = matches!(
                                    bo,
                                    Bin::Eq | Bin::LeU | Bin::GeU | Bin::LeS | Bin::GeS
                                ) as u32;
                                let _ = writeln!(self.body, "  {me} = add i32 {k}, 0");
                            } else {
                                let (mut lhs, mut rhs) = (x, y);
                                let mut lhs_loaded = false;
                                if let Some(&li) = self.fold.i32_loads.get(&(v, xv)) {
                                    let dst = format!("{me}lx");
                                    self.emit_folded_i32(li, &dst);
                                    lhs = dst;
                                    lhs_loaded = true;
                                }
                                if let Some(&li) = self.fold.i32_loads.get(&(v, yv)) {
                                    let dst = format!("{me}ly");
                                    self.emit_folded_i32(li, &dst);
                                    rhs = dst;
                                }
                                if lhs_loaded && matches!(bo, Bin::Eq | Bin::Ne) {
                                    std::mem::swap(&mut lhs, &mut rhs);
                                }
                                let _ = writeln!(
                                    self.body,
                                    "  {me}c = icmp {c} i32 {lhs}, {rhs}\n  {me} = zext i1 {me}c to i32"
                                );
                            }
                        } else if matches!(bo, Bin::Xor | Bin::Sub) && x == y {
                            let _ = writeln!(self.body, "  {me} = add i32 0, 0");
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
                            let (mut lhs, mut rhs) = (x, y);
                            let mut lhs_loaded = false;
                            if let Some(&li) = self.fold.i32_loads.get(&(v, xv)) {
                                let dst = format!("{me}lx");
                                self.emit_folded_i32(li, &dst);
                                lhs = dst;
                                lhs_loaded = true;
                            }
                            if let Some(&li) = self.fold.i32_loads.get(&(v, yv)) {
                                let dst = format!("{me}ly");
                                self.emit_folded_i32(li, &dst);
                                rhs = dst;
                            }
                            if lhs_loaded
                                && matches!(bo, Bin::Add | Bin::And | Bin::Or | Bin::Xor | Bin::Mul)
                            {
                                std::mem::swap(&mut lhs, &mut rhs);
                            }
                            let _ = writeln!(self.body, "  {me} = {o} i32 {lhs}, {rhs}");
                        }
                    }
                    Op::Eqz(x) => {
                        let xv = if let Some(&li) = self.fold.i32_loads.get(&(v, *x)) {
                            let dst = format!("{me}lx");
                            self.emit_folded_i32(li, &dst);
                            dst
                        } else {
                            self.val(*x)
                        };
                        let _ = writeln!(
                            self.body,
                            "  {me}c = icmp eq i32 {xv}, 0\n  {me} = zext i1 {me}c to i32"
                        );
                    }
                    Op::F32ToI32(x) | Op::F32ToI32Near(x) => {
                        let near = matches!(op, Op::F32ToI32Near(_));
                        let whole = indefinite_use(&b.ops, v, *x);
                        if let Some(&li) = self.fold.f32_loads.get(&(v, *x)) {
                            self.emit_folded_f32(li, &format!("{me}f"));
                        } else {
                            let x = self.val(*x);
                            let _ = writeln!(self.body, "  {me}f = bitcast i32 {x} to float");
                        }
                        if let Some(i) = whole {
                            // With the front end's range select (Fe::cvt), which then is a copy.
                            converted = Some(i);
                        }
                        if whole.is_some() && self.native_sse {
                            // cvttss2si, cvtss2si themselves: the host's MXCSR is never changed, so
                            // the second rounds to nearest even, and both give the integer indefinite
                            // for a NaN or a value out of range. The same bits as the portable forms
                            // below for every input the front end's range select lets through.
                            let t = if near { "" } else { "t" };
                            let _ = writeln!(
                                self.body,
                                "  {me}w = insertelement <4 x float> zeroinitializer, float {me}f, i32 0\n  {me} = call i32 @llvm.x86.sse.cvt{t}ss2si(<4 x float> {me}w)"
                            );
                        } else if whole.is_some() {
                            // As Sd::ToI32's portable form: saturation, and the indefinite for a NaN
                            // and for 2^31 or more. A single that large is an integer already, so
                            // the unrounded value is compared.
                            let r = if near {
                                let _ = writeln!(
                                    self.body,
                                    "  {me}r = call float @llvm.roundeven.f32(float {me}f)"
                                );
                                format!("{me}r")
                            } else {
                                format!("{me}f")
                            };
                            let _ = writeln!(
                                self.body,
                                "  {me}lt = fcmp olt float {me}f, 0x{:016X}\n  {me}k = call i32 @llvm.fptosi.sat.i32.f32(float {r})\n  {me} = select i1 {me}lt, i32 {me}k, i32 {}",
                                2147483648.0f64.to_bits(),
                                i32::MIN
                            );
                        } else if !near {
                            let _ = writeln!(
                                self.body,
                                "  {me} = call i32 @llvm.fptosi.sat.i32.f32(float {me}f)"
                            );
                        } else {
                            let _ = writeln!(
                                self.body,
                                "  {me}d = fpext float {me}f to double\n  {me}r = call double @llvm.roundeven.f64(double {me}d)\n  {me} = call i32 @llvm.fptosi.sat.i32.f64(double {me}r)"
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
                    Op::Cov { idx, tick } => {
                        let sym = self.cov_sym;
                        if *tick == 0 {
                            let _ = writeln!(
                                self.body,
                                "  {me}p = getelementptr i8, ptr @{sym}, i64 {idx}\n  store i8 1, ptr {me}p, align 1"
                            );
                        } else {
                            let _ = writeln!(
                                self.body,
                                "  {me}p = getelementptr i8, ptr @{sym}, i64 {idx}\n  {me}v = load i8, ptr {me}p, align 1\n  {me}i = add i8 {me}v, 1\n  {me}s = icmp eq i8 {me}v, -1\n  {me}n = select i1 {me}s, i8 -1, i8 {me}i\n  store i8 {me}n, ptr {me}p, align 1\n  call void @tcir_cov_tick(i64 {tick})"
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
                    Op::Dos { .. } | Op::DosDue | Op::SegBase(_) => {
                        if self.r.real {
                            self.real_dos_op(&me, op);
                        } else {
                            self.dos_op(&me, op);
                        }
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
                        } else if self.vga_may_hit(*addr, u32::from(*size)) {
                            let t = ["", "i8", "i16", "", "i32"][*size as usize];
                            self.vga_load_scalar(*addr, *size, &me, "", "", "");
                            let old = if *size == 4 {
                                format!("  {me} = add i32 {me}l, 0")
                            } else {
                                format!("  {me} = zext {t} {me}l to i32")
                            };
                            let _ = writeln!(self.body, "{old}\n  {me}c = icmp eq i32 {me}, {e}");
                            self.vga_store_on(*addr, *size, &me, &n);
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
                            let a = self.fold_i32(&a, &format!("{me}af"));
                            let _ = writeln!(
                                self.body,
                                "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a"
                            );
                            self.emit_guest_load(
                                v,
                                *addr,
                                &format!("{me}p"),
                                t,
                                *size,
                                "",
                                "",
                                "",
                                &format!("{me}l"),
                            );
                            let _ = writeln!(
                                self.body,
                                "{old}\n{new}\n  {me}c = icmp eq i32 {me}, {e}"
                            );
                            self.store_on(v, *addr, &me, t, *size);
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
                        } else if self.vga_may_hit(*addr, 8) {
                            self.vga_load_i64(*addr, &me, &format!("{me}t"), false, "", "", "");
                            let _ = writeln!(self.body, "  {me}c = icmp eq i64 {me}t, {me}e");
                            self.vga_store_on(*addr, 8, &me, &format!("{me}n"));
                        } else {
                            let a = self.fold_i32(&a, &format!("{me}af"));
                            let _ = writeln!(
                                self.body,
                                "  {me}a = zext i32 {a} to i64\n  {me}p = getelementptr i8, ptr %mem, i64 {me}a"
                            );
                            self.emit_guest_load(
                                v,
                                *addr,
                                &format!("{me}p"),
                                "i64",
                                8,
                                "",
                                "",
                                "",
                                &format!("{me}t"),
                            );
                            let _ = writeln!(self.body, "  {me}c = icmp eq i64 {me}t, {me}e");
                            self.store_on(v, *addr, &me, "i64", 8);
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
                    // The front end emits both halves of FISTP m64 together.
                    Op::X87(X87::St0I64Hi)
                        if v > 0 && matches!(b.ops[v - 1], Op::X87(X87::St0I64Lo)) =>
                    {
                        let lo = self.val(v as V - 1);
                        let _ = writeln!(
                            self.body,
                            "  {me}h = lshr i64 {lo}k, 32\n  {me} = trunc i64 {me}h to i32"
                        );
                    }
                    Op::X87(x) => self.x87(x, &me),
                    Op::Sd(x) => self.sd(x, &me),
                    Op::Select(_, a, _) if converted == Some(v) => {
                        let _ = writeln!(self.body, "  {me} = add i32 {}, 0", self.val(*a));
                    }
                    // minss, maxss and a lane of minps, maxps (front.rs: a select between the two
                    // operands of their own ordered less-than): a select of the singles, not of
                    // their bits. That is one min or max instruction where the target has x86's
                    // (the source for a NaN or two zeros), a compare and a select of floats
                    // elsewhere; a select of the bits is a compare and a conditional move after
                    // both operands went to general registers.
                    Op::Select(c, a, bb)
                        if matches!(b.ops[*c as usize], Op::Bin(Bin::FLt, p, q)
                        if (p, q) == (*a, *bb) || (p, q) == (*bb, *a)) =>
                    {
                        let (c, a, bb) = (self.val(*c), self.val(*a), self.val(*bb));
                        let _ = writeln!(
                            self.body,
                            "  {me}c = icmp ne i32 {c}, 0\n  {me}fa = bitcast i32 {a} to float\n  {me}fb = bitcast i32 {bb} to float\n  {me}fr = select i1 {me}c, float {me}fa, float {me}fb\n  {me} = bitcast float {me}fr to i32"
                        );
                    }
                    Op::Select(c, a, bb) => {
                        let (a, bb) = (self.val(*a), self.val(*bb));
                        self.emit_cond_i1(*c, &me);
                        let _ = writeln!(self.body, "  {me} = select i1 {me}c, i32 {a}, i32 {bb}");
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
                            break 'op;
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
                                    DivPart::Quot => {
                                        format!("{common}  {me} = trunc i64 {me}q to i32")
                                    }
                                    DivPart::Rem => {
                                        format!("{common}  {me} = trunc i64 {me}r to i32")
                                    }
                                    DivPart::Ok => format!(
                                        "{common}  {me}t = trunc i64 {me}q to i32\n  {me}b = sext i32 {me}t to i64\n  {me}f = icmp eq i64 {me}b, {me}q\n  {me}nz = icmp ne i32 {d}, 0\n  {me}k = and i1 {me}f, {me}nz\n  {me} = zext i1 {me}k to i32"
                                    ),
                                }
                            }
                        };
                        let _ = writeln!(self.body, "{w}");
                    }
                    Op::Load128(addr) | Op::Store128(addr, _) => {
                        let vol = self.guest_volatile();
                        let tag = self.frame.of(v);
                        if self.vga_may_hit(*addr, 16) {
                            if let Op::Store128(_, lanes) = op {
                                let values = lanes.map(|v| self.val(v));
                                let vec = pack_lanes(&mut self.body, &format!("{me}lane"), &values);
                                self.vga_store_v4i32(*addr, &vec, &me, vol, &tag);
                            } else {
                                let ro = self.ro_load_tag(*addr, 16);
                                self.vga_load_v4i32(*addr, &me, vol, &tag, &ro);
                                let _ = writeln!(
                                    self.body,
                                    "  {me} = extractelement <4 x i32> {me}v, i32 0"
                                );
                            }
                        } else {
                            let p = self.wide_ptr(*addr, &me);
                            if let Op::Store128(_, lanes) = op {
                                let values = lanes.map(|v| self.val(v));
                                let vec = pack_lanes(&mut self.body, &format!("{me}lane"), &values);
                                self.emit_guest_store(
                                    v,
                                    *addr,
                                    &p,
                                    "<4 x i32>",
                                    &vec,
                                    16,
                                    vol,
                                    &tag,
                                );
                            } else {
                                let ro = self.ro_load_tag(*addr, 16);
                                self.emit_guest_load(
                                    v,
                                    *addr,
                                    &p,
                                    "<4 x i32>",
                                    16,
                                    vol,
                                    &tag,
                                    ro,
                                    &format!("{me}v"),
                                );
                                let _ = writeln!(
                                    self.body,
                                    "  {me} = extractelement <4 x i32> {me}v, i32 0"
                                );
                            }
                        }
                    }
                    Op::Store64(addr, lanes) => {
                        let values = lanes.map(|v| self.val(v));
                        let vec = pack_lanes(&mut self.body, &format!("{me}lane"), &values);
                        if let Some(slot) = self.frame.promoted(v) {
                            let _ = writeln!(
                                self.body,
                                "  {me}w = bitcast <2 x i32> {vec} to i64\n  store i64 {me}w, ptr %fslot_{}, align 8",
                                slot.id
                            );
                            if slot.needs_init_flag {
                                let _ = writeln!(
                                    self.body,
                                    "  store i1 true, ptr %finit_{}, align 1",
                                    slot.id
                                );
                            }
                        } else if self.vga_may_hit(*addr, 8) {
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            let _ = writeln!(self.body, "  {me}w = bitcast <2 x i32> {vec} to i64");
                            self.vga_store_i64(*addr, &format!("{me}w"), &me, true, vol, &tag);
                        } else {
                            let p = self.wide_ptr(*addr, &me);
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            self.emit_guest_store(v, *addr, &p, "<2 x i32>", &vec, 8, vol, &tag);
                        }
                    }
                    Op::Load64(addr) => {
                        if let Some(slot) = self.frame.promoted(v) {
                            let _ = writeln!(
                                self.body,
                                "  {me}w = load i64, ptr %fslot_{}, align 8\n  {me}v = bitcast i64 {me}w to <2 x i32>\n  {me} = extractelement <2 x i32> {me}v, i32 0",
                                slot.id
                            );
                        } else if self.vga_may_hit(*addr, 8) {
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            let ro = self.ro_load_tag(*addr, 8);
                            self.vga_load_i64(*addr, &me, &format!("{me}w"), true, vol, &tag, &ro);
                            let _ = writeln!(
                                self.body,
                                "  {me}v = bitcast i64 {me}w to <2 x i32>\n  {me} = extractelement <2 x i32> {me}v, i32 0"
                            );
                        } else {
                            let p = self.wide_ptr(*addr, &me);
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            let ro = self.ro_load_tag(*addr, 8);
                            self.emit_guest_load(
                                v,
                                *addr,
                                &p,
                                "<2 x i32>",
                                8,
                                vol,
                                &tag,
                                ro,
                                &format!("{me}v"),
                            );
                            let _ = writeln!(
                                self.body,
                                "  {me} = extractelement <2 x i32> {me}v, i32 0"
                            );
                        }
                    }
                    Op::Load { size, signed, addr } => {
                        if self.r.real {
                            self.real_load(&me, *size, *signed, *addr);
                            break 'op;
                        }
                        if let Some(sig) = self.values
                            && self.bi == sig.entry
                            && let Some(arg) = sig.words.iter().position(|&op| op == Some(v))
                        {
                            self.load_argument(&me, *addr, *size, arg);
                            break 'op;
                        }
                        let t = ["", "i8", "i16", "", "i32"][*size as usize];
                        if let Some(slot) = self.frame.promoted(v) {
                            let _ = writeln!(
                                self.body,
                                "  {me}l = load {t}, ptr %fslot_{}, align {}",
                                slot.id, slot.size
                            );
                        } else if self.vga_may_hit(*addr, u32::from(*size)) {
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            let ro = self.ro_load_tag(*addr, u32::from(*size));
                            self.vga_load_scalar(*addr, *size, &me, vol, &tag, &ro);
                        } else {
                            let p = self.guest_ptr(*addr, &me, false);
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            let ro = self.ro_load_tag(*addr, u32::from(*size));
                            self.emit_guest_load(
                                v,
                                *addr,
                                &p,
                                t,
                                *size,
                                vol,
                                &tag,
                                ro,
                                &format!("{me}l"),
                            );
                        }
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
                    Op::Store { size, addr, val } => {
                        if self.r.real {
                            self.real_store(&me, *size, *addr, *val);
                            break 'op;
                        }
                        let t = ["", "i8", "i16", "", "i32"][*size as usize];
                        let x = self.val(*val);
                        if let Some(slot) = self.frame.promoted(v) {
                            if *size == 4 {
                                let _ = writeln!(
                                    self.body,
                                    "  store i32 {x}, ptr %fslot_{}, align 4",
                                    slot.id
                                );
                            } else {
                                let _ = writeln!(
                                    self.body,
                                    "  {me}t = trunc i32 {x} to {t}\n  store {t} {me}t, ptr %fslot_{}, align {}",
                                    slot.id, slot.size
                                );
                            }
                            if slot.needs_init_flag {
                                let _ = writeln!(
                                    self.body,
                                    "  store i1 true, ptr %finit_{}, align 1",
                                    slot.id
                                );
                            }
                        } else if self.vga_may_hit(*addr, u32::from(*size)) {
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            self.vga_store_scalar(*addr, *size, &x, &me, vol, &tag);
                        } else {
                            let p = self.guest_ptr(*addr, &me, false);
                            let vol = self.guest_volatile();
                            let tag = self.frame.of(v);
                            if *size == 4 {
                                self.emit_guest_store(v, *addr, &p, "i32", &x, 4, vol, &tag);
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
                                let _ = writeln!(self.body, "  {me}t = trunc i32 {x} to {t}");
                                self.emit_guest_store(
                                    v,
                                    *addr,
                                    &p,
                                    t,
                                    &format!("{me}t"),
                                    *size,
                                    vol,
                                    &tag,
                                );
                            }
                        }
                    }
                    Op::Spin(true) => {
                        let _ = writeln!(self.body, "  call void @tcir_spin()");
                    }
                    Op::Barrier => {
                        if self.row.is_some_and(|row| !row.depth_checked) && !self.r.dos {
                            // Native unchecked rows fold the loop barrier into the block's
                            // attention poll (`emit_attention_poll` emits the compiler fence and
                            // polls `ctx.attention`, which serves `ATTN_SUSPEND` without a second
                            // load/branch per iteration).
                            debug_assert!(self.polled.contains(&self.bi));
                        } else {
                            // Rust mode's `runtime::loop_barrier()`: compiler_fence, then one
                            // relaxed load and a cold call that returns. Nothing is spilled for
                            // it: the hook reads no guest CPU state (winapi gil.rs safepoint), as
                            // in Rust mode.
                            let (go, sp) = (self.fresh("bag"), self.fresh("bas"));
                            let load = self.shared_load(Shared::Requests);
                            let _ = writeln!(
                                self.body,
                                "  fence syncscope(\"singlethread\") seq_cst\n  {me}q = {load}\n  {me}z = icmp eq i32 {me}q, 0\n  br i1 {me}z, label %{go}, label %{sp}, !prof !5"
                            );
                            self.label(sp);
                            let bar_plan = self.frame.barrier_plan(v);
                            self.materialize_slots(bar_plan.spill, &format!("{}bs", &me[1..]));
                            let _ = writeln!(self.body, "  call void @tcir_safepoint()");
                            self.reload_slots(bar_plan.reload, &format!("{}br", &me[1..]));
                            let _ = writeln!(self.body, "  br label %{go}");
                            self.label(go);
                        }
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
                    // irsimd: sqrtss.
                    Op::F32Sqrt(x) => {
                        if let Some(&li) = self.fold.f32_loads.get(&(v, *x)) {
                            self.emit_folded_f32(li, &format!("{me}f"));
                        } else {
                            let x = self.val(*x);
                            let _ = writeln!(self.body, "  {me}f = bitcast i32 {x} to float");
                        }
                        let _ = writeln!(
                            self.body,
                            "  {me}q = call float @llvm.sqrt.f32(float {me}f)\n  {me} = bitcast float {me}q to i32"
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
                        let _ = writeln!(self.body, "  call void @tcir_ldmxcsr(ptr %st, i32 {x})");
                    }
                    Op::Stmxcsr => {
                        let _ = writeln!(self.body, "  {me} = call i32 @tcir_stmxcsr(ptr %st)");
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
                        // operations touch nothing else of it), and the registers in the image
                        // (vec_state's events).
                        let a = self.val(*a);
                        let tag = &me[1..];
                        self.spill_fpu(&format!("{tag}fo"));
                        self.vec_out();
                        let _ = writeln!(
                            self.body,
                            "  call void @tcir_fpu_image(ptr %st, i32 {}, i32 {a})",
                            k.code()
                        );
                        self.reload_fcc(&format!("{tag}rfcc"));
                        if let Some(d) = self.depth {
                            let after = match k {
                                FpuImage::Save(_) => 0,
                                FpuImage::Bld | FpuImage::Xtract => d + 1,
                                FpuImage::Bstp => d.saturating_sub(1),
                                _ => d,
                            };
                            self.bad_depth |= after > 8
                                || d == 0 && matches!(k, FpuImage::Xtract | FpuImage::Bstp);
                            self.depth = Some(after);
                            exchange(&mut self.body, after, true, &format!("{tag}fi"));
                        }
                    }
                    Op::DivError {
                        bad,
                        y,
                        op,
                        at,
                        next,
                        state,
                    } => {
                        if self.r.real {
                            merged_until =
                                self.real_div_error(&me, v, end, *bad, *y, *op, *at, *next, state);
                            break 'op;
                        }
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
                            self.dispatch_state(false);
                        }
                        // A notice an fldcw before it owes goes first, as before a call.
                        let tag = &me[1..];
                        let div_plan = self.frame.div_plan(v);
                        self.materialize_slots(div_plan.spill, &format!("{tag}dfs"));
                        self.spill_fpu(&format!("{tag}do"));
                        self.vec_leave();
                        // Mark only the exceptional call site cold. This keeps
                        // the common declaration and its cache keys unchanged.
                        let (at, next) = (*at as i32, *next as i32);
                        let _ = writeln!(
                            self.body,
                            "  {me}r = call i32 @tcir_divide_error(ptr %st, i32 {at}, i32 {next}, i32 {y}, i32 {op}) cold"
                        );
                        if private {
                            self.dispatch_state(true);
                        }
                        let _ = writeln!(
                            self.body,
                            "  {me}u = icmp ne i32 {me}r, {next}\n  br i1 {me}u, label %{unw}, label %{back}"
                        );
                        // Unwinding: the runtime holds the state at the instruction (issue 2433).
                        self.label(unw);
                        if self.row.is_some() {
                            self.leave_at(&format!("{me}r"));
                        } else {
                            self.ret_tc(EXIT_UNWIND, &format!("{me}r"));
                        }
                        self.label(back);
                        self.emit_tso_reload();
                        self.reload_slots(div_plan.reload, &format!("{tag}dfr"));
                        self.vec_back();
                        self.reload_fcc(&format!("{tag}rfcc"));
                        if let Some(d) = self.depth {
                            exchange(&mut self.body, d, true, &format!("{tag}di"));
                        }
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
                            if c != bad || *loaded as usize != merged_until || *value as usize >= v
                            {
                                break;
                            }
                            let old = if *off == S_FLAGS
                                && self.tc.is_some()
                                && division::masked_flags(
                                    &self.r.blocks[self.bi].ops,
                                    (merged_until + 1) as V,
                                ) {
                                if self.vmask == 0
                                    && !self.polled.contains(&self.bi)
                                    && matches!(ops[*value as usize], Op::Param(P_FLAGS))
                                {
                                    self.div_merges.insert(self.bi);
                                    format!("%b{}_preserved", self.bi)
                                } else {
                                    // Do not keep flag packing live on a successful divide
                                    // solely for this PHI. The handler gets the full word.
                                    self.val(
                                        division::preserved_part(ops, *value).unwrap_or(*value),
                                    )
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
                        // x86-64: the instruction itself, as the original runs it, when the
                        // direction is up and neither range runs past the guest's 4 GiB (the
                        // host's string instruction copies element by element as the guest's
                        // does, overlap included). Only esi, edi and ecx change, and they are
                        // what comes back from the state after it (Fe::rep_bulk).
                        // Not in a DOS program: its es and ds have a selector's base, and a copy
                        // into the frame buffer is counted (the runtime's dos::copied).
                        // Not under Addresses::Folded: string ops must fold and check 512 MiB
                        // fold-boundary contiguity via runtime's tcir_rep_movs/tcir_rep_stos.
                        let join = self.native_sse
                            && !(self.r.dos || self.r.real)
                            && !self.addresses.is_folded()
                            && (!*movs || *seg == 3);
                        let (host, call, done) =
                            (self.fresh("reph"), self.fresh("repc"), self.fresh("repd"));
                        if join {
                            let [a, c, s, d, f] =
                                [0, 1, 4, 5, P_FLAGS as usize].map(|k| self.val(state[k]));
                            let sfx = match size {
                                1 => "b",
                                2 => "w",
                                _ => "l",
                            };
                            let _ = writeln!(
                                self.body,
                                "  {me}df = and i32 {f}, 1024\n  {me}up = icmp eq i32 {me}df, 0\n  {me}c = zext i32 {c} to i64\n  {me}len = mul i64 {me}c, {size}\n  {me}d = zext i32 {d} to i64\n  {me}de = add i64 {me}d, {me}len\n  {me}dk = icmp ule i64 {me}de, 4294967296\n  {me}k0 = and i1 {me}up, {me}dk"
                            );
                            let ok = if *movs {
                                let _ = writeln!(
                                    self.body,
                                    "  {me}s = zext i32 {s} to i64\n  {me}se = add i64 {me}s, {me}len\n  {me}sk = icmp ule i64 {me}se, 4294967296\n  {me}k1 = and i1 {me}k0, {me}sk"
                                );
                                format!("{me}k1")
                            } else {
                                format!("{me}k0")
                            };
                            let _ =
                                writeln!(self.body, "  br i1 {ok}, label %{host}, label %{call}");
                            self.label(host);
                            let _ = writeln!(
                                self.body,
                                "  {me}pd = getelementptr i8, ptr %mem, i64 {me}d\n  {me}l32 = trunc i64 {me}len to i32\n  {me}nd = add i32 {d}, {me}l32"
                            );
                            if *movs {
                                let _ = writeln!(
                                    self.body,
                                    "  {me}ps = getelementptr i8, ptr %mem, i64 {me}s\n  {me}r = call {{ ptr, ptr, i64 }} asm sideeffect \"rep movs{sfx}\", \"={{di}},={{si}},={{cx}},0,1,2,~{{memory}},~{{dirflag}},~{{fpsr}},~{{flags}}\"(ptr {me}pd, ptr {me}ps, i64 {me}c)\n  {me}ns = add i32 {s}, {me}l32"
                                );
                                self.store_state(param_off(4), &format!("{me}ns"));
                            } else {
                                let (t, v) = match size {
                                    1 => ("i8", format!("{me}a8")),
                                    2 => ("i16", format!("{me}a8")),
                                    _ => ("i32", a.clone()),
                                };
                                if *size != 4 {
                                    let _ = writeln!(self.body, "  {me}a8 = trunc i32 {a} to {t}");
                                }
                                let _ = writeln!(
                                    self.body,
                                    "  {me}r = call {{ ptr, i64 }} asm sideeffect \"rep stos{sfx}\", \"={{di}},={{cx}},0,1,{{ax}},~{{memory}},~{{dirflag}},~{{fpsr}},~{{flags}}\"(ptr {me}pd, i64 {me}c, {t} {v})"
                                );
                            }
                            self.store_state(param_off(5), &format!("{me}nd"));
                            self.store_state(param_off(1), "0");
                            let _ = writeln!(self.body, "  br label %{done}");
                            self.label(call);
                        }
                        // The helper reads the CPU, and so does a fault in it.
                        for (j, &x) in state.iter().enumerate() {
                            let s = self.val(x);
                            self.store_state(param_off(j as u32), &s);
                        }
                        let _ = if *movs {
                            writeln!(
                                self.body,
                                "  call void @tcir_rep_movs(ptr %st, i32 {size}, i32 {seg})"
                            )
                        } else {
                            writeln!(self.body, "  call void @tcir_rep_stos(ptr %st, i32 {size})")
                        };
                        if join {
                            let _ = writeln!(self.body, "  br label %{done}");
                            self.label(done);
                        }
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
                            self.dispatch_state(false);
                        }
                        self.body += "  call void @tcir_spin()\n";
                        if private {
                            self.dispatch_state(true);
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
                        self.emit_tso_reload();
                    }
                    Op::Ext { target, state } => {
                        for (j, &x) in state.iter().enumerate() {
                            let s = self.val(x);
                            self.store_state(param_off(j as u32), &s);
                        }
                        let t = self.val(*target);
                        let _ = writeln!(self.body, "  {me} = call i32 @jit_ext(ptr %st, i32 {t})");
                        self.emit_tso_reload();
                    }
                    Op::BrIf(c, t) => {
                        self.emit_cond_i1(*c, &me);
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
                        self.branch_if(&format!("{me}c"), t);
                    }
                    Op::Br(t) => self.target(t),
                    Op::Call(c) => {
                        if self.tc.is_some() {
                            self.call_tc(c, &me);
                            break 'op;
                        }
                        let Some(cont) = c.cont else {
                            self.exit(&c.exit);
                            break 'op;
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
            if ranges::ZextPlan::def_eligible(op) {
                self.maybe_emit_def_zext(v as V, &me);
            }
        }
        self.fold = saved_fold;
    }

    fn declare(&mut self, d: String) {
        self.decls.push(d);
    }

    /// A private callback shared by dead and carry-only users keeps CF
    /// on both. Only the latter can observe it. Apply the same mask on
    /// edges into a merged RET as on a local flag result.
    fn return_flags_mask(&self) -> i32 {
        !division::ARITHMETIC_FLAGS as i32 | i32::from(self.carry_returns.contains(&self.r.pc))
    }

    fn dead_return(&self, c: &Call, pc: u32) -> Option<u32> {
        if self.is_pointer_flag_call(c.exit.at) {
            return None;
        }
        let hooked = self
            .by_pc
            .is_some_and(|m| m.get(&pc).is_some_and(|r| r.hooked));
        let dead = !hooked && c.flags_dead && self.dead_returns.is_some_and(|s| s.contains(&pc));
        let carry =
            !hooked && self.private_regs && c.flags_carry_only && self.carry_returns.contains(&pc);
        (c.cont.is_some() && (dead || carry)).then_some(c.exit.next)
    }

    /// tc's call: the state to `%st`, the return address pushed, the callee run on `%st`; back
    /// at the return address, on in `cont` (or out at it), anywhere else out with that address.
    fn call_tc(&mut self, c: &Call, me: &str) {
        if self.row.is_some() {
            return self.call_registers(c, me);
        }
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
            || self.leaves.iter().any(|r| r.pc == self.r.pc)
                && leaf::guarded_body(self.r, true, &|t| self.ret_pop(t));
        let nested = guarded && leaf::guarded(self.r, &|t| self.ret_pop(t));
        let inline = target
            .filter(|_| !guarded && self.tail.is_none())
            .and_then(|pc| self.leaves.iter().copied().find(|r| r.pc == pc));
        // Only bypass the C entry when it is the wrapper for the exact
        // non-split primary definition in this translation. Resume PCs,
        // counters, skipped frames and unresolved entries keep their shims.
        let primary = target
            .filter(|_| !guarded && self.tail.is_none() && inline.is_none())
            .and_then(|pc| direct_entry(pc, self.by_pc, self.tc));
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
        let ptr_flag_call = target.is_none() && self.is_pointer_flag_call(c.exit.at);
        let callback = self.forward_callbacks
            && !ptr_flag_call
            && !self.indirect.is_empty()
            && c.cont.is_some()
            && !nested
            && target.is_none()
            && self.tail.is_none();
        let fast = primary.and_then(|r| self.fast_call.filter(|s| s.signature.pc == r.pc));
        let kept = self.vec.is_some_and(|f| f.kept(self.bi));
        // A call `Flow` thinks leaves the registers alone has to be one of these: the copies
        // stay as they are across it.
        assert!(
            !kept || integer || fast.is_some(),
            "{:x}: kept call",
            self.r.pc
        );
        // By the whole function, as `forwardable` and `dirty_params` go: a block without vector
        // state has `vmask` 0 in any function.
        let conditional = vec_mask(self.r) == 0
            && c.cont.is_some()
            && inline.is_some_and(|r| leaf::guarded_regs(r, self.leaves, &|t| self.ret_pop(t)));
        let forward = (self.can_forward && (integer || conditional)) || callback;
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
            // `call_primary` sets the flags a primary entry gets. Only a
            // rejected call or dispatch fallback needs the guest flags at CALL.
            self.commit_masked(&c.exit.state, !(1 << P_FLAGS | overwritten));
        } else if c.exit.flags == 0 && !self.writes_direction {
            self.commit_masked(&c.exit.state, !(1 << P_FLAGS));
        } else {
            self.commit_state(&c.exit.state);
        }
        let next = c.exit.next as i32;
        let esp = self.val(c.exit.state[6]);
        let _ = writeln!(self.body, "  {me}sp = sub i32 {esp}, 4");
        let slot = self.return_slot(c.exit.state[6], &me);
        if self.vga_planar {
            self.vga_store_raw_u32(
                &format!("{me}sp"),
                &next.to_string(),
                &format!("{me}ret"),
                &slot,
            );
        } else {
            let _ = writeln!(
                self.body,
                "  store i32 {next}, ptr {slot}, align 1, !tbaa !4"
            );
        }
        if fast.is_none() {
            self.store_state(param_off(6), &format!("{me}sp"));
        }
        self.spill_fpu(&me[1..]);
        self.vec_out();
        if ptr_flag_call {
            self.store_ret_flags_esp("0");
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
            self.call_primary(
                me,
                leaf.pc,
                c,
                returns || leaf::guarded(leaf, &|t| self.ret_pop(t)),
                expected,
                0,
            );
        } else if let Some(r) = primary {
            self.invalidate_indirect();
            let expected = self.dead_return(c, r.pc);
            if r.pc != self.r.pc {
                self.declare(if expected.is_some() {
                    format!(
                        "declare dso_local i64 @t_{:x}_ret(ptr, ptr, i32, i64)",
                        r.pc
                    )
                } else {
                    format!("declare dso_local i64 @t_{:x}(ptr, ptr, i32)", r.pc)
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
            let callee = match direct {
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
                self.dispatch_state(false);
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
            } else {
                let args_s = format!("ptr %st, i32 {t}");
                self.fn_rec.call_from_args(&callee, &args_s);
                if callee == "tcir_dispatch" {
                    self.fn_rec.hand_str(&t);
                }
                let _ = writeln!(self.body, "  {me}r = call i32 @{callee}({args_s})");
            }
            if private {
                self.dispatch_state(true);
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
        self.vec_leave();
        if let Some(plan) = self.self_loop {
            plan.leaf_redirect(self, me);
        }
        self.ret_tc(EXIT_UNWIND, &format!("{me}r"));
        self.label(go);
        self.emit_tso_reload();
        match c.cont {
            Some(cont) => {
                self.reload_fcc(&format!("{}rfcc", &me[1..]));
                if let Some(depths) = self.depths {
                    exchange(
                        &mut self.body,
                        depths[&self.r.blocks[cont as usize].pc],
                        true,
                        &format!("{}back", &me[1..]),
                    );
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
                if ptr_flag_call {
                    self.check_ret_flags_esp(c.exit.at, &args[6]);
                }
                if self.tail.is_some() {
                    // Only the normal return reaches here. The outer epilogue
                    // will compute its flags from its own pre-cleanup ESP.
                    let _ = writeln!(self.body, "  %outer_sp = add i32 {}, %bytes", args[6]);
                    args[6] = "%outer_sp".into();
                }
                self.edge(cont, args);
            }
            None => {
                if ptr_flag_call {
                    let post_esp = self.load_state(param_off(6));
                    self.check_ret_flags_esp(c.exit.at, &post_esp);
                }
                match self.chunk_target(c.exit.next) {
                    Some(chunk) if c.after == EXIT_CHUNK => self.chunk_jump(chunk, c.exit.next),
                    _ => self.ret_tc(c.after, &format!("{next}")),
                }
            }
        }
    }

    pub(super) fn is_pointer_flag_call(&self, at: u32) -> bool {
        self.pointer_flag_calls.is_some_and(|m| m.contains(&at))
    }

    pub(super) fn store_ret_flags_esp(&mut self, val: &str) {
        let p = self.fresh("rfe");
        let off = runtime::exit_kind::RET_FLAGS_ESP_OFF;
        let _ = writeln!(
            self.body,
            "  %{p} = getelementptr i8, ptr %st, i64 {off}\n  store i32 {val}, ptr %{p}, align 4, !tbaa !2"
        );
    }

    pub(super) fn check_ret_flags_esp(&mut self, call_at: u32, esp: &str) {
        let p = self.fresh("rfp");
        let v = self.fresh("rfv");
        let ok = self.fresh("rfok");
        let bad = self.fresh("rfbad");
        let off = runtime::exit_kind::RET_FLAGS_ESP_OFF;
        let _ = writeln!(
            self.body,
            "  %{p} = getelementptr i8, ptr %st, i64 {off}\n  %{v} = load i32, ptr %{p}, align 4, !tbaa !2\n  %{ok}_eq = icmp eq i32 %{v}, {esp}\n  br i1 %{ok}_eq, label %{ok}, label %{bad}, !prof !5"
        );
        self.label(bad);
        let _ = writeln!(
            self.body,
            "  call void @tcir_ret_flags_trap(ptr %st, i32 {}, i32 {esp})\n  unreachable",
            call_at as i32
        );
        self.label(ok);
    }
}

pub fn emit(out: &mut String, r: &Region) {
    emit_with(
        out,
        r,
        None,
        &mut Decls::default(),
        EntryMode::Normal,
        false,
        &[],
        Links::default(),
        &mut check::FnRecord::default(),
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
/// XMM, MMX and x87 state.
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
        || (S_ST..S_ST + 64).contains(&off)
}

/// The runtime asserts this layout. The condition codes follow the
/// pointer-sized TOP, then the two-byte control word. A pointer GEP
/// uses the build target's width even when tc runs on a different host.
pub const TC_FPU_ST: u32 = 56;
pub const TC_FPU_TOP: u32 = 120;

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

/// Whether the store at `at` of `x` to state offset `off` begins a whole packed result's
/// (or wide load's) dwords into one XMM (4 dwords) or MMX (2 dwords) register: `x` is the
/// result's dword 0, `off` the register's first dword, and the remaining dwords' stores
/// follow with nothing between them but the result's `PackedLane`s. Returns `(nlanes, rest)`.
fn packed_store(ops: &[Op], at: usize, off: u32, x: V) -> Option<(usize, [usize; 3])> {
    let nlanes = if (S_XMM..S_MM).contains(&off) && (off - S_XMM) % 16 == 0 {
        if !matches!(
            ops.get(x as usize),
            Some(Op::Packed { wide: true, op, .. }) if !op.is_mask()
        ) && !matches!(ops.get(x as usize), Some(Op::Load128(_)))
        {
            return None;
        }
        4usize
    } else if (S_MM..S_MM + 64).contains(&off) && (off - S_MM) % 8 == 0 {
        if !matches!(
            ops.get(x as usize),
            Some(Op::Packed { wide: false, op, .. }) if !op.is_mask()
        ) && !matches!(ops.get(x as usize), Some(Op::Load64(_)))
        {
            return None;
        }
        2usize
    } else {
        return None;
    };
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
                if lane as usize == nlanes {
                    return Some((nlanes, rest));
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
        And | Or | Xor | AndN | AddD | SubD | ShlD | ShrD | SarD | PackSD | EqD | GtD | MaskPs => {
            (n, "i32")
        }
        ShlQ | ShrQ | AddQ | SubQ | MaskPd => (n / 2, "i64"),
        AddUW | AvgW | EqW | GtW | PackSS | PackUS | MaddW | UnpackW(_) | ShufW(..) | MulLW
        | MulHW | MulHUW | AddW | SubW | AddSW | SubSW | SubUW | MaxSW | MinSW | ShlW | ShrW
        | SarW => (2 * n, "i16"),
        AddB | SubB | AddSB | SubSB | AddUB | SubUB | AvgB | MinUB | MaxUB | EqB | GtB
        | UnpackB(_) | SadB | MaskB => (4 * n, "i8"),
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
            if op == SqrtPs {
                let _ = writeln!(s, "  {me}r = call {t} @llvm.sqrt.v4f32({t} {q})");
            } else {
                let _ = writeln!(s, "  {me}r = f{f} {t} {p}, {q}");
            }
        }
        // Each lane's sign as one bit: movmskps, movmskpd and pmovmskb to x86-64, the bitmask
        // operations to wasm, and a compare's own bits when `b` is a compare's result.
        MaskPs | MaskPd | MaskB => {
            let _ = writeln!(
                s,
                "  {me}c = icmp slt {t} {q}, zeroinitializer\n  {me}k = bitcast <{m} x i1> {me}c to i{m}\n  {me} = zext i{m} {me}k to i32"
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
        // forms above). Elsewhere the scalar forms' own steps on four lanes: saturation, and the
        // indefinite for a NaN and for 2^31 or more.
        CvtPs2Dq(near) if native_sse => {
            let f = if near { "cvtps2dq" } else { "cvttps2dq" };
            let _ = writeln!(s, "  {me}r = call {dv} @llvm.x86.sse2.{f}({t} {q})");
            rt = dv.clone();
        }
        CvtPs2Dq(near) => {
            let r = if near {
                let _ = writeln!(s, "  {me}e = call {t} @llvm.roundeven.v4f32({t} {q})");
                format!("{me}e")
            } else {
                q.clone()
            };
            let two31 = format!("float 0x{:016X}", 2147483648.0f64.to_bits());
            let _ = writeln!(
                s,
                "  {me}k = call {dv} @llvm.fptosi.sat.v4i32.v4f32({t} {r})\n  {me}o = fcmp olt {t} {q}, <{}>\n  {me}r = select <4 x i1> {me}o, {dv} {me}k, {dv} {}",
                [two31.as_str(); 4].join(", "),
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
        ShufW(hi, imm) => {
            let sel = mask(m, &|i| {
                let half = if hi { 4 } else { 0 };
                if i >= half && i < half + 4 {
                    half + ((imm as usize >> (2 * (i - half))) & 3)
                } else {
                    i
                }
            });
            let _ = writeln!(s, "  {me}r = shufflevector {t} {q}, {t} poison, {sel}");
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
        MaddW if native_sse && !wide => {
            // SSE2 pmaddwd on padded 128-bit operands; upper lanes don't interact with lanes 0..2.
            rt = dv.clone();
            let _ = writeln!(
                s,
                "  {me}pa = shufflevector {t} {p}, {t} poison, <8 x i32> <i32 0, i32 1, i32 2, i32 3, i32 poison, i32 poison, i32 poison, i32 poison>\n  {me}pb = shufflevector {t} {q}, {t} poison, <8 x i32> <i32 0, i32 1, i32 2, i32 3, i32 poison, i32 poison, i32 poison, i32 poison>\n  {me}pm = call <4 x i32> @llvm.x86.sse2.pmadd.wd(<8 x i16> {me}pa, <8 x i16> {me}pb)\n  {me}r = shufflevector <4 x i32> {me}pm, <4 x i32> poison, <2 x i32> <i32 0, i32 1>"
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

/// `%st` for the GPRs and flags, `%vst` for st[0..8], `%vs` for the rest.
fn tc_base(off: u32) -> (&'static str, u32) {
    if off == S_FTOP {
        ("%st", TC_FPU_TOP)
    } else if off == S_FCC {
        ("%fccb", 0)
    } else if off == S_FCW {
        ("%fccb", 2)
    } else if (S_ST..S_ST + 64).contains(&off) {
        ("%vst", off - S_ST)
    } else if (S_XMM..S_MM).contains(&off) {
        ("%vx", off - S_XMM)
    } else if (S_MM..S_MM + 64).contains(&off) {
        ("%vs", off - S_MM)
    } else if off >= S_XMM {
        ("%vs", off)
    } else {
        ("%st", off)
    }
}

/// Whether `v` is a 16-bit partial-register write `(prev & 0xffff_0000) | (val & m)`
/// with `m & 0xffff_0000 == 0` (e.g. `fnstsw ax`, `mov ax, ...`). Returns `prev`.
fn lo16_overwrite(ops: &[Op], v: V) -> Option<V> {
    let Op::Bin(Bin::Or, x, y) = ops.get(v as usize)? else {
        return None;
    };
    let hi_part = |u: V| -> Option<V> {
        let Op::Bin(Bin::And, a, b) = ops.get(u as usize)? else {
            return None;
        };
        if matches!(ops.get(*b as usize), Some(Op::Const(0xffff_0000))) {
            Some(*a)
        } else if matches!(ops.get(*a as usize), Some(Op::Const(0xffff_0000))) {
            Some(*b)
        } else {
            None
        }
    };
    let is_lo16 = |u: V| -> bool {
        match ops.get(u as usize) {
            Some(Op::Const(c)) => c & 0xffff_0000 == 0,
            Some(Op::Bin(Bin::And, a, b)) => {
                matches!(ops.get(*a as usize), Some(Op::Const(c)) if c & 0xffff_0000 == 0)
                    || matches!(ops.get(*b as usize), Some(Op::Const(c)) if c & 0xffff_0000 == 0)
            }
            _ => false,
        }
    };
    if let Some(prev) = hi_part(*x)
        && is_lo16(*y)
    {
        Some(prev)
    } else if let Some(prev) = hi_part(*y)
        && is_lo16(*x)
    {
        Some(prev)
    } else {
        None
    }
}

/// Backward liveness returning, per block, the bitmask of GPR parameters (bits 0..8)
/// whose upper 16 bits ARE read on some path while their low 16 bits are NEVER read
/// before being overwritten or masked off with `& ~0xffff`.
fn live_lo16(r: &Region) -> Vec<u8> {
    let nb = r.blocks.len();
    let mut lo = vec![0u8; nb];
    let mut hi = vec![0u8; nb];
    let mut edges: Vec<Vec<(usize, u8, u8)>> = vec![Vec::new(); nb];
    for (bi, b) in r.blocks.iter().enumerate() {
        let ops = &b.ops;
        let param_gpr = |v: V| match ops.get(v as usize) {
            Some(Op::Param(k)) if *k < 8 => Some(*k as u8),
            _ => None,
        };
        for op in ops {
            match op {
                Op::Bin(Bin::And, a, bb) => {
                    let a_hi =
                        matches!(ops.get(*a as usize), Some(Op::Const(c)) if c & 0xffff == 0);
                    let b_hi =
                        matches!(ops.get(*bb as usize), Some(Op::Const(c)) if c & 0xffff == 0);
                    if let Some(k) = param_gpr(*a) {
                        if b_hi {
                            hi[bi] |= 1 << k;
                        } else {
                            lo[bi] |= 1 << k;
                        }
                    }
                    if let Some(k) = param_gpr(*bb) {
                        if a_hi {
                            hi[bi] |= 1 << k;
                        } else {
                            lo[bi] |= 1 << k;
                        }
                    }
                }
                Op::Br(Target::Block(e)) => {
                    if let Some(p) = &e.poll {
                        if let Some(k) = param_gpr(p.pc) {
                            lo[bi] |= 1 << k;
                        }
                        for &v in &p.state {
                            if let Some(k) = param_gpr(v) {
                                lo[bi] |= 1 << k;
                            }
                        }
                    }
                    for (j, &v) in e.args.iter().enumerate() {
                        if let Some(k) = param_gpr(v) {
                            if j < 8 {
                                edges[e.to as usize].push((bi, j as u8, k));
                            } else {
                                lo[bi] |= 1 << k;
                            }
                        }
                    }
                }
                Op::BrIf(c, Target::Block(e)) => {
                    if let Some(k) = param_gpr(*c) {
                        lo[bi] |= 1 << k;
                    }
                    if let Some(p) = &e.poll {
                        if let Some(k) = param_gpr(p.pc) {
                            lo[bi] |= 1 << k;
                        }
                        for &v in &p.state {
                            if let Some(k) = param_gpr(v) {
                                lo[bi] |= 1 << k;
                            }
                        }
                    }
                    for (j, &v) in e.args.iter().enumerate() {
                        if let Some(k) = param_gpr(v) {
                            if j < 8 {
                                edges[e.to as usize].push((bi, j as u8, k));
                            } else {
                                lo[bi] |= 1 << k;
                            }
                        }
                    }
                }
                _ => {
                    inputs(op, |v| {
                        if let Some(k) = param_gpr(v) {
                            lo[bi] |= 1 << k;
                        }
                    });
                }
            }
        }
    }
    for live in [&mut lo, &mut hi] {
        let mut work: Vec<usize> = (0..nb).filter(|&i| live[i] != 0).collect();
        while let Some(to) = work.pop() {
            let mask = live[to];
            for &(pred, dst_reg, src_reg) in &edges[to] {
                if mask & (1 << dst_reg) != 0 && live[pred] & (1 << src_reg) == 0 {
                    live[pred] |= 1 << src_reg;
                    work.push(pred);
                }
            }
        }
    }
    (0..nb).map(|i| hi[i] & !lo[i]).collect()
}

/// Whether `(lo, hi)` are constant words forming a finite double that is
/// exactly representable in IEEE-754 `f32` (e.g. `fldz`, `fld1`, exact powers/halves).
fn exact_f32_const(ops: &[Op], lo: V, hi: V) -> Option<u64> {
    let (&Op::Const(cl), &Op::Const(ch)) = (&ops[lo as usize], &ops[hi as usize]) else {
        return None;
    };
    let bits = (u64::from(ch) << 32) | u64::from(cl);
    let d = f64::from_bits(bits);
    let f = d as f32;
    (d.is_finite() && (f as f64).to_bits() == bits).then_some(bits)
}

/// Def-use narrowing plan for static-depth x87 stack values (`%fs0..%fs7`).
/// Each x87 value node (op def or block-entry slot phi) belongs to a union-find
/// equivalence class. A class narrows to IEEE-754 `float` iff the result cannot
/// differ from `double`: every definition is `m32fp` (`PushF32`), an exact
/// finite `f32` constant, an exact pass-through (`PushSt`/`SetSt`/`Xch`/`Cmov`/
/// `fchs`/`fabs`), or at most one `add`/`sub`/`mul`/`div`/`sqrt` under default
/// round-to-nearest (`rc == 0`) fed only by loaded/exact-constant values and
/// consumed only by `St0F32` (never another arithmetic/sqrt op, a compare, a
/// loop-carried phi, `m64fp`, `fild`, `fistp`, directed rounding, trig, or a
/// CPU stack boundary). Compares (`Com`/`Comi`) may use `float` only when both
/// sides are loaded/exact-constant values.
struct X87F32Plan {
    f32_ops: HashMap<(usize, usize), bool>,
    xch_ops: HashMap<(usize, usize), (bool, bool)>,
    any: bool,
}

impl X87F32Plan {
    fn is_f32(&self, bi: usize, at: usize) -> bool {
        self.f32_ops.get(&(bi, at)).copied().unwrap_or(false)
    }

    fn xch_f32(&self, bi: usize, at: usize) -> Option<(bool, bool)> {
        self.xch_ops.get(&(bi, at)).copied()
    }

    fn any_narrow(&self) -> bool {
        self.any
    }

    fn analyze(
        r: &Region,
        depths: &HashMap<u32, usize>,
        modes: &HashMap<(usize, usize), Option<u32>>,
    ) -> Option<Self> {
        struct Uf {
            parent: Vec<usize>,
            wide: Vec<bool>,
            computed: Vec<bool>,
        }
        impl Uf {
            fn new_node(&mut self, wide: bool) -> usize {
                let id = self.parent.len();
                self.parent.push(id);
                self.wide.push(wide);
                self.computed.push(false);
                id
            }
            fn find(&mut self, mut x: usize) -> usize {
                while self.parent[x] != x {
                    self.parent[x] = self.parent[self.parent[x]];
                    x = self.parent[x];
                }
                x
            }
            fn taint(&mut self, x: usize) {
                let rx = self.find(x);
                self.wide[rx] = true;
            }
            fn union(&mut self, a: usize, b: usize) {
                let (ra, rb) = (self.find(a), self.find(b));
                if ra != rb {
                    self.parent[rb] = ra;
                    self.wide[ra] |= self.wide[rb];
                }
            }
            fn is_f32(&mut self, x: usize) -> bool {
                let r = self.find(x);
                !self.wide[r]
            }
        }

        let nb = r.blocks.len();
        let mut entry_d = Vec::with_capacity(nb);
        let mut uf = Uf {
            parent: Vec::new(),
            wide: Vec::new(),
            computed: Vec::new(),
        };
        let mut phis: Vec<[usize; 8]> = Vec::with_capacity(nb);
        for b in &r.blocks {
            let d = *depths.get(&b.pc)?;
            if d > 8 {
                return None;
            }
            entry_d.push(d);
            let mut row = [0usize; 8];
            for slot in row.iter_mut().take(d) {
                *slot = uf.new_node(false);
            }
            phis.push(row);
        }
        // Any slot live at an external entry comes from the runtime CPU stack (`double`).
        for s in 0..entry_d[0] {
            uf.taint(phis[0][s]);
        }
        for &(_, b) in &r.entries {
            let bi = b as usize;
            if bi < nb {
                for s in 0..entry_d[bi] {
                    uf.taint(phis[bi][s]);
                }
            }
        }

        let mut op_nodes: Vec<((usize, usize), usize)> = Vec::new();
        let mut xch_nodes: Vec<((usize, usize), (usize, usize))> = Vec::new();
        // Directed dataflow edges along which "already produced by a rounding op"
        // propagates without performing another rounding op.
        let mut prop_edges: Vec<(usize, usize)> = Vec::new();
        // `(input_node, class_node)`: if `input_node` can hold a computed value,
        // `class_node`'s equivalence class must remain `double`.
        let mut must_be_loaded: Vec<(usize, usize)> = Vec::new();
        let mut cfg_succs: Vec<Vec<usize>> = vec![Vec::new(); nb];

        for (bi, b) in r.blocks.iter().enumerate() {
            let mut d = entry_d[bi];
            let mut cur = phis[bi];
            for (v, op) in b.ops.iter().enumerate() {
                let rc = modes
                    .get(&(bi, v))
                    .copied()
                    .unwrap_or_else(|| (!predicate::conversion(op)).then_some(0));
                let nearest = rc == Some(0);
                match op {
                    Op::StoreState(S_FTOP, x) => {
                        if !matches!(b.ops[*x as usize], Op::Const(8)) {
                            return None;
                        }
                        d = 0;
                    }
                    Op::X87(x) => match *x {
                        X87::PushF32(_) => {
                            if d >= 8 {
                                return None;
                            }
                            let n = uf.new_node(false);
                            cur[d] = n;
                            d += 1;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::PushF64(lo, hi) => {
                            if d >= 8 {
                                return None;
                            }
                            let wide = exact_f32_const(&b.ops, lo, hi).is_none();
                            let n = uf.new_node(wide);
                            cur[d] = n;
                            d += 1;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::LoadF64(_)
                        | X87::PushI32(_)
                        | X87::PushI64(_, _)
                        | X87::PushF80(_, _, _) => {
                            if d >= 8 {
                                return None;
                            }
                            let n = uf.new_node(true);
                            cur[d] = n;
                            d += 1;
                        }
                        X87::PushSt(k) => {
                            if d >= 8 || k as usize >= d {
                                return None;
                            }
                            let src = cur[d - 1 - k as usize];
                            let n = uf.new_node(false);
                            uf.union(n, src);
                            prop_edges.push((src, n));
                            cur[d] = n;
                            d += 1;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::SetSt(k) => {
                            if d == 0 || k as usize >= d {
                                return None;
                            }
                            let src = cur[d - 1];
                            let n = uf.new_node(false);
                            uf.union(n, src);
                            prop_edges.push((src, n));
                            cur[d - 1 - k as usize] = n;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::Pop => {
                            if d == 0 {
                                return None;
                            }
                            d -= 1;
                        }
                        X87::Xch(k) => {
                            if d == 0 || k as usize >= d {
                                return None;
                            }
                            let (s0, sk) = (d - 1, d - 1 - k as usize);
                            xch_nodes.push(((bi, v), (cur[s0], cur[sk])));
                            cur.swap(s0, sk);
                        }
                        X87::St0F32 => {
                            if d == 0 {
                                return None;
                            }
                            let a = cur[d - 1];
                            if !nearest {
                                uf.taint(a);
                            }
                            op_nodes.push(((bi, v), a));
                        }
                        X87::StoreF64(_)
                        | X87::St0Lo
                        | X87::St0Hi
                        | X87::St0I16
                        | X87::St0I32
                        | X87::St0I64Lo
                        | X87::St0I64Hi => {
                            if d == 0 {
                                return None;
                            }
                            uf.taint(cur[d - 1]);
                        }
                        X87::Arith(_, k, src) => {
                            if k as usize >= d {
                                return None;
                            }
                            let dst = d - 1 - k as usize;
                            let old = cur[dst];
                            let n = uf.new_node(!nearest);
                            uf.computed[n] = true;
                            uf.union(n, old);
                            must_be_loaded.push((old, n));
                            match src {
                                FSrc::St(s) => {
                                    if s as usize >= d {
                                        return None;
                                    }
                                    let rhs = cur[d - 1 - s as usize];
                                    uf.union(n, rhs);
                                    must_be_loaded.push((rhs, n));
                                }
                                FSrc::F32(_) => {}
                                FSrc::F64(lo, hi) => {
                                    if exact_f32_const(&b.ops, lo, hi).is_none() {
                                        uf.taint(n);
                                    }
                                }
                                FSrc::Mem64(_) | FSrc::I32(_) => uf.taint(n),
                            }
                            cur[dst] = n;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::Un(uop) => {
                            if d == 0 {
                                return None;
                            }
                            let ok = match uop {
                                FUn::Chs | FUn::Abs => true,
                                FUn::Sqrt => nearest,
                                FUn::Round | FUn::Sin | FUn::Cos | FUn::Tan => false,
                            };
                            let old = cur[d - 1];
                            let n = uf.new_node(!ok);
                            uf.union(n, old);
                            match uop {
                                FUn::Chs | FUn::Abs => prop_edges.push((old, n)),
                                FUn::Sqrt => {
                                    uf.computed[n] = true;
                                    must_be_loaded.push((old, n));
                                }
                                _ => {}
                            }
                            cur[d - 1] = n;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::Com(src) => {
                            if d == 0 {
                                return None;
                            }
                            let a = cur[d - 1];
                            must_be_loaded.push((a, a));
                            match src {
                                FSrc::St(s) => {
                                    if s as usize >= d {
                                        return None;
                                    }
                                    let rhs = cur[d - 1 - s as usize];
                                    uf.union(a, rhs);
                                    must_be_loaded.push((rhs, a));
                                }
                                FSrc::F32(_) => {}
                                FSrc::F64(lo, hi) => {
                                    if exact_f32_const(&b.ops, lo, hi).is_none() {
                                        uf.taint(a);
                                    }
                                }
                                FSrc::Mem64(_) | FSrc::I32(_) => uf.taint(a),
                            }
                            op_nodes.push(((bi, v), a));
                        }
                        X87::Comi(k) => {
                            if d == 0 || k as usize >= d {
                                return None;
                            }
                            let a = cur[d - 1];
                            let b_node = cur[d - 1 - k as usize];
                            uf.union(a, b_node);
                            must_be_loaded.push((a, a));
                            must_be_loaded.push((b_node, a));
                            op_nodes.push(((bi, v), a));
                        }
                        X87::Cmov(_, k) => {
                            if d == 0 || k as usize >= d {
                                return None;
                            }
                            let old = cur[d - 1];
                            let src = cur[d - 1 - k as usize];
                            let n = uf.new_node(false);
                            uf.union(n, old);
                            uf.union(n, src);
                            prop_edges.push((old, n));
                            prop_edges.push((src, n));
                            cur[d - 1] = n;
                            op_nodes.push(((bi, v), n));
                        }
                        X87::Patan | X87::Prem(_) => {
                            if d < 2 {
                                return None;
                            }
                            uf.taint(cur[d - 1]);
                            uf.taint(cur[d - 2]);
                        }
                        X87::Rt(f) => {
                            if d == 0 || (f != X87Rt::F2xm1 && d < 2) {
                                return None;
                            }
                            uf.taint(cur[d - 1]);
                            if f != X87Rt::F2xm1 {
                                uf.taint(cur[d - 2]);
                            }
                        }
                        X87::Xam => {
                            if d > 0 {
                                uf.taint(cur[d - 1]);
                            }
                        }
                    },
                    Op::FpuImage(k, _) => {
                        for &node in cur.iter().take(d) {
                            uf.taint(node);
                        }
                        let after = match k {
                            FpuImage::Save(_) => 0,
                            FpuImage::Bld | FpuImage::Xtract => d + 1,
                            FpuImage::Bstp => d.checked_sub(1)?,
                            _ => d,
                        };
                        if after > 8 {
                            return None;
                        }
                        d = after;
                        for slot in cur.iter_mut().take(d) {
                            *slot = uf.new_node(true);
                        }
                    }
                    Op::DivError { .. } | Op::Fallback { .. } | Op::Ext { .. } => {
                        for &node in cur.iter().take(d) {
                            uf.taint(node);
                        }
                    }
                    Op::Br(t) | Op::BrIf(_, t) => match t {
                        Target::Out(_) => {
                            for &node in cur.iter().take(d) {
                                uf.taint(node);
                            }
                        }
                        Target::Block(e) => {
                            let to = e.to as usize;
                            if entry_d[to] != d {
                                return None;
                            }
                            cfg_succs[bi].push(to);
                            for s in 0..d {
                                uf.union(cur[s], phis[to][s]);
                                prop_edges.push((cur[s], phis[to][s]));
                            }
                        }
                    },
                    Op::Call(c) => {
                        for &node in cur.iter().take(d) {
                            uf.taint(node);
                        }
                        if let Some(cont) = c.cont {
                            let to = cont as usize;
                            for s in 0..entry_d[to] {
                                uf.taint(phis[to][s]);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // Propagate `computed` forward along copy/sign/select/phi edges.
        let n_nodes = uf.computed.len();
        let mut prop_adj: Vec<Vec<usize>> = vec![Vec::new(); n_nodes];
        for &(src, dst) in &prop_edges {
            prop_adj[src].push(dst);
        }
        let mut work: Vec<usize> = (0..n_nodes).filter(|&i| uf.computed[i]).collect();
        while let Some(u) = work.pop() {
            for &w in &prop_adj[u] {
                if !uf.computed[w] {
                    uf.computed[w] = true;
                    work.push(w);
                }
            }
        }

        // Any block on a CFG cycle cannot carry a computed `f32` value in a slot phi
        // (loop-invariant loaded `f32` values have `computed == false` and remain `f32`).
        let mut seen = vec![false; nb];
        let mut stack = Vec::new();
        for start in 0..nb {
            if entry_d[start] == 0 {
                continue;
            }
            seen.fill(false);
            stack.clear();
            for &succ in &cfg_succs[start] {
                if !seen[succ] {
                    seen[succ] = true;
                    stack.push(succ);
                }
            }
            let mut in_cycle = false;
            while let Some(u) = stack.pop() {
                if u == start {
                    in_cycle = true;
                    break;
                }
                for &succ in &cfg_succs[u] {
                    if !seen[succ] {
                        seen[succ] = true;
                        stack.push(succ);
                    }
                }
            }
            if in_cycle {
                for s in 0..entry_d[start] {
                    let phi = phis[start][s];
                    must_be_loaded.push((phi, phi));
                }
            }
        }

        for (inp, cls) in must_be_loaded {
            if uf.computed[inp] {
                uf.taint(cls);
            }
        }

        let mut f32_ops = HashMap::new();
        let mut any = false;
        for (key, node) in op_nodes {
            if uf.is_f32(node) {
                f32_ops.insert(key, true);
                any = true;
            }
        }
        let mut xch_ops = HashMap::new();
        for (key, (n0, nk)) in xch_nodes {
            let (f0, fk) = (uf.is_f32(n0), uf.is_f32(nk));
            if f0 || fk {
                xch_ops.insert(key, (f0, fk));
                any = true;
            }
        }
        Some(Self {
            f32_ops,
            xch_ops,
            any,
        })
    }
}

// CPU TOP is the base below the mapped values. At CPU boundaries
// take the live slots off the CPU stack or push them back in Rust order.
fn exchange(out: &mut String, d: usize, take: bool, tag: &str) {
    if d == 0 {
        return;
    }
    let p = format!("%{tag}_stack");
    let op = if take { "add" } else { "sub" };
    let _ = writeln!(
        out,
        "  {p} = getelementptr i8, ptr %st, i64 {TC_FPU_TOP}
  {p}old = load i32, ptr {p}, align 4
  {p}new = {op} i32 {p}old, {d}
  store i32 {p}new, ptr {p}, align 4"
    );
    let top = if take { "old" } else { "new" };
    for k in 0..d {
        let a = format!("{p}_{k}");
        let local = format!("%f{}", d - 1 - k);
        let (from, to) = if take { (&a, &local) } else { (&local, &a) };
        let _ = writeln!(
            out,
            "  {a}i = add i32 {p}{top}, {k}
  {a}j = and i32 {a}i, 7
  {a} = getelementptr double, ptr %vst, i32 {a}j
  {a}v = load double, ptr {from}, align 8
  store double {a}v, ptr {to}, align 8"
        );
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
    module_tc_target(regions, resolve, false)
}

/// A target-specific variant can use SSE for f32 arithmetic and x87 fist[p].
/// Use the build target, never the architecture of the host running tc.
pub fn module_tc_target(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
) -> String {
    module_tc_planned(regions, resolve, native_sse, None)
}

pub fn module_tc_planned(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
    depths: Option<&HashMap<u32, HashMap<u32, usize>>>,
) -> String {
    let form = Addresses::Wrapping;
    module_tc_addressed(regions, resolve, native_sse, depths, form)
}

/// As module_tc_planned, with the guest address form tc chooses for the
/// image (tc tcir.rs flat_addresses). Every other entry here keeps
/// Addresses::Wrapping, as the JIT's `emit` does.
pub fn module_tc_addressed(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
    depths: Option<&HashMap<u32, HashMap<u32, usize>>>,
    addresses: Addresses,
) -> String {
    module_tc_dos_planar(regions, resolve, native_sse, depths, addresses, false)
}

/// As `module_tc_addressed`, with optional flat-DOS `vga_planar` (Mode X) guards.
pub fn module_tc_dos_planar(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
    depths: Option<&HashMap<u32, HashMap<u32, usize>>>,
    addresses: Addresses,
    vga_planar: bool,
) -> String {
    let links = Links {
        depths,
        addresses,
        vga_planar,
        ..Links::default()
    };
    let (ll, record, handed) = module_tc_inner(regions, resolve, native_sse, &[], links);
    record.verify();
    #[cfg(test)]
    {
        record.verify_against_text(&ll);
        entries::verify_handed(&ll, &handed, false);
    }
    let _ = handed;
    ll
}

/// `module_tc` with the registers of calls between `regions` in host registers. `reads_flags`:
/// `Indirect::reads_flags`.
pub fn module_tc_registers(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    row: &'static crate::calls::Row,
    depths: Option<&HashMap<u32, HashMap<u32, usize>>>,
    reads_flags: Option<&std::collections::BTreeSet<u32>>,
    predicted: Option<&HashMap<u32, Vec<u32>>>,
) -> String {
    module_tc_registers_frames(
        regions,
        resolve,
        row,
        depths,
        reads_flags,
        predicted,
        None,
        Addresses::Wrapping,
    )
}

pub fn module_tc_registers_frames(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    row: &'static crate::calls::Row,
    depths: Option<&HashMap<u32, HashMap<u32, usize>>>,
    reads_flags: Option<&std::collections::BTreeSet<u32>>,
    predicted: Option<&HashMap<u32, Vec<u32>>>,
    frames: Option<&std::collections::BTreeMap<u32, crate::facts::frame::Frame>>,
    addresses: Addresses,
) -> String {
    let by_pc = regions.iter().map(|&r| (r.pc, r)).collect();
    let ret_pops: std::collections::BTreeMap<u32, i32> = regions
        .iter()
        .filter_map(|&r| Some((r.pc, body::direct_ret_pop(r)?)))
        .collect();
    let (ll, record, handed) = module_tc_inner(
        regions,
        resolve,
        row.arch == "x86_64",
        &[],
        Links {
            depths,
            by_pc: Some(&by_pc),
            row: Some(row),
            reads_flags,
            predicted,
            frames,
            ret_pops: Some(&ret_pops),
            addresses,
            wasm: row.arch == "wasm32",
            ..Links::default()
        },
    );
    record.verify();
    #[cfg(test)]
    {
        record.verify_against_text(&ll);
        entries::verify_handed(&ll, &handed, row.packed());
    }
    let _ = handed;
    ll
}

/// The primary entry needs no exit dispatch or observable depth frame.
/// The same proof is used by the inliner and the public Rust wrapper.
pub fn tc_return_leaf(r: &Region) -> bool {
    leaf::eligible(r)
}

/// Portable `.ll` module only (without building the register-form x86-64 body), for callers
/// emitting per-target register-form bodies with distinct `plan.tso` flags.
pub fn module_tc_portable(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
) -> String {
    module_tc_portable_emitted(r, by_pc, resolve, plan).ll
}

/// Like `module_tc_portable`, also returning the emission-recorded `handed` PCs.
pub fn module_tc_portable_emitted(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
) -> Emitted {
    module_tc_linked_opt(r, by_pc, resolve, plan, false).0
}

/// A tc module with one public function and optional internal leaves.
/// Both variants include the same dependencies for the object cache.
pub fn module_tc_linked(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
) -> (String, Option<String>) {
    let (ll, native) = module_tc_linked_emitted(r, by_pc, resolve, plan);
    (ll.ll, native.map(|e| e.ll))
}

/// Like `module_tc_linked`, also returning the emission-recorded `handed` PCs.
pub fn module_tc_linked_emitted(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
) -> (Emitted, Option<Emitted>) {
    module_tc_linked_opt(r, by_pc, resolve, plan, true)
}

fn module_tc_linked_opt(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
    with_native: bool,
) -> (Emitted, Option<Emitted>) {
    // A flat DOS callee reads and returns the flags and is entered by its address: no private
    // leaves, and no narrower protocol.
    let by_pc = Some(by_pc).filter(|_| !(r.dos || r.real));
    let callee_pop = |t| plan.bodies.ret_pop.get(&t).copied();
    let mut regions = by_pc.map_or_else(Vec::new, |by_pc| {
        leaf::select(r, by_pc, resolve, &callee_pop)
    });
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
        .any(|op| matches!(op, Op::Count(_) | Op::Cov { .. }));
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
        .map(|s| indirect::reusable(r, s, &regions[1..], &callee_pop))
        .unwrap_or_default();
    let links = Links {
        narrow: None,
        depths: plan.depths,
        reusable: &reusable,
        caller: (!counted).then_some(r),
        ret_pops: Some(&plan.bodies.ret_pop),

        sites,
        profiled: (!plan.profiled.is_empty()).then_some(&plan.profiled),
        summaries: (!counted).then_some(&plan.summaries),
        signatures: (!counted).then_some(&plan.signatures),
        carry_returns: &carry_returns,
        by_pc: by_pc.filter(|_| !counted),
        dead_returns: (!counted).then_some(&plan.dead_returns),
        addresses: plan.addresses,
        ro_ranges: &plan.ro_ranges,
        wasm: plan.wasm,
        tso: plan.tso,
        tso_mode: if plan.tso && !r.dos && tso::has_guest_mem(r) {
            tso::TsoMode::Dynamic
        } else {
            tso::TsoMode::Off
        },
        vga_planar: plan.vga_planar,
        cov_sym: plan.cov_sym.as_deref(),
        writes_direction: plan.direction.contains(&r.pc) || (r.dos && r.writes_df),
        returns_flags: plan.returns_flags.as_ref(),
        reads_flags: plan.reads_flags.as_ref(),
        pointer_flag_calls: (!plan.pointer_flag_calls.is_empty())
            .then_some(&plan.pointer_flag_calls),
        pointer_flag_resumes: (!plan.pointer_flag_resumes.is_empty())
            .then_some(&plan.pointer_flag_resumes),
        pointer_returns_flags: (!plan.pointer_returns_flags.is_empty())
            .then_some(&plan.pointer_returns_flags),
        ..Links::default()
    };
    let emit =
        |native, regions: &[&Region], links| emit_linked(r, resolve, plan, native, regions, links);
    let ll = emit(false, &regions, links);
    if !with_native || plan.wasm {
        return (ll, None);
    }
    if let (Some(row), Some(by_pc)) = (plan.registers, by_pc) {
        return (
            ll,
            Some(module_tc_body_emitted(r, by_pc, resolve, plan, row)),
        );
    }
    // The module for every target returns to the trampoline at a jump between chunks; the
    // x86-64 one makes the jump (llvm_chunk.rs).
    let jumps = !r.chunks.is_empty() && links.by_pc.is_some() && !plan.wasm;
    // An inlined body can introduce FIST even if the caller has none.
    let fist = regions
        .iter()
        .flat_map(|r| &r.blocks)
        .flat_map(|b| &b.ops)
        .any(|op| {
            use X87::*;
            matches!(op, Op::X87(St0I16 | St0I32 | St0I64Lo | St0I64Hi))
        });
    // cvt(t)ss2si, cvt(t)sd2si, cvt(t)ps2dq, cvt(t)pd2dq and cvt(t)ps2pi: the instructions
    // themselves on x86-64.
    let cvt = regions
        .iter()
        .flat_map(|r| &r.blocks)
        .flat_map(|b| &b.ops)
        .any(|op| {
            matches!(
                op,
                Op::F32ToI32(_)
                    | Op::F32ToI32Near(_)
                    | Op::Sd(Sd::ToI32(..))
                    | Op::Packed {
                        op: Packed::CvtPs2Dq(_),
                        ..
                    }
                    | Op::Packed {
                        op: Packed::MaddW,
                        wide: false,
                        ..
                    }
            )
        });
    let masks = regions
        .iter()
        .flat_map(|r| &r.blocks)
        .any(|b| reduce::word_mask(&b.ops).is_some());
    // rep movs and rep stos: the host's own (Op::RepStr's lowering).
    let reps = regions
        .iter()
        .filter(|r| !(r.dos || r.real))
        .flat_map(|r| &r.blocks)
        .flat_map(|b| &b.ops)
        .any(|op| matches!(op, Op::RepStr { .. }));
    let native = (fist
        || cvt
        || masks
        || reps
        || regions
            .iter()
            .any(|r| division::repeated_divisor(r).is_some()))
    .then(|| {
        let links = Links {
            chunk_tail: jumps,
            ..links
        };
        emit(true, &regions, links)
    })
    .or_else(|| {
        // The generic lowering once more, for its chunk jumps alone: marked, so that tc's
        // build.rs gives it the generic lowering's configuration.
        let links = Links {
            chunk_tail: true,
            ..links
        };
        let mut e = jumps.then(|| emit(false, &regions, links))?;
        if e.ll.contains(chunk::JUMP) {
            e.ll = format!("{PLAIN_VARIANT}{}", e.ll);
            Some(e)
        } else {
            None
        }
    });
    (ll, native)
}

fn emit_linked(
    r: &Region,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
    native: bool,
    regions: &[&Region],
    links: Links<'_>,
) -> Emitted {
    let use_wasm_kept = links.row.map_or(true, |row| row.depth_checked);
    let mut enter = if use_wasm_kept {
        plan.entries_of_wasm(r)
    } else {
        plan.entries_of(r)
    };
    let (ll, record, handed, final_cases) = loop {
        let narrow = enter.as_ref().map(|enter| entries::Narrow {
            pc: r.pc,
            enter,
            cases: Default::default(),
            used: Default::default(),
        });
        let links = Links {
            narrow: narrow.as_ref(),
            ..links
        };
        let (ll, record, handed) = module_tc_inner(regions, resolve, native, &regions[1..], links);
        let more = narrow.as_ref().map(|n| n.missing(r)).unwrap_or_default();
        let final_cases = narrow.and_then(|n| n.cases.into_inner());
        match &mut enter {
            Some(enter) if !more.is_empty() => enter.extend(more),
            _ => break (ll, record, handed, final_cases),
        }
    };
    let _ = &final_cases;
    record.verify();
    #[cfg(test)]
    {
        record.verify_against_text(&ll);
        entries::verify_handed(&ll, &handed, links.row.is_some_and(|row| row.packed()));
        if enter.is_some() {
            entries::verify_narrow(r, &ll, final_cases.as_ref());
        }
        crate::tests_tcgeneric::written(native, &ll);
        // A text with chunk jumps is for x86-64 alone (PLAIN_VARIANT): no wasm copy to match.
        if !native && !links.wasm && !links.chunk_tail {
            let narrow = enter.as_ref().map(|enter| entries::Narrow {
                pc: r.pc,
                enter,
                cases: Default::default(),
                used: Default::default(),
            });
            let links = Links {
                wasm: true,
                narrow: narrow.as_ref(),
                ..links
            };
            let (wasm, _, _) = module_tc_inner(regions, resolve, false, &regions[1..], links);
            crate::tests_tcgeneric::wasm_loads(&ll, &wasm);
        }
    }
    Emitted { ll, handed }
}

/// `module`, one `.ll-x86_64` module of a register-form program, finished with what the program
/// has once: the shared LLVM entry adapter `@tcir_enter`, the compact 4-byte PC-relative offset
/// table `@{table_sym}` for all `bodies` (`tr_X` / `tm_X`), and the stubs `@tr_via` and
/// `@tr_via_iat`. Declares only bodies that `module` neither defines nor declares, and drops
/// `module`'s own declarations of what is defined here: its functions may call the stubs.
pub fn tcir_enter_table(
    row: &crate::calls::Row,
    table_sym: &str,
    bodies: &[String],
    iat_table_sym: Option<&str>,
    module: &str,
    folded: bool,
) -> String {
    let mut known: std::collections::HashSet<&str> = (module.lines())
        .filter_map(check::introduced)
        .map(|(name, _)| name)
        .collect();
    let mut out = String::new();
    for sym in bodies {
        if known.insert(sym.as_str()) {
            out += &row.declare(sym);
        }
    }
    let _ = writeln!(
        out,
        "@{table_sym} = dso_local constant [{} x i32] [",
        bodies.len()
    );
    for (i, sym) in bodies.iter().enumerate() {
        let comma = if i + 1 < bodies.len() { "," } else { "" };
        let _ = writeln!(
            out,
            "  i32 trunc (i64 sub (i64 ptrtoint (ptr @{sym} to i64), i64 ptrtoint (ptr @{table_sym} to i64)) to i32){comma}"
        );
    }
    out += "], align 4\n";
    out += &body::shared_enter(row);
    out += &body::shared_via(row, module, folded);
    if let Some(iat_sym) = iat_table_sym {
        let combined = format!("{module}\n{out}");
        out += &body::shared_via_iat(row, iat_sym, &combined, folded);
    }
    check::module(body::undeclared(module, &out) + &out)
}

/// Standalone `@tcir_enter` definition (for JIT execution tests that invoke register-form bodies).
pub fn tcir_enter_only(row: &crate::calls::Row) -> String {
    body::shared_enter(row)
}

/// Standalone `@tr_via` definition (for JIT execution tests that invoke register-form bodies).
pub fn tcir_via_only(row: &crate::calls::Row, existing: &str) -> String {
    body::shared_via(row, existing, false)
}

/// Standalone `@tr_via` definition with explicit `folded` flag (`Addresses::Folded`).
pub fn tcir_via_folded(row: &crate::calls::Row, existing: &str, folded: bool) -> String {
    body::shared_via(row, existing, folded)
}

/// Standalone `@tr_via_iat` definition (for JIT execution tests verifying direct IAT dispatch).
pub fn tcir_via_iat_only(row: &crate::calls::Row, iat_table_sym: &str, existing: &str) -> String {
    body::shared_via_iat(row, iat_table_sym, existing, false)
}

/// Register form for one target, sharing the portable module's resolution and kept entries.
/// ThinLTO handles cross-module inlining directly on `tr_`/`tm_` bodies, so no per-caller
/// `@tl_` leaf copies are duplicated here.
pub fn module_tc_body(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
    row: &'static crate::calls::Row,
) -> String {
    module_tc_body_emitted(r, by_pc, resolve, plan, row).ll
}

/// Like `module_tc_body`, also returning the emission-recorded `handed` PCs.
pub fn module_tc_body_emitted(
    r: &Region,
    by_pc: &HashMap<u32, &Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    plan: &Indirect<'_>,
    row: &'static crate::calls::Row,
) -> Emitted {
    let predicted = plan.predictions(r);
    let links = Links {
        row: Some(row),
        predicted: Some(&predicted),
        iat_calls: (!plan.iat_calls.is_empty()).then_some(&plan.iat_calls),
        depths: plan.depths,
        caller: Some(r),
        by_pc: Some(by_pc),
        returns_flags: plan.returns_flags.as_ref(),
        reads_flags: plan.reads_flags.as_ref(),
        pointer_flag_calls: (!plan.pointer_flag_calls.is_empty())
            .then_some(&plan.pointer_flag_calls),
        pointer_flag_resumes: (!plan.pointer_flag_resumes.is_empty())
            .then_some(&plan.pointer_flag_resumes),
        pointer_returns_flags: (!plan.pointer_returns_flags.is_empty())
            .then_some(&plan.pointer_returns_flags),
        words: plan.words.as_ref(),
        frames: plan.frames.as_ref(),
        writes_direction: plan.direction.contains(&r.pc) || (r.dos && r.writes_df),
        facts: Some(&plan.bodies),
        addresses: plan.addresses,
        ro_ranges: &plan.ro_ranges,
        wasm: plan.wasm,
        tso: plan.tso,
        vga_planar: plan.vga_planar,
        cov_sym: plan.cov_sym.as_deref(),
        ..Links::default()
    };
    emit_linked(r, resolve, plan, row.arch == "x86_64", &[r], links)
}

fn module_tc_inner(
    regions: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
    native_sse: bool,
    leaves: &[&Region],
    links: Links<'_>,
) -> (String, check::Record, std::collections::BTreeSet<u32>) {
    let sites = links.sites;
    let mut s = String::from(HEADER);
    cov_decls(&mut s, regions, links.cov_sym);
    let mut decls = Decls::default();
    let mut record = check::Record::new();
    let mut handed = std::collections::BTreeSet::new();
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
        let start = s.len();
        let mut fn_rec = check::FnRecord::default();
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
                addresses: links.addresses,
                wasm: links.wasm,
                tso: links.tso,
                tso_mode: links.tso_mode,
                vga_planar: links.vga_planar,
                returns_flags: links.returns_flags,
                cov_sym: links.cov_sym,
                ..Links::default()
            },
            &mut fn_rec,
        );
        record.commit(
            fn_rec,
            &mut handed,
            links.narrow.filter(|n| n.pc == regions[0].pc),
        );
        record.check_functions(&s[start..]);
    }
    if let Some(row) = links.row {
        for r in regions {
            body::emit_bodies(
                &mut s,
                r,
                resolve,
                &mut decls,
                native_sse,
                links,
                &mut record,
                &mut handed,
            );
        }
        if s.contains("@tcir_attn_slow(") {
            let helper = body::attention_helper(row);
            record.check_functions(&helper);
            s += &helper;
        }
        if s.contains("@tcir_ret_jump(") {
            let helper = body::ret_jump_helper(row);
            record.check_functions(&helper);
            s += &helper;
        }
        body::declarations(&s, &record.defined_all, &mut decls);
    }
    for r in regions.iter().filter(|_| links.row.is_none()) {
        let narrow_r = links.narrow.filter(|n| n.pc == r.pc);
        // A flat DOS function has its one general entry.
        let primary = (vec_mask(r) & TC_X87 == 0 && !(r.dos || r.real))
            .then(|| {
                let callee_pop = |t| links.ret_pop(t);
                primary_entry(r, leaves, links.addresses, &callee_pop).or_else(|| {
                    let sites = sites.filter(|_| r.pc == regions[0].pc)?;
                    indirect::callback_entry(r, sites, leaves, &callee_pop)
                })
            })
            .flatten();
        let mode = if let Some(entry) = primary {
            let start = s.len();
            let mut fn_rec = check::FnRecord::default();
            emit_with(
                &mut s,
                r,
                Some(resolve),
                &mut decls,
                EntryMode::Primary(entry),
                native_sse,
                leaves,
                links,
                &mut fn_rec,
            );
            record.commit(fn_rec, &mut handed, narrow_r);
            record.check_functions(&s[start..]);
            EntryMode::OtherEntry
        } else {
            EntryMode::Normal
        };
        let start = s.len();
        let mut fn_rec = check::FnRecord::default();
        emit_with(
            &mut s,
            r,
            Some(resolve),
            &mut decls,
            mode,
            native_sse,
            leaves,
            links,
            &mut fn_rec,
        );
        record.commit(fn_rec, &mut handed, narrow_r);
        record.check_functions(&s[start..]);
    }
    if links.row.is_none() && s.contains("@tcir_ret_dispatch(") {
        s += "declare i64 @tcir_ret_dispatch(ptr, i32)\n";
    }
    for d in decls.lines {
        if d.starts_with("define ") {
            record.check_functions(&d);
        } else {
            record.declare_line(&d);
        }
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
    if s.contains("@tcir_entry_hook(") {
        s += "declare i64 @tcir_entry_hook(ptr, i32)\n";
    }
    if s.contains("@tcir_ret_flags_trap(") {
        s += "declare void @tcir_ret_flags_trap(ptr, i32, i32) cold noreturn\n";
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
            "llvm.roundeven.v4f32",
            "<4 x float> @llvm.roundeven.v4f32(<4 x float>)",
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
    if s.contains("@llvm.fabs.f32(") {
        s += "declare float @llvm.fabs.f32(float)\n";
    }
    if s.contains("@llvm.sqrt.v4f32(") {
        s += "declare <4 x float> @llvm.sqrt.v4f32(<4 x float>)\n";
    }
    if s.contains("@llvm.roundeven.f32(") {
        s += "declare float @llvm.roundeven.f32(float)\n";
    }
    if s.contains("@llvm.x86.sse2.pmadd.wd(") {
        s += "declare <4 x i32> @llvm.x86.sse2.pmadd.wd(<8 x i16>, <8 x i16>)\n";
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
    if s.contains("call i32 @tcir_call_nested(") {
        s += "declare i32 @tcir_call_nested(ptr, i32, i32, ptr)\n";
    }
    if s.contains("call i32 @tcir_call_skipped(") {
        s += "declare i32 @tcir_call_skipped(ptr, i32, i32, ptr)\n";
    }
    if s.contains("@llvm.experimental.noalias.scope.decl") {
        s += "declare void @llvm.experimental.noalias.scope.decl(metadata)\n";
    }
    if s.contains("@llvm.stacksave.p0(") {
        s += "declare ptr @llvm.stacksave.p0()\n";
    }
    if s.contains("@tcir_parallel") {
        s += "@tcir_parallel = external hidden global i8\n";
    }
    if s.contains("@tcir_seg_bases") {
        s += "@tcir_seg_bases = external hidden global [8192 x i32]\n";
    }
    if s.contains("@tcir_vga_planar_active") {
        s += "@tcir_vga_planar_active = external hidden global i8\n";
    }
    let limit = s.contains("@tcir_max_depth");
    if limit || (links.row.is_some() && s.contains("!tbaa !9")) {
        if limit {
            // The runtime and the generated objects are linked into the
            // same image. Bind the atomic without an indirect pointer.
            s += "@tcir_max_depth = external hidden global i32\n";
        }
        s += "!8 = !{!\"depth\", !0, i64 0}\n!9 = !{!8, !8, i64 0}\n";
    }
    if s.contains("@tcir_after_return") {
        s += "@tcir_after_return = external hidden global i8\n";
    }
    if s.contains("call i32 @tcir_recursion_room(") {
        s += "declare i32 @tcir_recursion_room(ptr)\n";
    }
    if s.contains("!prof !18") {
        s += "!18 = !{!\"branch_weights\", i32 1, i32 16}\n";
    }
    if s.contains("!prof !5") {
        s += "!5 = !{!\"branch_weights\", i32 2000, i32 1}\n";
    }
    if s.contains("!prof !19") {
        s += "!19 = !{!\"branch_weights\", i32 1, i32 2000}\n";
    }
    if regions.iter().any(|r| load_branch_chain(r)) {
        s += "!tc.load.branch.chain = !{}\n";
    }
    s += &frame::scopes(&s);
    s += FOOTER;
    (s, record, handed)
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
fn primary_entry(
    r: &Region,
    leaves: &[&Region],
    addresses: Addresses,
    callee_pop: &dyn Fn(u32) -> Option<i32>,
) -> Option<usize> {
    if r.hooked || r.entries.len() < 2 || r.blocks.len() > 32 {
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
            || ranges::LoopBases::has_loop_candidate(r, entry, addresses)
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
        && !addresses.is_folded()
        && recurrence::self_loop(r, entry, leaves, callee_pop).is_some()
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
                Op::Packed { wide: true, op, .. } if !op.is_mask() => packed = true,
                Op::Call(c) => {
                    if short && matches!(b.ops[c.exit.pc as usize], Op::Const(t) if t == r.pc) {
                        return Some(entry);
                    }
                    if mask == 0
                        && let Op::Const(t) = b.ops[c.exit.pc as usize]
                        && let Some(l) = leaves.iter().find(|l| l.pc == t)
                    {
                        nested |= short && leaf::guarded(l, callee_pop)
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

enum EntryMode {
    Normal,
    Primary(usize),
    Values(abi::Signature),
    /// General dispatch when the primary entry guard fails.
    OtherEntry,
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

/// The function a direct call of `pc` can enter without its C entry: a whole one of this
/// translation, whose C entry is the plain wrapper.
fn direct_entry<'a>(
    pc: u32,
    by_pc: Option<&HashMap<u32, &'a Region>>,
    tc: Option<&dyn Fn(u32) -> Option<String>>,
) -> Option<&'a Region> {
    by_pc?.get(&pc).copied().filter(|r| {
        !r.split
            && r.entries.iter().any(|&(p, _)| p == r.pc)
            && tc.and_then(|resolve| resolve(r.pc)) == Some(format!("tcc_{:x}", r.pc))
            && !r
                .blocks
                .iter()
                .flat_map(|b| &b.ops)
                .any(|op| matches!(op, Op::Count(_) | Op::Cov { .. }))
    })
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
        inputs(op, |v| {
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
    decls: &mut Decls,
    mode: EntryMode,
    native_sse: bool,
    leaves: &[&Region],
    links: Links<'_>,
    rec: &mut check::FnRecord,
) {
    let depths = links
        .depths
        .and_then(|m| m.get(&r.pc))
        .filter(|_| vec_mask(r) & TC_X87 != 0);
    let depth_at = |pc| depths.map(|d| d[&pc]);
    let sites = links.sites;
    let mut bodies = Vec::new();
    let mut incoming: HashMap<usize, Vec<(String, Vec<String>)>> = HashMap::new();
    // Entry: the parameters from the state struct.
    let mut entry = String::new();
    // The ordinary symbol passes -1, which cannot match a zero-extended
    // guest PC. Resumes, other entries and recursive slow paths can
    // always return a complete flag word.
    let guarded_return = (links
        .dead_returns
        .is_some_and(|targets| targets.contains(&r.pc))
        || links.carry_returns.contains(&r.pc))
        && !r.hooked
        && !matches!(mode, EntryMode::OtherEntry);
    let callback_body = sites.is_some_and(|m| m.values().flatten().any(|b| b.pc == r.pc));
    let callee_pop = |t| links.ret_pop(t);
    // Keep large callback copies out of the cold resume dispatcher.
    let sites = sites.filter(|s| {
        !leaves.iter().any(|l| l.pc == r.pc)
            && (!matches!(mode, EntryMode::OtherEntry)
                || s.values()
                    .flatten()
                    .all(|l| leaf::eligible(l) || leaf::guarded(l, &callee_pop)))
    });
    // their private registers at that boundary. Use the existing proof
    // for divide-fault reloads on paths leading to these callbacks.
    let guarded_compare = vec_mask(r) == 0
        && sites.is_some_and(|s| {
            s.values()
                .flatten()
                .any(|l| leaf::guarded_regs(l, leaves, &callee_pop))
        });
    let bodies_form = links.row.is_some();
    let forwarded = if bodies_form {
        Vec::new()
    } else {
        leaf::forwardable(r, leaves, guarded_compare, &callee_pop)
    };
    let resumed = if tc.is_some()
        && !bodies_form
        && sites.is_none()
        && matches!(mode, EntryMode::Normal)
        && vec_mask(r) == 0
    {
        leaf::split_call_entries(r, leaves, &forwarded)
    } else {
        None
    };
    let r = resumed.as_ref().unwrap_or(r);
    // A pure integer callback can use the same private frame as a direct
    // integer leaf. Check each site independently: a destructor elsewhere
    // in this caller may need to run a nested call on the real Context.
    let integer_sites = sites.filter(|_| vec_mask(r) == 0);
    let mut private_callbacks = Vec::new();
    let mut guarded_sites = Vec::new();
    let mut late_call_flags = Vec::new();
    if let Some(sites) = integer_sites {
        let callbacks = indirect::callback_loops(r, sites, leaves, &forwarded, &callee_pop);
        private_callbacks = callbacks.private;
        guarded_sites = callbacks.guarded;
        late_call_flags = callbacks.late;
    } else if !forwarded.is_empty() && vec_mask(r) == 0 {
        // A direct call needs the incoming word only on rejection, or for
        // a leaf that reads it (`call_primary`).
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
    if !forwarded.is_empty() {
        let _ = writeln!(
            entry,
            "  %leaf_regs = alloca [{} x i8], align 4",
            S_FLAGS + 4
        );
    }
    let reusable = match sites {
        Some(_) if !matches!(mode, EntryMode::OtherEntry) => links.reusable,
        _ => &[],
    };
    if !reusable.is_empty() {
        entry += "  %checked = alloca i32, align 4\n  store i32 0, ptr %checked, align 4\n";
    }
    let values = match mode {
        EntryMode::Values(sig) => Some(sig),
        _ => None,
    };
    let guarded_regs = !bodies_form
        && leaves.iter().any(|l| l.pc == r.pc)
        && leaf::guarded_regs(r, leaves, &callee_pop);
    // A chunk jump is a `musttail` call: only from the function `t_<pc>` itself, whose
    // prototype its siblings share (the last tc arm of `head` below). With a primary entry
    // that function is the primary form; the body for the other entries (`_resume`) keeps
    // the return.
    let chunk_tail = links.chunk_tail
        && !bodies_form
        && tc.is_some()
        && values.is_none()
        && matches!(mode, EntryMode::Normal | EntryMode::Primary(_))
        && !guarded_return
        && !leaves.iter().any(|l| l.pc == r.pc);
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
    let hook_entry = r.hooked
        && tc.is_some()
        && values.is_none()
        && (!matches!(mode, EntryMode::OtherEntry)
            || (bodies_form && !links.row.unwrap().mid_apart && !links.internal_mid));
    let vmask = if tc.is_some() { vec_mask(r) } else { 0 };
    let vectors = vmask & (TC_MM | 0xff) != 0;
    let integer_leaf = tc.is_some() && vmask == 0 && !(r.dos || r.real) && leaf::eligible(r);
    let big_switch = tc.is_some()
        && !r.split
        && !matches!(mode, EntryMode::OtherEntry)
        && r.entries.len() >= 128
        && r.entries.first() == Some(&(r.pc, 0))
        && r.blocks.iter().any(|b| {
            b.ops
                .iter()
                .filter(|op| matches!(op, Op::BrIf(_, Target::Block(_))))
                .nth(31)
                .is_some()
        });
    let local_fcc = tc.is_some()
        && !bodies_form
        && !(r.dos || r.real)
        && vmask & TC_X87 != 0
        && r.blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::LoadState(S_FCC) | Op::StoreState(S_FCC, _)));
    let need_topb = vmask & TC_X87 != 0
        && r.blocks.iter().flat_map(|b| &b.ops).any(|op| {
            predicate::conversion(op)
                || matches!(
                    op,
                    Op::LoadState(S_FCC | S_FCW)
                        | Op::StoreState(S_FCC | S_FCW, _)
                        | Op::FpuImage(..)
                )
        });
    let mut eargs = Vec::new();
    let entry_label: &str;
    let entry_regs: [String; 8];
    let entry_zext_pos: usize;
    if hook_entry {
        entry_label = "hook_cont";
        // Keep all static allocas in the LLVM `entry:` block before branching on the hook.
        for s in 0..r.slots {
            let _ = writeln!(entry, "  %slot{s} = alloca i32, align 4");
        }
        if r.blocks
            .iter()
            .any(|b| b.ops.iter().any(|o| matches!(o, Op::Spin(false))))
        {
            let _ = writeln!(
                entry,
                "  %spins = alloca i32, align 4\n  store i32 0, ptr %spins, align 4"
            );
        }
        if vmask != 0 {
            if vmask & TC_MM != 0 {
                let _ = writeln!(entry, "  %vs = alloca [64 x i8], align 16");
            }
            if vmask & 0xff != 0 {
                let _ = writeln!(entry, "  %vx = alloca [128 x i8], align 16");
            }
            if need_topb && local_fcc {
                let _ = writeln!(entry, "  %fcc = alloca i16, align 2");
            }
            if depths.is_some() {
                for k in 0..8 {
                    let _ = writeln!(entry, "  %f{k} = alloca double, align 8");
                }
            }
        }
        if bodies_form {
            let row = links.row.unwrap();
            let shared_mid = !row.mid_apart;
            if shared_mid {
                let _ = writeln!(
                    entry,
                    "  %at_start = icmp eq i32 %pc_in, {}\n  br i1 %at_start, label %hook_chk, label %hook_cont, !prof !5\nhook_chk:",
                    r.pc as i32
                );
            }
            for (k, reg) in crate::calls::REGS.iter().enumerate() {
                let off = param_off(k as u32);
                let _ = writeln!(
                    entry,
                    "  %hp{k} = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %{reg}, ptr %hp{k}, align 4, !tbaa !2"
                );
            }
            let _ = writeln!(
                entry,
                "  %hook_w = call i64 @tcir_entry_hook(ptr %st, i32 {})",
                r.pc as i32
            );
            let mut hook_regs: [String; 8] = std::array::from_fn(|k| format!("%hr{k}"));
            for (k, hr) in hook_regs.iter().enumerate() {
                let off = param_off(k as u32);
                let _ = writeln!(
                    entry,
                    "  %hrp{k} = getelementptr inbounds i8, ptr %st, i64 {off}\n  {hr} = load i32, ptr %hrp{k}, align 4, !tbaa !2"
                );
            }
            let _ = writeln!(
                entry,
                "  %hook_hit = icmp slt i64 %hook_w, 0\n  br i1 %hook_hit, label %hook_ret, label %hook_cont\nhook_ret:\n  %hook_u = and i64 %hook_w, 9223372036854775807"
            );
            let out_word = if r.split {
                "%hook_u"
            } else {
                let _ = writeln!(
                    entry,
                    "  %hook_ez = zext i32 %entry_ret to i64\n  %hook_ok = icmp eq i64 %hook_u, %hook_ez\n  %hook_z0 = icmp eq i64 %hook_u, 0\n  %hook_nz = select i1 %hook_z0, i64 {}, i64 %hook_u\n  %hook_out = select i1 %hook_ok, i64 0, i64 %hook_nz",
                    u64::from(EXIT_JUMP) << 32
                );
                "%hook_out"
            };
            let ret_args = crate::calls::Args {
                regs: hook_regs.each_ref().map(String::as_str),
                st: "%st",
                mem: "%mem",
                pc: "0",
            };
            entry += &row.ret_word("hookout", &ret_args, out_word, "poison");
            entry += "hook_cont:\n";
            if shared_mid {
                for (k, reg) in crate::calls::REGS.iter().enumerate() {
                    let _ = writeln!(
                        entry,
                        "  %he{k} = phi i32 [ %{reg}, %entry ], [ %hr{k}, %hook_chk ]"
                    );
                    hook_regs[k] = format!("%he{k}");
                }
            }
            if links.facts.is_some_and(|f| f.owner(r.pc)) {
                if shared_mid {
                    let _ = writeln!(
                        entry,
                        "  %activation = call i64 @frame_{:x}(i32 %pc_in, i32 {}, i32 {})",
                        r.pc, hook_regs[6], hook_regs[7]
                    );
                } else {
                    let _ = writeln!(entry, "  %activation = zext i32 {} to i64", hook_regs[6]);
                }
            }
            eargs.extend(hook_regs.iter().cloned());
            let _ = writeln!(
                entry,
                "  %eflags_p = getelementptr inbounds i8, ptr %st, i64 {S_FLAGS}\n  %eflags = load i32, ptr %eflags_p, align 4, !tbaa !2"
            );
            eargs.push("%eflags".into());
            entry_regs = hook_regs;
        } else {
            let _ = writeln!(
                entry,
                "  %hook_at = icmp eq i32 %pc_in, {}\n  br i1 %hook_at, label %hook_chk, label %hook_cont, !prof !5\nhook_chk:\n  %hook_w = call i64 @tcir_entry_hook(ptr %st, i32 {})\n  %hook_hit = icmp slt i64 %hook_w, 0\n  br i1 %hook_hit, label %hook_ret, label %hook_cont\nhook_ret:\n  %hook_u = and i64 %hook_w, 9223372036854775807\n  %hook_k = lshr i64 %hook_u, 32\n  %hook_j = icmp eq i64 %hook_k, {EXIT_JUMP}\n  %hook_b = and i64 %hook_u, 4294967295\n  %hook_up = or i64 %hook_b, {}\n  %hook_r = select i1 %hook_j, i64 %hook_up, i64 %hook_u\n  ret i64 %hook_r\nhook_cont:",
                r.pc as i32,
                r.pc as i32,
                u64::from(EXIT_UNWIND) << 32
            );
            for k in 0..NP as u32 {
                let off = param_off(k);
                let _ = writeln!(
                    entry,
                    "  %e_p{k} = getelementptr inbounds i8, ptr {regs}, i64 {off}\n  %e{k} = load i32, ptr %e_p{k}, align 4, !tbaa !2"
                );
                eargs.push(format!("%e{k}"));
            }
            entry_regs = std::array::from_fn(|k| eargs[k].clone());
        }
        entry_zext_pos = entry.len();
        if vmask != 0 {
            if vmask & TC_X87 != 0 {
                let _ = writeln!(
                    entry,
                    "  %vst = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_ST}"
                );
            }
            if vmask & 0xff != 0 {
                let _ = writeln!(
                    entry,
                    "  %xmmo = load i64, ptr @tcir_xmm_off, align 8\n  %xmmb = getelementptr inbounds i8, ptr %st, i64 %xmmo"
                );
            }
            if need_topb {
                let _ = writeln!(
                    entry,
                    "  %topb = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_TOP}\n  %fccb = getelementptr inbounds ptr, ptr %topb, i32 1"
                );
                if local_fcc {
                    let _ = writeln!(
                        entry,
                        "  %fcc_in = load i16, ptr %fccb, align 2, !tbaa !2\n  store i16 %fcc_in, ptr %fcc, align 2"
                    );
                }
            }
        }
    } else {
        entry_label = "entry";
        if bodies_form {
            if links.facts.is_some_and(|f| f.owner(r.pc)) {
                if matches!(mode, EntryMode::OtherEntry)
                    || (!links.row.unwrap().mid_apart && !links.wasm_mid_dispatch)
                {
                    let _ = writeln!(
                        entry,
                        "  %activation = call i64 @frame_{:x}(i32 %pc_in, i32 %esp, i32 %ebp)",
                        r.pc
                    );
                } else {
                    entry += "  %activation = zext i32 %esp to i64\n";
                }
            }
            eargs.extend(crate::calls::REGS.map(|r| format!("%{r}")));
            let start = !matches!(mode, EntryMode::OtherEntry) && !r.split;
            let read = !start || links.reads_flags.is_none_or(|m| m.contains(&r.pc));
            if read && !links.wasm_mid_dispatch {
                let _ = writeln!(
                    entry,
                    "  %eflags_p = getelementptr inbounds i8, ptr %st, i64 {S_FLAGS}\n  %eflags = load i32, ptr %eflags_p, align 4, !tbaa !2"
                );
            }
            eargs.push(if read { "%eflags" } else { "0" }.into());
        }
        for k in (0..NP as u32).filter(|_| !bodies_form) {
            if let Some(sig) = values {
                eargs.push(if sig.inputs & (1 << k) != 0 {
                    format!("%e{k}")
                } else {
                    "0".into()
                });
                continue;
            }
            let off = param_off(k);
            let _ = writeln!(
                entry,
                "  %e_p{k} = getelementptr inbounds i8, ptr {regs}, i64 {off}\n  %e{k} = load i32, ptr %e_p{k}, align 4, !tbaa !2"
            );
            eargs.push(format!("%e{k}"));
        }
        entry_regs = std::array::from_fn(|k| eargs[k].clone());
        entry_zext_pos = entry.len();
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
        if vmask != 0 {
            if vmask & TC_MM != 0 {
                let _ = writeln!(entry, "  %vs = alloca [64 x i8], align 16");
            }
            if vmask & TC_X87 != 0 {
                let _ = writeln!(
                    entry,
                    "  %vst = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_ST}"
                );
            }
            if vmask & 0xff != 0 {
                let _ = writeln!(entry, "  %vx = alloca [128 x i8], align 16");
                let _ = writeln!(
                    entry,
                    "  %xmmo = load i64, ptr @tcir_xmm_off, align 8\n  %xmmb = getelementptr inbounds i8, ptr %st, i64 %xmmo"
                );
            }
            if need_topb {
                let _ = writeln!(
                    entry,
                    "  %topb = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_TOP}\n  %fccb = getelementptr inbounds ptr, ptr %topb, i32 1"
                );
                if local_fcc {
                    let _ = writeln!(
                        entry,
                        "  %fcc = alloca i16, align 2\n  %fcc_in = load i16, ptr %fccb, align 2, !tbaa !2\n  store i16 %fcc_in, ptr %fcc, align 2"
                    );
                }
            }
            if depths.is_some() {
                for k in 0..8 {
                    let _ = writeln!(entry, "  %f{k} = alloca double, align 8");
                }
            }
        }
    }
    // Where in `entry` a block is entered, to load the registers it needs there.
    let mut entered: Vec<(usize, usize)> = Vec::new();
    let mut wasm_mid_call: Option<String> = None;
    let mut primary_resume_call: Option<(String, String)> = None;
    if let Some(sig) = values {
        if sig.words[0].is_some() {
            let load = shared_load(Shared::Parallel, links.wasm);
            let _ = writeln!(
                entry,
                "  %parallel_args = {load}\n  %serial_args = icmp eq i8 %parallel_args, 0"
            );
        }
        let _ = writeln!(entry, "  br label %b{}", sig.entry);
        incoming
            .entry(sig.entry)
            .or_default()
            .push(("entry".into(), eargs));
    } else if bodies_form && !matches!(mode, EntryMode::OtherEntry) {
        let b = body::start(r);
        let pred = if links.wasm_mid_dispatch {
            let row = links.row.unwrap();
            let regs: [String; 8] = crate::calls::REGS.map(|r| format!("%{r}"));
            let has_mid = r.entries.iter().any(|e| {
                e.0 != r.pc
                    && links
                        .narrow
                        .is_none_or(|n| n.pc != r.pc || n.enter.contains(&e.0))
            });
            let _ = writeln!(
                entry,
                "  %at_start = icmp eq i32 %pc_in, {}\n  br i1 %at_start, label %start, label %mid_tramp, !prof !5\nmid_tramp:",
                r.pc as i32
            );
            if has_mid {
                let name = body::mid_symbol(r.pc);
                entry += &row.call(
                    "mt",
                    crate::calls::How::Jump,
                    &format!("@{name}"),
                    &crate::calls::Args {
                        regs: regs.each_ref().map(String::as_str),
                        st: "%st",
                        mem: "%mem",
                        pc: "%pc_in",
                    },
                );
                wasm_mid_call = Some(name);
            } else {
                let _ = writeln!(
                    entry,
                    "  %ne = call i64 @tcir_leave(ptr %st, i32 %pc_in, i32 {EXIT_ENTRY})\n  unreachable"
                );
            }
            entry += "start:\n";
            let read = !r.split && links.reads_flags.is_none_or(|m| m.contains(&r.pc));
            if read {
                let _ = writeln!(
                    entry,
                    "  %eflags_p = getelementptr inbounds i8, ptr %st, i64 {S_FLAGS}\n  %eflags = load i32, ptr %eflags_p, align 4, !tbaa !2"
                );
            }
            "start"
        } else {
            entry_label
        };
        exchange(&mut entry, depth_at(r.pc).unwrap_or(0), true, "take");
        entered.push((entry.len(), b as usize));
        let _ = writeln!(entry, "  br label %b{b}");
        incoming
            .entry(b as usize)
            .or_default()
            .push((pred.into(), eargs));
    } else if let EntryMode::Primary(b) = mode {
        entered.push((entry.len(), b));
        let resume_callee = format!("t_{:x}_resume", r.pc);
        let resume_args_s = format!("{params}, ptr %mem, i32 %pc_in");
        let _ = writeln!(
            entry,
            "  %primary = icmp eq i32 %pc_in, {}\n  br i1 %primary, label %b{b}, label %other, !prof !5\nother:\n  %ret = tail call i64 @{resume_callee}({resume_args_s})\n  ret i64 %ret",
            r.pc as i32
        );
        primary_resume_call = Some((resume_callee, resume_args_s));
        incoming
            .entry(b)
            .or_default()
            .push((entry_label.into(), eargs));
    } else if r.entries.is_empty() {
        entered.push((entry.len(), 0));
        let _ = writeln!(entry, "  br label %b0");
        incoming
            .entry(0)
            .or_default()
            .push((entry_label.into(), eargs));
    } else {
        // A large jump table otherwise needs two dispatches on every
        // ordinary call: a sparse search for the initial guest PC, then
        // the actual switch. Leave the full search to trampoline resumes.
        let mut entries = r.entries.as_slice();
        if bodies_form && !links.mid_start && entries.first().is_some_and(|e| e.0 == r.pc) {
            entries = &entries[1..];
        }
        let narrow = links.narrow.filter(|n| n.pc == r.pc);
        let dispatch = if big_switch && depth_at(r.pc).unwrap_or(0) == 0 {
            entered.push((entry.len(), 0));
            let _ = writeln!(
                entry,
                "  %primary = icmp eq i32 %pc_in, {}\n  br i1 %primary, label %b0, label %resume, !prof !5\nresume:",
                r.pc as i32
            );
            incoming
                .entry(0)
                .or_default()
                .push((entry_label.into(), eargs.clone()));
            entries = &entries[1..];
            "resume"
        } else {
            entry_label
        };
        // With their places in the whole list.
        let entries: Vec<(usize, u32, B)> = match narrow {
            Some(n) => n.select(r, entries),
            None => {
                let first = r.entries.len() - entries.len();
                let all = entries.iter().enumerate();
                all.map(|(i, &(pc, b))| (first + i, pc, b)).collect()
            }
        };
        let cases: Vec<String> = entries
            .iter()
            .map(|&(_, pc, b)| {
                let ptr_resume = links
                    .pointer_flag_resumes
                    .is_some_and(|m| m.contains_key(&pc));
                let prefix = if ptr_resume || vectors || depth_at(pc).unwrap_or(0) > 0 {
                    "take"
                } else {
                    "b"
                };
                format!("i32 {}, label %{prefix}{b}", pc as i32)
            })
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
            && matches!(mode, EntryMode::Normal)
            && entries.len() >= 4
            && entries[0] == (0, r.pc, 0)
            && !leaves.iter().any(|l| l.pc == r.pc)
        {
            entry.push_str(", !prof !{!\"branch_weights\", i32 1");
            for &(i, ..) in &entries {
                let weight = if i == 0 { 2000 } else { 1 };
                let _ = write!(entry, ", i32 {weight}");
            }
            entry.push('}');
        }
        entry.push('\n');
        for &(_, pc, b) in &entries {
            let mut dispatch = dispatch.to_owned();
            let d = depth_at(pc).unwrap_or(0);
            let call_at = links.pointer_flag_resumes.and_then(|m| m.get(&pc)).copied();
            if call_at.is_some() || vectors || d > 0 {
                dispatch = format!("take{b}");
                let _ = writeln!(entry, "{dispatch}:");
                if let Some(call_at) = call_at {
                    let ok = format!("take{b}_rfok");
                    let bad = format!("take{b}_rfbad");
                    let esp = &eargs[6];
                    let off = runtime::exit_kind::RET_FLAGS_ESP_OFF;
                    let _ = writeln!(
                        entry,
                        "  %{dispatch}_rfp = getelementptr i8, ptr %st, i64 {off}\n  %{dispatch}_rfv = load i32, ptr %{dispatch}_rfp, align 4, !tbaa !2\n  %{dispatch}_rfeq = icmp eq i32 %{dispatch}_rfv, {esp}\n  br i1 %{dispatch}_rfeq, label %{ok}, label %{bad}, !prof !5\n{bad}:\n  call void @tcir_ret_flags_trap(ptr %st, i32 {}, i32 {esp})\n  unreachable\n{ok}:",
                        call_at as i32
                    );
                    dispatch = ok;
                }
                if vectors || d > 0 {
                    exchange(&mut entry, d, true, &dispatch);
                    entered.push((entry.len(), b as usize));
                }
                let _ = writeln!(entry, "  br label %b{b}");
            }
            incoming
                .entry(b as usize)
                .or_default()
                .push((dispatch.into(), eargs.clone()));
        }
        // An entry none of the blocks is.
        let _ = writeln!(entry, "noentry:");
        if bodies_form {
            // The report and the panic.
            let _ = writeln!(
                entry,
                "  %ne = call i64 @tcir_leave(ptr %st, i32 %pc_in, i32 {EXIT_ENTRY})\n  unreachable"
            );
        } else if tc.is_some() {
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
    let vga_planar = links.vga_planar && r.dos;
    // A recursive call folded into a loop enters the function without flags: never one that
    // reads its caller's.
    let has_cov = r
        .blocks
        .iter()
        .flat_map(|b| &b.ops)
        .any(|op| matches!(op, Op::Cov { .. }));
    let folds = !vga_planar
        && !has_cov
        && !r.split
        && !r.hooked
        && !bodies_form
        && !links.addresses.is_folded()
        && links.reads_flags.is_none_or(|m| !m.contains(&r.pc));
    let (recurrence, tail) = match mode {
        EntryMode::Primary(entry) if folds => {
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
            if folds
                && tail.is_none()
                && recurrence.is_none()
                && links.by_pc.is_some_and(|m| m.contains_key(&r.pc)) =>
        {
            recurrence::self_loop(r, i, leaves, &callee_pop)
                .filter(|_| tc.and_then(|resolve| resolve(r.pc)) == Some(format!("tcc_{:x}", r.pc)))
        }
        _ => None,
    };
    let deferred = self_loop.and_then(|plan| plan.deferred(r));
    let r = deferred.as_ref().unwrap_or(r);
    let copies = r.blocks.len();
    let divided = match mode {
        EntryMode::Normal if tc.is_some() => division::loop_copy(r),
        _ => None,
    };
    let r = divided.as_ref().map_or(r, |(_, copy)| copy);
    let entry_blocks: Vec<usize> = incoming.keys().copied().collect();
    let modes = predicate::rounding(r, &entry_blocks);
    let lo16 = live_lo16(r);
    let f32_plan = depths
        .filter(|_| tc.is_some())
        .and_then(|d| X87F32Plan::analyze(r, d, &modes));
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
    let writes = tc.filter(|_| self_loop.is_none() && !bodies_form).map(|_| {
        dirty_params(
            r,
            &forwarded,
            private_callbacks.iter().any(Option::is_some) || guarded_sites.contains(&true),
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
        EntryMode::Primary(entry) if vmask == 0 && !vga_planar => ranges::lookup_loop(r, entry),
        _ => None,
    };
    // A primary integer lookup can contain several already-unrolled
    // accesses per pointer. Check the displacements once at the header.
    let byte_latch = match mode {
        EntryMode::Primary(_)
            if vmask == 0
                && !vga_planar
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
        .filter(|_| !guarded_regs && !borrowed_check && !vga_planar && !links.addresses.is_folded())
        .and_then(|edge| ranges::ByteBases::find(r, edge));
    let move_loop = match mode {
        EntryMode::Primary(_) if vmask == 0 && !vga_planar => conditional_move_loop(r),
        _ => None,
    };
    let exchange = match mode {
        EntryMode::Primary(entry)
            if vmask == 0 && self_loop.is_none() && !vga_planar && !has_cov =>
        {
            reduce::Exchange::find(r, entry)
        }
        _ => None,
    };
    let mut grow_flags = HashMap::new();
    let append = match mode {
        EntryMode::Primary(_) => append_guards(r),
        _ => HashMap::new(),
    };
    let mut late = HashMap::new();
    let mut div_merges = std::collections::BTreeSet::new();
    let original_count = r.blocks.len();
    let r = copy.as_ref().map_or(r, |(_, copy)| copy);
    let flow = vectors.then(|| {
        // A leaf's copy or a call of its values, neither with any registers in it.
        let kept = |(bi, b): (usize, &Block)| {
            let Some(Op::Call(c)) = b.ops.last() else {
                return false;
            };
            let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
                return false;
            };
            let guarded = !bodies_form
                && (callback_body
                    || leaves.iter().any(|l| l.pc == r.pc)
                        && leaf::guarded_body(r, true, &callee_pop));
            c.cont.is_some()
                && !guarded
                && match leaves.iter().find(|l| l.pc == pc) {
                    Some(l) => tail.is_none() && vec_mask(l) == 0 && leaf::inline_return(l),
                    None if bodies_form => false,
                    None => {
                        let site = calls.get(bi).copied().flatten();
                        site.is_some_and(|s| s.signature.pc == pc)
                            && direct_entry(pc, links.by_pc, tc).is_some()
                    }
                }
        };
        let words = links.words.and_then(|w| w.get(&r.pc));
        vec_state::Flow::new(r, r.blocks.iter().enumerate().map(kept).collect(), words)
    });
    if let Some(flow) = &flow {
        for (i, &(at, to)) in entered.iter().enumerate().rev() {
            let mut load = String::new();
            vec_state::copy(&mut load, flow.entry(to), true, &format!("vin{i}"));
            entry.insert_str(at, &load);
        }
    }
    let mut link_slots = Vec::new();
    let predict = tc.is_some() && vmask == 0 && !vga_planar && matches!(mode, EntryMode::Normal);
    let live = if bodies_form {
        body::reachable(r, incoming.keys().copied().chain(copies..r.blocks.len()))
    } else {
        vec![true; r.blocks.len()]
    };
    let polled = if let Some(row) = links.row {
        body::poll_blocks(
            r,
            links.by_pc,
            links.facts,
            links.predicted,
            links.iat_calls,
            row,
            matches!(mode, EntryMode::OtherEntry),
        )
    } else {
        std::collections::BTreeSet::new()
    };
    let preserve_blocks: Vec<bool> = (0..r.blocks.len())
        .map(|bi| {
            !vga_planar
                && !has_cov
                && tc.is_some()
                && (reduce::fill(&r.blocks[bi], bi as B).is_some()
                    || reduce::descending(&r.blocks[bi], bi as B).is_some())
        })
        .collect();
    let mut skip_ops: Vec<(usize, usize)> = Vec::new();
    if let Some(p) = exchange {
        skip_ops.push((p.head, p.load));
    }
    if predict {
        for bi in 0..r.blocks.len() {
            if live[bi]
                && let Some(l) = ranges::link(r, bi)
            {
                skip_ops.push((bi, l.load));
                if let Some(s) = l.store() {
                    skip_ops.push((bi, s));
                }
            }
        }
    }
    let entry_targets: std::collections::HashSet<usize> = incoming.keys().copied().collect();
    let can_guard_loops = tc.is_some()
        && vmask == 0
        && !r.split
        && !guarded_regs
        && !borrowed_check
        && values.is_none()
        && self_loop.is_none()
        && tail.is_none()
        && divided.is_none()
        && exchange.is_none()
        && (links
            .row
            .is_some_and(|row| row.mid_apart && !matches!(mode, EntryMode::OtherEntry))
            || matches!(mode, EntryMode::Primary(_)));
    let loop_bases = if tc.is_some()
        && values.is_none()
        && self_loop.is_none()
        && tail.is_none()
        && divided.is_none()
    {
        ranges::LoopBases::analyze(
            r,
            links.addresses,
            &entry_targets,
            can_guard_loops,
            |pc| {
                links
                    .narrow
                    .is_none_or(|n| n.pc != r.pc || n.enter.contains(&pc))
            },
            byte_bases.map(|b| b.head),
        )
    } else {
        ranges::LoopBases::default()
    };
    let mut guard_edges: Vec<(usize, B)> = loop_bases.guards.keys().copied().collect();
    if let Some(bb) = byte_bases {
        for (bi, b) in r.blocks.iter().enumerate() {
            if bi != bb.head as usize
                && b.ops.iter().any(|op| {
                    matches!(
                        op,
                        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.to == bb.head
                    )
                })
            {
                guard_edges.push((bi, bb.head));
            }
        }
    }
    let caller_saved_abi = links.row.is_some_and(|row| row.arch != "wasm32");
    let body_entries: Vec<usize> = incoming.keys().copied().collect();
    let frame = (!vga_planar && !r.hooked)
        .then(|| links.frames.and_then(|f| f.get(&r.pc)))
        .flatten()
        .map(|f| {
            frame::Words::new(
                f,
                r,
                matches!(mode, EntryMode::OtherEntry),
                &body_entries,
                bodies_form,
                caller_saved_abi,
                &live,
                &preserve_blocks,
                &skip_ops,
                &guard_edges,
                &polled,
            )
        });
    let enable_zext_phis = tc.is_some()
        && links.row.is_none_or(|row| row.arch != "wasm32")
        && values.is_none()
        && self_loop.is_none()
        && tail.is_none()
        && divided.is_none();
    let need_entry_esp =
        bodies_form && frame.is_some() && links.row.is_none_or(|row| row.arch != "wasm32");
    let zext_plan = if tc.is_some() {
        ranges::ZextPlan::analyze(
            r,
            links.addresses,
            enable_zext_phis,
            incoming.keys().copied(),
            need_entry_esp && !links.addresses.is_folded(),
            &loop_bases.zext_indices,
            &polled,
        )
    } else {
        ranges::ZextPlan::empty(r.blocks.len())
    };
    if zext_plan.entry_mask != 0 {
        let mut ez = String::new();
        for k in 0..8usize {
            if zext_plan.entry_mask & (1 << k) != 0 && entry_regs[k] != "0" {
                let _ = writeln!(ez, "  %ez{k} = zext i32 {} to i64", entry_regs[k]);
            }
        }
        entry.insert_str(entry_zext_pos, &ez);
    }
    let mut incoming_z: HashMap<usize, Vec<(String, [Option<String>; 8])>> = HashMap::new();
    for (&bi, edges) in &incoming {
        let mask = zext_plan.phis.get(bi).copied().unwrap_or(0);
        for (label, _) in edges {
            let zargs = std::array::from_fn(|k| {
                (mask & (1 << k) != 0).then(|| {
                    if entry_regs[k] == "0" {
                        "0".into()
                    } else {
                        format!("%ez{k}")
                    }
                })
            });
            incoming_z
                .entry(bi)
                .or_default()
                .push((label.clone(), zargs));
        }
    }
    let mut leave_spills: body::SpillGroups = Vec::new();
    let fallback_facts = body::FallbackFacts::default();
    let separate_mid = matches!(mode, EntryMode::OtherEntry)
        && (links.row.is_none_or(|row| row.mid_apart) || links.internal_mid);
    let intra_ret_blocks =
        if tc.is_some() && !r.split && !r.real && values.is_none() && !separate_mid {
            body::intra_frame_ret_blocks_with(r, &callee_pop)
        } else {
            vec![false; r.blocks.len()]
        };
    let fn_returns_flags = r.hooked
        || guarded_regs
        || values.is_some()
        || links.returns_flags.is_none_or(|m| m.contains(&r.pc));
    let has_ret_wild_flags = !bodies_form
        && tc.is_some()
        && !r.split
        && !r.real
        && values.is_none()
        && !fn_returns_flags
        && r.drop_ret_flags
        && r.blocks.iter().any(|b| {
            matches!(
                b.ops.last(),
                Some(Op::Br(Target::Out(x))) if x.kind == EXIT_RET && x.flags != 0
            )
        });
    if !bodies_form && (intra_ret_blocks.iter().any(|&b| b) || has_ret_wild_flags) {
        // H284 / H366: snapshot `[entry_esp]` at entry for portable `pc != %entry_ret` checks.
        let mut er = String::new();
        let p = body::emit_mem_ptr(&mut er, "%e6", "%er_", links.addresses.is_folded());
        let _ = writeln!(er, "  %entry_ret = load i32, ptr {p}, align 1, !tbaa !4");
        entry.insert_str(entry_zext_pos, &er);
    }
    let mut fn_rec = check::FnRecord::default();
    for bi in 0..r.blocks.len() {
        if !live[bi] {
            bodies.push((String::new(), Vec::new()));
            continue;
        }
        let link = predict.then(|| ranges::link(r, bi)).flatten();
        if link.and_then(ranges::Link::store).is_some() {
            link_slots.push(bi);
        }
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
                .any(|op| matches!(op, Op::Packed { wide: true, op, .. } if !op.is_mask()))
            && !ops.iter().any(|op| {
                op.is_helper() || matches!(op, Op::Call(_) | Op::Spin(_) | Op::Cov { .. })
            });
        // A periodic handoff looks costly to LLVM, even in an otherwise
        // register-only loop. Pair iterations to expose short recurrences.
        // Each original handoff test still runs at its original position.
        let unroll_spin = tc.is_some() && !has_cov && reduce::register_spin(ops);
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
        let apart = if !links.addresses.is_flat() || links.row.is_some() {
            ranges::Apart::default()
        } else {
            ranges::neighbours_apart(&r.blocks[bi])
        };
        let mut addr_cache = ranges::AddrCache::default();
        addr_cache.seed_block(
            bi,
            ops,
            links.addresses,
            &apart,
            zext_plan.phis[bi],
            need_entry_esp
                && !links.addresses.is_folded()
                && zext_plan.entry_mask & (1 << P_ESP) != 0,
        );
        let mut lx = Lx {
            wasm: links.wasm,
            vga_planar,
            cov_sym: links.cov_sym.unwrap_or("tcir_cov"),
            depths,
            depth: depth_at(r.blocks[bi].pc),
            bad_depth: false,
            f32_plan: f32_plan.as_ref(),
            local_fcc,
            live_lo16: &lo16,
            fp_cmps: HashMap::new(),
            ops_start: 0,
            modes: &modes,
            rc: Some(0),
            index_alias: None,
            integer_leaf,
            repeated_divisor,
            divisor_source: divided
                .as_ref()
                .and_then(|(source, copy)| (bi + 1 == copy.blocks.len()).then_some(*source)),
            reusable,
            borrowed_check,
            copy_flags: None,
            private_regs: guarded_regs,
            can_forward: !forwarded.is_empty(),
            by_pc: links.by_pc,
            chunk_tail,
            summaries: links.summaries,
            values,
            fast_call: calls.get(bi).copied().flatten(),
            dead_returns: links.dead_returns,
            carry_returns: links.carry_returns,
            // A private register frame and a returned value are the caller's to interpret.
            returns_flags: r.hooked
                || guarded_regs
                || values.is_some()
                || links.returns_flags.is_none_or(|m| m.contains(&r.pc)),
            pointer_returns_flags: links
                .pointer_returns_flags
                .is_some_and(|m| m.contains(&r.pc)),
            pointer_flag_calls: links.pointer_flag_calls,
            row: links.row,
            reads_flags: links.reads_flags,
            writes_direction: links.writes_direction || (r.dos && r.writes_df),
            flag_returns: links.returns_flags,
            mid: matches!(mode, EntryMode::OtherEntry),
            wasm_mid_dispatch: links.wasm_mid_dispatch,
            internal_mid: links.internal_mid,
            intra_ret: intra_ret_blocks[bi],
            ret_pops: links.ret_pops,
            leave_spills: &mut leave_spills,
            facts: links.facts,
            fallback_facts: &fallback_facts,
            narrow: links.narrow,
            guarded_return,
            forward_callbacks: private_callbacks.get(bi).is_some_and(Option::is_some)
                || guarded_sites.get(bi) == Some(&true),
            cold_flags: Vec::new(),
            private_callbacks: &private_callbacks,
            late_call_flags: &late_call_flags,
            callback_body,
            indirect: sites.and_then(|m| m.get(&bi)).map_or(&[], Vec::as_slice),
            profiled: links.profiled,
            predicted: links.predicted,
            iat_calls: links.iat_calls,
            leaves,
            unroll_pairs: unroll_packed || unroll_spin,
            exchange,
            link,
            move_loop,
            lookup_loop,
            byte_bases,
            loop_bases: &loop_bases,
            fold: ranges::FoldPlan::default(),
            grow: append.get(&bi).copied(),
            grow_flags: &mut grow_flags,
            tail,
            self_loop,
            div_merges: &mut div_merges,
            polled: &polled,
            linear_bases: 0,
            addresses: links.addresses,
            ro_ranges: links.ro_ranges,
            // In the body form the registers are in no struct.
            apart,
            frame: (frame.as_ref()).map_or_else(Default::default, |f| f.tags(r, bi)),
            native_sse,
            dirty: write.pending,
            resumed: write.resumed,
            r,
            bi,
            body: String::new(),
            cur: format!("b{bi}"),
            incoming: HashMap::new(),
            incoming_z: HashMap::new(),
            zext_phis: &zext_plan.phis,
            zext_defs: &zext_plan.defs[bi],
            addr_cache,
            cache_write: true,
            late,
            n: 0,
            tc,
            decls: std::mem::take(decls),
            fn_rec: &mut fn_rec,
            vmask,
            vec: flow.as_ref(),
            at: 0,
            fast: 0..0,
            fast_suffix: None,
            preserve_accesses: preserve_blocks[bi],
            tso_mode: links.tso_mode,
            tso_suffix: links.tso_suffix,
        };
        if polled.contains(&bi) {
            lx.emit_attention_poll(bi);
        }
        if !r.real
            && (byte_latch == Some(bi)
                || (matches!(mode, EntryMode::Primary(i) if i == bi)
                    && r.blocks.len() == 2
                    && lx.vmask == 0
                    && lx.tail.is_none()
                    && recurrence.is_none()
                    // A wrap can resume the multi-entry copy only at native
                    // depth. It cannot abandon pending local continuations.
                    && self_loop.is_none()
                    && ranges::stack_frame(&r.blocks[bi])))
        {
            lx.check_displacements();
        }
        match mode {
            EntryMode::Primary(_) if lx.vmask == 0 && lx.pair_divide(copied_return).is_some() => {}
            EntryMode::Primary(_) if recurrence.as_ref().is_some_and(|p| p.first == bi) => {
                let Some(Op::Call(c)) = ops.last() else {
                    unreachable!()
                };
                lx.ops(0..ops.len() - 1);
                recurrence.as_ref().unwrap().emit(&mut lx, c);
                lx.ops(ops.len() - 1..ops.len());
            }
            EntryMode::Normal
                if !r.real
                    && lx.vmask == 0
                    && links.caller.and_then(|c| lx.product_loop(c)).is_some() => {}
            _ if !r.real && lx.target_table().is_some() => {}
            _ => {
                if tc.is_some() && lx.vmask & 0xff != 0 && lx.body.is_empty() {
                    lx.copy_vector_prefix(ops);
                }
                if lx.vmask == 0
                    && !(r.dos || r.real)
                    && let Some((first, c)) = lx.flag_suffix(ops)
                {
                    lx.ops(0..first);
                    let name = lx.val((ops.len() - 1) as V);
                    lx.copy_flags = Some(first as V);
                    lx.at = ops.len() - 1;
                    lx.call_tc(c, &name);
                } else {
                    lx.ops(0..ops.len());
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
        // Those of the module's other functions too: a plan given up below must not lose them.
        *decls = lx.decls;
        // Like Rust mode's fpu_stack_underflow marker, an unmapped
        // operand invalidates the plan for the entire function.
        // Every internal branch must agree with the shared plan, including
        // jump-table cases. Call continuations instead import the post-call depth.
        if lx.bad_depth
            || lx.depth.is_some()
                && ops.iter().any(|op| match op {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        depth_at(r.blocks[e.to as usize].pc) != lx.depth
                    }
                    _ => false,
                })
        {
            return emit_with(
                out,
                r,
                tc,
                decls,
                mode,
                native_sse,
                leaves,
                Links {
                    depths: None,
                    ..links
                },
                rec,
            );
        }
        late = lx.late;
        for (k, v) in lx.incoming {
            incoming.entry(k).or_default().extend(v);
        }
        for (k, v) in lx.incoming_z {
            incoming_z.entry(k).or_default().extend(v);
        }
        bodies.push((lx.body, lx.cold_flags));
    }
    let mut guarded_ret_call: Option<(String, String)> = None;
    let head = match (tc.is_some(), &mode) {
        _ if links.row.is_some() => {
            let row = links.row.unwrap();
            let (name, linkage, more) = match mode {
                EntryMode::OtherEntry if row.mid_apart => {
                    (body::mid_symbol(r.pc), "dso_local ", row.mid_section)
                }
                EntryMode::OtherEntry if links.internal_mid => {
                    (body::mid_symbol(r.pc), "internal ", "")
                }
                // Bodies are externally linked within the generated image.
                // Direct calls need no indirection through the GOT.
                _ if links.tso_suffix.is_some() => (
                    format!("{}_{}", body::symbol(r.pc), links.tso_suffix.unwrap()),
                    "internal ",
                    if links.tso_suffix == Some("tso") {
                        " noinline"
                    } else {
                        ""
                    },
                ),
                _ => (body::symbol(r.pc), "dso_local ", ""),
            };
            row.define_as(&name, linkage, more).trim_end().to_string()
        }
        (true, _) if values.is_some() => values.unwrap().head(true),
        (true, EntryMode::OtherEntry) => format!(
            "define internal i64 @t_{:x}_resume({params}, ptr %mem, i32 %pc_in) noinline cold {{",
            r.pc
        ),
        (true, _) if guarded_return => {
            let (link, attr) = if leaves.iter().any(|l| l.pc == r.pc) {
                ("internal ", " alwaysinline")
            } else {
                ("dso_local ", "")
            };
            let ret_callee = format!("t_{:x}_ret", r.pc);
            let ret_args_s = format!("{params}, ptr %mem, i32 %pc_in, i64 -1");
            let head = format!(
                "define {link}i64 @t_{0:x}({params}, ptr %mem, i32 %pc_in){attr} {{\n  %r = tail call i64 @{ret_callee}({ret_args_s})\n  ret i64 %r\n}}\ndefine {link}i64 @{ret_callee}({params}, ptr %mem, i32 %pc_in, i64 %dead_return){attr} {{",
                r.pc
            );
            guarded_ret_call = Some((ret_callee, ret_args_s));
            head
        }
        (true, _) if leaves.iter().any(|l| l.pc == r.pc) => {
            format!(
                "define internal i64 @t_{:x}({params}, ptr %mem, i32 %pc_in) alwaysinline {{",
                r.pc
            )
        }
        (true, _) => format!(
            "define dso_local i64 @t_{:x}(ptr %st, ptr %mem, i32 %pc_in) {{",
            r.pc
        ),
        (false, _) if r.entries.is_empty() => format!(
            "define i32 @r_{:x}(ptr noalias %st, ptr %mem) nounwind {{",
            r.pc
        ),
        (false, _) => format!(
            "define i32 @r_{:x}(ptr noalias %st, ptr %mem, i32 %pc_in) nounwind {{",
            r.pc
        ),
    };
    assert!(
        !chunk_tail
            || head
                == format!(
                    "define dso_local i64 @t_{:x}(ptr %st, ptr %mem, i32 %pc_in) {{",
                    r.pc
                ),
        "a chunk that jumps to its siblings isn't the plain function: {head}"
    );
    let mut extra_blocks = match (links.row, frame.as_ref().and_then(|f| f.promote.as_ref())) {
        (Some(row), Some(p)) if !leave_spills.is_empty() => {
            body::emit_spill_blocks(row, &p.slots, links.addresses, &leave_spills)
        }
        _ => Vec::new(),
    };
    let mut texts: Vec<&mut String> = bodies
        .iter_mut()
        .map(|(body, _)| body)
        .chain(extra_blocks.iter_mut())
        .collect();
    body::prepend_entry_ret(links.row, r.pc, links.addresses, &mut entry, &texts);
    body::thread_state(links.row, &mut entry, &mut texts);
    let _ = writeln!(out, "{head}\nentry:");
    if let Some(p) = frame.as_ref().and_then(|f| f.promote.as_ref()) {
        *out += &p.allocas();
    }
    if links.tso_mode == tso::TsoMode::Dynamic {
        let load = shared_load(Shared::Parallel, links.wasm);
        let _ = writeln!(
            out,
            "  %tso_flag = alloca i1, align 1\n  %tso_p0 = {load}\n  %tso_v0 = icmp ne i8 %tso_p0, 0\n  store i1 %tso_v0, ptr %tso_flag, align 1"
        );
    }
    if f32_plan.as_ref().is_some_and(X87F32Plan::any_narrow) {
        for k in 0..8 {
            let _ = writeln!(out, "  %fs{k} = alloca float, align 4");
        }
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
    if let Some(plan) = self_loop {
        plan.init(out);
    }
    let _ = writeln!(out, "{entry}");
    for (bi, (body, cold_flags)) in bodies.iter().enumerate().filter(|(bi, _)| live[*bi]) {
        let _ = writeln!(out, "b{bi}:");
        let is_polled = polled.contains(&bi);
        let inc = incoming.get(&bi).map_or(&[][..], |v| &v[..]);
        let wide = (!is_polled && !vga_planar && !has_cov)
            .then(|| tc.and_then(|_| reduce::WideSum::find(&r.blocks[bi].ops, bi, inc)))
            .flatten();
        let mut truncs = Vec::new();
        for k in 0..NP {
            if wide.as_ref().is_some_and(|w| w.replaces(k)) {
                continue;
            }
            if !is_polled
                && k == P_FLAGS as usize
                && let Some(plan) = late.get(&bi)
            {
                plan.emit_phis(out, bi, inc);
                continue;
            }
            if !is_polled
                && k == P_FLAGS as usize
                && wide.is_none()
                && inc.len() > 1
                && !grow_flags.is_empty()
                && grow_flag_phi(out, bi, inc, &grow_flags).is_some()
            {
                continue;
            }
            let pname = if is_polled {
                format!("%b{bi}_pin{k}")
            } else {
                format!("%b{bi}_p{k}")
            };
            if inc.is_empty() {
                // Unreachable block: its parameters are undefined.
                let _ = writeln!(out, "  {pname} = add i32 0, 0");
                if !is_polled && k < 8 && zext_plan.phis[bi] & (1 << k) != 0 {
                    let _ = writeln!(out, "  %b{bi}_p{k}z = add i64 0, 0");
                }
                continue;
            }
            if !is_polled && k < 8 && zext_plan.phis[bi] & (1 << k) != 0 {
                let inc_z = &incoming_z[&bi];
                let list: Vec<String> = inc_z
                    .iter()
                    .map(|(l, za)| format!("[ {}, %{l} ]", za[k].as_deref().unwrap()))
                    .collect();
                let _ = writeln!(out, "  %b{bi}_p{k}z = phi i64 {}", list.join(", "));
                truncs.push(k);
                continue;
            }
            let list: Vec<String> = inc
                .iter()
                .map(|(l, a)| format!("[ {}, %{l} ]", a[k]))
                .collect();
            let _ = writeln!(out, "  {pname} = phi i32 {}", list.join(", "));
        }
        if let Some(wide) = wide {
            wide.emit(out, bi, inc);
        }
        for k in truncs {
            let _ = writeln!(out, "  %b{bi}_p{k} = trunc i64 %b{bi}_p{k}z to i32");
        }
        let late_plan = (!is_polled).then(|| late.get(&bi)).flatten();
        if let Some(plan) = late_plan
            && cold_flags.is_empty()
        {
            plan.emit_shared(out);
        }
        if !is_polled && div_merges.contains(&bi) && late_plan.is_none() {
            let _ = writeln!(out, "  %b{bi}_preserved = add i32 %b{bi}_p{P_FLAGS}, 0");
        }
        let mut start = 0;
        for (i, &at) in cold_flags.iter().enumerate() {
            out.push_str(&body[start..at]);
            start = at;
            if let Some(plan) = late_plan {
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
    for extra in &extra_blocks {
        out.push_str(extra);
    }
    let _ = writeln!(out, "}}\n");
    if let Some(name) = wasm_mid_call {
        fn_rec.call_static(&name, links.row.unwrap().param_types());
    } else if let Some((callee, args_s)) = primary_resume_call {
        fn_rec.call_from_args(&callee, &args_s);
    }
    if let Some((callee, args_s)) = guarded_ret_call {
        fn_rec.call_from_args(&callee, &args_s);
    }
    rec.extend(fn_rec);
}
