//! tc only. A straight run of x87 operations (including intervening integer and memory
//! operations) shares a TOP and control-word guard. Its cold copy is a separate LLVM
//! function so even a long chain's exact arithmetic stays out of the hot function.

use super::*;
use std::collections::BTreeMap;
use std::ops::Range;

#[path = "llvm_x87_bytes.rs"]
mod bytes;
#[path = "llvm_x87_chop.rs"]
mod chop;
pub(super) use chop::Chop;
#[path = "llvm_x87_fill.rs"]
mod fill;
#[path = "llvm_x87_remainder.rs"]
mod remainder;
#[path = "llvm_x87_inputs.rs"]
mod reuse;
#[path = "llvm_x87_sums.rs"]
mod sums;

/// Runtime calls with only floating-point operands and no access to the
/// CPU or guest memory. Return the symbol and the slot receiving its result.
/// FYL2X and FYL2XP1 have a separate Pop in the IR.
pub(super) fn numeric_helper(f: X87Rt) -> (&'static str, u32) {
    match f {
        X87Rt::F2xm1 => ("tcir_f2xm1", 0),
        X87Rt::Scale => ("tcir_fscale", 0),
        X87Rt::Yl2x => ("tcir_fyl2x", 1),
        X87Rt::Yl2xp1 => ("tcir_fyl2xp1", 1),
    }
}

// FST without a pop often saves a partial result before extending
// the same computation. Skip only address arithmetic between steps.
fn following(ops: &[Op], i: usize) -> impl Iterator<Item = &Op> {
    ops[i + 1..]
        .iter()
        .filter(|op| !matches!(op, Op::Const(_) | Op::Param(_) | Op::Bin(..)))
}

// FLD [global], FADD ST(0), ST(i), FST [global]. Each repeated
// update consumes the previous sum. This selects a lowering only.
fn absolute_sum(ops: &[Op], i: usize) -> Option<u32> {
    if !matches!(ops[i], Op::X87(X87::Arith(FOp::Add, 0, FSrc::St(k))) if k > 0) {
        return None;
    }
    let Op::X87(X87::StoreF64(out)) = following(ops, i).next()? else {
        return None;
    };
    let Op::Const(dst) = ops[*out as usize] else {
        return None;
    };
    let Op::X87(X87::LoadF64(input)) = ops[..i]
        .iter()
        .rev()
        .find(|op| !matches!(op, Op::Const(_) | Op::Param(_) | Op::Bin(..)))?
    else {
        return None;
    };
    matches!(ops[*input as usize], Op::Const(src) if src == dst).then_some(dst)
}

// Adjacent sums and differences can lead SLP to compute *both* packed
// operations and blend the lanes. With a divide between updates, that
// also serializes the independent accumulator on the slow quotient.
// On repeated updates to one stack slot, a separate multiply to quiet
// each stored result would delay the following addition.
// This selects a lowering only. It never permits memory forwarding.
fn accumulator_updates(ops: &[Op]) -> bool {
    let mut previous: Option<(u32, i32, bool)> = None;
    let mut absolute = None;
    let mut divided = false;
    for (i, op) in ops.iter().enumerate() {
        let Op::X87(X87::Arith(op, 0, src)) = op else {
            continue;
        };
        let add = match op {
            FOp::Div | FOp::DivR => {
                divided = true;
                continue;
            }
            FOp::Add => true,
            FOp::Sub | FOp::SubR => false,
            FOp::Mul => continue,
        };
        if let Some(dst) = absolute_sum(ops, i)
            && absolute.replace(dst) == Some(dst)
        {
            return true;
        }
        if let Some(Op::X87(X87::StoreF64(addr))) = following(ops, i).next()
            && let Some((base, offset)) = ranges::displacement(ops, *addr)
        {
            if let Some((p, off, was_add)) = previous
                && p == base
            {
                if divided && add != was_add && off.abs_diff(offset) == 8 {
                    return true;
                }
                if base == 6
                    && off == offset
                    && let FSrc::Mem64(input) = src
                    && ranges::displacement(ops, *input) == Some((base, offset))
                {
                    return true;
                }
            }
            previous = Some((base, offset, add));
            divided = false;
        }
    }
    false
}

// When several scalar sums are updated on every trip, keeping the sum in
// the destination register avoids a copy and a separate quieting multiply
// on each recurrence. Require distinct fields of one stationary base. This
// selects instructions only. The guest loads and stores stay in order.
fn sum_field(ops: &[Op], i: usize) -> Option<(u32, i32)> {
    let Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(src))) = ops[i] else {
        return None;
    };
    let Op::X87(X87::StoreF64(dst)) = following(ops, i).next()? else {
        return None;
    };
    let slot = ranges::displacement(ops, src)?;
    (ranges::displacement(ops, *dst) == Some(slot)).then_some(slot)
}

pub(super) fn parallel_sums(ops: &[Op], bi: usize) -> bool {
    let Some(back) = ops.iter().find_map(|op| match op {
        Op::BrIf(_, Target::Block(e)) if e.to as usize == bi => Some(e),
        _ => None,
    }) else {
        return false;
    };
    let mut fields = (0..ops.len()).filter_map(|i| sum_field(ops, i));
    let Some((base, first)) = fields.next() else {
        return false;
    };
    if ranges::displacement(ops, back.args[base as usize]) != Some((base, 0)) {
        return false;
    }
    let mut others = fields.filter(|&(reg, off)| reg == base && off != first);
    others
        .next()
        .is_some_and(|second| others.any(|field| field != second))
}

// Repeated memory arithmetic feeding a square root is a long latency
// path. On x86-64, use the SSE2 operation itself to quiet the inputs,
// keeping canonicalization multiplies out of the dependency chain.
// Limit this to self loops to retain SLP for independent vector updates.
pub(super) fn sqrt_prefix(ops: &[Op], bi: usize) -> usize {
    let Some(end) = ops
        .iter()
        .position(|op| matches!(op, Op::X87(X87::Un(FUn::Sqrt))))
    else {
        return 0;
    };
    if !ops[end..]
        .iter()
        .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi))
    {
        return 0;
    }
    let inputs = ops[..end]
        .iter()
        .filter(|op| matches!(op, Op::X87(X87::Arith(_, 0, FSrc::Mem64(_)))));
    if inputs.take(2).count() == 2 { end } else { 0 }
}

/// A scalar slot needs at least three stores to be worth guarding. Ask
/// for the x86 variant only when an explicit stack add can feed one.
pub(super) fn sum_loop(ops: &[Op], bi: usize) -> bool {
    ops.iter()
        .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi))
        && ops
            .iter()
            .filter(|op| matches!(op, Op::X87(X87::StoreF64(_))))
            .nth(2)
            .is_some()
        && ops.iter().enumerate().any(|(i, op)| {
            matches!(op, Op::X87(X87::Arith(FOp::Add, 0, FSrc::St(1))))
                && matches!(following(ops, i).next(), Some(Op::X87(X87::StoreF64(_))))
        })
}

/// A resume edge can hide constant initial values from LLVM's sparse
/// conditional constant propagation. Look for multiple products carried
/// around a self loop and initialized just before it, possibly through
/// a register copy block. These are predictions only. The fast path tests
/// each value and leaves the original backedge operands in the PHIs.
fn product_seeds(r: &Region, bi: usize, back: &Edge) -> Vec<(usize, u32)> {
    let updates = &r.blocks[bi].ops;
    let product = |k: usize| matches!(updates[back.args[k] as usize], Op::Bin(Bin::Mul, ..));
    if (0..P_FLAGS as usize)
        .filter(|&k| product(k))
        .nth(1)
        .is_none()
    {
        return Vec::new();
    }
    let mut to = bi;
    for _ in 0..2 {
        let mut incoming = None;
        for (from, block) in r.blocks.iter().enumerate() {
            if from == bi {
                continue;
            }
            for op in &block.ops {
                if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
                    && e.to as usize == to
                    && incoming.replace((from, e)).is_some()
                {
                    return Vec::new();
                }
            }
        }
        let Some((from, edge)) = incoming else {
            break;
        };
        let ops = &r.blocks[from].ops;
        let mut seeds = Vec::new();
        let mut forwarded = true;
        for k in (0..P_FLAGS as usize).filter(|&k| product(k)) {
            match ops[edge.args[k] as usize] {
                Op::Const(v) => seeds.push((k, v)),
                Op::Param(p) if p as usize == k => (),
                _ => forwarded = false,
            }
        }
        if seeds.len() >= 2 {
            return seeds;
        }
        if !seeds.is_empty() || !forwarded {
            break;
        }
        to = from;
    }
    Vec::new()
}

// A conditional square root can have a chain of differences in the
// preceding block. Use the same SSE2 quieting there and on intermediate
// stores, limited to short acyclic leaves with a fixed stack.
pub(super) fn branch_sqrt(r: &Region) -> bool {
    if r.split || !(3..=12).contains(&r.blocks.len()) {
        return false;
    }
    let ops = &r.blocks[0].ops;
    let [.., Op::BrIf(_, yes), Op::Br(no)] = ops.as_slice() else {
        return false;
    };
    let sqrt = |t: &Target| {
        matches!(t, Target::Block(e)
            if matches!(r.blocks[e.to as usize].ops.first(), Some(Op::X87(X87::Un(FUn::Sqrt)))))
    };
    (sqrt(yes) || sqrt(no))
        && ops
            .iter()
            .filter(|op| {
                matches!(
                    op,
                    Op::X87(X87::Arith(FOp::Sub | FOp::SubR, 0, FSrc::Mem64(_)))
                )
            })
            .nth(1)
            .is_some()
        && ops.iter().any(|op| matches!(op, Op::X87(X87::StoreF64(_))))
        && r.blocks.iter().enumerate().all(|(i, b)| {
            b.ops.iter().all(|op| match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => e.to as usize > i,
                Op::Call(_) => false,
                _ => true,
            })
        })
}

// Detect an unrolled recurrence that divides, scales and stores a
// coefficient, then reads it back in a later multiplication. Intervening
// writes can alias the slot. Keep all accesses and use this only to
// choose SSE2 arithmetic that quiets the result before its store.
fn scaled_recurrence(ops: &[Op]) -> bool {
    let mut slot = None;
    let mut uses = 0;
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::X87(X87::Arith(FOp::Div | FOp::DivR, 0, _)) => {
                let mut next = following(ops, i);
                if matches!(next.next(), Some(Op::X87(X87::Arith(FOp::Mul, 0, _))))
                    && let Some(Op::X87(X87::StoreF64(dst))) = next.next()
                {
                    slot = ranges::displacement(ops, *dst);
                }
            }
            Op::X87(X87::Arith(FOp::Mul, 0, FSrc::Mem64(src)))
                if slot.is_some() && slot == ranges::displacement(ops, *src) =>
            {
                slot = None;
                uses += 1;
                if uses == 2 {
                    return true;
                }
            }
            _ => (),
        }
    }
    false
}

// An unrolled update scales an independent term by a live stack value,
// adds the destination element and writes it back. Select a memory ADDSD
// only for the last add, retaining the original order of all operations.
fn scaled_update(ops: &[Op], i: usize) -> Option<FSrc> {
    let Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(a))) = ops[i] else {
        return None;
    };
    let mut uses = following(ops, i);
    let Some(Op::X87(X87::StoreF64(out))) = uses.next() else {
        return None;
    };
    if !matches!(uses.next(), Some(Op::X87(X87::Pop)))
        || ranges::displacement(ops, a)? != ranges::displacement(ops, *out)?
    {
        return None;
    }
    // The live scale may be either the source of FMUL or the value
    // duplicated by FLD ST(i) immediately before multiplying by memory.
    let mut previous = ops[..i].iter().rev().filter(|op| matches!(op, Op::X87(_)));
    match previous.next()? {
        Op::X87(X87::Arith(FOp::Mul, 0, src @ FSrc::St(1..))) => Some(*src),
        Op::X87(X87::Arith(FOp::Mul, 0, src @ FSrc::Mem64(_)))
            if matches!(previous.next(), Some(Op::X87(X87::PushSt(_)))) =>
        {
            Some(*src)
        }
        _ => None,
    }
}

pub(super) fn scaled_updates(ops: &[Op], bi: usize) -> bool {
    ops.iter()
        .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi))
        && (0..ops.len())
            .filter_map(|i| scaled_update(ops, i))
            .nth(2)
            .is_some()
}

// Butterfly updates store both differences and sums. A separate
// quieting multiply for each store doubles the number of multiplies.
// Select only the lowering, preserving every intervening memory access.
pub(super) fn paired_outputs(ops: &[Op], bi: usize, butterfly: bool) -> bool {
    if !ops
        .iter()
        .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi))
    {
        return false;
    }
    let (mut sums, mut differences) = (0, 0);
    for (i, op) in ops.iter().enumerate() {
        let count = match op {
            Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(_))) => &mut sums,
            Op::X87(X87::Arith(FOp::Sub, 0, FSrc::St(1..))) => &mut differences,
            _ => continue,
        };
        let mut uses = following(ops, i);
        if matches!(uses.next(), Some(Op::X87(X87::StoreF64(_))))
            && matches!(uses.next(), Some(Op::X87(X87::Pop)))
        {
            *count += 1;
        }
    }
    if differences != 0 || sums < 3 {
        return butterfly && sums >= 2 && differences >= 2;
    }
    // A second common shape is a row of destination += x * y.
    // The final ADDSD already quiets the result. Keep both loads of
    // every product, as either may alias a preceding destination.
    let mut fp = ops.iter().filter_map(|op| match op {
        Op::X87(x) => Some(*x),
        _ => None,
    });
    while let Some(load) = fp.next() {
        let (
            X87::LoadF64(_),
            Some(X87::Arith(FOp::Mul, 0, FSrc::Mem64(_))),
            Some(X87::Arith(FOp::Add, 0, FSrc::Mem64(add))),
            Some(X87::StoreF64(store)),
            Some(X87::Pop),
        ) = (load, fp.next(), fp.next(), fp.next(), fp.next())
        else {
            return false;
        };
        // A register-indexed accumulator can have distinct SSA names
        // for the two evaluations of the same effective address.
        let indexed = matches!((&ops[add as usize], &ops[store as usize]),
            (Op::Bin(Bin::Add, a, b), Op::Bin(Bin::Add, c, d)) if a == c && b == d);
        if !indexed
            && !ranges::displacement(ops, add)
                .is_some_and(|a| Some(a) == ranges::displacement(ops, store))
        {
            return false;
        }
    }
    true
}

// FST m64 followed by FSTP ST(i) saves the same result to memory
// and to a carried register. Quiet it once in the arithmetic so a
// later iteration can consume either copy without another multiply.
fn carried_store(ops: &[Op], bi: usize) -> bool {
    ops.iter()
        .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if (e.to as usize) <= bi))
        && ops.iter().enumerate().any(|(i, op)| {
            if !matches!(op, Op::X87(X87::Arith(_, 0, _))) {
                return false;
            }
            let mut uses = following(ops, i);
            matches!(uses.next(), Some(Op::X87(X87::StoreF64(_))))
                && matches!(uses.next(), Some(Op::X87(X87::SetSt(1..))))
                && matches!(uses.next(), Some(Op::X87(X87::Pop)))
        })
}

pub(super) fn store_chain(ops: &[Op], bi: usize) -> bool {
    ops.iter()
        .enumerate()
        .filter(|(i, op)| {
            if !matches!(op, Op::X87(X87::Arith(_, 0, _))) {
                return false;
            }
            let mut uses = following(ops, *i);
            if !matches!(uses.next(), Some(Op::X87(X87::StoreF64(_)))) {
                return false;
            }
            match uses.next() {
                Some(Op::X87(X87::Arith(_, 0, _))) => true,
                // A non-popping FST can keep a scaled result in ST(1)
                // while ST(0) collects the next terms. FADDP consumes
                // the saved result, so quiet it in the multiply.
                Some(Op::X87(X87::LoadF64(_)))
                    if matches!(op, Op::X87(X87::Arith(FOp::Mul, 0, _))) =>
                {
                    matches!(
                        uses.find(|op| !matches!(
                            op,
                            Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(_)))
                        )),
                        Some(Op::X87(X87::Arith(FOp::Add, 1, FSrc::St(0))))
                    ) && matches!(uses.next(), Some(Op::X87(X87::Pop)))
                }
                _ => false,
            }
        })
        .nth(1)
        .is_some()
        || accumulator_updates(ops)
        || scaled_recurrence(ops)
        || carried_store(ops, bi)
}

pub(super) fn trig_function(op: FUn) -> &'static str {
    match op {
        FUn::Sin => "llvm.sin.f64",
        FUn::Cos => "llvm.cos.f64",
        FUn::Tan => "tan",
        _ => unreachable!(),
    }
}

/// Operations that can observe/change the stack, call out or leave. Also keep multi-result
/// operations and their projections together in the caller (their extra results aren't i32).
pub(super) fn barrier(op: &Op) -> bool {
    op.is_helper()
        || match op {
            Op::BrIf(..)
            | Op::Br(_)
            | Op::Call(_)
            | Op::DivError { .. }
            | Op::Spin(_)
            | Op::Fallback { .. }
            | Op::Ext { .. }
            | Op::LoadSlot(_)
            | Op::StoreSlot(..)
            | Op::RdtscHi(_)
            | Op::BcdHi(_)
            | Op::Load128(_)
            | Op::Load64(_)
            | Op::Store64(..)
            | Op::Store128(..)
            | Op::Packed { .. }
            | Op::PackedLane { .. }
            | Op::CmpXchg8 { .. }
            | Op::CmpXchg8Hi(_) => true,
            // fxam can read the stale sign of physical register zero on an empty stack.
            Op::X87(
                X87::Xam | X87::Patan | X87::PushF80(..) | X87::Un(FUn::Sin | FUn::Cos | FUn::Tan),
            ) => true,
            Op::LoadState(o) => *o >= S_FTOP,
            Op::StoreState(o, _) => *o >= S_FTOP && *o != S_FCC,
            _ => false,
        }
}

/// Collect the SSA operands, including those consumed by exits. The only values shared
/// across windows are i32s. Constants are always inlined, parameters are always live-ins.
pub(super) fn inputs(op: &Op, mut use_v: impl FnMut(V)) {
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
        | Op::Rdtsc => {}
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

/// The guard proves every *physical* slot touched is in 0..8. Checking just the net push
/// and pop counts would miss a deep st(i) (including fld st(i)'s source before the push).
#[derive(Default)]
struct Window {
    range: Range<usize>,
    lower: i32,
    upper: i32,
    delta: i32,
    inputs: Vec<V>,
    outputs: Vec<V>,
}

/// A balanced x87 copy with many narrow stores can otherwise spill
/// all the integer inputs across its outlined fallback. Keep that frame
/// cold by using the terminal return path for a bounded leaf.
pub(super) fn byte_transfer(ops: &[Op]) -> bool {
    if ops.len() > 512
        || ops
            .iter()
            .filter(|op| matches!(op, Op::Store { size: 1, .. }))
            .nth(7)
            .is_none()
    {
        return false;
    }
    let mut fp = ops.iter().filter(|op| matches!(op, Op::X87(_)));
    matches!(fp.next(), Some(Op::X87(X87::LoadF64(_))))
        && matches!(fp.next(), Some(Op::X87(X87::StoreF64(_))))
        && matches!(fp.next(), Some(Op::X87(X87::Pop)))
        && fp.next().is_none()
}

fn terminal_arithmetic(ops: &[Op]) -> Option<(Window, &Exit, &[Op])> {
    let (Op::Br(Target::Out(exit)), prefix) = ops.split_last()? else {
        return None;
    };
    // Materializing the block parameters on the cold edge must
    // not affect an explicit load of the original CPU slots. Reserve
    // the second return sequence for substantial windows.
    if exit.kind != EXIT_RET
        || prefix.iter().any(|op| {
            barrier(op) || matches!(op, Op::Count(_) | Op::LoadState(_) | Op::StoreState(..))
        })
        || (prefix
            .iter()
            .filter(|op| matches!(op, Op::X87(X87::Arith(..))))
            .nth(2)
            .is_none()
            && !byte_transfer(ops))
    {
        return None;
    }
    let w = Window::new(ops, 0..prefix.len())?;
    if w.directed_suffix(ops).is_some() {
        return None;
    }
    Some((w, exit, prefix))
}

/// Branches pass the local x87 state without a copy. Join their endpoints
/// in both directions so every predecessor and successor agrees where it
/// lives, including backedges and secondary entries. A component containing
/// only integer computations and calls can leave the state in the CPU.
/// Ordinary exits also require locals unless the emitter suppresses
/// their stores on CPU-only paths. Always use locals on fault paths.
pub(super) fn call_state(r: &Region, allow_out: bool) -> Vec<bool> {
    let mut branches = vec![Vec::new(); r.blocks.len()];
    let mut local = vec![false; r.blocks.len()];
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    local[i] |= e.poll.is_some();
                    let to = e.to as usize;
                    branches[i].push(to);
                    branches[to].push(i);
                }
                Op::Br(Target::Out(_)) | Op::BrIf(_, Target::Out(_)) if allow_out => {}
                Op::Param(_)
                | Op::Const(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::Load { .. }
                | Op::Store { .. }
                | Op::Call(_) => {}
                _ => local[i] = true,
            }
        }
    }
    let mut work: Vec<_> = (0..local.len()).filter(|&i| local[i]).collect();
    while let Some(i) = work.pop() {
        for &to in &branches[i] {
            if !local[to] {
                local[to] = true;
                work.push(to);
            }
        }
    }
    local
}

pub(super) fn arithmetic_leaf(r: &Region) -> bool {
    matches!(r.blocks.as_slice(), [b] if r.slots == 0 && vec_mask(r) == TC_X87 && terminal_arithmetic(&b.ops).is_some())
}

/// A short arithmetic leaf consumes one x87 argument on every
/// return. A private copy may see the caller's effective precision
/// instead of its original control word, so exclude explicit reads.
pub(super) fn popping_leaf(r: &Region) -> bool {
    r.slots == 0
        && vec_mask(r) == TC_X87
        && !r
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::LoadState(S_FCW)))
        && analyze(r, Vec::new(), &[])
            .is_some_and(|p| p.upper < 8 && p.delta == Some(1) && !p.comparison)
}

/// Find a closed x87 recurrence whose only other changing input is a
/// unit countdown. Only the loop test and its live-outs can use the count.
/// balanced_loop has already excluded calls, polls and unbalanced TOP.
fn fixed_point_counter(ops: &[Op], cond: V, back: &Edge, w: &Window) -> Option<u32> {
    if w.upper == 8 || !w.needs_control(ops) {
        return None;
    }
    let Op::Bin(Bin::Ne, next, zero) = ops[cond as usize] else {
        return None;
    };
    let (reg, -1) = ranges::displacement(ops, next)? else {
        return None;
    };
    if reg >= P_FLAGS || !matches!(ops[zero as usize], Op::Const(0)) {
        return None;
    }
    for (k, &v) in back.args.iter().enumerate() {
        if k as u32 == reg {
            if v != next {
                return None;
            }
        } else if !matches!(ops[v as usize], Op::Param(p) if p == k as u32) {
            return None;
        }
    }

    // Only constants and stack slots feed the x87 operations. No guest
    // accesses or control-word writes. As in the ordinary balanced loop,
    // the entry guard fixes effective precision and rounding for all trips.
    // The four numeric helpers in runtime/src/x87_fns.rs depend only
    // on their arguments. They never observe guest state. The x87
    // model exposes no host exception flags. Only pay for a fixed-point
    // test in a loop with at least one such expensive operation.
    let mut numeric = false;
    for op in ops {
        match *op {
            Op::Const(_)
            | Op::Param(_)
            | Op::Bin(Bin::Add | Bin::Sub | Bin::Ne, ..)
            | Op::X87(
                X87::PushSt(_)
                | X87::Xch(_)
                | X87::SetSt(_)
                | X87::Pop
                | X87::Arith(_, _, FSrc::St(_))
                | X87::Un(FUn::Sqrt | FUn::Chs | FUn::Abs | FUn::Round),
            ) => (),
            Op::X87(X87::PushF64(a, b))
                if matches!(ops[a as usize], Op::Const(_))
                    && matches!(ops[b as usize], Op::Const(_)) =>
            {
                ()
            }
            Op::X87(X87::Rt(X87Rt::F2xm1 | X87Rt::Scale | X87Rt::Yl2x | X87Rt::Yl2xp1)) => {
                numeric = true
            }
            _ => return None,
        }
    }
    numeric.then_some(reg)
}

impl Window {
    // Transfers and comparisons do not consult the guest rounding mode or
    // precision. Keep the stack bounds check, including on side entries.
    fn needs_control(&self, ops: &[Op]) -> bool {
        ops[self.range.clone()].iter().any(|op| {
            // FRNDINT selects its operation using the live rounding bits.
            if matches!(op, Op::X87(X87::Un(FUn::Round))) {
                return false;
            }
            matches!(
                op,
                Op::X87(
                    X87::Arith(..)
                        | X87::Un(_)
                        | X87::St0F32
                        | X87::St0I16
                        | X87::St0I32
                        | X87::St0I64Lo
                        | X87::St0I64Hi
                )
            )
        })
    }

    /// The PC=24 copy checks x87 live-ins for narrow products. The
    /// PC=53 copy accepts wide operands and computes their residuals.
    /// No guest writes until after the last operation that could restart the window.
    fn directed_suffix(&self, ops: &[Op]) -> Option<Self> {
        // FCW and TOP are live across stores, e.g. when several FILDs
        // reuse a temporary on the guest stack. Run those stores once,
        // then check the resulting stack before the retryable arithmetic.
        let block = &ops[self.range.clone()];
        let last = block
            .iter()
            .rposition(|op| matches!(op, Op::X87(X87::Arith(..))))?;
        let tail = |start| {
            let w = Self::new(ops, self.range.start + start..self.range.end)?;
            Self::directed_ops(ops[w.range.clone()].iter(), false).then_some(w)
        };
        let offset = block[..last]
            .iter()
            .rposition(|op| {
                matches!(op, Op::Store { .. }) || matches!(op, Op::StoreState(o, _) if *o != S_FCC)
            })
            .map_or(0, |i| i + 1);
        // The condition codes live in the private frame. Reads end the
        // window (barrier), so retrying it overwrites each earlier FCC
        // result before it can be observed. If the prefix is ineligible,
        // keep the shorter suffix following the last comparison.
        tail(offset).or_else(|| {
            let i = block[offset..last]
                .iter()
                .rposition(|op| matches!(op, Op::StoreState(S_FCC, _)))?;
            tail(offset + i + 1)
        })
    }

    fn directed_ops<'a>(ops: impl Iterator<Item = &'a Op>, whole: bool) -> bool {
        let mut count = 0;
        let mut double_input = false;
        let mut stored = false;
        for op in ops {
            match *op {
                Op::Store { .. } if !whole => stored = true,
                Op::StoreState(S_FCC, _) => (),
                // Across blocks, reads of status and updates to the local
                // condition codes are safe. Guest writes must be excluded
                // even at a block's end in case a later block retries.
                Op::LoadState(S_FCC | S_FTOP) | Op::Br(_) | Op::BrIf(..) if whole => (),
                Op::Param(_)
                | Op::Const(_)
                | Op::Load { .. }
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::X87(
                    X87::PushF32(_)
                    | X87::PushSt(_)
                    | X87::Xch(_)
                    | X87::SetSt(_)
                    | X87::Pop
                    | X87::St0F32
                    | X87::St0I16
                    | X87::St0I32
                    | X87::St0I64Lo
                    | X87::St0I64Hi
                    | X87::Com(FSrc::St(_) | FSrc::F32(_) | FSrc::Mem64(_)),
                ) => (),
                Op::X87(X87::PushI32(_)) if !stored => (),
                // These operations only change a sign bit. They preserve
                // the significant width used by the PC24 product proof.
                Op::X87(X87::Un(FUn::Chs | FUn::Abs)) if !whole => (),
                Op::X87(X87::Arith(
                    FOp::Add | FOp::Sub | FOp::SubR | FOp::Mul | FOp::Div | FOp::DivR,
                    _,
                    src,
                )) if !stored => match src {
                    FSrc::F32(_) | FSrc::St(_) | FSrc::I32(_) => count += 1,
                    // Let an isolated m64 operand stay in a longer
                    // mixed-precision window. Do not clone double-only
                    // kernels or entire functions for this case.
                    FSrc::Mem64(_) if !whole && !double_input => double_input = true,
                    _ => return false,
                },
                _ => return false,
            }
        }
        // In an outlined copy even one arithmetic operation avoids an
        // expensive control-word helper in PC=24. Keep the higher bar
        // for cloning the entire function.
        count >= if whole { 3 } else { 1 }
    }

    fn new(ops: &[Op], range: Range<usize>) -> Option<Self> {
        // Leave unrelated leading/trailing work in the caller.
        let is_x87 = |op: &Op| matches!(op, Op::X87(_));
        let start = range.start + ops[range.clone()].iter().position(is_x87)?;
        let end = range.start + ops[range.clone()].iter().rposition(is_x87)? + 1;
        let (mut lower, mut upper, mut delta) = (0, 8, 0);
        for op in &ops[start..end] {
            let Op::X87(x) = *op else { continue };
            let src = |s| if let FSrc::St(k) = s { k } else { 0 };
            let depth = match x {
                X87::PushSt(k) => k + 1,
                X87::PushF32(_)
                | X87::PushF64(..)
                | X87::PushI32(_)
                | X87::PushI64(..)
                | X87::LoadF64(_) => 0,
                X87::SetSt(k) | X87::Xch(k) | X87::Comi(k) | X87::Cmov(_, k) => k + 1,
                X87::Arith(_, d, s) => d.max(src(s)) + 1,
                X87::Com(s) => src(s) + 1,
                X87::Rt(X87Rt::F2xm1) => 1,
                X87::Rt(_) | X87::Patan => 2,
                _ => 1,
            };
            upper = upper.min(8 - delta - depth as i32);
            match x {
                X87::PushSt(_)
                | X87::PushF32(_)
                | X87::PushF64(..)
                | X87::PushI32(_)
                | X87::PushI64(..)
                | X87::LoadF64(_) => delta -= 1,
                X87::Pop => delta += 1,
                _ => {}
            }
            lower = lower.max(-delta);
            if lower > upper {
                // No possible entry TOP: emit just the original code.
                return None;
            }
        }
        Some(Self {
            range: start..end,
            lower,
            upper,
            delta,
            ..Self::default()
        })
    }
}

/// A function with consistent stack depth checks its windows at the primary
/// entry. Keep fixed slots for loops entered with an empty stack. A function
/// taking x87 arguments can have other, unrelated values below them, so use
/// constant offsets relative to its incoming TOP.
pub(super) struct Fixed {
    pub entry: usize,
    pub directed: bool,
    pub fraction: bool,
    pub chop: Option<Chop>,
    /// Small comparison leaves use slots relative to the incoming TOP.
    pub comparison: bool,
    /// Skip the control-word guard for calls surrounded by transfers.
    pub transfer_call: bool,
    /// Local slots are costly across repeated recursive calls.
    recursive: bool,
    /// Every direct self call starts with TOP at its checked entry value.
    pub(super) balanced_self: bool,
    pub(super) tops: Vec<i32>,
    pub(super) extrema: Vec<Option<predicate::Extremum>>,
    pub(super) nested_dot: Option<usize>,
    /// Net TOP change if every return under this plan agrees.
    delta: Option<i32>,
    resume: Vec<Vec<B>>,
    divisors: BTreeMap<usize, u32>,
    divide_prefix: BTreeMap<usize, DividePrefix>,
    lower: i32,
    upper: i32,
}

impl Fixed {
    /// Taken BrIf edges handled by resume_windows leave this fixed copy.
    pub(super) fn resumes(&self, from: usize, to: B) -> bool {
        self.resume.get(from).is_some_and(|v| v.contains(&to))
    }

    // Only ordinary edges and call continuations may enter other blocks.
    pub(super) fn plain_edges(&self, r: &Region) -> bool {
        self.resume.is_empty()
            && !self.recursive
            && self.divide_prefix.is_empty()
            && self.divisors.is_empty()
            && !r.split
    }

    pub(super) fn loop_eax(&self, r: &Region, header: usize) -> Option<(usize, V)> {
        if !self.plain_edges(r) {
            return None;
        }
        predicate::loop_eax(r, self.entry, header)
    }

    // A table recovery edge commits state and leaves the fixed copy.
    // It cannot enter a loop elsewhere in the same function.
    pub(super) fn can_count(&self, blocks: [usize; 3]) -> bool {
        !self.directed
            && !self.recursive
            && self.divide_prefix.is_empty()
            && self.divisors.is_empty()
            && blocks
                .iter()
                .all(|&i| self.resume.get(i).is_none_or(Vec::is_empty))
    }

    pub(super) fn relative(&self) -> bool {
        self.comparison || self.upper < 8
    }

    /// With TOP = 8 at entry and checked after each call, lower is the maximum
    /// number of slots occupied on any path, including popped stale slots.
    /// Recursive callers use CPU slots directly. A branch that returns
    /// early then leaves any untouched slots alone, while a recursive
    /// call already has all changed slots visible to it.
    pub(super) fn local_depth(&self) -> u32 {
        debug_assert!(!self.relative());
        if !self.divide_prefix.is_empty() {
            // A handler can change TOP and expose any physical slot.
            8
        } else if self.recursive {
            0
        } else {
            self.lower as u32
        }
    }

    pub(super) fn serial_only(&self) -> bool {
        !self.extrema.is_empty() || self.nested_dot.is_some()
    }

    pub(super) fn guard(&self, aligned_leaf: bool, native_sse: bool) -> String {
        if self.serial_only() || aligned_leaf {
            let kind = if aligned_leaf {
                "aligned"
            } else if self.nested_dot.is_some() {
                "dot"
            } else {
                "ext"
            };
            // A native private leaf may join two dword stores at an
            // eight-byte guest alignment. Check the host base once too.
            let ready = if aligned_leaf && native_sse {
                "%aligned_host = ptrtoint ptr %mem to i64
  %aligned_bits = and i64 %aligned_host, 7
  %aligned_base = icmp eq i64 %aligned_bits, 0
  %aligned_ready = and i1 %aligned_empty, %aligned_base
  %valid_top = and i1 %aligned_serial, %aligned_ready"
                    .to_owned()
            } else {
                format!("%valid_top = and i1 %{kind}_serial, %{kind}_empty")
            };
            return format!(
                "%{kind}_parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1\n  %{kind}_serial = icmp eq i8 %{kind}_parallel, 0\n  %{kind}_empty = icmp eq i32 %top, 8\n  {ready}"
            );
        }
        if !self.relative() {
            return "%valid_top = icmp eq i32 %top, 8".into();
        }
        format!(
            "%adjusted = sub i32 %top, {}\n  %valid_top = icmp ule i32 %adjusted, {}\n  %slot = zext i32 %top to i64\n  %origin = getelementptr double, ptr %vst, i64 %slot",
            self.lower,
            self.upper - self.lower
        )
    }
}

pub(super) fn fixed_stack(r: &Region, leaves: &[&Region]) -> Option<Fixed> {
    analyze(r, Vec::new(), &[])
        .or_else(|| analyze(r, table_exits(r)?, &[]))
        .or_else(|| {
            if r.split
                || leaves.is_empty()
                || r.blocks.len() > 96
                || !r
                    .blocks
                    .iter()
                    .any(|b| matches!(b.ops.last(), Some(Op::Call(_))))
            {
                return None;
            }
            // A continuation may use the x87 result much later. Predict
            // its depth from the inlined leaf, then still check the actual
            // TOP on every return before using absolute slots.
            let hints = leaves
                .iter()
                .filter_map(|l| {
                    if vec_mask(l) != TC_X87 || !leaf::eligible(l) {
                        return None;
                    }
                    Some((l.pc, analyze(l, Vec::new(), &[])?.delta?))
                })
                .collect::<Vec<_>>();
            if hints.is_empty() {
                return None;
            }
            analyze(r, Vec::new(), &hints)
        })
        .or_else(|| analyze(r, Vec::new(), &forwarded_results(r)?))
}

/// A result can go straight into another call, leaving no
/// local x87 use from which to predict the return depth.
/// Look for a second call to the same function whose result
/// is consumed locally. As with the leaf hints, every actual
/// return must still pass the TOP and control-word checks.
fn forwarded_results(r: &Region) -> Option<Vec<(u32, i32)>> {
    if r.split || !(16..=128).contains(&r.blocks.len()) {
        return None;
    }
    let mut returns = BTreeMap::<u32, (bool, bool)>::new();
    for (i, block) in r.blocks.iter().enumerate() {
        for op in &block.ops {
            match op {
                Op::Call(c) => {
                    let Op::Const(pc) = block.ops[c.exit.pc as usize] else {
                        return None;
                    };
                    let cont = c.cont? as usize;
                    if cont <= i || pc == r.pc {
                        return None;
                    }
                    let uses = returns.entry(pc).or_default();
                    match return_top(&r.blocks[cont]) {
                        7 => uses.0 = true,
                        8 => uses.1 = true,
                        _ => return None,
                    }
                }
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.to as usize <= i => {
                    return None;
                }
                _ => {}
            }
        }
    }
    let hints = returns
        .into_iter()
        .filter_map(|(pc, (used, passed))| (used && passed).then_some((pc, -1)))
        .collect::<Vec<_>>();
    (!hints.is_empty()).then_some(hints)
}

// The gatherer reads jump tables in both directions to handle negative
// indices. Adjacent tables can consequently have identical candidate sets
// even when their dispatches have different x87 depths. On a failed proof,
// try keeping each case with the nearest preceding dispatch in code order.
// This is only a layout heuristic. Every other edge still compares the
// actual guest target and resumes the multi-entry implementation there.
fn table_exits(r: &Region) -> Option<Vec<Vec<B>>> {
    let mut tables = BTreeMap::<Vec<B>, Vec<usize>>::new();
    for (i, b) in r.blocks.iter().enumerate() {
        if !matches!(b.ops.last(), Some(Op::Br(Target::Out(x))) if x.kind == EXIT_JUMP) {
            continue;
        }
        let targets: Vec<_> = b
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => Some(e.to),
                _ => None,
            })
            .collect();
        if targets.len() > 1 {
            tables.entry(targets).or_default().push(i);
        }
    }
    let mut resume = Vec::new();
    for (targets, dispatch) in tables {
        if dispatch.len() < 2 {
            continue;
        }
        for to in targets {
            let pc = r.blocks[to as usize].pc;
            let owner = dispatch
                .iter()
                .min_by_key(|&&i| pc.wrapping_sub(r.blocks[i].pc))?;
            if !r.entries.contains(&(pc, to)) {
                return None;
            }
            if resume.is_empty() {
                resume.resize_with(r.blocks.len(), Vec::new);
            }
            for &i in &dispatch {
                if i != *owner {
                    resume[i].push(to);
                }
            }
        }
    }
    (!resume.is_empty()).then_some(resume)
}

/// A continuation that immediately consumes an x87 result needs at least
/// that many occupied slots. Pick the shallowest feasible stack and
/// guard the actual return against it before using fixed slots.
fn return_top(block: &Block) -> i32 {
    let ops = &block.ops;
    let end = ops.iter().position(barrier).unwrap_or(ops.len());
    Window::new(ops, 0..end).map_or(8, |w| w.upper)
}

// A handled divide error can change the entire x87 state. Allow a
// straight integer block only if we can finish it with the ordinary
// emitter and leave the fixed plan at the successor without replay.
fn divide_resume(r: &Region, ops: &[Op]) -> bool {
    let [body @ .., Op::Br(Target::Block(e))] = ops else {
        return false;
    };
    !r.split
        && r.slots == 0
        && e.poll.is_none()
        && r.entries.contains(&(r.blocks[e.to as usize].pc, e.to))
        && body.iter().all(|op| {
            matches!(op, Op::DivError { .. }) || (!barrier(op) && !matches!(op, Op::X87(_)))
        })
}

// One IDIV error before any x87 work. The handler may change the
// depth or control word. On a resumed fault the ordinary emitter
// finishes the block, then either successor leaves the fixed plan.
// Both destinations must be directly dispatchable, even for a forward
// branch in an integer setup block preceding the floating-point loop.
struct DividePrefix {
    fault: usize,
    branch: usize,
}

fn divide_prefix(r: &Region, bi: usize) -> Option<DividePrefix> {
    let [body @ .., Op::Br(Target::Block(exit))] = &r.blocks[bi].ops[..] else {
        return None;
    };
    let entry = |edge: &Edge| {
        edge.poll.is_none()
            && r.entries
                .contains(&(r.blocks[edge.to as usize].pc, edge.to))
    };
    if r.split || r.slots != 0 || body.len() > 192 || !entry(exit) {
        return None;
    }
    let (mut fault, mut branch) = (None, None);
    for (i, op) in body.iter().enumerate() {
        match op {
            Op::DivError { op: 0x104, .. } if fault.is_none() => fault = Some(i),
            Op::X87(
                X87::PushI32(_)
                | X87::LoadF64(_)
                | X87::StoreF64(_)
                | X87::PushSt(_)
                | X87::SetSt(_)
                | X87::Xch(_)
                | X87::Arith(..)
                | X87::Un(_)
                | X87::Pop,
            ) if fault.is_some() && branch.is_none() => {}
            Op::BrIf(_, Target::Block(taken))
                if fault.is_some() && branch.is_none() && entry(taken) =>
            {
                branch = Some(i)
            }
            Op::Param(_)
            | Op::Const(_)
            | Op::Eqz(_)
            | Op::Bin(..)
            | Op::Popcnt(_)
            | Op::Select(..)
            | Op::Load { .. }
            | Op::Store { .. }
            | Op::Div { .. } => {}
            Op::LoadState(off) if *off < S_FTOP => {}
            _ => return None,
        }
    }
    Some(DividePrefix {
        fault: fault?,
        branch: branch?,
    })
}

// Keep scalar trig in the verified post-IDIV suffix. These calls only
// transform ST(0) and cannot access the CPU or change TOP. Restrict
// the extra fixed-stack copy to those checked blocks so a single trig
// operation elsewhere does not trigger cloning a large dispatcher.
fn fixed_barrier(op: &Op, prefixes: &BTreeMap<usize, DividePrefix>, bi: usize) -> bool {
    barrier(op)
        && !(matches!(op, Op::X87(X87::Un(FUn::Sin | FUn::Cos | FUn::Tan)))
            && prefixes.contains_key(&bi))
}

/// A counted spin at the end of a function still needs its ordinary
/// counter and yield. Permit it as a barrier only if no branch can get
/// back to the x87 work or reach a call from this point.
fn integer_spin_suffix(r: &Region, i: usize) -> bool {
    r.blocks[i..]
        .iter()
        .flat_map(|b| &b.ops)
        .all(|op| match op {
            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                e.to as usize >= i && e.poll.is_none()
            }
            Op::Br(Target::Out(_))
            | Op::BrIf(_, Target::Out(_))
            | Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..)
            | Op::Load { .. }
            | Op::Store { .. }
            | Op::Spin(false) => true,
            _ => false,
        })
}

/// A leaf can extract the fractional part by subtracting its own
/// FISTP/FILD integer. Require the two actual SSA halves, never infer
/// that a read from the same guest address returns what was stored.
/// At entry to the guarded copy, x is finite and |x| < 2^52. With
/// RC=chop, FILD returns trunc(x) exactly. For |x| < 1 it is zero.
/// Otherwise x and trunc(x) differ in magnitude by at most a factor
/// of two, so their subtraction is exact by Sterbenz's lemma. Exact
/// cancellation has the same zero sign under nearest and chop.
fn fraction_leaf(r: &Region, entry: usize, tops: &[i32]) -> bool {
    let mut subtract = false;
    for (bi, b) in r.blocks.iter().enumerate() {
        // Original slot 0 holds x. The entry block forms trunc(x)
        // in slot -1 before any branch. All later blocks can only
        // pop slots or consume that pair in one subtraction and pop.
        let mut top = tops[bi];
        let mut ready = bi != entry;
        let mut lo = None;
        let mut hi = None;
        for (i, op) in b.ops.iter().enumerate() {
            let Op::X87(x) = *op else {
                if barrier(op) {
                    let (Op::Br(t) | Op::BrIf(_, t)) = op else {
                        return false;
                    };
                    // Block order need not be topological. Equal-depth
                    // joins prevent cycles through a pop. Only entry
                    // can push, so exclude all edges back to entry.
                    if !ready
                        || matches!(t, Target::Block(e) if e.to as usize == entry || e.poll.is_some())
                    {
                        return false;
                    }
                }
                continue;
            };
            match x {
                X87::PushSt(0) if !ready && top == 0 => top -= 1,
                X87::St0I64Lo if !ready && top <= 0 => lo = Some(i as V),
                X87::St0I64Hi if !ready && top <= 0 => hi = Some(i as V),
                X87::PushI64(a, h) if !ready && top == 0 && lo == Some(a) && hi == Some(h) => {
                    top -= 1;
                    ready = true;
                }
                X87::St0F32 => {}
                X87::Pop => top += 1,
                X87::Arith(FOp::Sub | FOp::SubR, 1, FSrc::St(0))
                    if ready
                        && top == -1
                        && matches!(b.ops.get(i + 1), Some(Op::X87(X87::Pop))) =>
                {
                    subtract = true;
                }
                _ => return false,
            }
        }
        if !ready {
            return false;
        }
    }
    subtract
}

fn analyze(r: &Region, resume: Vec<Vec<B>>, hints: &[(u32, i32)]) -> Option<Fixed> {
    let entry = r.entries.iter().find(|&&(pc, _)| pc == r.pc)?.1 as usize;
    let mut tops = vec![None; r.blocks.len()];
    let mut todo = vec![entry];
    tops[entry] = Some(0);
    let mut back_edge = false;
    let mut x87_loop = false;
    let mut multiblock_loop = false;
    let mut compare_branch = false;
    let mut recursive = false;
    let mut balanced_self = true;
    let (mut lower, mut upper) = (0, 8);
    let mut windows = 0;
    let mut comparisons = 0;
    let mut needs_control = false;
    let mut calls = 0;
    let mut callback = false;
    let mut predicted = 0;
    let mut forwarded_result = false;
    let mut spin = false;
    let mut delta = None;
    let mut consistent = true;
    let mut divisors = BTreeMap::new();
    let mut prefixes = BTreeMap::new();
    while let Some(i) = todo.pop() {
        let ops = &r.blocks[i].ops;
        let mut top = tops[i]?;
        let mut start = 0;
        let mut division = None;
        for (j, op) in ops.iter().enumerate() {
            if !fixed_barrier(op, &prefixes, i) {
                continue;
            }
            let target = match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => Some(e.to),
                Op::BrIf(_, Target::Out(_)) | Op::Br(Target::Out(_)) => None,
                // Restart the proof at a call's continuation. A failed
                // post-call guard must be able to resume at exactly that PC.
                Op::Call(c) if r.entries.contains(&(c.exit.next, c.cont?)) => {
                    calls += 1;
                    callback |= !matches!(ops[c.exit.pc as usize], Op::Const(_));
                    recursive |= matches!(ops[c.exit.pc as usize], Op::Const(t) if t == r.pc);
                    c.cont
                }
                // fnstsw observes the preceding compare and its pops. Keep it
                // as a window boundary so fixed_block flushes TOP first.
                Op::LoadState(S_FCC | S_FTOP) => None,
                Op::Spin(false)
                    if j == 0
                        && !hints.is_empty()
                        && r.blocks.len() <= 64
                        && integer_spin_suffix(r, i) =>
                {
                    spin = true;
                    None
                }
                // REP helpers update only the GPRs and guest memory.
                Op::RepStr { .. } => None,
                Op::DivError { .. }
                    if *division.get_or_insert_with(|| {
                        if let Some(k) = division::x87_divisor(r, i) {
                            divisors.insert(i, k);
                            true
                        } else if let Some(prefix) = divide_prefix(r, i) {
                            prefixes.insert(i, prefix);
                            true
                        } else {
                            !hints.is_empty() && divide_resume(r, ops)
                        }
                    }) =>
                {
                    None
                }
                // Reject anything that can change the control word or TOP
                // outside the pushes and pops accounted for in Window::new.
                _ => return None,
            };
            if ops[start..j].iter().any(|op| matches!(op, Op::X87(_))) {
                let w = Window::new(ops, start..j)?;
                // Intersect the permitted entry TOPs along every path.
                lower = lower.max(w.lower - top);
                upper = upper.min(w.upper - top);
                if lower > upper {
                    return None;
                }
                top += w.delta;
                windows += 1;
                if ops[start..j]
                    .iter()
                    .any(|op| matches!(op, Op::X87(X87::Com(_) | X87::Comi(_))))
                {
                    comparisons += 1;
                }
                needs_control |= w.needs_control(ops);
            }
            start = j + 1;
            match op {
                Op::Call(c) => {
                    // Use the depth *before* replacing it with the prediction
                    // for the continuation. Only direct self calls qualify.
                    if matches!(ops[c.exit.pc as usize], Op::Const(t) if t == r.pc) {
                        balanced_self &= top == 0;
                    }
                    let change = match ops[c.exit.pc as usize] {
                        Op::Const(pc) => hints.iter().find(|(p, _)| *p == pc),
                        _ => None,
                    };
                    if let Some(&(_, d)) = change {
                        predicted += 1;
                        top += d;
                        if !(-8..=0).contains(&top) {
                            return None;
                        }
                    } else {
                        let next = &r.blocks[target? as usize];
                        top = return_top(next) - 8;
                        // A producer can return ST(0) straight to a
                        // conversion leaf. Its caller need not have any
                        // x87 ops between the calls. As with return_top,
                        // check the actual TOP and resume at the original
                        // continuation if this prediction was wrong.
                        if !hints.is_empty()
                            && let [body @ .., Op::Call(consume)] = next.ops.as_slice()
                            && !body
                                .iter()
                                .any(|op| barrier(op) || matches!(op, Op::X87(_)))
                            && let Some(Op::Const(pc)) = body.get(consume.exit.pc as usize)
                            && hints.contains(&(*pc, 1))
                        {
                            top = -1;
                            forwarded_result = true;
                        }
                    }
                }
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {
                    consistent &= *delta.get_or_insert(top) == top;
                }
                _ => {}
            }
            if let Some(to) = target {
                if matches!(op, Op::BrIf(..)) && resume.get(i).is_some_and(|v| v.contains(&to)) {
                    continue;
                }
                let to = to as usize;
                back_edge |= to <= i;
                x87_loop |= to == i && ops[..j].iter().any(|op| matches!(op, Op::X87(_)));
                // Setup and teardown calls can outnumber all the x87
                // windows in a short loop. Estimate the cost in the
                // backedge span instead. This only selects candidates.
                // The normal TOP proof and every call guard still apply.
                if !multiblock_loop && to < i && r.blocks.len() <= 32 {
                    let span = &r.blocks[to..=i];
                    if span
                        .iter()
                        .filter(|b| matches!(b.ops.last(), Some(Op::Call(_))))
                        .count()
                        <= 1
                    {
                        multiblock_loop = span
                            .iter()
                            .filter(|b| b.ops.iter().any(|op| matches!(op, Op::X87(_))))
                            .count()
                            >= 3;
                        // An internal comparison branch can select the
                        // next pointer directly, bypassing FNSTSW/TEST.
                        // Exclude comparisons that exit or skip to the latch.
                        let internal = |op: &Op| {
                            matches!(op, Op::BrIf(_, Target::Block(e))
                                if (to..i).contains(&(e.to as usize)))
                        };
                        compare_branch |= span.iter().any(|b| {
                            b.ops.iter().any(internal)
                                && b.ops.iter().any(|op| matches!(op, Op::X87(X87::Com(_))))
                        });
                    }
                }
                if tops[to].is_none() {
                    tops[to] = Some(top);
                    todo.push(to);
                } else if tops[to] != Some(top) {
                    return None;
                }
            }
        }
    }
    if (!divisors.is_empty() || !prefixes.is_empty())
        && (calls != 0 || !resume.is_empty() || r.blocks.len() > 64)
    {
        return None;
    }
    // A call can move TOP. Only specialize loops using absolute slots,
    // where call_tc rechecks the expected depth. Avoid cloning large
    // call-heavy dispatchers for small stretches of arithmetic.
    // A single window in a self loop pays the guard on every trip.
    // A setup value and a loop-carried conversion can use the same
    // inlined popping leaf. This also admits private forwarding across
    // the call, without relaxing the TOP or control-word guards.
    let small_loop = r.blocks.len() <= 16
        && (x87_loop && calls == 1
            || windows == 2 && calls == 2 && predicted == 2 && matches!(hints, [(_, 1)])
            || compare_branch
                && !needs_control
                && calls <= 2
                && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 1024);
    // Branch-heavy recursive walks repeat the same guarded windows via
    // calls instead of a CFG back edge. Apply the same post-call proof.
    let recursive = recursive && calls <= 6 && windows >= 6 && r.blocks.len() <= 64;
    // A loop with several x87 windows per call benefits from a fixed
    // stack even when there are multiple cold call sites in the function.
    // In a short loop with about one window per call, setup and cleanup
    // calls can outnumber those in the loop. Bound the extra cold copy.
    let dense_loop = (calls <= 8 && r.blocks.len() <= 96 && windows >= 2 * calls)
        || (calls <= 16 && multiblock_loop)
        || (calls <= 6 && r.blocks.len() <= 24 && windows >= calls)
        || (predicted == calls && calls <= 8 && windows >= calls && r.blocks.len() <= 96);
    // An unrolled loop can call a helper before every comparison. A
    // fixed stack lets predicate() use the floating comparison directly
    // instead of testing a packed x87 status after each window join.
    // Bound the cold copy and keep the usual post-call guards.
    let comparison_loop = !callback
        && calls <= 24
        && r.blocks.len() <= 128
        && comparisons >= 8
        && comparisons * 2 >= calls;
    // Transfer loops frequently pass doubles to several callback sites.
    // A fixed stack avoids copying all eight slots around each call and
    // still checks TOP at each continuation, including dispatch misses.
    let callback_loop = callback && !needs_control && calls <= 10 && r.blocks.len() <= 48;
    // Repeated floating-point calls can lead into a long acyclic
    // computation. Bound the cold copy and require enough windows
    // to amortize the continuation checks.
    // A single call can also follow a dense block of integer-to-float
    // transforms. Keep this exception small and acyclic.
    let transform = calls == 1
        && windows >= 3
        && r.blocks.len() <= 12
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 1024
        && r.blocks.iter().any(|b| Chop::transform(&b.ops));
    let dense_tail = !back_edge
        && !callback
        && !r.split
        && needs_control
        && (transform
            || predicted >= 2
                && calls <= 12
                && windows >= (4 * calls).max(16)
                && r.blocks.len() <= 128);
    // Several conversions in straight-line code can reuse the same
    // private frame. Bound the number of return checks and the cold copy.
    if spin && !forwarded_result {
        return None;
    }
    if forwarded_result
        && (callback
            || r.blocks.len() > 64
            || calls > 12
            || predicted < 2
            || windows < 2
            || !needs_control)
    {
        return None;
    }
    if calls > 0
        && (upper != 8
            || (!forwarded_result
                && !recursive
                && !dense_tail
                && (!back_edge
                    || (calls > 4 && !callback_loop && !dense_loop && !comparison_loop)
                    || (windows < 3 && !small_loop))))
    {
        return None;
    }
    // A small read-only leaf can retry from entry on an exceptional value.
    // Empty TOP at entry excludes unverified live-ins in the PC=24 copy.
    // Bound code growth and leave large dispatchers and loops alone.
    let directed = !back_edge
        && upper == 8
        && windows >= 3
        && r.blocks.len() <= 16
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 1024
        && Window::directed_ops(r.blocks.iter().flat_map(|b| &b.ops), true);
    // Comparing and moving values does not use the rounding mode. Keep
    // the comparison and its status branch together on the primary path
    // so predicate() can reuse the floating condition instead of rebuilding
    // it from the status word after an outlined-window join.
    // Only a leaf can keep an origin relative to its entry TOP. Even
    // a recursive call can leave a value on the stack. Such a caller
    // needs the absolute-slot plan and its post-call TOP check (#2859).
    let comparison = calls == 0
        && !back_edge
        && !needs_control
        && (2..=8).contains(&r.blocks.len())
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 512
        && r.blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::X87(X87::Com(_) | X87::Comi(_))));
    // Short arithmetic leaves can keep a live result across several
    // comparisons under one TOP and control check. The windowed copy
    // still handles arbitrary dispatch and non-default rounding.
    let branch_leaf = calls == 0
        && !r.split
        && needs_control
        && !back_edge
        && upper == 8
        && comparisons >= 2
        && windows >= 3
        && r.blocks.len() <= 12
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 768;
    if !back_edge
        && !forwarded_result
        && !recursive
        && !dense_tail
        && !directed
        && !comparison
        && !branch_leaf
        && !(upper < 8 && windows >= 3 && r.blocks.len() <= 8)
    {
        return None;
    }
    let tops = tops.into_iter().collect::<Option<Vec<_>>>()?;
    Some(Fixed {
        // A call with a static stack plan checks TOP on return.
        // Only arithmetic additionally needs the control-word check.
        transfer_call: calls > 0 && !needs_control,
        recursive,
        balanced_self: recursive
            && balanced_self
            && !r.split
            && resume.is_empty()
            && hints.is_empty()
            && divisors.is_empty()
            && prefixes.is_empty(),
        comparison,
        directed,
        chop: None,
        fraction: upper == 7
            && resume.is_empty()
            && !r.split
            && r.blocks.len() <= 8
            && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 512
            && vec_mask(r) == TC_X87
            && fraction_leaf(r, entry, &tops),
        entry,
        tops,
        nested_dot: if back_edge
            && calls == 0
            && comparisons == 0
            && upper == 8
            && resume.is_empty()
            && !r.split
            && r.blocks.len() <= 32
        {
            reduce::nested_dot(r, entry)
        } else {
            None
        },
        extrema: if back_edge
            && calls == 0
            && comparisons >= 4
            && upper == 8
            && resume.is_empty()
            && !r.split
            && r.blocks.len() <= 128
        {
            predicate::extrema(r, entry)
        } else {
            Vec::new()
        },
        resume,
        divisors,
        divide_prefix: prefixes,
        delta: if consistent && calls == 0 {
            delta
        } else {
            None
        },
        lower,
        upper,
    })
}

fn windows(ops: &[Op]) -> Vec<Window> {
    let mut start = 0;
    let mut list = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        // These helpers consume only scalar values. Keep their stack
        // operands in SSA and apply the TOP guard to the whole chain.
        if !barrier(op)
            || matches!(
                op,
                Op::X87(X87::Rt(_) | X87::Patan | X87::Un(FUn::Sin | FUn::Cos | FUn::Tan))
            )
        {
            continue;
        }
        // A lone sign change needs neither rounding nor a stack shift.
        // The ordinary bit operation already clamps TOP for an empty
        // stack. Keep it in SSA when it is part of a larger window.
        if let Some(w) = Window::new(ops, start..i)
            && !matches!(
                &ops[w.range.clone()],
                [Op::X87(X87::Un(FUn::Chs | FUn::Abs))]
            )
        {
            list.push(w);
        }
        start = i + 1;
    }
    connect(ops, list)
}

// A directed window can restart only after the last guest write. Split
// earlier arithmetic at stores in the outlined helper, keeping a single
// TOP/precision guard and uninterrupted load reuse on the nearest path.
fn prefixes(ops: &[Op], range: Range<usize>) -> Vec<Window> {
    let mut parts = Vec::new();
    let Some(last) = ops[range.clone()]
        .iter()
        .rposition(|op| matches!(op, Op::X87(X87::Arith(..))))
    else {
        return parts;
    };
    let mut start = range.start;
    for i in range.start..range.start + last {
        if matches!(ops[i], Op::Store { .. }) {
            if let Some(part) = Window::new(ops, start..i).and_then(|w| w.directed_suffix(ops)) {
                parts.push(part);
            }
            start = i + 1;
        }
    }
    connect(ops, parts)
}

fn connect(ops: &[Op], mut list: Vec<Window>) -> Vec<Window> {
    if list.is_empty() {
        return list;
    }
    let mut owner = vec![None; ops.len()];
    for (i, w) in list.iter().enumerate() {
        owner[w.range.clone()].fill(Some(i));
    }
    for (i, op) in ops.iter().enumerate() {
        inputs(op, |v| {
            let j = v as usize;
            if matches!(ops[j], Op::Const(_)) {
                return;
            }
            let from = if matches!(ops[j], Op::Param(_)) {
                None
            } else {
                owner[j]
            };
            if from != owner[i] {
                if let Some(k) = from {
                    list[k].outputs.push(v);
                }
                if let Some(k) = owner[i] {
                    list[k].inputs.push(v);
                }
            }
        });
    }
    for w in &mut list {
        for vs in [&mut w.inputs, &mut w.outputs] {
            vs.sort_unstable();
            vs.dedup();
        }
        // val() names a parameter by its block argument, even if several
        // Param ops read it. The call and definition must list it only once.
        let mut seen = [false; NP];
        w.inputs.retain(|&v| match ops[v as usize] {
            Op::Param(k) => !std::mem::replace(&mut seen[k as usize], true),
            _ => true,
        });
    }
    list
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Precision {
    Single,
    Double,
    DoubleCeil,
    DoubleChop,
}

impl Precision {
    pub(super) fn bits(self) -> u32 {
        match self {
            Self::Single => 24,
            _ => 53,
        }
    }

    pub(super) fn ceil(self) -> &'static str {
        match self {
            Self::DoubleCeil => "true",
            Self::DoubleChop => "false",
            _ => "%ceil",
        }
    }
}

/// Physical slots relative to TOP on entry. Keep stale popped values too: they remain
/// observable (fxam, fsave and an out-of-range st(i) in a subsequent slow window).
#[derive(Default)]
pub(super) struct Stack {
    sums: Option<Vec<sums::Sum>>,
    inputs: Option<Box<reuse::Plan>>,
    guard_nan: bool,
    directed: Option<Precision>,
    base: String,
    delta: i32,
    slots: BTreeMap<i32, (String, Slot)>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Clean,
    // In either directed copy, track finite values on a bounded binary grid.
    // Zero denotes a raw f32 which could still be infinite or NaN.
    Single(u8),
    // A locally converted i32, preserved by x87 stack moves.
    Integer,
    Dirty,
    // Either a converted integer or an SSE2 arithmetic result. FST can
    // use its bits directly until another operation replaces the slot.
    Quiet,
    // An FLD m64, or arithmetic replacing it, whose bits have yet to be
    // observed. Ordinary LLVM arithmetic may propagate a signaling NaN
    // unchanged (e.g. x * 1). Keep this obligation through the whole chain.
    QuietOnRead,
}

// A double is often copied through two dword stores to stack temporaries.
// Track only writes from this trip. An unknown destination can alias any
// slot. The caller guards the ESP displacements and excludes other threads.
fn paired_words(ops: &[Op]) -> Vec<(usize, V, V)> {
    let mut words = BTreeMap::<i32, V>::new();
    let mut pairs = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        let (addr, size, word) = match *op {
            Op::Store { addr, size, val } => (addr, size, Some(val)),
            Op::X87(X87::StoreF64(a)) => (a, 8, None),
            Op::X87(X87::LoadF64(a) | X87::Arith(_, _, FSrc::Mem64(a))) => {
                if let Some((6, off)) = ranges::displacement(ops, a)
                    && let Some(&lo) = words.get(&off)
                    && let Some(&hi) = off.checked_add(4).and_then(|d| words.get(&d))
                {
                    pairs.push((i, lo, hi));
                }
                continue;
            }
            _ => continue,
        };
        if let Some((6, off)) = ranges::displacement(ops, addr) {
            words.retain(|&d, _| {
                i64::from(d) + 4 <= i64::from(off)
                    || i64::from(d) >= i64::from(off) + i64::from(size)
            });
            if size == 4
                && let Some(v) = word
            {
                words.insert(off, v);
            }
        } else {
            words.clear();
        }
    }
    pairs
}

impl Stack {
    fn integer(&self, src: FSrc) -> bool {
        match src {
            FSrc::I32(_) => true,
            FSrc::St(k) => self
                .slots
                .get(&(self.delta + k as i32))
                .is_some_and(|slot| slot.1 == Slot::Integer),
            _ => false,
        }
    }

    fn single(&self, src: FSrc) -> Option<u8> {
        match src {
            FSrc::F32(_) => Some(0),
            FSrc::I32(_) => Some(1),
            FSrc::St(k) => match self.slots.get(&(self.delta + k as i32))?.1 {
                Slot::Single(n) => Some(n),
                _ => None,
            },
            _ => None,
        }
    }

    // A finite input has magnitude <= 2^128 and is a multiple of 2^-149.
    // A product adds the two scale bounds. A sum costs at most one more
    // unit than the larger scale. Both f64 rounding and the PC=24 cut
    // preserve this grid and its inclusive upper bound (a power of two).
    // Six units fit within the normal f64 range, including cancellation
    // down to the smallest nonzero multiple, 2^-894. Still check untrusted
    // inputs: any nonfinite operand makes +, - or * nonfinite.
    fn single_result(&self, op: FOp, d: u32, src: FSrc) -> Option<(u8, bool)> {
        let (a, b) = (self.single(FSrc::St(d))?, self.single(src)?);
        let n = match op {
            FOp::Mul => a.max(1) + b.max(1),
            FOp::Add | FOp::Sub | FOp::SubR => a.max(b).max(1) + 1,
            _ => return None,
        };
        (n <= 6).then_some((n, a == 0 || b == 0))
    }

    fn moved(&self, k: u32) -> Slot {
        if self.integer(FSrc::St(k)) {
            Slot::Integer
        } else if self.directed.is_some()
            && let Some(n) = self.single(FSrc::St(k))
        {
            Slot::Single(n)
        } else {
            Slot::Dirty
        }
    }

    fn operand(&mut self, lx: &mut Lx, k: u32) -> (String, Slot) {
        let i = self.delta + k as i32;
        self.slots.entry(i).or_insert_with(|| {
            let n = lx.fresh("st");
            let base = &self.base;
            let _ = writeln!(lx.body, "  %{n}p = getelementptr double, ptr {base}, i64 {i}\n  %{n} = load double, ptr %{n}p, align 8, !tbaa !2");
            (format!("%{n}"), Slot::Clean)
        }).clone()
    }

    fn get(&mut self, lx: &mut Lx, k: u32) -> String {
        let (value, state) = self.operand(lx, k);
        if state != Slot::QuietOnRead {
            return value;
        }
        let name = lx.fresh("fld");
        let v = lx.quiet64(&format!("%{name}"), &value);
        self.set(k, v.clone());
        v
    }

    fn set(&mut self, k: u32, value: String) {
        self.slots
            .insert(self.delta + k as i32, (value, Slot::Dirty));
    }

    fn push(&mut self, value: String, state: Slot) {
        self.delta -= 1;
        self.slots.insert(self.delta, (value, state));
    }

    fn flush(self, lx: &mut Lx, top: Option<&str>, initial: i32) {
        for (i, (mut value, state)) in self.slots {
            if state != Slot::Clean {
                let n = lx.fresh("st");
                if state == Slot::QuietOnRead {
                    value = lx.quiet64(&format!("%{n}"), &value);
                }
                let _ = writeln!(
                    lx.body,
                    "  %{n} = getelementptr double, ptr {}, i64 {i}\n  store double {value}, ptr %{n}, align 8, !tbaa !2",
                    self.base
                );
            }
        }
        if let Some(top) = top {
            if self.delta == initial {
                return;
            }
            let n = lx.fresh("top");
            let _ = writeln!(lx.body, "  %{n} = add i32 {top}, {}", self.delta);
            lx.store_state(S_FTOP, &format!("%{n}"));
        } else {
            lx.store_state(S_FTOP, &self.delta.to_string());
        }
    }
}

impl Lx<'_> {
    fn resume_windows(&mut self, edge: &Edge, tag: &str) {
        let pc = self.r.blocks[edge.to as usize].pc;
        self.commit_state(&edge.args);
        self.resume_vectors(tag);
        let _ = writeln!(
            self.body,
            "  %{tag}r = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 {pc})\n  ret i64 %{tag}r",
            self.r.pc
        );
    }

    fn conditional_resume(&mut self, cond: V, edge: &Edge) {
        let (yes, no) = (self.fresh("resume"), self.fresh("case"));
        let value = self.val(cond);
        let _ = writeln!(
            self.body,
            "  %{no}c = icmp eq i32 {value}, 0\n  br i1 %{no}c, label %{no}, label %{yes}, !prof !5"
        );
        self.label(yes.clone());
        self.resume_windows(edge, &yes);
        self.label(no);
    }

    /// Commit dirty slots before each branch, including side exits. In the
    /// relative case TOP may return to its entry value after earlier pushes.
    pub(super) fn fixed_block(
        &mut self,
        plan: &Fixed,
        directed: Option<Precision>,
        suffix: Option<&remainder::Remainder>,
    ) {
        let bi = self.bi;
        let source = self.ordinary_source().unwrap_or(bi);
        if let Some(k) = plan.divisors.get(&source) {
            // A sign-extended dividend can fault only for divisors 0 or
            // -1. Resume the full block before the first guest access.
            let name = format!("b{bi}_idiv");
            let _ = writeln!(
                self.body,
                "  %{name}_biased = add i32 %b{bi}_p{k}, 1
  %{name}_ok = icmp ugt i32 %{name}_biased, 1
  br i1 %{name}_ok, label %{name}_safe, label %{name}_retry, !prof !5"
            );
            self.label(format!("{name}_retry"));
            self.resume_block(&name, &name);
            self.label(format!("{name}_safe"));
            self.divisor_source = Some(division::Checked::Input(*k));
        }
        self.check_displacements();
        if suffix.and_then(|s| s.local_cases(self, plan)).is_some() {
            return;
        }
        if let Some(prefix) = plan.divide_prefix.get(&source) {
            self.divide_start(prefix);
            self.fixed_ops(plan, directed, prefix.fault + 1);
            return;
        }
        if plan.resume.is_empty() && self.divisor_source.is_none() && self.spill_loop().is_some() {
            return;
        }
        let separate = match self.frame {
            Some(ranges::Frame::Offset {
                root,
                scope: Some(scope),
                ..
            }) => Some((root as usize, scope)),
            _ => self.counted().map(|c| (bi, c.scope)),
        };
        let rows = if separate.is_none() {
            self.check_rows(plan)
        } else {
            None
        };
        if rows.is_some() || separate.is_some() {
            // Both arms keep the Fixed stack. Parallel guests and low
            // stacks retain the original sequence of memory operations.
            if let Some((root, _)) = separate {
                let _ = writeln!(
                    self.body,
                    "  br i1 %b{root}_separate, label %b{bi}_scoped, label %b{bi}_ordered, !prof !5"
                );
            }
            self.label(format!("b{bi}_ordered"));
            self.fast = 0..self.r.blocks[bi].ops.len() - 1;
            self.fast_suffix = Some("ordered");
            self.preserve_accesses = true;
            self.fixed_ops(plan, directed, 0);
            self.preserve_accesses = false;
            self.fast_suffix = None;
            self.fast = 0..0;
            self.label(format!("b{bi}_scoped"));
            self.stack_scope = separate.map(|(_, scope)| scope);
            self.rows = rows.unwrap_or_default();
            if let Some(c) = self.counted() {
                c.bases(self);
            }
        }
        // Retain the same paired SSE2 stores a balanced loop used
        // before its containing function gained a fixed stack.
        self.native_pairs = self.native_sse
            && paired_outputs(&self.r.blocks[bi].ops, bi, !plan.divide_prefix.is_empty());
        self.fixed_ops(plan, directed, 0);
        self.native_pairs = false;
    }

    fn divide_start(&mut self, prefix: &DividePrefix) {
        let ops = &self.r.blocks[self.bi].ops;
        let DividePrefix { fault, branch } = *prefix;
        let Op::DivError { bad, .. } = ops[fault] else {
            unreachable!()
        };
        let Op::BrIf(cond, Target::Block(taken)) = &ops[branch] else {
            unreachable!()
        };
        let Some(Op::Br(Target::Block(exit))) = ops.last() else {
            unreachable!()
        };
        self.ops(0..fault + 1, None);
        let (slow, fast) = (self.fresh("div_slow"), self.fresh("div_fast"));
        let bad = self.val(bad);
        let _ = writeln!(
            self.body,
            "  %{fast}_ok = icmp eq i32 {bad}, 0
  br i1 %{fast}_ok, label %{fast}, label %{slow}, !prof !5"
        );
        self.label(slow);
        // Do not re-read the divisor or repeat the pre-fault operations.
        // Displacement checks cannot cover changed register values.
        let linear = std::mem::take(&mut self.linear_bases);
        let scope = self.stack_scope.take();
        self.fast = fault + 1..ops.len();
        self.fast_suffix = Some("resumed");
        self.ops(fault + 1..branch, None);
        let (taken_path, done) = (self.fresh("div_again"), self.fresh("div_done"));
        let cond = self.val(*cond);
        let _ = writeln!(
            self.body,
            "  %{taken_path}_test = icmp ne i32 {cond}, 0
  br i1 %{taken_path}_test, label %{taken_path}, label %{done}"
        );
        self.label(taken_path.clone());
        self.resume_windows(taken, &taken_path);
        self.label(done.clone());
        self.ops(branch + 1..ops.len() - 1, None);
        self.resume_windows(exit, &done);
        self.fast = 0..0;
        self.fast_suffix = None;
        self.stack_scope = scope;
        self.linear_bases = linear;
        self.label(fast);
    }

    fn fixed_ops(&mut self, plan: &Fixed, directed: Option<Precision>, mut start: usize) {
        // No fixed slots are used. In particular, do not overwrite a
        // returning callee's real TOP with the plan's prediction.
        if leaf::integer_epilogue(self.r, self.bi) {
            self.ops(0..self.r.blocks[self.bi].ops.len(), None);
            return;
        }
        let source = self.ordinary_source().unwrap_or(self.bi);
        let (base, origin, mut top) = if plan.relative() {
            ("%origin", Some("%top"), plan.tops[source])
        } else {
            ("%vst", None, 8 + plan.tops[source])
        };
        let ops = &self.r.blocks[self.bi].ops;
        let mut errors = ops.iter().filter_map(|op| match op {
            Op::DivError { bad, .. } => Some(*bad),
            _ => None,
        });
        if start == 0
            && self.divisor_source.is_none()
            && let Some(first) = errors.next()
        {
            debug_assert!(divide_resume(self.r, ops));
            let [body @ .., Op::Br(Target::Block(edge))] = ops.as_slice() else {
                unreachable!()
            };
            // In particular, do not flush the predicted TOP between two
            // faults. The second handler must see all of the first one's
            // updates, and either can redirect directly out of the frame.
            self.ops(0..body.len(), None);
            let mut bad = self.val(first);
            for v in errors {
                let tag = self.fresh("fault");
                let next = self.val(v);
                let _ = writeln!(self.body, "  %{tag} = or i32 {bad}, {next}");
                bad = format!("%{tag}");
            }
            let (yes, no) = (self.fresh("div_resume"), self.fresh("normal"));
            let _ = writeln!(
                self.body,
                "  %{no}c = icmp eq i32 {bad}, 0\n  br i1 %{no}c, label %{no}, label %{yes}, !prof !5"
            );
            self.label(yes.clone());
            self.resume_windows(edge, &yes);
            self.label(no);
            self.ops(body.len()..ops.len(), None);
            return;
        }
        let mut on_fallthrough = None;
        for (i, op) in ops.iter().enumerate().skip(start) {
            if !fixed_barrier(op, &plan.divide_prefix, source) {
                continue;
            }
            let mut stack = Stack {
                sums: None,
                guard_nan: plan.directed && directed.is_none(),
                directed,
                base: base.into(),
                delta: top,
                slots: BTreeMap::new(),
                inputs: None,
            };
            // A fixed stack flush has no use for integer flags. Preserve
            // every x87 operation and its writes before the call, and
            // rebuild only a pure flag suffix on dispatch or rejection.
            let deferred = if plan.transfer_call && matches!(op, Op::Call(_)) {
                self.flag_suffix(ops).filter(|(first, _)| *first >= start)
            } else {
                None
            };
            let end = deferred.map_or(i, |(first, _)| first);
            if directed == Some(Precision::Double)
                && self.bi == plan.entry
                && start == 0
                && let Some(prefix) = sums::product_prefix(&ops[..end])
            {
                stack.sums = Some(Vec::new());
                self.ops(0..prefix, Some(&mut stack));
                stack.finish_sums(self);
                start = prefix;
            }
            self.ops(start..end, Some(&mut stack));
            let initial = top;
            top = stack.delta;
            stack.flush(self, origin, initial);
            if matches!(op, Op::DivError { .. }) {
                debug_assert!(plan.divisors.contains_key(&source));
            } else if let Some((first, call)) = deferred {
                let name = self.val(i as V);
                self.copy_flags = Some(first as V);
                self.call_tc(call, &name);
            } else if let Op::BrIf(cond, Target::Block(edge)) = op
                && plan.resumes(self.bi, edge.to)
            {
                self.conditional_resume(*cond, edge);
            } else if let Op::BrIf(cond, target) = op
                && let Some((bit, fcc, other)) = self.predicate(i, *cond, target)
            {
                self.branch_if(&bit, target, fcc);
                if predicate::successor_load(self.r, self.bi, i) {
                    // Keep one path distinct without guessing branch
                    // weights or imposing volatile guest accesses.
                    self.declare("declare void @llvm.sideeffect()".into());
                    self.body += "  call void @llvm.sideeffect()\n";
                }
                on_fallthrough = other;
            } else if let Op::Br(target) = op
                && let Some(status) = on_fallthrough.take()
            {
                self.target(target, Some(status));
            } else {
                self.ops(i..i + 1, None);
            }
            start = i + 1;
        }
    }

    /// A fault or helper elsewhere in the function can invalidate a
    /// fixed-stack plan. A straight, balanced self loop can still check
    /// TOP and the control word once and run to completion on success.
    pub(super) fn balanced_loop(&mut self) -> Option<()> {
        let bi = self.bi;
        let ops = &self.r.blocks[bi].ops;
        let [before_exit @ .., Op::Br(Target::Block(exit))] = ops.as_slice() else {
            return None;
        };
        // A fall-through edge may compute its own flag mask. Keep that
        // work on the exit and out of the loop-carried values.
        let branch = before_exit
            .iter()
            .rposition(|op| matches!(op, Op::BrIf(..)))?;
        let Op::BrIf(_, Target::Block(back)) = &before_exit[branch] else {
            return None;
        };
        let body = &before_exit[..branch];
        let tail = branch + 1..before_exit.len();
        if !ops[tail.clone()].iter().all(|op| {
            matches!(
                op,
                Op::Const(_) | Op::Param(_) | Op::Bin(Bin::And | Bin::Or, ..)
            )
        }) {
            return None;
        }
        if back.to as usize != bi
            || back.poll.is_some()
            || exit.to == back.to
            || exit.poll.is_some()
            || body.len() > 384
            || !body.iter().all(|op| {
                matches!(
                    op,
                    Op::Const(_)
                        | Op::Param(_)
                        | Op::Bin(..)
                        | Op::Eqz(_)
                        | Op::Popcnt(_)
                        | Op::Select(..)
                        | Op::Load { .. }
                        | Op::Store { .. }
                        | Op::X87(
                            X87::LoadF64(_)
                                | X87::StoreF64(_)
                                | X87::PushF32(_)
                                | X87::PushI32(_)
                                | X87::St0F32
                                | X87::PushF64(..)
                                | X87::PushSt(_)
                                | X87::SetSt(_)
                                | X87::Xch(_)
                                | X87::Rt(_)
                                | X87::Patan
                                | X87::Un(_)
                                | X87::Arith(_, _, FSrc::Mem64(_) | FSrc::F32(_) | FSrc::St(_))
                                | X87::Pop
                        )
                )
            })
        {
            return None;
        }
        let w = Window::new(ops, 0..body.len())?;
        // FILD dword is exact in f64, regardless of the guest precision.
        // Keeping the integer producer and both exits in the same loop
        // also lets LLVM discard the flags that neither edge needs.
        let integer = body.iter().any(|op| matches!(op, Op::X87(X87::PushI32(_))));
        let transfer = !integer && !w.needs_control(ops);
        // A second loop copy pays off for short rotations with live
        // slots. Exclude arithmetic helpers and pure push/pop sequences.
        if w.delta != 0
            || (transfer
                && (w.upper == 8
                    || body.len() > 96
                    || body
                        .iter()
                        .any(|op| matches!(op, Op::X87(X87::Un(_) | X87::Rt(_) | X87::Patan)))))
        {
            return None;
        }
        let id = self.fresh("x87loop");
        let seeds = if integer {
            product_seeds(self.r, bi, back)
        } else {
            Vec::new()
        };
        let top = self.window_guard(&w, &id, None, &seeds);
        self.ops(0..ops.len(), None);

        // A transfer may cache a slot across the backedge. A split
        // spill may bypass a guest load in the same iteration. Only
        // do either when guest threads run serially. Keep the TOP proof
        // and stack PHIs for parallel guests, with ordinary accesses.
        let pairs = if transfer {
            Vec::new()
        } else {
            paired_words(body)
        };
        if transfer || (pairs.len() >= 2 && ranges::stationary_stack(&self.r.blocks[bi], back)) {
            self.label(format!("{id}fast"));
            let _ = writeln!(
                self.body,
                "  %{id}parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}turns = icmp eq i8 %{id}parallel, 0
  br i1 %{id}turns, label %{id}serialfast, label %{id}sharedfast, !prof !5"
            );
            self.fast_suffix = Some("shared");
            self.balanced_body(&id, &top, &w, branch, true, &seeds);
            self.fast_suffix = Some("serial");
            self.paired_words = pairs;
            self.balanced_body(&id, &top, &w, branch, false, &seeds);
            self.paired_words.clear();
            self.fast_suffix = None;
        } else {
            self.balanced_body(&id, &top, &w, branch, integer || !tail.is_empty(), &seeds);
        }
        Some(())
    }

    fn balanced_body(
        &mut self,
        guard: &str,
        top: &str,
        w: &Window,
        branch: usize,
        preserve: bool,
        seeds: &[(usize, u32)],
    ) {
        let id = &format!("{guard}{}", self.fast_suffix.unwrap_or(""));
        let bi = self.bi;
        let ops = &self.r.blocks[bi].ops;
        let [
            Op::BrIf(cond, Target::Block(back)),
            ..,
            Op::Br(Target::Block(exit)),
        ] = &ops[branch..]
        else {
            unreachable!()
        };
        let mut stack = self.window_stack(id, top);
        // The TOP guard proves these incoming slots are occupied. They
        // may carry results between iterations as well as constants.
        let mut initial = Vec::new();
        for k in 0..8 - w.upper {
            initial.push(stack.get(self, k as u32));
            stack
                .slots
                .insert(k, (format!("%{id}live{k}"), Slot::Clean));
        }
        self.fast = 0..ops.len();
        let check_ranges = self.fast_suffix.is_none() || !self.paired_words.is_empty();
        let mut prefix = None;
        if !check_ranges || self.local_ranges(id, guard, *cond, back).is_none() {
            if preserve && self.fast_suffix.is_none() && initial.is_empty() {
                prefix = fill::emit(self, id, &ops[..branch], *cond, back);
            }
            let _ = writeln!(self.body, "  br label %{id}body");
        }
        let entry = if prefix.is_some() { "rest" } else { "fast" };
        self.label(format!("{id}body"));
        let suffix = self.fast_suffix.unwrap_or("fast");
        let counter = fixed_point_counter(&ops[..branch], *cond, back, w);
        for (k, &v) in back.args.iter().enumerate() {
            let next = if counter == Some(k as u32) {
                format!("%{id}left")
            } else {
                self.val(v)
            };
            let first = if prefix == Some(k as u32) {
                format!("%{id}pos")
            } else if let Some(&(_, value)) = seeds.iter().find(|&&(reg, _)| reg == k) {
                (value as i32).to_string()
            } else {
                format!("%b{bi}_p{k}")
            };
            let _ = writeln!(
                self.body,
                "  %b{bi}_p{k}{suffix} = phi i32 [ {first}, %{id}{entry} ], [ {next}, %{id}back ]"
            );
        }
        let live_phis = self.body.len();
        for k in 0..NP {
            if self.linear_bases & (1 << k) != 0 {
                let _ = writeln!(
                    self.body,
                    "  %b{bi}_base{k}z = zext i32 %b{bi}_p{k}{suffix} to i64
  %b{bi}_base{k} = getelementptr i8, ptr %mem, i64 %b{bi}_base{k}z"
                );
            }
        }
        self.preserve_accesses = preserve;
        self.native_pairs = self.native_sse && paired_outputs(ops, bi, true);
        self.ops(0..branch, Some(&mut stack));
        self.native_pairs = false;
        self.preserve_accesses = false;
        let mut phis = String::new();
        let mut carried = Vec::new();
        for (k, first) in initial.iter().enumerate() {
            let next = stack.get(self, k as u32);
            if counter.is_some() {
                carried.push((k, next.clone()));
            }
            let _ = writeln!(
                phis,
                "  %{id}live{k} = phi double [ {first}, %{id}fast ], [ {next}, %{id}back ]"
            );
        }
        self.body.insert_str(live_phis, &phis);
        let test = self.val(*cond);
        let _ = writeln!(
            self.body,
            "  %{id}again = icmp ne i32 {test}, 0
  br i1 %{id}again, label %{id}back, label %{id}done
{id}back:"
        );
        if let Some(reg) = counter {
            // Only shorten after a complete trip reproduces every live
            // slot bit for bit (including the sign of zero). Leave NaNs
            // and infinities to ordinary iteration. Run the last trip
            // normally for exit flags, counter values and stale slots.
            let mut stable = "true".to_string();
            for (k, next) in carried {
                let v = format!("%{id}carry{k}");
                let _ = writeln!(
                    self.body,
                    "  {v}old = bitcast double %{id}live{k} to i64
  {v}new = bitcast double {next} to i64
  {v}same = icmp eq i64 {v}old, {v}new
  {v}abs = and i64 {v}new, 9223372036854775807
  {v}finite = icmp ult i64 {v}abs, 9218868437227405312
  {v}ok = and i1 {v}same, {v}finite
  {v}stable = and i1 {stable}, {v}ok"
                );
                stable = format!("{v}stable");
            }
            let next = self.val(back.args[reg as usize]);
            let _ = writeln!(
                self.body,
                "  %{id}left = select i1 {stable}, i32 1, i32 {next}"
            );
        }
        let _ = writeln!(self.body, "  br label %{id}body");
        self.label(format!("{id}done"));
        // Every iteration writes the same slots, and no intervening
        // helper observes them. Commit even the stale slots on exit.
        stack.flush(self, Some(top), 0);
        self.ops(branch + 1..ops.len() - 1, None);
        self.edge(exit.to, exit.args.iter().map(|&v| self.val(v)).collect());
        self.fast = 0..0;
    }

    pub(super) fn windowed_block(&mut self, floating: Option<&recurrence::FloatPlan>) {
        if floating.is_none() && self.terminal_window().is_some() {
            return;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let mut start = 0;
        let list = windows(ops);
        self.kept.windows = list.iter().map(|w| w.range.clone()).collect();
        for w in list {
            self.ops(start..w.range.start, None);
            start = w.range.end;
            self.window(w, false);
        }
        if let Some(plan) = floating {
            self.ops(start..ops.len() - 1, None);
            plan.emit(self);
            start = ops.len() - 1;
        }
        self.ops(start..ops.len(), None);
    }

    // Conversion-only windows have no arithmetic to retry. Their FST and
    // FIST operations use the rounding direction but ignore the precision.
    // Keep each access in its original order, including any intervening
    // store and reload of the converted integer. Only clone short runs.
    fn conversion_window(&mut self, w: &Window) -> bool {
        let ops = &self.r.blocks[self.bi].ops;
        if w.range.len() > 64
            || !w.needs_control(ops)
            || !ops[w.range.clone()].iter().all(|op| {
                matches!(
                    op,
                    Op::Param(_)
                        | Op::Const(_)
                        | Op::Bin(..)
                        | Op::Load { .. }
                        | Op::Store { .. }
                        | Op::X87(
                            X87::PushSt(_)
                                | X87::PushI64(..)
                                | X87::PushI32(_)
                                | X87::St0F32
                                | X87::St0I64Lo
                                | X87::St0I64Hi
                                | X87::St0I32
                                | X87::St0I16
                                | X87::Pop
                        )
                )
            })
        {
            return false;
        }
        let top = self.load_state(S_FTOP);
        let cw = self.load_state(S_FCW);
        let _ = writeln!(
            self.body,
            "  %rc = and i32 {cw}, 3072
  %ceil = icmp eq i32 %rc, 2048
  %directed = icmp uge i32 %rc, 2048
  %adj = sub i32 {top}, {}
  %room = icmp ule i32 %adj, {}
  %use = and i1 %directed, %room
  br i1 %use, label %cast, label %general",
            w.lower,
            w.upper - w.lower
        );
        self.label("cast".into());
        let _ = writeln!(
            self.body,
            "  %idx = zext i32 {top} to i64
  %base = getelementptr double, ptr %vst, i64 %idx"
        );
        self.directed_copy(w, &w.outputs, &top, Precision::Double);
        self.label("general".into());
        true
    }

    // The ordinary nearest path stays outside this outlined helper. Only
    // retry the suffix after the last guest store if a math check fails.
    fn directed_window(&mut self, w: &Window, outputs: &[V]) {
        // An arbitrary m64 arithmetic operand breaks the 24-bit product
        // width proof. The PC53 copy already handles unbounded inputs.
        let single = !self.r.blocks[self.bi].ops[w.range.clone()]
            .iter()
            .any(|op| matches!(op, Op::X87(X87::Arith(_, _, FSrc::Mem64(_)))));
        let narrow = if single { "try24" } else { "general" };
        let top = self.load_state(S_FTOP);
        let cw = self.load_state(S_FCW);
        // RC=11 with PC=10 or 11 is a single mask test (0xe00). Include
        // the stack check before entering the specialized path. The GEP
        // does not assert bounds and no slot is accessed until room holds.
        let _ = writeln!(
            self.body,
            r#"  %dpf = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2
  %dpg = zext i16 %dpf to i32
  %dcwf = or i32 {cw}, %dpg
  %mode = and i32 %dcwf, 3840
  %rc = and i32 %mode, 3072
  %ceil = icmp eq i32 %rc, 2048
  %chop = icmp eq i32 %rc, 3072
  %directed = or i1 %ceil, %chop
  %adj = sub i32 {top}, {}
  %room = icmp ule i32 %adj, {}
  %use = and i1 %directed, %room
  %idx = zext i32 {top} to i64
  %base = getelementptr double, ptr %vst, i64 %idx
  %masked = and i32 %dcwf, 3584
  %toward = icmp eq i32 %masked, 3584
  %fullchop = and i1 %room, %toward
  br i1 %fullchop, label %chop53, label %other_mode, !prof !5
other_mode:
  br i1 %use, label %precision, label %general
precision:
  %pc = and i32 %mode, 768
  %wide = icmp uge i32 %pc, 512
  br i1 %wide, label %double, label %{narrow}"#,
            w.lower,
            w.upper - w.lower
        );
        if single {
            self.label("try24".into());
            self.body.push_str(
                "  %pc24 = icmp eq i32 %pc, 0\n  br i1 %pc24, label %single, label %general\n",
            );
        }
        self.label("double".into());
        // A wide directed mode that missed the chop guard can only round up.
        self.body.push_str("  br label %ceil53\n");
        self.label("chop53".into());
        self.directed_copy(w, outputs, &top, Precision::DoubleChop);
        self.label("ceil53".into());
        self.directed_copy(w, outputs, &top, Precision::DoubleCeil);
        if single {
            self.label("single".into());
            self.directed_copy(w, outputs, &top, Precision::Single);
        }
        self.label("general".into());
    }

    fn directed_copy(&mut self, w: &Window, outputs: &[V], top: &str, precision: Precision) {
        let mut stack = Stack {
            sums: None,
            guard_nan: false,
            directed: Some(precision),
            base: "%base".into(),
            delta: 0,
            slots: BTreeMap::new(),
            inputs: None,
        };
        // FCW can change while wider values remain on the stack. Only
        // multiply directly if all incoming slots fit in 24 bits.
        if precision == Precision::Single && w.upper < 8 {
            let mut bits = "0".to_owned();
            for k in 0..(8 - w.upper) as u32 {
                let v = stack.get(self, k);
                let _ = writeln!(
                    self.body,
                    "  %in{k} = bitcast double {v} to i64\n  %all{k} = or i64 {bits}, %in{k}"
                );
                bits = format!("%all{k}");
            }
            let _ = writeln!(
                self.body,
                "  %low = and i64 {bits}, 536870911\n  %narrow = icmp eq i64 %low, 0\n  br i1 %narrow, label %checked, label %general, !prof !5"
            );
            self.label("checked".into());
        }
        let suffix = match precision {
            Precision::DoubleCeil => "wideup",
            Precision::DoubleChop => "widechop",
            Precision::Single => "fast",
            Precision::Double => "convert",
        };
        self.fast_suffix = Some(suffix);
        self.fast = w.range.clone();
        if precision == Precision::DoubleChop
            && self.native_sse
            && let Some(end) = self.scale_pair(w, &mut stack)
        {
            self.ops(end..w.range.end, Some(&mut stack));
        } else if precision == Precision::DoubleChop
            && let Some(end) = sums::end(&self.r.blocks[self.bi].ops, w.range.clone(), w.upper < 8)
        {
            stack.sums = Some(Vec::new());
            self.ops(w.range.start..end, Some(&mut stack));
            stack.finish_sums(self);
            self.ops(end..w.range.end, Some(&mut stack));
        } else {
            self.ops(w.range.clone(), Some(&mut stack));
        }
        stack.flush(self, Some(top), 0);
        for (i, &v) in outputs.iter().enumerate() {
            let val = self.val(v);
            let _ = writeln!(
                self.body,
                "  %out{i}{suffix} = getelementptr i32, ptr %x87out, i64 {i}\n  store i32 {val}, ptr %out{i}{suffix}, align 4"
            );
        }
        self.fast_suffix = None;
        self.fast = 0..0;
        self.body.push_str("  ret void\n");
    }

    // FLD ST(0) duplicates a common scale factor. Both FMULs read
    // older stack entries, so each can use one lane of a packed
    // residual. Stop before any conversion or guest store. No state
    // has been committed if either lane needs the general path.
    fn scale_pair(&mut self, w: &Window, st: &mut Stack) -> Option<usize> {
        let ops = &self.r.blocks[self.bi].ops[w.range.clone()];
        let prefix = ops
            .iter()
            .take_while(|op| matches!(op, Op::X87(X87::Xch(_))))
            .count();
        let [
            Op::X87(X87::PushSt(0)),
            Op::X87(X87::Arith(FOp::Mul, 0, FSrc::St(i))),
            Op::X87(X87::Xch(1)),
            Op::X87(X87::Arith(FOp::Mul, 0, FSrc::St(j))),
            ..,
        ] = ops[prefix..]
        else {
            return None;
        };
        // ST(0) and ST(1) refer to the exchange or one of its
        // operands. A reference there could create a dependency.
        if i < 2 || j < 2 || i == j {
            return None;
        }
        let start = w.range.start + prefix;
        self.ops(w.range.start..start, Some(st));
        let scale = st.get(self, 0);
        let a = st.get(self, i - 1);
        let b = st.get(self, j - 1);
        self.declare(
            "declare <2 x double> @llvm.fma.v2f64(<2 x double>, <2 x double>, <2 x double>)".into(),
        );
        self.declare("declare <2 x double> @llvm.fabs.v2f64(<2 x double>)".into());
        self.declare(r#"define internal <2 x double> @tcir_residual_pair(<2 x double> %a, <2 x double> %b, <2 x double> %r) alwaysinline {
; tc.residual.pair
  %neg = fneg <2 x double> %r
  %error = call <2 x double> @llvm.fma.v2f64(<2 x double> %a, <2 x double> %b, <2 x double> %neg)
  ret <2 x double> %error
}"#.into());
        // As in directed_result, only zero products and those of 2^-959
        // or more stay on this path: below that an inexact product's
        // residual can lie under the subnormals, where the FMA gives
        // zero (issue 2967). Chop subtracts one ULP from the encoding if
        // the nonzero residual and the nearest product disagree in sign.
        let _ = writeln!(
            self.body,
            r#"  %p0 = insertelement <2 x double> poison, double {scale}, i64 0
  %p = shufflevector <2 x double> %p0, <2 x double> poison, <2 x i32> zeroinitializer
  %q0 = insertelement <2 x double> poison, double {a}, i64 0
  %q = insertelement <2 x double> %q0, double {b}, i64 1
  %r = fmul <2 x double> %p, %q
  %bits = bitcast <2 x double> %r to <2 x i64>
  %abs = call <2 x double> @llvm.fabs.v2f64(<2 x double> %r)
  %tiny = fcmp olt <2 x double> %abs, <double 0x0400000000000000, double 0x0400000000000000>
  %finite = fcmp olt <2 x double> %abs, <double 0x7FF0000000000000, double 0x7FF0000000000000>
  %nonzero = fcmp one <2 x double> %r, zeroinitializer
  %bad = and <2 x i1> %tiny, %nonzero
  %good = xor <2 x i1> %bad, <i1 true, i1 true>
  %ok = and <2 x i1> %good, %finite
  %mask = bitcast <2 x i1> %ok to i2
  %all = icmp eq i2 %mask, -1
  br i1 %all, label %vf, label %general, !prof !5"#
        );
        self.label("vf".into());
        self.body.push_str(r#"  %err = call <2 x double> @tcir_residual_pair(<2 x double> %p, <2 x double> %q, <2 x double> %r)
  %errbits = bitcast <2 x double> %err to <2 x i64>
  %sgn = and <2 x i64> %bits, <i64 -9223372036854775808, i64 -9223372036854775808>
  %delta = xor <2 x i64> %errbits, %sgn
  %diff = bitcast <2 x i64> %delta to <2 x double>
  %adjust = fcmp olt <2 x double> %diff, zeroinitializer
  %step = sext <2 x i1> %adjust to <2 x i64>
  %resbits = add <2 x i64> %bits, %step
  %res = bitcast <2 x i64> %resbits to <2 x double>
  %cut0 = extractelement <2 x double> %res, i32 0
  %cut1 = extractelement <2 x double> %res, i32 1
"#);
        // After FXCH, the first product is in ST(1). Both physical
        // slots remain observable after either or both are popped.
        st.set(0, "%cut0".into());
        st.push("%cut1".into(), Slot::Dirty);
        Some(start + 4)
    }

    fn check_bounded_result(&mut self, me: &str) {
        let good = self.fresh("finite");
        let _ = writeln!(
            self.body,
            r#"  {me}bits = bitcast double {me}r to i64
  {me}twice = shl i64 {me}bits, 1
  {me}finite = icmp ult i64 {me}twice, -9007199254740992
  br i1 {me}finite, label %{good}, label %general, !prof !5"#
        );
        self.label(good);
    }

    /// PC=24 keeps the exponent range. A product of two 24-bit operands
    /// fits in 48 bits. A sum can round to a 24-bit boundary in f64, in
    /// which case the sign of its residual decides (runtime round_cw).
    /// Restart on exceptional values before any memory or state writes.
    fn directed_result(
        &mut self,
        me: &str,
        op: FOp,
        a: &str,
        b: &str,
        bounds: Option<(u8, bool)>,
        precision: Precision,
        raw_f32: (bool, bool),
    ) -> String {
        let add = matches!(op, FOp::Add | FOp::Sub | FOp::SubR);
        let single = precision == Precision::Single;
        let ceil = precision.ceil();
        let chop_div = precision == Precision::DoubleChop && matches!(op, FOp::Div | FOp::DivR);
        if matches!(bounds, Some((_, true))) {
            self.check_bounded_result(me);
        } else {
            let _ = writeln!(self.body, "  {me}bits = bitcast double {me}r to i64");
            if bounds.is_none() {
                let good = self.fresh("finite");
                // Reuse the exponent guard for TwoSum. Below 2^1022 a
                // sum with either operand >= 2^1023 in magnitude has
                // exact cancellation by Sterbenz. Otherwise subtracting
                // either operand from the sum stays below 3 * 2^1022,
                // and recovering the other differs only by rounding.
                // Retry the top two bins where recovery could overflow.
                //
                // The FMA residual of a product or quotient has bits down
                // to 2^-105 of the product (the dividend) and rounds to
                // zero if they lie below the subnormals. Leave those under
                // 2^-959 to the runtime, which scales them (issue 2937).
                let (low, limit) = match op {
                    _ if single => (1, 2046),
                    FOp::Mul => (64, 1983),
                    _ if add => (1, 2044),
                    _ => (1, 2046),
                };
                let _ = writeln!(
                    self.body,
                    r#"  {me}exp = lshr i64 {me}bits, 52
  {me}e = and i64 {me}exp, 2047
  {me}bias = sub i64 {me}e, {low}
  {me}normal = icmp ult i64 {me}bias, {limit}
  {me}zero = fcmp oeq double {me}r, 0.0"#
                );
                let mut fits = format!("{me}normal");
                if !single && matches!(op, FOp::Div | FOp::DivR) {
                    // The dividend's biased exponent is 64 or more.
                    let _ = writeln!(
                        self.body,
                        r#"  {me}abits = bitcast double {a} to i64
  {me}atwice = shl i64 {me}abits, 1
  {me}large = icmp uge i64 {me}atwice, {}
  {me}sized = and i1 {fits}, {me}large"#,
                        64u64 << 53
                    );
                    fits = format!("{me}sized");
                }
                let _ = writeln!(
                    self.body,
                    r#"  {me}ok = or i1 {fits}, {me}zero
  br i1 {me}ok, label %{good}, label %general, !prof !5"#
                );
                self.label(good);
            }
        }
        // A widened f32 times a value with at most 29 significant bits
        // fits in f64. A finite, normal product then needs no correction.
        // The checks above already sent nonfinite and small nonzero results
        // to general. A product that rounded to zero keeps it: its FMA
        // residual rounds to zero too.
        let exact = if !single && op == FOp::Mul && (raw_f32.0 || raw_f32.1) {
            if raw_f32.0 && raw_f32.1 {
                return format!("{me}r");
            }
            let other = if raw_f32.0 { b } else { a };
            let from = self.cur.clone();
            let slow = self.fresh("residual");
            let end = self.fresh("product");
            let _ = writeln!(
                self.body,
                r#"  {me}factor = bitcast double {other} to i64
  {me}low = and i64 {me}factor, 16777215
  {me}exact = icmp eq i64 {me}low, 0
  br i1 {me}exact, label %{end}, label %{slow}, !prof !5"#
            );
            self.label(slow);
            Some((from, end))
        } else {
            None
        };
        if single && matches!(op, FOp::Div | FOp::DivR) {
            // As in tcir_x87, clearing the low bits is exact between
            // boundaries. At a boundary the quotient needs its residual.
            let interior = self.fresh("interior");
            let _ = writeln!(
                self.body,
                "  {me}lo = and i64 {me}bits, 536870911\n  {me}inside = icmp ne i64 {me}lo, 0\n  br i1 {me}inside, label %{interior}, label %general, !prof !5"
            );
            self.label(interior);
        }
        if single {
            let _ = writeln!(
                self.body,
                "  {me}pos = icmp sge i64 {me}bits, 0\n  {me}away = and i1 {ceil}, {me}pos"
            );
        }
        if add {
            // Reverse operations have already exchanged a and b.
            let rhs = if op == FOp::Add {
                b.to_owned()
            } else {
                let _ = writeln!(self.body, "  {me}neg = fneg double {b}");
                format!("{me}neg")
            };
            // For bounded inputs only the sign of (a + rhs) - r matters.
            // Compute both orders of FastTwoSum in parallel. Subtracting
            // the larger-magnitude operand from r recovers the other
            // operand minus the exact error (Sterbenz, or the original
            // sum was exact by cancellation). The other order may round
            // that difference, but monotonicity means its residual can
            // only have the same sign or be zero. Adding the residuals
            // therefore preserves the sign, including an exact zero.
            // Keep runtime's TwoSum for unbounded operands, where an
            // intermediate subtraction can overflow even for finite r.
            let recover = if bounds.is_some() {
                rhs.clone()
            } else {
                format!("{me}bb")
            };
            let _ = writeln!(
                self.body,
                r#"  {me}bb = fsub double {me}r, {a}
  {me}aa = fsub double {me}r, {recover}
  {me}da = fsub double {a}, {me}aa
  {me}db = fsub double {rhs}, {me}bb
  {me}error = fadd double {me}da, {me}db"#
            );
        } else if !single {
            // Match fpu_pc::{mul_slow,div_slow}. PC=53 intermediates can
            // have 53 significant bits even when every input was an f32.
            self.declare("declare double @llvm.fma.f64(double, double, double)".into());
            // Keep exact residuals portable. Generic x86-64 builds can add a
            // guarded hardware arm to these two helpers before inlining.
            let (kind, neg, args) = if op == FOp::Mul {
                ("mul", "%r", "double %a, double %b, double %neg")
            } else {
                ("div", "%a", "double %neg, double %b, double %r")
            };
            self.declare(format!(
                "define internal double @tcir_residual_{kind}(double %a, double %b, double %r) alwaysinline {{
; tc.residual.{kind}
  %neg = fneg double {neg}
  %error = call double @llvm.fma.f64({args})
  ret double %error
}}"
            ));
            if op == FOp::Mul {
                let _ = writeln!(
                    self.body,
                    "  {me}error = call double @tcir_residual_mul(double {a}, double {b}, double {me}r)"
                );
            } else if chop_div {
                // For q = a / b, chop steps toward zero when the
                // remainder a - q*b has the opposite sign to a. The
                // divisor's sign cancels against the quotient's sign.
                // If q underflows to zero the remainder is a itself.
                // Zero remainders and 0 * infinity (NaN) both fail
                // the ordered negative test below.
                let _ = writeln!(
                    self.body,
                    "  {me}error = call double @tcir_residual_div(double {me}r, double {b}, double {a})"
                );
            } else {
                // The signed remainder has the opposite sign to the
                // quotient error for a negative divisor. round_cw keeps
                // either signed zero, including underflow to zero.
                let _ = writeln!(
                    self.body,
                    r#"  {me}rem = call double @tcir_residual_div(double {me}r, double {b}, double {a})
  {me}minus = fcmp olt double {b}, 0.0
  {me}flip = fneg double {me}rem
  {me}res = select i1 {me}minus, double {me}flip, double {me}rem
  {me}error = select i1 {me}zero, double 0.0, double {me}res"#
                );
            }
        }
        if !single {
            // Keep both comparisons and the one-ULP step in SIMD registers.
            // Only the low lane is used. Ceil changes a result for positive
            // error. Chop changes it when the error opposes its sign. Both
            // modes decrement the encoding, except ceil on a positive value.
            // Neither signed zero has a correction, so the step for -0 is
            // unused. Ordered comparison rejects either zero residual and NaNs.
            let sign = if chop_div {
                let _ = writeln!(
                    self.body,
                    "  {me}numvec = insertelement <2 x double> poison, double {a}, i64 0\n  {me}numbits = bitcast <2 x double> {me}numvec to <2 x i64>"
                );
                "numbits"
            } else {
                "vbits"
            };
            let _ = writeln!(
                self.body,
                r#"  {me}vv = insertelement <2 x double> poison, double {me}r, i64 0
  {me}ve = insertelement <2 x double> poison, double {me}error, i64 0
  {me}vbits = bitcast <2 x double> {me}vv to <2 x i64>
  {me}ebits = bitcast <2 x double> {me}ve to <2 x i64>
  {me}xorrc = select i1 {ceil}, <2 x i64> <i64 -9223372036854775808, i64 poison>, <2 x i64> zeroinitializer
  {me}sign = and <2 x i64> {me}{sign}, <i64 -9223372036854775808, i64 poison>
  {me}negate = or <2 x i64> {me}xorrc, {me}sign
  {me}adjbits = xor <2 x i64> {me}ebits, {me}negate
  {me}delta = bitcast <2 x i64> {me}adjbits to <2 x double>
  {me}change = fcmp olt <2 x double> {me}delta, zeroinitializer
  {me}vmask = sext <2 x i1> {me}change to <2 x i64>
  {me}decr = fcmp olt <2 x double> {me}vv, zeroinitializer
  {me}d = sext <2 x i1> {me}decr to <2 x i64>
  {me}rs = select i1 {ceil}, <2 x i64> <i64 1, i64 poison>, <2 x i64> <i64 -1, i64 poison>
  {me}step = or <2 x i64> {me}d, {me}rs
  {me}offset = and <2 x i64> {me}vmask, {me}step
  {me}sum = add <2 x i64> {me}vbits, {me}offset
  {me}rounded = extractelement <2 x i64> {me}sum, i64 0"#
            );
        } else if add {
            let _ = writeln!(
                self.body,
                r#"  {me}ebits = bitcast double {me}error to i64
  {me}sign = and i64 {me}bits, -9223372036854775808
  {me}relative = xor i64 {me}sign, {me}ebits
  {me}delta = bitcast i64 {me}relative to double
  {me}above = fcmp olt double {me}delta, 0.0
  {me}below = fcmp ogt double {me}delta, 0.0
  {me}down = sext i1 {me}above to i64
  {me}up = select i1 {me}below, i64 536870912, i64 536870911
  {me}offset = select i1 {me}away, i64 {me}up, i64 {me}down"#
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {me}offset = select i1 {me}away, i64 536870911, i64 0"
            );
        }
        if single {
            let _ = writeln!(self.body, "  {me}rounded = add i64 {me}bits, {me}offset");
            let _ = writeln!(
                self.body,
                "  {me}high = and i64 {me}rounded, -536870912\n  {me}cut = bitcast i64 {me}high to double"
            );
        } else {
            let _ = writeln!(self.body, "  {me}cut = bitcast i64 {me}rounded to double");
        }
        if let Some((from, end)) = exact {
            let slow = self.cur.clone();
            let _ = writeln!(self.body, "  br label %{end}");
            self.label(end);
            let _ = writeln!(
                self.body,
                "  {me}product = phi double [ {me}r, %{from} ], [ {me}cut, %{slow} ]"
            );
            return format!("{me}product");
        }
        format!("{me}cut")
    }

    fn window_guard(
        &mut self,
        w: &Window,
        id: &str,
        pack: Option<&bytes::Pack>,
        seeds: &[(usize, u32)],
    ) -> String {
        let top = self.load_state(S_FTOP);
        let control = w
            .needs_control(&self.r.blocks[self.bi].ops)
            .then(|| self.load_state(S_FCW));
        let (lo, span) = (w.lower, w.upper - w.lower);
        let _ = writeln!(
            self.body,
            "  %{id}off = sub i32 {top}, {lo}\n  %{id}range = icmp ule i32 %{id}off, {span}"
        );
        let guard = if let Some(cw) = control {
            // PC=10 or 11 and RC=00, with the runtime's PC force ORed in first (fpu_pc.rs
            // PC_FORCE, `@tcir_x87_pc_force`: 0x200 unless THESEUS_X87_PC=1), as llvm.rs x87_pc
            // and Rust mode's x87_cw_plain: PC = 24 is plain by default. PC=01 is reserved:
            // leave it to the exact copy (unless forced).
            let _ = writeln!(
                self.body,
                "  %{id}pf = load atomic i16, ptr @tcir_x87_pc_force monotonic, align 2\n  %{id}pg = zext i16 %{id}pf to i32\n  %{id}cwf = or i32 {cw}, %{id}pg\n  %{id}cw = and i32 %{id}cwf, 3584\n  %{id}plain = icmp eq i32 %{id}cw, 512\n  %{id}ok = and i1 %{id}range, %{id}plain"
            );
            "ok"
        } else {
            "range"
        };
        let guard = if let Some(pack) = pack {
            pack.guard(self, id, guard);
            "fastbytes"
        } else {
            guard
        };
        let mut guard = std::borrow::Cow::Borrowed(guard);
        for &(k, value) in seeds {
            let _ = writeln!(
                self.body,
                "  %{id}seed{k} = icmp eq i32 %b{}_p{k}, {}\n  %{id}match{k} = and i1 %{id}{guard}, %{id}seed{k}",
                self.bi, value as i32
            );
            guard = std::borrow::Cow::Owned(format!("match{k}"));
        }
        let _ = writeln!(
            self.body,
            "  br i1 %{id}{guard}, label %{id}fast, label %{id}slow, !prof !5"
        );
        self.label(format!("{id}slow"));
        top
    }

    fn window_stack(&mut self, id: &str, top: &str) -> Stack {
        self.label(format!("{id}fast"));
        let _ = writeln!(
            self.body,
            "  %{id}ix = zext i32 {top} to i64\n  %{id}base = getelementptr double, ptr %vst, i64 %{id}ix"
        );
        Stack {
            sums: None,
            guard_nan: false,
            directed: None,
            base: format!("%{id}base"),
            delta: 0,
            slots: BTreeMap::new(),
            inputs: None,
        }
    }

    // A terminal arithmetic window can return directly from either path.
    // Keep the exact copy's locals in its own frame so the hot path needs
    // neither an escaping vector allocation nor a live-out argument buffer.
    fn terminal_window(&mut self) -> Option<()> {
        let ops = &self.r.blocks[self.bi].ops;
        if self.vmask != TC_X87 || self.fcwnote || self.tail.is_some() || self.r.slots != 0 {
            return None;
        }
        let (w, exit, prefix) = terminal_arithmetic(ops)?;
        let id = self.fresh("x87");
        // A terminal block cannot be its own predecessor. When it is the
        // only x87 user, TOP, FCC and CW still match their CPU values at
        // entry: ordinary calls reload them and integer leaves preserve them.
        let clean = self.r.blocks.iter().enumerate().all(|(i, block)| {
            i == self.bi
                || block.ops.iter().all(|op| {
                    !op.is_helper()
                        && !matches!(
                            op,
                            Op::X87(_)
                                | Op::StoreState(..)
                                | Op::DivError { .. }
                                | Op::Ext { .. }
                                | Op::Fallback { .. }
                        )
                })
        });
        let name = format!("x87_return_{:x}_{id}", self.r.pc);
        let extra = if self.guarded_return {
            ", i64 %dead_return"
        } else {
            ""
        };
        let pack = self
            .guest_volatile()
            .is_empty()
            .then(|| bytes::Pack::find(ops))
            .flatten();
        let top = self.window_guard(&w, &id, pack.as_ref(), &[]);
        let params = (0..NP)
            .map(|k| format!("%b{}_p{k}", self.bi))
            .collect::<Vec<_>>();
        // The guard precedes the entire terminal block. If all its
        // incoming registers still match the CPU, the outlined return
        // can load them there directly. Storing them back on the cold
        // edge makes SLP widen scalar reloads on the hot path too.
        if self.dirty != 0 || self.private_regs || self.values.is_some() {
            self.flush_regs(&params);
        }
        if !clean {
            vec_copy(&mut self.body, self.vmask, false, &id);
        }
        let _ = writeln!(
            self.body,
            "  %{id}ret = tail call i64 @{name}(ptr %st, ptr %mem{extra})\n  ret i64 %{id}ret"
        );

        let body = std::mem::take(&mut self.body);
        self.cur = "entry".into();
        let _ = writeln!(
            self.body,
            "define internal i64 @{name}(ptr %st, ptr %mem{extra}) noinline cold {{
entry:
  %vs = alloca [{STATE_SIZE} x i8], align 16
  %vst = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_ST}
  %topb = getelementptr inbounds i8, ptr %st, i64 {TC_FPU_TOP}
  %fccb = getelementptr inbounds ptr, ptr %topb, i32 1"
        );
        vec_copy(&mut self.body, self.vmask, true, "vin");
        for (k, param) in params.iter().enumerate() {
            let v = self.load_state(param_off(k as u32));
            let _ = writeln!(self.body, "  {param} = add i32 {v}, 0");
        }
        let ordered = self.preserve_accesses;
        self.preserve_accesses |= pack.is_some();
        self.ops(0..ops.len(), None);
        self.preserve_accesses = ordered;
        self.slow.push_str(&self.body);
        self.slow.push_str("}\n\n");
        self.body = body;
        let mut stack = self.window_stack(&id, &top);
        if let Some(pack) = pack {
            pack.emit(self, &mut stack, &id, prefix.len());
        } else {
            self.ops(0..prefix.len(), Some(&mut stack));
        }
        stack.flush(self, Some(&top), 0);
        // Fixed operations write the physical slots directly. With no
        // explicit state stores only a nonzero stack delta changes metadata.
        let saved = self.vmask;
        if clean && w.delta == 0 {
            self.vmask = 0;
        }
        self.exit(exit);
        self.vmask = saved;
        Some(())
    }

    fn window(&mut self, w: Window, prefix: bool) {
        let id = self.fresh("x87");
        let name = format!("x87_slow_{:x}_{id}", self.r.pc);
        let mut args = String::from("ptr %st, ptr %mem, ptr %vs, ptr %vst");
        // An outlined copy uses the CPU's XMM slots. Copy only the
        // caller's locals around the call. A caller already using the
        // CPU slots has no locals and stays in direct mode afterward.
        let saved = self.vmask;
        let xmm = saved & 0xff;
        let direct = saved & (TC_DIRECT_XMM | 0xff) != 0
            && ops_mask(self.r.blocks[self.bi].ops[w.range.clone()].iter()) & 0xff != 0;
        if direct {
            args += ", ptr %xmmb";
            self.vmask |= TC_DIRECT_XMM;
        }
        for &v in &w.inputs {
            let _ = write!(args, ", i32 {}", self.val(v));
        }
        if !w.outputs.is_empty() {
            self.scratch = self.scratch.max(w.outputs.len());
            args.push_str(", ptr %x87out");
        }
        // Reuse the unmodified op emitter. The outlined function has its own namespace,
        // so its input arguments and the values it computes have their usual names.
        let body = std::mem::take(&mut self.body);
        let from = std::mem::replace(&mut self.cur, "entry".into());
        let outer = std::mem::replace(&mut self.outlined, true);
        // Only the window's inputs exist in the helper, and the register
        // under an address need not be one: keep the operand's own sum.
        let addresses = std::mem::replace(&mut self.addresses, Addresses::Wrapping);
        let mut exact = w.range.clone();
        if !prefix && !direct {
            let parts = prefixes(&self.r.blocks[self.bi].ops, exact.clone());
            // Each child returns any cross-window SSA values through the
            // same scratch buffer. If the caller has no outputs of its own,
            // make the buffer local to this helper.
            if w.outputs.is_empty()
                && let Some(n) = parts.iter().map(|p| p.outputs.len()).max()
                && n != 0
            {
                let _ = writeln!(self.body, "  %x87out = alloca [{n} x i32], align 4");
            }
            for part in parts {
                self.ops(exact.start..part.range.start, None);
                exact.start = part.range.end;
                self.window(part, true);
            }
        }
        let mut inline = prefix;
        if let Some(tail) = w.directed_suffix(&self.r.blocks[self.bi].ops) {
            // A guest may keep directed rounding active for a whole loop.
            // Include short dot products and transforms so LLVM can forward
            // TOP and stack slots across the guard. Bound the entire retry,
            // including any arithmetic before the last guest store.
            const INLINE_ARITH: usize = 16;
            inline |= self.r.blocks[self.bi].ops[exact.clone()]
                .iter()
                .filter(|op| matches!(op, Op::X87(X87::Arith(..))))
                .take(INLINE_ARITH + 1)
                .count()
                <= INLINE_ARITH;
            self.ops(exact.start..tail.range.start, None);
            self.directed_window(&tail, &w.outputs);
            exact.start = tail.range.start;
        } else if exact.start == w.range.start && self.conversion_window(&w) {
            inline = true;
        }
        self.ops(exact, None);
        self.vmask = saved;
        self.outlined = outer;
        let attr = if inline {
            "alwaysinline"
        } else {
            "noinline cold"
        };
        let _ = writeln!(
            self.slow,
            "define internal void @{name}({args}) {attr} {{\nentry:\n{}",
            self.body
        );
        self.body = body;
        self.cur = from;
        self.addresses = addresses;
        for (i, &v) in w.outputs.iter().enumerate() {
            let val = self.val(v);
            let _ = writeln!(
                self.slow,
                "  %out{i} = getelementptr i32, ptr %x87out, i64 {i}\n  store i32 {val}, ptr %out{i}, align 4"
            );
        }
        self.slow.push_str("  ret void\n}\n\n");

        if prefix {
            let _ = writeln!(self.body, "  call void @{name}({args})");
            for (i, &v) in w.outputs.iter().enumerate() {
                let val = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  %{id}p{i} = getelementptr i32, ptr %x87out, i64 {i}\n  {val} = load i32, ptr %{id}p{i}, align 4"
                );
            }
            return;
        }

        let top = self.window_guard(&w, &id, None, &[]);
        if direct {
            vec_copy(&mut self.body, xmm, false, &format!("{id}xo"));
        }
        let _ = writeln!(self.body, "  call void @{name}({args})");
        if direct {
            vec_copy(&mut self.body, xmm, true, &format!("{id}xi"));
        }
        for i in 0..w.outputs.len() {
            let _ = writeln!(
                self.body,
                "  %{id}p{i} = getelementptr i32, ptr %x87out, i64 {i}\n  %{id}out{i} = load i32, ptr %{id}p{i}, align 4"
            );
        }
        let _ = writeln!(self.body, "  br label %{id}end");
        let mut stack = self.window_stack(&id, &top);
        let mut ordered = None;
        if let Some(plan) = reuse::Plan::analyze(self, &w, &id) {
            plan.guard(self, &id);
            // Alias, wrap, or concurrent writers: retain every original
            // access and the same fast arithmetic under the TOP/FCW guard.
            self.label(format!("{id}ordered"));
            let mut original = Stack {
                base: stack.base.clone(),
                ..Stack::default()
            };
            self.fast = w.range.clone();
            self.fast_suffix = Some("ordered");
            self.preserve_accesses = true;
            self.ops(w.range.clone(), Some(&mut original));
            self.preserve_accesses = false;
            self.fast_suffix = None;
            self.fast = 0..0;
            original.flush(self, Some(&top), 0);
            ordered = Some(self.cur.clone());
            let _ = writeln!(self.body, "  br label %{id}end");
            self.label(format!("{id}cached"));
            stack.inputs = Some(plan);
        }
        self.fast = w.range.clone();
        self.ops(w.range, Some(&mut stack));
        self.fast = 0..0;
        stack.flush(self, Some(&top), 0);
        let fast = self.cur.clone();
        let _ = writeln!(self.body, "  br label %{id}end");
        self.label(format!("{id}end"));
        for (i, v) in w.outputs.into_iter().enumerate() {
            let val = self.val(v);
            let third = ordered
                .as_ref()
                .map_or_else(String::new, |label| format!(", [ {val}ordered, %{label} ]"));
            let _ = writeln!(
                self.body,
                "  {val} = phi i32 [ {val}fast, %{fast} ], [ %{id}out{i}, %{id}slow ]{third}"
            );
        }
    }

    fn fast_src(&mut self, st: &mut Stack, src: FSrc, me: &str, i: usize) -> String {
        match src {
            FSrc::St(k) => return st.get(self, k),
            FSrc::Mem64(a) => {
                if self.linear_bases & (1 << 6) != 0
                    && let Some(&(_, lo, hi)) =
                        self.paired_words.iter().find(|&&(op, _, _)| op == i)
                {
                    let (lo, hi) = (self.val(lo), self.val(hi));
                    let _ = writeln!(
                        self.body,
                        "  {me}lo = zext i32 {lo} to i64
  {me}hi = zext i32 {hi} to i64
  {me}upper = shl i64 {me}hi, 32
  {me}bits = or i64 {me}lo, {me}upper
  {me}src = bitcast i64 {me}bits to double"
                    );
                    return format!("{me}src");
                }
                if let Some(value) = self.forwarded_load(i) {
                    return value;
                }
                let p = if let Some(plan) = &mut st.inputs {
                    if let Some(saved) = plan.previous(a, me) {
                        return saved;
                    }
                    plan.pointer(self, a, me)
                } else {
                    self.guest_ptr(a, me, true)
                };
                let vol = self.guest_volatile();
                let alias = self.stack_alias(a, 8);
                let _ = writeln!(
                    self.body,
                    "  {me}src = load {vol}double, ptr {p}, align 1, !tbaa !4{alias}"
                );
            }
            FSrc::I32(v) => {
                let v = self.val(v);
                if st.directed == Some(Precision::Single) {
                    // FILD preserves the full integer regardless of PC.
                    // The 48-bit product bound needs a 24-bit input.
                    let narrow = self.fresh("narrow");
                    let _ = writeln!(
                        self.body,
                        "  {me}biased = add i32 {v}, 16777216\n  {me}fits = icmp ule i32 {me}biased, 33554432\n  br i1 {me}fits, label %{narrow}, label %general, !prof !5"
                    );
                    self.label(narrow);
                }
                let _ = writeln!(self.body, "  {me}src = sitofp i32 {v} to double");
            }
            FSrc::F32(v) => {
                let v = self.val(v);
                let _ = writeln!(
                    self.body,
                    "  {me}f = bitcast i32 {v} to float\n  {me}src = fpext float {me}f to double"
                );
            }
            FSrc::F64(..) => {
                self.x87_src(src, me);
                let _ = writeln!(self.body, "  {me}src = bitcast i64 {me}y to double");
            }
        }
        format!("{me}src")
    }

    /// FLD and FST m64 quiet a signaling NaN even when no arithmetic touches
    /// it. Keep the raw load separate: arithmetic can use the same memory
    /// operand directly and needs the original bits.
    fn quiet64(&mut self, me: &str, value: &str) -> String {
        self.declare("declare double @llvm.canonicalize.f64(double)".into());
        let _ = writeln!(
            self.body,
            "  {me}quiet = call double @llvm.canonicalize.f64(double {value})"
        );
        format!("{me}quiet")
    }

    // The same addend can come back with its sign flipped by FCHS.
    // When it is a NaN, resolve ties with the x87 rule. Test the
    // addend alone so the branch is independent of the carried sum.
    fn absolute_add(&mut self, me: &str, sum: &str, term: &str) {
        let from = self.cur.clone();
        let nan = self.fresh("addnan");
        let end = self.fresh("addend");
        let _ = writeln!(
            self.body,
            r#"  {me}add = call double asm "addsd $2, $0", "=x,0,x"(double {sum}, double {term}) willreturn memory(none)
  {me}ord = fcmp ord double {term}, {term}
  br i1 {me}ord, label %{end}, label %{nan}, !prof !5"#
        );
        self.label(nan.clone());
        // FLD quieted the memory operand before comparing payloads.
        let q = self.quiet64(me, sum);
        let _ = writeln!(
            self.body,
            "  {me}sa = bitcast double {q} to i64\n  {me}sb = bitcast double {term} to i64\n  {me}fix = call i64 @tcir_x87_nan(i64 {me}sa, i64 {me}sb)\n  {me}fixed = bitcast i64 {me}fix to double\n  br label %{end}"
        );
        self.label(end);
        let _ = writeln!(
            self.body,
            "  {me}r = phi double [ {me}add, %{from} ], [ {me}fixed, %{nan} ]"
        );
    }

    /// FCOM m64 followed by a conditional FSTP ST(0), FLD m64 often
    /// implements a min/max reduction. This is only a cost hint. Keep
    /// both loads and let LLVM prove whether it can reuse the value.
    fn compare_reload(&self, addr: V) -> bool {
        let ops = &self.r.blocks[self.bi].ops;
        let [
            ..,
            Op::BrIf(_, Target::Block(yes)),
            Op::Br(Target::Block(no)),
        ] = &ops[..]
        else {
            return false;
        };
        let Some(base) = ranges::displacement(ops, addr) else {
            return false;
        };
        [yes, no].iter().any(|edge| {
            let next = &self.r.blocks[edge.to as usize].ops;
            let mut seq = next.iter().filter(|op| {
                !matches!(op, Op::Param(_) | Op::Const(_) | Op::Bin(..))
            });
            matches!(seq.next(), Some(Op::X87(X87::SetSt(0))))
                && matches!(seq.next(), Some(Op::X87(X87::Pop)))
                && matches!(seq.next(), Some(Op::X87(X87::LoadF64(a))) if ranges::displacement(next, *a) == Some(base))
        })
    }

    /// Three-way comparisons often test a < b, then b < a. The second
    /// comparison typically overwrites the status on fall-through. Use
    /// matching displacements only to choose the select order. Keep all
    /// memory operations and produce the full status on both paths.
    fn reverse_comparison(&self, i: usize, rhs: V) -> bool {
        let ops = &self.r.blocks[self.bi].ops;
        let [.., Op::BrIf(..), Op::Br(Target::Block(no))] = ops.as_slice() else {
            return false;
        };
        let prev = ops[..i].iter().rev().find(|op| matches!(op, Op::X87(_)));
        let Some(Op::X87(X87::LoadF64(lhs))) = prev else {
            return false;
        };
        let (Some(a), Some(b)) = (
            ranges::displacement(ops, *lhs),
            ranges::displacement(ops, rhs),
        ) else {
            return false;
        };
        let next = &self.r.blocks[no.to as usize].ops;
        let mut x87 = next.iter().filter(|op| matches!(op, Op::X87(_)));
        matches!(x87.next(), Some(Op::X87(X87::LoadF64(x))) if ranges::displacement(next, *x) == Some(b))
            && matches!(x87.next(), Some(Op::X87(X87::Com(FSrc::Mem64(y)))) if ranges::displacement(next, *y) == Some(a))
    }

    /// FSCALE multiplies ST(0) by 2^trunc(ST(1)). For a normal
    /// factor its bits are exactly the biased exponent. Keep both
    /// NaN inputs and exceptional factors in the shared runtime helper.
    fn fast_scale(&mut self, me: &str, x: &str, y: &str) {
        let [normal, slow, done] = ["normal", "scale", "scaled"].map(|s| self.fresh(s));
        let _ = writeln!(
            self.body,
            "  {me}lo = fcmp ogt double {y}, -1023.0
  {me}hi = fcmp olt double {y}, 1024.0
  {me}range = and i1 {me}lo, {me}hi
  {me}ordered = fcmp ord double {x}, {x}
  {me}ok = and i1 {me}range, {me}ordered
  br i1 {me}ok, label %{normal}, label %{slow}, !prof !5
{normal}:
  {me}exp = fptosi double {y} to i64
  {me}biased = add i64 {me}exp, 1023
  {me}bits = shl i64 {me}biased, 52
  {me}scale = bitcast i64 {me}bits to double
  {me}product = fmul double {x}, {me}scale
  br label %{done}
{slow}:
  {me}helper = call double @tcir_fscale(double {x}, double {y})
  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me}r = phi double [ {me}product, %{normal} ], [ {me}helper, %{slow} ]"
        );
    }

    // Each lane follows the original FMUL then FADD. ADDPD quiets the
    // stored result. Restore the stale physical slot from the final lane.
    fn axpy(&mut self, st: &mut Stack, me: &str, plan: ranges::Axpy) {
        let bi = self.bi;
        let scale = st.get(self, plan.scale);
        let _ = writeln!(
            self.body,
            "  {me}one = insertelement <2 x double> poison, double {scale}, i32 0
  {me}two = shufflevector <2 x double> {me}one, <2 x double> poison, <2 x i32> zeroinitializer"
        );
        for i in (0..plan.bytes).step_by(16) {
            let _ = writeln!(
                self.body,
                r#"  {me}x{i} = getelementptr i8, ptr %b{bi}_base{}, i64 {i}
  {me}y{i} = getelementptr i8, ptr %b{bi}_base{}, i64 {i}
  {me}a{i} = load <2 x double>, ptr {me}x{i}, align 1, !tbaa !4
  {me}p{i} = fmul <2 x double> {me}two, {me}a{i}
  {me}b{i} = load <2 x double>, ptr {me}y{i}, align 1, !tbaa !4
  {me}r{i} = call <2 x double> asm "addpd $2, $0", "=x,0,x"(<2 x double> {me}p{i}, <2 x double> {me}b{i}) willreturn memory(none)
  store <2 x double> {me}r{i}, ptr {me}y{i}, align 1, !tbaa !4"#,
                plan.src, plan.dst
            );
        }
        let _ = writeln!(
            self.body,
            "  {me}last = extractelement <2 x double> {me}r{}, i32 1",
            plan.bytes - 16
        );
        st.slots
            .insert(st.delta - 1, (format!("{me}last"), Slot::Quiet));
    }

    pub(super) fn fast_x87(&mut self, st: &mut Stack, x: X87, me: &str, i: usize) {
        if let Some(plan) = self.packed_axpy() {
            debug_assert!(st.directed.is_none() && !st.guard_nan && st.inputs.is_none());
            if i == plan.first {
                self.axpy(st, me, plan);
            }
            return;
        }
        if self.chop.is_some() && matches!(x, X87::Arith(..)) {
            self.chop_arithmetic(st, x, me, i);
            return;
        }
        let conversion = if self.fraction || self.chop.is_some() {
            Some(Precision::DoubleChop)
        } else {
            st.directed
        };
        match x {
            X87::LoadF64(a) => {
                let v = self.fast_src(st, FSrc::Mem64(a), me, i);
                st.push(v, Slot::QuietOnRead);
            }
            X87::PushF32(a) | X87::PushI32(a) | X87::PushF64(a, _) | X87::PushSt(a) => {
                let src = match x {
                    X87::PushF32(_) => FSrc::F32(a),
                    X87::PushI32(_) => FSrc::I32(a),
                    X87::PushF64(_, hi) => FSrc::F64(a, hi),
                    _ => FSrc::St(a),
                };
                let v = self.fast_src(st, src, me, i);
                let state = if st.directed.is_some()
                    && let Some(n) = st.single(src)
                {
                    Slot::Single(n)
                } else if self.chop.is_some() && st.integer(src) {
                    Slot::Integer
                } else if matches!(src, FSrc::I32(_)) {
                    Slot::Quiet
                } else {
                    Slot::Dirty
                };
                st.push(v, state);
            }
            X87::PushI64(lo, hi) => {
                self.x87_src(FSrc::F64(lo, hi), me);
                let _ = writeln!(self.body, "  {me}d = sitofp i64 {me}y to double");
                st.push(format!("{me}d"), Slot::Quiet);
            }
            X87::SetSt(k) => {
                let v = st.get(self, 0);
                st.slots.insert(st.delta + k as i32, (v, st.moved(0)));
            }
            X87::Xch(k) => {
                let (a, b) = (st.get(self, 0), st.get(self, k));
                let (sa, sb) = (st.moved(0), st.moved(k));
                st.slots.insert(st.delta + k as i32, (a, sa));
                st.slots.insert(st.delta, (b, sb));
            }
            X87::Pop => st.delta += 1,
            X87::StoreF64(a) => {
                let (v, state) = st.operand(self, 0);
                let v = if matches!(state, Slot::Quiet | Slot::Integer) {
                    v
                } else {
                    self.quiet64(me, &v)
                };
                if state == Slot::QuietOnRead {
                    st.set(0, v.clone());
                }
                let p = if let Some(plan) = &st.inputs {
                    plan.pointer(self, a, me)
                } else {
                    self.guest_ptr(a, me, true)
                };
                let vol = self.guest_volatile();
                let alias = self.stack_alias(a, 8);
                let _ = writeln!(
                    self.body,
                    "  store {vol}double {v}, ptr {p}, align 1, !tbaa !4{alias}"
                );
            }
            X87::St0F32 => {
                let v = st.get(self, 0);
                let _ = writeln!(self.body, "  {me}f = fptrunc double {v} to float");
                if let Some(precision) = conversion {
                    let ceil = precision.ceil();
                    // Handle overflow and the single subnormal range too.
                    // As in fpu_pc::f32_slow, correct an inexact cast by
                    // one float if it rounded in the wrong direction.
                    let _ = writeln!(
                        self.body,
                        r#"  {me}back = fpext float {me}f to double
  {me}rounded = call double @llvm.fabs.f64(double {me}back)
  {me}abs = call double @llvm.fabs.f64(double {v})
  {me}above = fcmp ogt double {me}rounded, {me}abs
  {me}below = fcmp olt double {me}rounded, {me}abs
  {me}pos = fcmp ogt double {v}, 0.0
  {me}away = and i1 {ceil}, {me}pos
  {me}down = sext i1 {me}above to i32
  {me}up = zext i1 {me}below to i32
  {me}step = select i1 {me}away, i32 {me}up, i32 {me}down
  {me}bits = bitcast float {me}f to i32
  {me} = add i32 {me}bits, {me}step"#
                    );
                } else {
                    let _ = writeln!(self.body, "  {me} = bitcast float {me}f to i32");
                }
            }
            X87::St0Lo | X87::St0Hi => {
                let v = st.get(self, 0);
                let sh = if x == X87::St0Hi { 32 } else { 0 };
                let _ = writeln!(
                    self.body,
                    "  {me}w = bitcast double {v} to i64\n  {me}h = lshr i64 {me}w, {sh}\n  {me} = trunc i64 {me}h to i32"
                );
            }
            X87::St0I16 | X87::St0I32 | X87::St0I64Lo | X87::St0I64Hi => {
                let v = st.get(self, 0);
                let input = if let Some(precision) = conversion {
                    IntInput::Directed(&v, precision)
                } else {
                    IntInput::Nearest(&v)
                };
                self.x87_int(x, me, input);
            }
            X87::Arith(op, d, src) => {
                // In default f64 mode the payload of a NaN result is
                // chosen by the host. Quiet it when it becomes visible,
                // keeping the extra operation off the FLD dependency chain.
                st.before_arith(self, op, d, src);
                let (mut a, mut state) = st.operand(self, d);
                let ins = match op {
                    FOp::Add => "fadd",
                    FOp::Sub | FOp::SubR => "fsub",
                    FOp::Mul => "fmul",
                    FOp::Div | FOp::DivR => "fdiv",
                };
                let sqrt_input = (i < self.native_sqrt
                    || (self.native_branch_sqrt && self.bi == 0))
                    && state == Slot::QuietOnRead
                    && matches!(src, FSrc::Mem64(_));
                let scale = if self.native_updates && st.inputs.is_none() {
                    scaled_update(&self.r.blocks[self.bi].ops, i)
                        .filter(|src| state == Slot::QuietOnRead || matches!(src, FSrc::Mem64(_)))
                } else {
                    None
                };
                // A range check may change the address calculation while
                // leaving the actual reads in place. Keep the same guest
                // pointer and alignment, including for wrapped indices.
                let paired = self.native_pairs
                    && op == FOp::Add
                    && matches!(src, FSrc::Mem64(_))
                    && st.inputs.is_none()
                    && self
                        .loops
                        .get(self.bi)
                        .and_then(Option::as_ref)
                        .is_none_or(ranges::Loop::plain_reads)
                    && self.paired_words.is_empty()
                    && self.guest_volatile().is_empty()
                    && matches!(
                        following(&self.r.blocks[self.bi].ops, i).next(),
                        Some(Op::X87(X87::StoreF64(_)))
                    );
                if (sqrt_input || scale.is_some() || paired)
                    && st.directed.is_none()
                    && !st.guard_nan
                    && d == 0
                    && !matches!(op, FOp::SubR | FOp::DivR)
                    && let FSrc::Mem64(addr) = src
                    && (paired || self.fold_x87_read(i, addr, scale))
                {
                    // A register-only asm operand forces a separate load.
                    // Let the SSE2 instruction read the unaligned double.
                    let p = self.guest_ptr(addr, me, true);
                    let op = &ins[1..];
                    let _ = writeln!(
                        self.body,
                        r#"  {me}r = call double asm "{op}sd $2, $0", "=x,0,*m"(double {a}, ptr elementtype(double) align 1 {p}) memory(argmem: read)"#
                    );
                    st.slots.insert(st.delta, (format!("{me}r"), Slot::Quiet));
                    return;
                }
                if self.native_stores
                    && st.directed.is_none()
                    && !st.guard_nan
                    && let FSrc::St(k) = src
                    && absolute_sum(&self.r.blocks[self.bi].ops, i).is_some()
                {
                    let term = st.get(self, k);
                    self.absolute_add(me, &a, &term);
                    st.slots.insert(st.delta, (format!("{me}r"), Slot::Quiet));
                    return;
                }
                let mut b = match src {
                    FSrc::St(k) if k == d => a.clone(),
                    // The destination already requires quieting before
                    // observation. A second FLD need not be quieted just
                    // to feed it. Its own slot still carries that check.
                    FSrc::St(k) if state == Slot::QuietOnRead => st.operand(self, k).0,
                    // FADDP can carry an FLD's deferred quieting into an
                    // accumulator. Keep the original obligation on ST(0)
                    // too, since the popped slot can be observed on exit.
                    FSrc::St(0)
                        if d != 0
                            && op == FOp::Add
                            && st.directed.is_none()
                            && !st.guard_nan
                            // In a one-term dot loop the flush would put
                            // canonicalize on the carried sum every trip.
                            // Quiet the independent product instead.
                            && (self.fixed_tops.is_empty()
                                || !reduce::x87_dot(&self.r.blocks[self.bi].ops, self.bi as B))
                            && matches!(
                                following(&self.r.blocks[self.bi].ops, i).next(),
                                Some(Op::X87(X87::Pop))
                            ) =>
                    {
                        let (term, pending) = st.operand(self, 0);
                        if pending == Slot::QuietOnRead {
                            state = pending;
                        }
                        term
                    }
                    _ => self.fast_src(st, src, me, i),
                };
                if matches!(op, FOp::SubR | FOp::DivR) {
                    std::mem::swap(&mut a, &mut b);
                }
                // Chained updates already have a native lowering that keeps
                // intermediate results available to their following uses.
                let sums = self.native_sums && !self.native_stores;
                let sum = sums && sum_field(&self.r.blocks[self.bi].ops, i).is_some();
                let difference = sums
                    && op == FOp::Sub
                    && matches!(src, FSrc::St(_))
                    && state == Slot::QuietOnRead;
                // After the intermediate stores have been removed, the
                // final FSTP feeds the next trip. Let ADDSD quiet its own
                // result instead of adding a multiply to that dependency.
                let reduction = self.native_sse
                    && state == Slot::QuietOnRead
                    && op == FOp::Add
                    && matches!(src, FSrc::St(1))
                    && self.reducing_f64(i);
                // FLD ST(0) reads the pending sum just like a store.
                // Quiet it in the add so both consumers can use it.
                let duplicate = self.native_stores
                    && state == Slot::QuietOnRead
                    && op == FOp::Add
                    && matches!(
                        following(&self.r.blocks[self.bi].ops, i).next(),
                        Some(Op::X87(X87::PushSt(0)))
                    );
                // A square-root loop can end in a series of memory updates
                // dependent on the root. Quiet each final sum or difference
                // in the arithmetic itself, off the path to the next load.
                let sqrt_update = self.native_sqrt != 0
                    && i > self.native_sqrt
                    && matches!(op, FOp::Add | FOp::Sub | FOp::SubR)
                    && matches!(src, FSrc::Mem64(_));
                let stored =
                    if self.native_branch_sqrt && d == 1 && op == FOp::Add && src == FSrc::St(0) {
                        // FADDP followed by FST writes the result from ST(1).
                        let mut uses = following(&self.r.blocks[self.bi].ops, i);
                        matches!(uses.next(), Some(Op::X87(X87::Pop)))
                            && matches!(uses.next(), Some(Op::X87(X87::StoreF64(_))))
                    } else {
                        d == 0
                            && (self.native_branch_sqrt
                                || sqrt_update
                                || self.native_stores
                                || self.native_pairs
                                || reduction)
                            && matches!(
                                following(&self.r.blocks[self.bi].ops, i).next(),
                                Some(Op::X87(X87::StoreF64(_)))
                            )
                    };
                // Keep quieting off the carried sum of an unrolled
                // dot product. The popped product remains live in
                // its own slot, with its original quieting obligation.
                let dot = self.native_dot == Some(i);
                if st.directed.is_none()
                    && !st.guard_nan
                    && ((d == 0 && (sqrt_input || duplicate || sum || difference)) || stored || dot)
                {
                    if sum {
                        // Commute this addition so the accumulated value stays
                        // in its register on the loop backedge. In default
                        // f64 mode either NaN may supply the quiet result's
                        // payload and sign when both operands are NaNs
                        // (see runtime/src/sse.rs).
                        std::mem::swap(&mut a, &mut b);
                    }
                    // Plain fmul may return an unquieted SNaN for x * 1.
                    // SSE2 always quiets it, so the following store and
                    // arithmetic need no separate canonicalize operation.
                    // These single register operations always return and
                    // cannot observe guest memory. LLVM can then promote
                    // accumulators across them, even in large loop bodies.
                    let op = &ins[1..];
                    let _ = writeln!(
                        self.body,
                        r#"  {me}r = call double asm "{op}sd $2, $0", "=x,0,x"(double {a}, double {b}) willreturn memory(none)"#
                    );
                    st.slots
                        .insert(st.delta + d as i32, (format!("{me}r"), Slot::Quiet));
                    return;
                }
                let _ = writeln!(self.body, "  {me}r = {ins} double {a}, {b}");
                let result = if let Some(precision) = st.directed {
                    let bounds = st.single_result(op, d, src);
                    let raw_f32 = (st.single(FSrc::St(d)) == Some(0), st.single(src) == Some(0));
                    if let Some(sums) = &mut st.sums {
                        sums.push(sums::Sum {
                            raw_f32,
                            me: me.to_owned(),
                            a,
                            b,
                            op,
                            bounds,
                        });
                        st.slots.insert(
                            st.delta + d as i32,
                            (
                                format!("{me}r"),
                                bounds.map_or(Slot::Dirty, |(n, _)| Slot::Single(n)),
                            ),
                        );
                        return;
                    }
                    let value = self.directed_result(me, op, &a, &b, bounds, precision, raw_f32);
                    if let Some((n, _)) = bounds {
                        st.slots
                            .insert(st.delta + d as i32, (value, Slot::Single(n)));
                        return;
                    }
                    value
                } else {
                    // A larger f64 block can change LLVM's choice of NaN
                    // payload. Retry in the original windows in that case.
                    if st.guard_nan {
                        let ok = self.fresh("ordered");
                        let _ = writeln!(
                            self.body,
                            "  {me}ordered = fcmp ord double {me}r, {me}r\n  br i1 {me}ordered, label %{ok}, label %other, !prof !5"
                        );
                        self.label(ok);
                    }
                    format!("{me}r")
                };
                if state == Slot::QuietOnRead {
                    st.slots.insert(st.delta + d as i32, (result, state));
                } else {
                    st.set(d, result);
                }
            }
            X87::Un(op) => {
                let a = st.get(self, 0);
                let ins = match op {
                    FUn::Abs => format!("call double @llvm.fabs.f64(double {a})"),
                    FUn::Chs => format!("fneg double {a}"),
                    FUn::Sqrt => format!("call double @llvm.sqrt.f64(double {a})"),
                    FUn::Round => {
                        let _ = writeln!(self.body, "  {me}x = bitcast double {a} to i64");
                        self.x87_round(me);
                        let _ = writeln!(self.body, "  {me}round = bitcast i64 {me}r to double");
                        st.set(0, format!("{me}round"));
                        return;
                    }
                    FUn::Sin | FUn::Cos | FUn::Tan => {
                        format!("call double @{}(double {a})", trig_function(op))
                    }
                };
                let _ = writeln!(self.body, "  {me}r = {ins}");
                st.set(0, format!("{me}r"));
            }
            X87::Cmov(c, k) => {
                let (a, b, c) = (st.get(self, 0), st.get(self, k), self.val(c));
                let _ = writeln!(
                    self.body,
                    "  {me}c = icmp ne i32 {c}, 0\n  {me}r = select i1 {me}c, double {b}, double {a}"
                );
                st.set(0, format!("{me}r"));
            }
            X87::Com(_) | X87::Comi(_) => {
                let (src, lt, eq, un) = match x {
                    X87::Com(src) => (src, 0x100, 0x4000, 0x4500),
                    X87::Comi(k) => (FSrc::St(k), 1, 64, 69),
                    _ => unreachable!(),
                };
                let reverse = matches!(src, FSrc::Mem64(addr)
                    if !self.fixed_tops.is_empty() && self.reverse_comparison(i, addr));
                let raw = if reverse
                    && self.extremum.is_none()
                    && let Some((value, Slot::QuietOnRead)) = st.slots.get(&st.delta)
                {
                    Some(value.clone())
                } else {
                    None
                };
                let a = st.get(self, 0);
                let b = self.fast_src(st, src, me, i);
                let a = if let Some(step) = self.extremum
                    && let Some(merged) = step.fold(&mut self.body, &a, &b)
                {
                    st.set(0, merged.clone());
                    merged
                } else {
                    a
                };
                // Quieting cannot change a comparison outcome, including
                // unordered. Match the FLD value so the ordered comparison
                // and select can become a single MAXSD or MINSD.
                let b = if let FSrc::Mem64(addr) = src
                    && !self.fixed_tops.is_empty()
                    && self.compare_reload(addr)
                {
                    self.quiet64(me, &b)
                } else {
                    b
                };
                let quiet = a;
                let a = raw.as_ref().unwrap_or(&quiet);
                // Keep lt/eq ordered for predicate and flag_update. The
                // unordered result overrides the hardware zero test.
                let _ = writeln!(
                    self.body,
                    "  {me}lt = fcmp olt double {a}, {b}\n  {me}eq = fcmp oeq double {a}, {b}\n  {me}ult = fcmp ult double {a}, {b}\n  {me}ueq = fcmp ueq double {a}, {b}\n  {me}un = fcmp uno double {a}, {b}\n  {me}c0 = select i1 {me}ueq, i32 {eq}, i32 0"
                );
                if raw.is_some() {
                    // Ordered less-than excludes NaNs. The loaded bits
                    // already match FLD on this edge, even in a stale slot
                    // after FCOMP. Keep the quieted value on all other paths.
                    let _ = writeln!(
                        self.body,
                        "  {me}saved = select i1 {me}lt, double {a}, double {quiet}"
                    );
                    st.set(0, format!("{me}saved"));
                }
                // Match a register FCOM's final select to the predicate
                // used by TEST AH. This lets LLVM sink the remaining
                // status bits past the branch, including on fallthrough.
                let less = if !self.fixed_tops.is_empty() && matches!(x, X87::Com(FSrc::St(_))) {
                    predicate::less_branch(&self.r.blocks[self.bi].ops, i)
                } else {
                    None
                };
                if less == Some(true) {
                    // ULT contains both less and unordered. The other
                    // edge can only be equal or greater.
                    let _ = writeln!(
                        self.body,
                        "  {me}c1 = select i1 {me}un, i32 {un}, i32 {lt}\n  {me} = select i1 {me}ult, i32 {me}c1, i32 {me}c0"
                    );
                    return;
                }
                let (inner, first, outer, last) = if reverse || less == Some(false) {
                    // Match the ordered branch so LLVM folds the taken
                    // edge to C0 without rebuilding the packed status.
                    ("un", un, "lt", lt)
                } else {
                    ("ult", lt, "un", un)
                };
                let _ = writeln!(
                    self.body,
                    "  {me}c1 = select i1 {me}{inner}, i32 {first}, i32 {me}c0\n  {me} = select i1 {me}{outer}, i32 {last}, i32 {me}c1"
                );
            }
            X87::Rt(X87Rt::Scale) => {
                let x = st.get(self, 0);
                let y = st.get(self, 1);
                self.fast_scale(me, &x, &y);
                st.set(0, format!("{me}r"));
            }
            X87::Rt(f) => {
                let (name, dst) = numeric_helper(f);
                let x = st.get(self, 0);
                let y = if f == X87Rt::F2xm1 {
                    String::new()
                } else {
                    format!(", double {}", st.get(self, 1))
                };
                let _ = writeln!(self.body, "  {me}r = call double @{name}(double {x}{y})");
                st.set(dst, format!("{me}r"));
            }
            X87::Patan => {
                // FPATAN writes ST(1) and the following Pop advances TOP.
                let x = st.get(self, 0);
                let y = st.get(self, 1);
                let _ = writeln!(
                    self.body,
                    "  {me}r = call double @atan2(double {y}, double {x})"
                );
                st.set(1, format!("{me}r"));
            }
            X87::Xam | X87::PushF80(..) | X87::Prem(_) => {
                unreachable!("barrier inside x87 window")
            }
        }
    }
}
