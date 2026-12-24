//! Make a small, often-called leaf visible in its caller's LLVM module.
//! Keep the public entry in the leaf's own module for dispatch and other callers.

use super::*;

fn integer_op(op: &Op) -> bool {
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
    )
}

/// An integer epilogue can return any x87 state left by a callee.
/// Exclude faults that can resume in guest code, calls and side exits.
pub(super) fn integer_epilogue(r: &Region, index: usize) -> bool {
    matches!(r.blocks[index].ops.as_slice(), [body @ .., Op::Br(Target::Out(x))]
        if x.kind == EXIT_RET && body.iter().all(integer_op))
        && r.blocks
            .iter()
            .any(|b| matches!(b.ops.last(), Some(Op::Call(c)) if c.cont == Some(index as B)))
}

/// Scalar operations with no side exits or Context observers.
fn scalar(op: &Op) -> bool {
    match op {
        Op::LoadState(S_FTOP | S_FCC | S_FCW) | Op::StoreState(S_FCC, _) => true,
        // X87::Rt calls only x87_fns with numeric operands. None
        // inspects the Context, invokes guest code, or changes depth.
        Op::X87(X87::Rt(_)) => true,
        Op::X87(_) if !op.is_helper() => true,
        _ => integer_op(op),
    }
}

// Repeated single-precision accumulator spills can also be reduced
// to the last store in a checked copy of a loop.
fn float_sum(ops: &[Op], bi: usize) -> bool {
    let mut spills = ops.iter().filter(|op| {
        matches!(op, Op::Store { size: 4, val, .. }
            if matches!(ops[*val as usize], Op::X87(X87::St0F32)))
    });
    spills.nth(2).is_some()
        && ops
            .iter()
            .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi))
        && ops
            .iter()
            .any(|op| matches!(op, Op::X87(X87::Arith(FOp::Add, 0, _))))
}

/// A short loop that repeatedly spills its x87 accumulator. All exits
/// are returns and neither a call nor a helper can observe the frame.
pub(super) fn accumulator(r: &Region) -> bool {
    vec_mask(r) == TC_X87
        && r.blocks.len() <= 4
        && r.blocks
            .iter()
            .enumerate()
            .any(|(i, b)| x87win::sum_loop(&b.ops, i) || float_sum(&b.ops, i))
        && eligible(r)
}

// TOP uses a target-sized slot. Leave room for a 64-bit pointer even
// when emitting the same module for a 32-bit target.
pub(super) const FRAME_SIZE: u32 = TC_FPU_TOP + 8 + 4;

/// Passing the hot alloca to a cold noinline body prevents SROA from
/// promoting even the slots used only on the hot edge. Materialize a
/// separate frame on guard misses. Copy just the fields visible to the
/// leaf, including all eight physical FP values on a mid-loop resume.
pub(super) fn isolated_windows(pc: u32) -> String {
    let mut out = format!(
        "define internal i64 @t_{pc:x}_windows(ptr %st, ptr %mem, i32 %pc) alwaysinline {{
entry:
  %shadow = alloca [{FRAME_SIZE} x i8], align 8\n"
    );
    // Flags, ST and the low word of TOP are contiguous. FCC follows the
    // *pointer-sized* TOP slot, so handle FCC/FCW as a distinct pair.
    const _: () = assert!(S_FLAGS + 4 == TC_FPU_ST && TC_FPU_ST + 64 == TC_FPU_TOP);
    for base in ["st", "shadow"] {
        let _ = writeln!(
            out,
            "  %{base}_flags = getelementptr i8, ptr %{base}, i64 {S_FLAGS}
  %{base}_top = getelementptr i8, ptr %{base}, i64 {TC_FPU_TOP}
  %{base}_fcc = getelementptr ptr, ptr %{base}_top, i32 1"
        );
    }
    for (src, dst) in [("st", "shadow"), ("shadow", "st")] {
        if src == "shadow" {
            let _ = writeln!(
                out,
                "  %r = call i64 @t_{pc:x}_resume(ptr %shadow, ptr %mem, i32 %pc)"
            );
        }
        for (field, ty) in [
            ("", "[8 x i32]"),
            ("_flags", "<{ i32, [8 x double], i32 }>"),
            ("_fcc", "i32"),
        ] {
            let _ = writeln!(
                out,
                "  %{src}{field}_v = load {ty}, ptr %{src}{field}, align 4, !tbaa !2
  store {ty} %{src}{field}_v, ptr %{dst}{field}, align 4, !tbaa !2"
            );
        }
    }
    let _ = write!(
        out,
        "  ret i64 %r\n}}\ndefine internal i64 @t_{pc:x}_resume(ptr %st, ptr %mem, i32 %pc_in) noinline cold {{"
    );
    out
}

/// A normal entry to this function has no possible result except EXIT_RET.
/// In particular, reject guard exits, polls, traps, nested calls, counting
/// and helpers that could observe the Context. The scalar x87 rounding
/// helper takes only numeric operands and cannot inspect the call stack.
pub(super) fn eligible(r: &Region) -> bool {
    // Allow a few more scalar branches within the same budget as a
    // small loop helper. Keep x87 and vector expansion bounded as before.
    if r.split
        || r.blocks.len() > GUARDED_BLOCKS
        || (r.blocks.len() > 8
            && (vec_mask(r) != 0 || r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() > 384))
        || !r.entries.iter().any(|&(pc, _)| pc == r.pc)
    {
        return false;
    }
    return_body(r, false)
}

/// Branchy integer leaves often inline to very little code once ordinary
/// entry values and the consumed return address are visible together.
/// Allow a larger private copy without widening the public entry policy.
fn integer_leaf(r: &Region) -> bool {
    !r.split
        && r.blocks.len() <= 32
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 1024
        && r.entries.iter().any(|&(pc, _)| pc == r.pc)
        && return_body(r, true)
}

pub(super) fn inline_return(r: &Region) -> bool {
    eligible(r) || integer_leaf(r)
}

/// Why no caller may inline `r`, a function without calls (`inline_return`): its first op
/// that isn't allowed, else its size. For tc's refused.tsv.
pub(super) fn refusal(r: &Region) -> Option<&'static str> {
    if inline_return(r) {
        return None;
    }
    if r.split {
        return Some("split function");
    }
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        return Some(match op {
            _ if scalar(op) => continue,
            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {
                continue;
            }
            Op::Br(Target::Block(_)) | Op::BrIf(_, Target::Block(_)) => "loop that polls",
            Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => match x.kind {
                EXIT_RET => continue,
                EXIT_JUMP | EXIT_NEXT => "jump out of the function",
                EXIT_TRAP => "trap",
                _ => "other exit",
            },
            Op::Spin(_) => "loop that may wait",
            Op::DivError { .. } | Op::Div { .. } => "division",
            Op::RepStr { .. } => "rep movs or stos",
            Op::LoadState(_) | Op::StoreState(..) => "state read or written",
            _ if op.is_helper() => "runtime helper",
            _ if super::abi::vector(op) => "vector op",
            _ => "other op",
        });
    }
    Some(if return_body(r, false) {
        "too large"
    } else {
        "no return"
    })
}

fn return_body(r: &Region, integer: bool) -> bool {
    let allowed = if integer { integer_op } else { scalar };
    let mut returns = false;
    let mut terminal_spin = false;
    for (b, op) in r
        .blocks
        .iter()
        .flat_map(|b| b.ops.iter().map(move |op| (b, op)))
    {
        match op {
            _ if allowed(op) => {}
            // A backward jump to a shared RET can insert a loop counter.
            // A single counter in a terminal block can run at most once
            // per invocation, so it cannot reach the spin helper.
            Op::Spin(false)
                if !integer
                    && !terminal_spin
                    && !b.ops.iter().any(|op| {
                        matches!(op, Op::Br(Target::Block(_)) | Op::BrIf(_, Target::Block(_)))
                    }) =>
            {
                terminal_spin = true;
            }
            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {}
            Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {
                returns = true;
            }
            _ => return false,
        }
    }
    returns
}

/// Saving two consecutive registers in reverse order on the stack often
/// makes SLP load the pair as one i64. A caller publishing each i32
/// independently then blocks store forwarding on almost every iteration.
/// This is only a profitability test. All guest reads and writes remain.
pub(super) fn saves_pair(b: &Block, nonvolatile: bool) -> bool {
    let mut first = None;
    for op in &b.ops {
        if matches!(op, Op::BrIf(..)) {
            break;
        }
        let Op::Store { size: 4, addr, val } = *op else {
            continue;
        };
        let Op::Param(reg @ 0..=5) = b.ops[val as usize] else {
            continue;
        };
        let (base, off) = ranges::base_offset(&b.ops, addr);
        // ESI and EDI are the one aligned pair of nonvolatile GPRs.
        let second = if nonvolatile { reg == 5 } else { reg % 2 != 0 };
        if second && first == Some((reg, base, off)) {
            return true;
        }
        if matches!(b.ops[base as usize], Op::Param(P_ESP))
            || matches!(b.ops[base as usize], Op::Bin(Bin::And, sp, mask)
                if matches!(ranges::displacement(&b.ops, sp), Some((P_ESP, _)))
                    && matches!(b.ops[mask as usize], Op::Const(k) if k.wrapping_neg().is_power_of_two()))
        {
            first = Some((reg + 1, base, off.wrapping_sub(4)));
        }
    }
    false
}

/// Inline just the fixed entry of a branchy x87 leaf at one primary loop
/// call. Keep the ordinary depth, interrupt and return-PC checks. Limit
/// expansion to one call site, and leave all cold bodies out of line.
pub(super) fn loop_primary<'a>(
    links: Links<'a>,
    leaves: &[&Region],
    resolve: &dyn Fn(u32) -> Option<String>,
) -> Option<(&'a Region, x87win::Fixed)> {
    let caller = links.caller?;
    if caller.split || links.sites.is_some() || caller.blocks.len() > 24 || vec_mask(caller) != 0 {
        return None;
    }
    for (i, b) in caller.blocks.iter().enumerate() {
        let Some(Op::Call(c)) = b.ops.last() else {
            continue;
        };
        let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
            continue;
        };
        if !c.flags_dead || c.cont.is_none() || caller.pc == pc
            || !links.dead_returns?.contains(&pc)
            || links.signatures?.contains_key(&pc) || links.summaries?.contains_key(&pc)
            || leaves.iter().any(|l| l.pc == pc)
            || resolve(pc) != Some(format!("tcc_{pc:x}"))
            || caller.blocks.iter().enumerate().any(|(j, o)| j != i
                && matches!(o.ops.last(), Some(Op::Call(d)) if matches!(o.ops[d.exit.pc as usize], Op::Const(t) if t == pc)))
            || !caller.blocks[i..].iter().flat_map(|b| &b.ops).any(|op|
                matches!(op, Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                    if e.to as usize <= i && e.poll.is_none()))
        {
            continue;
        }
        let Some(&r) = links.by_pc?.get(&pc) else {
            continue;
        };
        if r.split
            || r.pc != pc
            || !(9..=32).contains(&r.blocks.len())
            || !r.entries.iter().any(|&(p, _)| p == pc)
            || r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() > 1536
            || vec_mask(r) != TC_X87
            || !return_body(r, false)
        {
            continue;
        }
        if let Some(plan) = x87win::fixed_stack(r, &[])
            && !plan.relative()
            && !plan.directed
            && !plan.transfer_call
            && !plan.serial_only()
            && saves_pair(&r.blocks[plan.entry], false)
        {
            return Some((r, plan));
        }
    }
    None
}

/// A fixed x87 entry keeps the actual FPU and depth on the Context.
/// A guard miss must materialize the incoming GPRs for the ordinary
/// public entry, then return its live registers even on redirection.
pub(super) fn loop_fallback(pc: u32) -> String {
    let mut out = String::new();
    for k in 0..NP as u32 {
        let off = param_off(k);
        let _ = writeln!(
            out,
            "  %cpu{k} = getelementptr inbounds i8, ptr %st, i64 {off}\n  store i32 %e{k}, ptr %cpu{k}, align 4, !tbaa !2"
        );
    }
    let _ = writeln!(
        out,
        "  %ret = call i64 @t_{pc:x}_ret(ptr %st, ptr %mem, i32 %pc_in, i64 %dead_return)"
    );
    for k in 0..NP {
        let _ = writeln!(
            out,
            "  %out{k} = load i32, ptr %cpu{k}, align 4, !tbaa !2\n  store i32 %out{k}, ptr %e_p{k}, align 4, !tbaa !2"
        );
    }
    out
}

const GUARDED_BLOCKS: usize = 10;

/// Some small integer helpers call out on only one path, e.g. a
/// character write that flushes a buffer. Require a direct nonrecursive
/// call with a continuation, an independent RET path and forward edges.
/// Only the nested call can observe its inlined caller's depth.
pub(super) fn guarded(r: &Region) -> bool {
    guarded_body(r, false)
}

/// A direct tail jump can dispatch through the runtime. Such helpers
/// need a real depth frame and full exit handling even when inlined.
pub(super) fn guarded_body(r: &Region, allow_tail: bool) -> bool {
    if r.split || r.blocks.len() > GUARDED_BLOCKS {
        return false;
    }
    let Some(&(_, entry)) = r.entries.iter().find(|&&(pc, _)| pc == r.pc) else {
        return false;
    };
    let mut bypass = [false; GUARDED_BLOCKS];
    bypass[entry as usize] = true;
    let mut returns = false;
    let mut call = false;
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                _ if integer_op(op) => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                    if e.poll.is_none() && e.to as usize > i =>
                {
                    bypass[e.to as usize] |= bypass[i];
                }
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {
                    returns |= bypass[i];
                }
                Op::Br(Target::Out(x))
                    if allow_tail
                        && x.kind == EXIT_JUMP
                        && matches!(b.ops[x.pc as usize], Op::Const(t) if t != r.pc) => {}
                Op::Call(c)
                    if !call
                        && c.cont.is_some_and(|to| to as usize > i)
                        && matches!(b.ops[c.exit.pc as usize], Op::Const(t) if t != r.pc) =>
                {
                    call = true;
                }
                _ => return false,
            }
        }
    }
    call && returns
}

/// The entire primary entry is a jump with no guest effects. Its
/// EXIT_JUMP would make tcir_finish dispatch this address verbatim.
fn jump_stub(r: &Region) -> Option<u32> {
    let [b] = r.blocks.as_slice() else {
        return None;
    };
    let [body @ .., Op::Br(Target::Out(x))] = b.ops.as_slice() else {
        return None;
    };
    let Op::Const(pc) = b.ops[x.pc as usize] else {
        return None;
    };
    (!r.split
        && r.entries.contains(&(r.pc, 0))
        && x.kind == EXIT_JUMP
        && changed_args(b, &x.state) == 0
        && body
            .iter()
            .all(|op| matches!(op, Op::Param(_) | Op::Const(_))))
    .then_some(pc)
}

/// A straight-line wrapper has a single call and a continuation
/// ending in RET. Unlike a guarded helper this frame is always counted
/// in the Context depth when we inline it.
fn wrapper_operand(r: &Region) -> Option<&Op> {
    let [body, ret] = r.blocks.as_slice() else {
        return None;
    };
    let (Op::Call(c), prefix) = body.ops.split_last()? else {
        return None;
    };
    let (Op::Br(Target::Out(x)), suffix) = ret.ops.split_last()? else {
        return None;
    };
    (!r.split
        && r.entries.contains(&(r.pc, 0))
        && c.cont == Some(1)
        && x.kind == EXIT_RET
        && prefix.iter().chain(suffix).all(scalar))
    .then_some(&body.ops[c.exit.pc as usize])
}

fn wrapper_target(r: &Region) -> Option<u32> {
    match wrapper_operand(r)? {
        Op::Const(pc) => Some(*pc),
        _ => None,
    }
}

/// The wrapper reloads dword arguments freshly pushed by its caller,
/// then pushes them again. Inlining keeps the two address calculations
/// visible to LLVM, which can forward the actual values across the call.
/// This is a cost estimate only. Guest stores and both depth checks remain.
fn stack_arguments(r: &Region, caller: &Block, minimum: usize) -> bool {
    let ops = &caller.ops;
    let Some(Op::Call(c)) = ops.last() else {
        return false;
    };
    let Some((6, sp)) = ranges::displacement(ops, c.exit.state[6]) else {
        return false;
    };
    let pushed = ops
        .iter()
        .filter_map(|op| {
            let Op::Store { size: 4, addr, .. } = *op else {
                return None;
            };
            let (6, off) = ranges::displacement(ops, addr)? else {
                return None;
            };
            Some(off)
        })
        .collect::<std::collections::BTreeSet<_>>();
    let body = &r.blocks[0].ops;
    let mut forwarded = std::collections::BTreeSet::new();
    for op in body {
        if let Op::Store { size: 4, addr, val } = *op
            && matches!(ranges::displacement(body, addr), Some((6, ..=-4)))
            && let Op::Load { size: 4, addr, .. } = body[val as usize]
            && let Some((6, n @ 4..)) = ranges::displacement(body, addr)
            && pushed.contains(&sp.wrapping_add(n - 4))
        {
            forwarded.insert(n);
        }
    }
    forwarded.len() >= minimum
}

/// Inline short wrapper chains under a combined operation budget. A
/// hard depth limit also bounds chains made of tiny forwarding stubs.
/// Require the whole chain to resolve, excluding cycles and side entries.
fn wrappers<'a>(
    caller: &Region,
    by_pc: &HashMap<u32, &'a Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
) -> Option<Vec<&'a Region>> {
    let mut pc = wrapper_target(caller)?;
    let mut chain = Vec::new();
    let mut budget = 1024usize;
    for _ in 0..8 {
        let &r = by_pc.get(&pc)?;
        let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
        budget = budget.checked_sub(cost)?;
        if pc == caller.pc || r.pc != pc || cost > 224 || resolve(pc) != Some(format!("tcc_{pc:x}"))
        {
            return None;
        }
        chain.push(r);
        if r.blocks.len() == 1 {
            let limit = if vec_mask(r) == 0 { 192 } else { 96 };
            return (chain.len() > 1 && cost <= limit && eligible(r)).then_some(chain);
        }
        pc = wrapper_target(r)?;
    }
    None
}

/// A straight-line helper can read the thread base to link or unlink
/// an exception frame. Keep it out of the private-register classifiers:
/// they copy the GPRs and flags, but do not populate S_FS.
fn thread_leaf(r: &Region) -> bool {
    let [block] = r.blocks.as_slice() else {
        return false;
    };
    let [body @ .., Op::Br(Target::Out(x))] = block.ops.as_slice() else {
        return false;
    };
    !r.split
        && r.entries.iter().any(|&(p, i)| p == r.pc && i == 0)
        && x.kind == EXIT_RET
        && body.iter().any(|op| matches!(op, Op::LoadState(S_FS)))
        && body
            .iter()
            .all(|op| integer_op(op) || matches!(op, Op::LoadState(S_FS)))
}

/// A retry loop can pass its argument through a wrapper to a second
/// small helper. Keep both real depth frames. All calls from the child
/// must go to other functions so the private copies cannot form a cycle.
fn retry_child(r: &Region, parent: u32, caller: u32) -> bool {
    if r.split
        || r.blocks.len() > GUARDED_BLOCKS
        || !r.entries.contains(&(r.pc, 0))
        || r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() > 384
    {
        return false;
    }
    let mut calls = 0;
    for b in &r.blocks {
        for op in &b.ops {
            match op {
                _ if integer_op(op) => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {}
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {}
                Op::Call(c) if c.cont.is_some() => {
                    let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
                        return false;
                    };
                    if [parent, caller, r.pc].contains(&pc) {
                        return false;
                    }
                    calls += 1;
                }
                _ => return false,
            }
        }
    }
    calls == 2
}

/// Exception-frame wrappers read the thread base in the prologue
/// and epilogue. A common branch bypasses all the intervening calls.
/// Keep the real CPU (including FS), depth checks and redirects.
fn thread_bypass(r: &Region) -> Option<Vec<u32>> {
    if r.split || !(4..=7).contains(&r.blocks.len()) || !r.entries.contains(&(r.pc, 0)) {
        return None;
    }
    let last = r.blocks.len() - 1;
    let fs = |b: &Block| b.ops.iter().any(|op| matches!(op, Op::LoadState(S_FS)));
    if !fs(&r.blocks[0]) || !fs(&r.blocks[last]) {
        return None;
    }
    let mut bypass = false;
    let mut children = Vec::new();
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                _ if integer_op(op) || matches!(op, Op::LoadState(S_FS)) => {}
                Op::BrIf(_, Target::Block(e))
                    if i == 0 && e.poll.is_none() && e.to as usize == last =>
                {
                    bypass = true
                }
                Op::Br(Target::Block(e)) if i == 0 && e.poll.is_none() && e.to == 1 => {}
                Op::Br(Target::Out(x)) if i == last && x.kind == EXIT_RET => {}
                Op::Call(c) if i > 0 && i < last && c.cont == Some(i as B + 1) => {
                    let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
                        return None;
                    };
                    if pc == r.pc {
                        return None;
                    }
                    children.push(pc);
                }
                _ => return None,
            }
        }
    }
    bypass.then_some(children)
}

/// A short integer helper that calls only a single direct target. Keep the
/// helper's own depth frame and redirect handling. Only its child may
/// run with a private register file. Forward edges bound the call count
/// and exclude a loop inside the loop we are specializing.
fn direct_child(r: &Region, minimum: usize) -> Option<(u32, usize)> {
    if r.split || r.blocks.len() > 16 || !r.entries.iter().any(|&(pc, _)| pc == r.pc) {
        return None;
    }
    let mut target = None;
    let mut sites = 0;
    for (i, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                _ if integer_op(op) => {}
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                    if e.poll.is_none() && e.to as usize > i => {}
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {}
                Op::Call(c) if c.cont.is_some_and(|to| to as usize > i) => {
                    let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
                        return None;
                    };
                    if pc == r.pc || target.replace(pc).is_some_and(|t| t != pc) {
                        return None;
                    }
                    sites += 1;
                }
                _ => return None,
            }
        }
    }
    (minimum..=6).contains(&sites).then_some((target?, sites))
}

/// Inline repeated direct targets and small integer leaves. Include a
/// guarded helper when a backward edge spans its call, as in a character
/// output loop. Bound the cloned IR, and break ties by guest PC
/// for stable cache keys. Single-site x87 bodies can be large after lowering.
pub(super) fn select<'a>(
    caller: &Region,
    by_pc: &HashMap<u32, &'a Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
    exact: bool,
) -> Vec<&'a Region> {
    // Large switches kept together past the ordinary split limit can
    // contain many calls to the same small integer helper. When
    // doubling the caller limit, admit only the majority target and
    // cap its total expansion at 1.5 times the ordinary ceiling.
    let majority_only = caller.blocks.len() > 384;
    let majority_limit = if majority_only { 49_152 } else { 32_768 };
    if caller.blocks.len() > 768 || (majority_only && caller.split) {
        return Vec::new();
    }
    let mut sites = std::collections::BTreeMap::new();
    let mut calls = 0;
    let mut back_edges = Vec::new();
    for (i, b) in caller.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Count(_) => return Vec::new(),
                Op::Call(c) => {
                    calls += 1;
                    if let Op::Const(pc) = b.ops[c.exit.pc as usize] {
                        sites.entry(pc).or_insert_with(Vec::new).push(i);
                    }
                }
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.to as usize <= i => {
                    back_edges.push(e.to as usize..=i);
                }
                _ => {}
            }
        }
    }
    // A short wrapper can pass arguments straight on to a leaf and
    // continue processing them after it returns. Keep the depth check,
    // but let LLVM see through the intervening CPU state transfers.
    let chain = calls == 1
        && caller.blocks.len() == 2
        && matches!(caller.blocks[0].ops.last(), Some(Op::Call(c)) if c.cont == Some(1))
        && matches!(caller.blocks[1].ops.last(), Some(Op::Br(Target::Out(x))) if x.kind == EXIT_RET);
    if chain && let Some(wrappers) = wrappers(caller, by_pc, resolve) {
        return wrappers;
    }
    let single_call = !chain && calls < 2 && back_edges.is_empty();
    let mut extra = Vec::new();
    let mut candidates = Vec::new();
    let mut forwarding = None;
    let mut result = None;
    let mut bypass = None;
    let mut budget = 3072;
    let direct_calls = sites.values().map(Vec::len).sum::<usize>();
    let recursive = !caller.split && caller.blocks.len() <= 32 && sites.contains_key(&caller.pc);
    let mut nested = None;
    if !caller.split && caller.blocks.len() <= 128 {
        for (&pc, blocks) in &sites {
            let [site] = blocks.as_slice() else { continue };
            if pc != caller.pc
                && back_edges.iter().any(|range| range.contains(site))
                && matches!(caller.blocks[*site].ops.last(), Some(Op::Call(c)) if c.cont.is_some())
                && let Some(&parent) = by_pc.get(&pc)
                && parent.pc == pc
                && let Some((to, count)) = direct_child(parent, 2)
                && to != caller.pc
                && !sites.contains_key(&to)
                && let Some(&child) = by_pc.get(&to)
                && child.pc == to
                && integer_leaf(child)
                && resolve(pc) == Some(format!("tcc_{pc:x}"))
                && resolve(to) == Some(format!("tcc_{to:x}"))
            {
                let cost = |r: &Region| r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
                let size = cost(parent) + count * cost(child);
                if size <= 1024 {
                    nested = Some((parent, child, size));
                    break;
                }
            }
        }
    }
    for (&pc, blocks) in &sites {
        let n = blocks.len();
        let Some(&r) = by_pc.get(&pc) else { continue };
        if pc == caller.pc || r.pc != pc {
            continue;
        }
        let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
        let looped = blocks
            .iter()
            .any(|i| back_edges.iter().any(|range| range.contains(i)));
        // Use the real CPU for both the thread base and the depth
        // check. Charge the clone to the ordinary extra-leaf budget.
        if !caller.split
            && n == 1
            && cost <= 192
            && matches!(caller.blocks[blocks[0]].ops.last(), Some(Op::Call(c)) if c.cont.is_some())
            && thread_leaf(r)
        {
            extra.push((n, cost, r));
            continue;
        }
        // Keep nontrivial integer leaves available even at one site.
        // Leave more heavily repeated sites to the dispatcher rule.
        if !caller.split
            && n <= 16
            && (n > 1 || looped || r.blocks.len() > 1)
            && blocks.iter().all(
                |&i| matches!(caller.blocks[i].ops.last(), Some(Op::Call(c)) if c.cont.is_some()),
            )
            && integer_leaf(r)
        {
            extra.push((n, cost, r));
        }
        // A small forwarding wrapper may dispatch through a global
        // function pointer. Clone only the wrapper. Its ordinary frame
        // stays live across dispatch, and every execution still reads
        // the guest pointer and handles redirects through the runtime.
        if !caller.split
            && (n > 1 || caller.blocks.len() <= 8)
            && n <= 8
            && cost <= 96
            && vec_mask(r) == 0
            && matches!(wrapper_operand(r), Some(Op::Load { size: 4, addr, .. })
                if matches!(r.blocks[0].ops[*addr as usize], Op::Const(_)))
            && blocks.iter().all(|&i| {
                matches!(caller.blocks[i].ops.last(), Some(Op::Call(c)) if c.cont.is_some())
                    && stack_arguments(r, &caller.blocks[i], 2)
            })
        {
            extra.push((n, cost, r));
        }
        if single_call {
            continue;
        }
        // DivError and register reloads inflate a two-limb divide
        // helper, but LLVM can remove most of them from a chain of
        // divisions or a loop over digits. A single loop site costs
        // only one copy, even in a larger caller.
        if !caller.split
            && ((caller.blocks.len() <= 128 && (2..=4).contains(&n)) || (n == 1 && looped))
            && cost <= 896
            && division::inline_pair(r)
        {
            budget = budget.max(n * cost);
            candidates.push((n, cost, false, r));
            continue;
        }
        if r.blocks.len() > GUARDED_BLOCKS || cost > 512 {
            continue;
        }
        // A loop unrolled around a small helper can exhaust the normal
        // clone budget even in a modest caller. Apply the same bound as
        // large dispatchers: clone only the majority direct target.
        // Never clone split callees or siblings that can inherit flags.
        let restricted = caller.split || caller.blocks.len() > 128;
        if (restricted || n * cost > budget)
            && n >= 8
            && n * 2 > direct_calls
            && cost <= 256
            && n * cost <= majority_limit
            && vec_mask(r) == 0
            && eligible(r)
            && resolve(r.pc) == Some(format!("tcc_{:x}", r.pc))
        {
            return vec![r];
        }
        if restricted {
            continue;
        }
        if bypass.is_none()
            && looped
            && n <= 4
            && cost <= 384
            && let Some(children) = thread_bypass(r)
        {
            bypass = Some((r, n * cost, children));
        }
        // A helper can always call out, then test and consume the
        // result. Limit this to a small, forward-only continuation
        // at a looped site and charge every copy to the extra budget.
        if result.is_none()
            && looped
            && n <= 2
            && cost <= 192
            && (3..=6).contains(&r.blocks.len())
            && r.entries.contains(&(r.pc, 0))
            && matches!(r.blocks[0].ops.last(), Some(Op::Call(c)) if c.cont == Some(1))
            && r.blocks[0].ops.iter().rev().skip(1).all(integer_op)
            && let Some((child, 1)) = direct_child(r, 1)
            && child != caller.pc
        {
            result = Some((r, child, n * cost));
        }
        // One newly pushed argument can justify inlining a tiny
        // forwarding stub when every retry calls it again.
        let minimum = if looped && n == 1 && cost <= 96 { 1 } else { 4 };
        if forwarding.is_none()
            && n <= 2
            && cost <= 192
            && vec_mask(r) == 0
            && wrapper_target(r).is_some_and(|child| child != pc && child != caller.pc)
            && blocks
                .iter()
                .any(|&i| stack_arguments(r, &caller.blocks[i], minimum))
        {
            forwarding = Some((r, minimum == 1));
        }
        // Tiny FLDCW helpers in math libraries often reload the word
        // immediately after the caller stored it. Keep the ordinary
        // frame and control-word notice. Inlining makes the store
        // visible to the load even when the call has a single site.
        if !exact
            && !r.split
            && cost <= 96
            && vec_mask(caller) & TC_X87 != 0
            && r.entries.iter().any(|&(p, _)| p == r.pc)
            && let [b] = r.blocks.as_slice()
            && let Some((Op::Br(Target::Out(exit)), prefix)) = b.ops.split_last()
            && exit.kind == EXIT_RET
            && prefix
                .iter()
                .any(|op| matches!(op, Op::StoreState(S_FCW, _)))
            && prefix.iter().all(|op| {
                !matches!(op, Op::X87(_))
                    && (scalar(op)
                        || matches!(
                            op,
                            Op::StoreState(S_FCW | S_FCWNOTE, _) | Op::LoadState(S_FCWNOTE)
                        ))
            })
        {
            candidates.push((n, cost, true, r));
            continue;
        }
        let conditional = looped && guarded_body(r, n >= 2);
        // A small rounding helper can read the control word set up
        // by the caller. Keep its full-stack case behind the TOP guard.
        if !exact
            && n == 1
            && cost <= 48
            && vec_mask(caller) & TC_X87 != 0
            && let [b] = r.blocks.as_slice()
            && b.ops
                .iter()
                .any(|op| matches!(op, Op::X87(X87::Un(FUn::Round))))
            && eligible(r)
        {
            candidates.push((n, cost, true, r));
            continue;
        }
        // A recursive loop can call one helper to update an object and
        // another to undo the update. Keep the guest registers visible
        // across both calls, including helpers with their own short loops.
        if recursive && looped && n == 1 && cost <= 384 && vec_mask(r) == 0 && eligible(r) {
            candidates.push((n, cost, true, r));
            continue;
        }
        // A single call site inside a loop can execute many times. A
        // short leaf with an inner loop can repeatedly update an x87
        // accumulator. Expose the caller's addresses to its range guards
        // even if another helper has already used the large-clone slot.
        let math_site = !exact && n == 1 && looped && caller.blocks.len() <= 48;
        if math_site && cost <= 256 && accumulator(r) {
            candidates.push((n, cost, true, r));
            continue;
        }
        // A terminal window keeps its exact path in a cold function.
        // Byte stores carry temporary register and flag ops that fold away.
        let arithmetic = math_site
            && (cost <= 96 || r.blocks.len() == 1 && x87win::byte_transfer(&r.blocks[0].ops))
            && x87win::arithmetic_leaf(r);
        // A loop can pass ST(0) to a conversion leaf on each trip.
        // Let a single call site reuse the same guarded private frame
        // that a repeated target gets. Charge the ordinary clone budget.
        let loop_pop =
            math_site && cost <= 384 && vec_mask(caller) & TC_X87 != 0 && x87win::popping_leaf(r);
        let math_loop = arithmetic || loop_pop;
        let single = chain && r.blocks.len() == 1;
        // A small scan can feed another loop (e.g. hash then probe).
        // Forward its live-outs even when the call precedes the loop.
        // Limit this to a single integer leaf in a modest caller.
        let loop_helper = calls == 1
            && !back_edges.is_empty()
            && caller.blocks.len() <= 48
            && cost <= 256
            && vec_mask(r) == 0
            && r.blocks.iter().enumerate().any(|(i, b)| {
                b.ops.iter().any(|op| {
                    matches!(op, Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.to as usize <= i)
                })
            });
        if !conditional && ((calls < 2 && !single && !math_loop && !loop_helper) || !eligible(r)) {
            continue;
        }
        let small = conditional || (r.blocks.len() <= 3 && cost <= 192 && vec_mask(r) == 0);
        // A lone x87 target also brings its outlined slow path.
        if n > 1 || small || math_loop || loop_helper || (single && cost <= 96) {
            candidates.push((n, cost, small, r));
        }
    }
    if majority_only {
        return Vec::new();
    }
    candidates.sort_by_key(|&(n, cost, _, _)| (std::cmp::Reverse(n), cost));
    let mut leaves = Vec::new();
    let mut large = false;
    for (n, cost, small, r) in candidates {
        // Only the ordinary tcc wrapper for this exact primary entry.
        if n * cost > budget
            || (!small && large)
            || resolve(r.pc) != Some(format!("tcc_{:x}", r.pc))
        {
            continue;
        }
        budget -= n * cost;
        large |= !small;
        leaves.push(r);
        if leaves.len() == 4 {
            break;
        }
    }
    // Preserve the choices above (including guarded and FP helpers).
    // Charge each additional copy at every call site because the internal
    // definition is alwaysinline. Break remaining ties in guest PC order.
    let limit = leaves.len() + 4;
    let mut remaining = 4096;
    extra.sort_by_key(|&(n, cost, _)| (std::cmp::Reverse(n), cost));
    for (n, cost, r) in extra {
        if n * cost > remaining
            || leaves.iter().any(|l| l.pc == r.pc)
            || resolve(r.pc) != Some(format!("tcc_{:x}", r.pc))
        {
            continue;
        }
        remaining -= n * cost;
        leaves.push(r);
        if leaves.len() == limit {
            break;
        }
    }
    // Charge all copies to the extra budget. Neither endpoint may
    // introduce an alwaysinline cycle or displace existing candidates.
    if let Some((parent, child, size)) = nested
        && size <= remaining
        && leaves.len() + 2 <= limit
        && !leaves.iter().any(|r| r.pc == parent.pc || r.pc == child.pc)
    {
        remaining -= size;
        leaves.extend([parent, child]);
    } else if let Some((r, child, size)) = result
        && size <= remaining
        && leaves.len() < limit
        && leaves
            .iter()
            .all(|l| l.pc != r.pc && l.pc != child && inline_return(l))
        && resolve(r.pc) == Some(format!("tcc_{:x}", r.pc))
    {
        remaining -= size;
        leaves.push(r);
    }
    // Add a single retry child only when the wrapper is its sole
    // direct caller in this module. At most 96 + 384 ops, one copy.
    if leaves.is_empty()
        && let Some((r, retry)) = forwarding
        && resolve(r.pc) == Some(format!("tcc_{:x}", r.pc))
    {
        leaves.push(r);
        if retry
            && let Some(pc) = wrapper_target(r)
            && !sites.contains_key(&pc)
            && let Some(&child) = by_pc.get(&pc)
            && child.pc == pc
            && retry_child(child, r.pc, caller.pc)
            && resolve(pc) == Some(format!("tcc_{pc:x}"))
        {
            leaves.push(child);
        }
    }
    // Charge all sites. Existing private copies can only be leaves
    // or short wrappers unrelated to this helper in either direction.
    if let Some((r, size, children)) = bypass
        && size <= remaining
        && leaves.len() < limit
        && leaves.iter().all(|l| {
            l.pc != r.pc
                && (inline_return(l) || matches!(direct_child(l, 1), Some((pc, 1)) if pc != r.pc))
        })
        && children
            .iter()
            .all(|&pc| pc != caller.pc && !leaves.iter().any(|l| l.pc == pc))
        && resolve(r.pc) == Some(format!("tcc_{:x}", r.pc))
    {
        leaves.push(r);
    }
    leaves
}

/// A string operation explicitly commits all register arguments before
/// calling its helper. Its following reloads see that commit, even when
/// a preceding call has kept its outputs in SSA.
pub(super) fn independent(r: &Region, allow_strings: bool) -> bool {
    independent_with(r, allow_strings, false)
}

fn independent_with(r: &Region, allow_strings: bool, allow_divide: bool) -> bool {
    r.blocks.iter().all(|b| {
        let mut committed = false;
        let mut fault = None;
        let mut uses = Vec::new();
        b.ops.iter().enumerate().all(|(i, op)| match op {
            Op::RepStr { .. } if allow_strings => {
                committed = true;
                true
            }
            // A divide handler sees all registers, committed on
            // its exceptional edge. A reload is safe only if the
            // same fault condition guards its sole use. Otherwise
            // a normal divide could expose the stale runtime CPU.
            Op::DivError { bad, .. } if allow_divide => {
                fault = Some(*bad);
                if uses.is_empty() {
                    uses.resize(b.ops.len(), 0usize);
                    for op in &b.ops {
                        x87win::inputs(op, |v| uses[v as usize] += 1);
                    }
                }
                true
            }
            Op::LoadState(off) if *off <= S_FLAGS => {
                committed
                    || fault.is_some()
                        && uses[i] == 1
                        && matches!(b.ops.get(i + 1), Some(Op::Select(c, v, _))
                        if Some(*c) == fault && *v as usize == i)
            }
            Op::StoreState(off, _) if *off <= S_FLAGS => false,
            Op::DivError { .. } | Op::Fallback { .. } | Op::Ext { .. } => false,
            _ => !op.is_helper(),
        })
    })
}

/// Guarded helpers publish a private register frame before their nested
/// call and before a tail jump reaches the runtime. In a division helper,
/// only an exceptional divide or periodic spin can reach the runtime.
/// Keep both hooks on the real CPU, including any updates on resume.
pub(super) fn guarded_regs(r: &Region, leaves: &[&Region]) -> bool {
    guarded_body(r, true) && primary_entry(r, leaves).is_none()
        || division::inline_pair(r)
            && r.blocks.iter().flat_map(|b| &b.ops).all(|op| match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => e.poll.is_none(),
                Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => x.kind == EXIT_RET,
                Op::Div { .. } | Op::DivError { .. } | Op::Spin(false) => true,
                Op::LoadState(off) => (0..NP as u32).any(|k| param_off(k) == *off),
                _ => integer_op(op),
            })
}

/// A private frame lets SROA forward a pure leaf's outputs to the
/// continuation. Transfer-loop callbacks also have room for x87 state.
/// Exclude callers with implicit register observers.
pub(super) fn forwardable(
    r: &Region,
    leaves: &[&Region],
    with_x87: bool,
    allow_divide: bool,
) -> Vec<u32> {
    if leaves.is_empty() || !independent_with(r, false, allow_divide) {
        return Vec::new();
    }
    if leaves.iter().any(|l| l.pc == r.pc) {
        if let Some((pc, _)) = direct_child(r, 2)
            && leaves.iter().any(|l| l.pc == pc && integer_leaf(l))
        {
            return vec![pc];
        }
        return Vec::new();
    }
    leaves
        .iter()
        .filter(|l| {
            (vec_mask(l) == 0 || with_x87 && vec_mask(l) == TC_X87) && inline_return(l)
                || vec_mask(r) == 0 && guarded_regs(l, leaves)
        })
        .map(|l| l.pc)
        .collect()
}

/// Repeated private leaf calls can pass their results straight to the
/// next call. The previous flags are often needed only if the next depth
/// check fails, but a PHI with the external resume entry makes LLVM form
/// them on every call. Keep a short copy of the chain for those entries.
/// The ordinary blocks keep all checks and outgoing edges, including
/// redirects. Limit cloning to small helpers with a carry comparison
/// since trivial getters and stubs have no expensive flag word to sink.
pub(super) fn split_call_entries(
    r: &Region,
    leaves: &[&Region],
    forwarded: &[u32],
) -> Option<Region> {
    if forwarded.is_empty() || r.split || r.entries.len() < 3 {
        return None;
    }
    let call = |i: usize| {
        let b = r.blocks.get(i)?;
        let Op::Call(c) = b.ops.last()? else {
            return None;
        };
        let Op::Const(pc) = b.ops[c.exit.pc as usize] else {
            return None;
        };
        if c.cont != Some(i as B + 1) || !forwarded.contains(&pc) {
            return None;
        }
        let [leaf] = leaves.iter().find(|l| l.pc == pc)?.blocks.as_slice() else {
            return None;
        };
        (leaf.ops.len() <= 128
            && leaf
                .ops
                .iter()
                .any(|op| matches!(op, Op::Bin(Bin::LtU, ..))))
        .then_some(c)
    };
    for first in 1..r.blocks.len() {
        if call(first - 1).is_none() {
            continue;
        }
        let mut end = first;
        while end - first < 4
            && let Some(c) = call(end)
            && r.entries
                .iter()
                .any(|&(pc, i)| pc != r.pc && i as usize == end)
        {
            let ops = &r.blocks[end].ops;
            if ops.len() > 24
                || !call_flag_only(ops, c)
                || !ops[..ops.len() - 1].iter().all(integer_op)
            {
                break;
            }
            end += 1;
        }
        if end - first < 2 {
            continue;
        }
        let mut copy = r.clone();
        let offset = (r.blocks.len() - first) as B;
        for (pc, i) in &mut copy.entries {
            if *pc != r.pc && (first..end).contains(&(*i as usize)) {
                *i += offset;
            }
        }
        for i in first..end {
            let mut b = r.blocks[i].clone();
            if i + 1 < end
                && let Some(Op::Call(c)) = b.ops.last_mut()
            {
                c.cont = Some((i + 1) as B + offset);
            }
            copy.blocks.push(b);
        }
        return Some(copy);
    }
    None
}

impl Lx<'_> {
    pub(super) fn flush_regs(&mut self, args: &[String]) {
        for (k, arg) in args.iter().enumerate() {
            self.store_state(param_off(k as u32), arg);
        }
    }

    pub(super) fn depth_guard(&mut self, me: &str) -> (String, String) {
        let blocked = self.fresh("blocked");
        let run = self.fresh("leaf");
        // The depth and interrupt bound are disjoint from guest bytes and
        // CPU registers. A volatile monotonic load keeps one interrupt check
        // per call, including on shared-memory targets.
        if self.self_loop.is_some() {
            let _ = writeln!(self.body, "  {me}depth = load i32, ptr %active, align 4");
        } else {
            let _ = writeln!(
                self.body,
                "  {me}offset = load i64, ptr @tcir_depth_off
  {me}dp = getelementptr i8, ptr %st, i64 {me}offset
  {me}depth = load i32, ptr {me}dp, align 4, !tbaa !9"
            );
        }
        let _ = writeln!(
            self.body,
            "  {me}limit = load atomic volatile i32, ptr @tcir_max_depth monotonic, align 4, !tbaa !9
  {me}ok = icmp ult i32 {me}depth, {me}limit
  br i1 {me}ok, label %{run}, label %{blocked}, !prof !5"
        );
        (run, blocked)
    }

    /// The normal call path has pushed the guest return address and
    /// committed the GPRs. The trampoline check precedes the flags reset:
    /// a full stack or pending interrupt returns the target PC unchanged.
    /// Inline leaf bodies account for any skipped depth themselves.
    /// General direct targets execute with a real frame and process
    /// non-RET results through the same runtime path as the C entry.
    pub(super) fn call_primary(
        &mut self,
        me: &str,
        pc: u32,
        c: &Call,
        leaf: bool,
        expected: Option<u32>,
        overwritten: u32,
    ) {
        let (run, blocked) = self.depth_guard(me);
        let join = self.fresh("back");
        self.label(blocked.clone());
        // A rejected call has not defined any of the callee's outputs.
        if overwritten != 0 {
            self.commit_masked(&c.exit.state, overwritten);
        }
        self.restore_call_flags(c.exit.state[P_FLAGS as usize]);
        let _ = writeln!(self.body, "  br label %{join}");
        self.label(run.clone());
        self.store_state(S_FLAGS, "0");
        let regs = if self.private_regs {
            "%leaf_regs"
        } else {
            "%st"
        };
        // An inlined guarded helper may reach the dispatcher. A nested
        // call enters its skipped frame itself. A direct tail jump uses
        // a real child frame, as on the non-recursive path.
        let recursive = self.self_loop.is_some();
        let publish = recursive && self.leaves.iter().any(|l| l.pc == pc && guarded(l));
        let (dp, restore) = if recursive {
            ("%depth_ptr".to_string(), "%outer".to_string())
        } else {
            (format!("{me}dp"), format!("{me}depth"))
        };
        if !leaf {
            let _ = writeln!(
                self.body,
                "  {me}deeper = add i32 {me}depth, 1\n  store i32 {me}deeper, ptr {dp}, align 4, !tbaa !9"
            );
        } else if publish {
            let _ = writeln!(
                self.body,
                "  store i32 {me}depth, ptr {dp}, align 4, !tbaa !9"
            );
        }
        let args = if self
            .leaves
            .iter()
            .any(|r| r.pc == pc && guarded_regs(r, self.leaves))
        {
            if self.reusable.contains(&pc) {
                format!("ptr %st, ptr {regs}, ptr %checked")
            } else {
                format!("ptr %st, ptr {regs}")
            }
        } else if !leaf && self.reusable.contains(&pc) {
            debug_assert!(!self.private_regs && self.indirect.iter().any(|l| l.pc == pc));
            "ptr %st, ptr %checked".into()
        } else {
            format!("ptr {regs}")
        };
        let call = match expected {
            _ if self.ordered_leaf == Some(pc) => {
                debug_assert!(!self.private_regs);
                format!("@t_{pc:x}_windows(ptr %st, ptr %mem, i32 {pc})")
            }
            Some(ret) if self.checked_self && pc == self.r.pc && !leaf && !self.private_regs => {
                format!("@t_{pc:x}_recur(ptr %st, ptr %mem, i64 {ret})")
            }
            Some(ret) if self.loop_primary == Some(pc) && !leaf => {
                format!("@tcip_{pc:x}(ptr %st, ptr {regs}, ptr %mem, i32 {pc}, i64 {ret})")
            }
            Some(ret) => format!("@t_{pc:x}_ret({args}, ptr %mem, i32 {pc}, i64 {ret})"),
            None => format!("@t_{pc:x}({args}, ptr %mem, i32 {pc})"),
        };
        // Copy all physical slots (including stale ones) only on the
        // resolved edge. Inlining removes untouched slots when TOP is known.
        let scratch = self.private_regs
            && self
                .indirect
                .iter()
                .chain(self.leaves.iter())
                .any(|r| r.pc == pc && vec_mask(r) == TC_X87);
        let mask = TC_X87 | (8 << TC_DEPTH) | (self.vmask & TC_CHECK_CW);
        if scratch {
            vec_copy_frame(
                &mut self.body,
                mask,
                false,
                &format!("{}out", &me[1..]),
                true,
            );
        }
        // Keep the stub's real depth, cleared flags and full dispatch
        // semantics (including cache fills, hooks and redirection).
        let jump = if !leaf
            && !self.private_regs
            && matches!(self.r.blocks[self.bi].ops[c.exit.pc as usize], Op::Const(_))
        {
            self.by_pc.and_then(|m| jump_stub(m.get(&pc)?))
        } else {
            None
        };
        if let Some(target) = jump {
            let _ = writeln!(
                self.body,
                "  {me}ret = call i32 @tcir_dispatch(ptr %st, i32 {target})"
            );
        } else {
            let _ = writeln!(
                self.body,
                "  {me}res = call i64 {call}
  {me}ret = trunc i64 {me}res to i32"
            );
        }
        if scratch {
            vec_copy_frame(&mut self.body, mask, true, &format!("{}in", &me[1..]), true);
        }
        let mut extra = String::new();
        let mut returned = format!("{me}ret");
        if leaf || jump.is_some() {
            let _ = writeln!(self.body, "  br label %{join}");
        } else {
            // tcir_finish can resume guest execution using the real CPU.
            let private = self.private_regs;
            debug_assert!(!private || self.vmask == 0);
            self.declare("declare i32 @tcir_finish(ptr, i32, i64) cold".into());
            let slow = self.fresh("finish");
            // Check both halves of a direct call result at once. On a
            // redirected RET, tcir_finish simply returns the actual PC.
            // Private frames must avoid the state transfer on that edge.
            if !private && matches!(self.r.blocks[self.bi].ops[c.exit.pc as usize], Op::Const(_)) {
                let packed = (u64::from(EXIT_RET) << 32) | u64::from(c.exit.next);
                returned = c.exit.next.to_string();
                let _ = writeln!(
                    self.body,
                    "  {me}expected = icmp eq i64 {me}res, {packed}
  br i1 {me}expected, label %{join}, label %{slow}, !prof !5"
                );
            } else {
                let _ = writeln!(
                    self.body,
                    "  {me}kind = lshr i64 {me}res, 32
  {me}normal = icmp eq i64 {me}kind, {EXIT_RET}
  br i1 {me}normal, label %{join}, label %{slow}, !prof !5"
                );
            }
            self.label(slow.clone());
            if private {
                self.dispatch_state(false, "finish_out");
            }
            let _ = writeln!(
                self.body,
                "  {me}other = call i32 @tcir_finish(ptr %st, i32 {pc}, i64 {me}res)"
            );
            if private {
                self.dispatch_state(true, "finish_in");
            }
            let _ = writeln!(self.body, "  br label %{join}");
            extra = format!(", [ {me}other, %{slow} ]");
        }
        self.label(join);
        let _ = writeln!(
            self.body,
            "  {me}r = phi i32 [ {pc}, %{blocked} ], [ {returned}, %{run} ]{extra}"
        );
        if !leaf || publish {
            let _ = writeln!(
                self.body,
                "  store i32 {restore}, ptr {dp}, align 4, !tbaa !9"
            );
        }
    }
}

/// Match 32-bit overflow tests from the front end.
/// A signed ADD overflows when equal-sign operands give a different-sign
/// result. SUB uses differing signs instead. Require the actual sum or
/// difference of these operands, excluding ADC/SBB and narrower operations.
pub(super) fn overflow(ops: &[Op], x: V, y: V) -> Option<(&'static str, V, V)> {
    let binary = |v: V, kind| match ops[v as usize] {
        Op::Bin(k, a, b) if k == kind => Some((a, b)),
        _ => None,
    };
    // IMUL sets CF and OF when the high half differs from the sign
    // extension of the low half of the same signed product.
    if let Some((a, b)) = binary(x, Bin::MulHS) {
        let (lo, count) = binary(y, Bin::ShrS)?;
        return (matches!(ops[count as usize], Op::Const(31))
            && binary(lo, Bin::Mul) == Some((a, b)))
        .then_some(("smul", a, b));
    }
    let (both, sign) = binary(x, Bin::And)?;
    if !matches!(ops[sign as usize], Op::Const(0x8000_0000))
        || !matches!(ops[y as usize], Op::Const(0))
    {
        return None;
    }
    let (inputs, output) = binary(both, Bin::And)?;
    let (a, rhs) = binary(inputs, Bin::Xor)?;
    let (lhs, result) = binary(output, Bin::Xor)?;
    if lhs != a {
        return None;
    }
    match ops[result as usize] {
        Op::Bin(Bin::Sub, left, b) if left == a && rhs == b => Some(("ssub", a, b)),
        Op::Bin(Bin::Add, left, b) if left == a => {
            let (inverted, mask) = binary(rhs, Bin::Xor)?;
            (inverted == b && matches!(ops[mask as usize], Op::Const(u32::MAX)))
                .then_some(("sadd", a, b))
        }
        _ => None,
    }
}

/// The three byte-result flags in front::cur_flags. Only combine the full
/// SF/ZF/PF expression. In particular, ZF tests the entire result, so a
/// low-byte parity computation alone cannot justify the table index.
pub(super) fn byte_flags(ops: &[Op], zs: V, parity: V) -> Option<V> {
    let imm = |v: V, kind, n| match ops[v as usize] {
        Op::Bin(k, x, c) if k == kind && matches!(ops[c as usize], Op::Const(m) if m == n) => {
            Some(x)
        }
        _ => None,
    };
    let Op::Bin(Bin::Or, zf, sf) = ops[zs as usize] else {
        return None;
    };
    let result = imm(imm(zf, Bin::Shl, 6)?, Bin::Eq, 0)?;
    imm(result, Bin::And, 255)?;
    let sign = imm(imm(sf, Bin::Shl, 7)?, Bin::Ne, 0)?;
    if imm(sign, Bin::And, 128)? != result {
        return None;
    }
    let Op::Eqz(odd) = ops[imm(parity, Bin::Shl, 2)? as usize] else {
        return None;
    };
    let Op::Popcnt(low) = ops[imm(odd, Bin::And, 1)? as usize] else {
        return None;
    };
    (imm(low, Bin::And, 255)? == result).then_some(result)
}

/// The ADD ESP flags after a call normally depend only on parity. Check
/// the complete expression for CF, OF, ZF and SF. Pass through the other
/// term as-is, so even a noncanonical parity computation is preserved.
fn stack_add(ops: &[Op], packed: V, carry: V) -> Option<(V, u32, V)> {
    let bin = |v: V, kind| match ops[v as usize] {
        Op::Bin(k, a, b) if k == kind => Some((a, b)),
        _ => None,
    };
    let shift = |v, n| {
        let (x, s) = bin(v, Bin::Shl)?;
        matches!(ops[s as usize], Op::Const(k) if k == n).then_some(x)
    };
    let (sum, sp) = bin(carry, Bin::LtU)?;
    let (a, imm) = bin(sum, Bin::Add)?;
    // An epilogue can pop saved registers before releasing its locals.
    // Check the actual i32 input to ADD, including any preceding wrap.
    if a != sp || !matches!(ranges::displacement(ops, sp), Some((P_ESP, 0..))) {
        return None;
    }
    let Op::Const(delta @ 1..=0x7fff_ffff) = ops[imm as usize] else {
        return None;
    };
    let (rest, of) = bin(packed, Bin::Or)?;
    let (input, zero) = bin(shift(of, 11)?, Bin::Ne)?;
    if overflow(ops, input, zero)? != ("sadd", sp, imm) {
        return None;
    }
    let (zs, parity) = bin(rest, Bin::Or)?;
    let (zf, sf) = bin(zs, Bin::Or)?;
    let (sign, sf_zero) = bin(shift(sf, 7)?, Bin::Ne)?;
    let (r, mask) = bin(sign, Bin::And)?;
    if bin(shift(zf, 6)?, Bin::Eq)? != (sum, zero)
        || sf_zero != zero
        || r != sum
        || !matches!(ops[mask as usize], Op::Const(0x8000_0000))
    {
        return None;
    }
    Some((sp, 0x8000_0000 - delta, parity))
}

impl Lx<'_> {
    pub(super) fn stack_add_flags(&mut self, me: &str, x: V, y: V, start: usize) -> Option<()> {
        let (sp, bound, parity) = stack_add(&self.r.blocks[self.bi].ops, x, y)?;
        // An outlined window receives only its direct inputs. The
        // expanded expression also needs the original SP and parity.
        if (sp as usize) < start || (parity as usize) < start {
            return None;
        }
        let (sp, parity, x, y) = (self.val(sp), self.val(parity), self.val(x), self.val(y));
        // A positive immediate and a nonnegative SP below the bound make
        // the sum positive and non-overflowing. Let LLVM sink the rest of
        // the original flag expressions to the rare high/wrapping case.
        let (low, high, join) = (
            self.fresh("lowsp"),
            self.fresh("highsp"),
            self.fresh("spflags"),
        );
        let _ = writeln!(self.body,
            "  {me}small = icmp ult i32 {sp}, {bound}\n  br i1 {me}small, label %{low}, label %{high}, !prof !5
{low}:
  br label %{join}
{high}:
  {me}full = or i32 {x}, {y}
  br label %{join}");
        self.label(join);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {parity}, %{low} ], [ {me}full, %{high} ]"
        );
        Some(())
    }
}

/// An edge passes a flag expression to a call or division block.
/// Carry the original flag word instead, then reconstruct the expression
/// after the PHIs. LLVM can now sink it to a failed call or divide guard.
pub(super) struct LateFlags {
    pub(super) returning: bool,
    // The original edge and any copies of the same callback latch.
    edges: Vec<(String, String)>,
    source: usize,
    input: Option<String>,
    masked: Option<String>,
    back: Edge,
    code: String,
}

impl LateFlags {
    pub(super) fn cold_copy(&self, out: &mut String, r: &Region, i: usize) {
        let ops = &r.blocks[self.source].ops;
        out.push_str(
            &replay(
                ops,
                &self.back,
                self.input.is_some(),
                &format!("_cold{i}"),
                self.back.to as usize == self.source,
            )
            .unwrap()
            .0,
        );
    }

    pub(super) fn emit(
        &self,
        out: &mut String,
        bi: usize,
        inc: &[(String, Vec<String>)],
        shared: bool,
    ) {
        let mut raw = Vec::new();
        let mut edges = Vec::new();
        for (from, args) in inc {
            let saved = self.edges.iter().find(|(edge, _)| edge == from);
            let replay = saved.is_some();
            let value = saved.map_or(&args[P_FLAGS as usize], |(_, v)| v);
            raw.push(format!("[ {value}, %{from} ]"));
            edges.push(format!("[ {replay}, %{from} ]"));
        }
        let _ = writeln!(
            out,
            "  %b{bi}_raw = phi i32 {}\n  %b{bi}_back = phi i1 {}",
            raw.join(", "),
            edges.join(", ")
        );
        if let Some(masked) = &self.masked {
            let args = inc
                .iter()
                .map(|(from, args)| {
                    let v = if self.edges.iter().any(|(edge, _)| edge == from) {
                        masked
                    } else {
                        &args[P_FLAGS as usize]
                    };
                    format!("[ {v}, %{from} ]")
                })
                .collect::<Vec<_>>();
            let _ = writeln!(out, "  %b{bi}_preserved = phi i32 {}", args.join(", "));
        }
        if let Some(input) = &self.input {
            let args = inc
                .iter()
                .map(|(from, _)| {
                    let v = if self.edges.iter().any(|(edge, _)| edge == from) {
                        input.as_str()
                    } else {
                        "0"
                    };
                    format!("[ {v}, %{from} ]")
                })
                .collect::<Vec<_>>();
            let _ = writeln!(out, "  %b{bi}_saved = phi i32 {}", args.join(", "));
        }
        if shared {
            out.push_str(&self.code);
        }
    }
}

/// A common epilogue can inherit the last comparison from its
/// predecessor. Defer it only if the flag parameter reaches RET
/// unchanged and nothing in the epilogue reads it first.
fn returns_flags(ops: &[Op]) -> bool {
    let Some((Op::Br(Target::Out(x)), prefix)) = ops.split_last() else {
        return false;
    };
    let flags = |v: V| matches!(ops[v as usize], Op::Param(P_FLAGS));
    x.kind == EXIT_RET
        && flags(x.state[P_FLAGS as usize])
        && !flags(x.pc)
        && !x.state[..P_FLAGS as usize].iter().copied().any(flags)
        && prefix.iter().all(|op| {
            let mut ok = scalar(op);
            x87win::inputs(op, |v| ok &= !flags(v));
            ok
        })
}

/// A common LEAVE/RET can join arithmetic flags from different paths in
/// an x87 conversion helper. Give an arithmetic predecessor its own small
/// epilogue so LLVM can sink its flags past the return-PC check. Keep the
/// block boundary (and the x87 flush) and every guest load in order.
pub(super) fn split_returns(r: &Region) -> Option<Region> {
    if vec_mask(r) != TC_X87 || !eligible(r) {
        return None;
    }
    let mut incoming = vec![0; r.blocks.len()];
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
            incoming[e.to as usize] += 1;
        }
    }
    let mut expanded = None;
    for (bi, b) in r.blocks.iter().enumerate() {
        let Some(Op::Br(Target::Block(e))) = b.ops.last() else {
            continue;
        };
        let to = e.to as usize;
        if to <= bi
            || incoming[to] <= 1
            || !matches!(
                b.ops[e.args[P_FLAGS as usize] as usize],
                Op::Bin(Bin::Or, ..)
            )
        {
            continue;
        }
        let end = &r.blocks[to];
        if end.ops.len() > 24
            || !returns_flags(&end.ops)
            || !end.ops[..end.ops.len() - 1].iter().all(|op| {
                matches!(
                    op,
                    Op::Const(_)
                        | Op::Param(_)
                        | Op::Bin(Bin::Add | Bin::Sub, ..)
                        | Op::Load { .. }
                )
            })
        {
            continue;
        }
        let copy = expanded.get_or_insert_with(|| r.clone());
        let id = copy.blocks.len() as B;
        let Some(Op::Br(Target::Block(edge))) = copy.blocks[bi].ops.last_mut() else {
            unreachable!()
        };
        edge.to = id;
        copy.blocks.push(end.clone());
        incoming[to] -= 1;
    }
    expanded
}

impl Lx<'_> {
    pub(super) fn delay_flags(&mut self, e: &Edge, args: &[String]) {
        let to = e.to as usize;
        // The preheader's flags may already have a replay plan, but a
        // private callback loop executes its latch on every iteration.
        // Keep the preheader plan unless the latch also passes replay.
        let latch = self.private_callbacks.get(to).copied().flatten() == Some(self.bi as B);
        let bi = self.bi;
        let suffix = if latch && self.fast.len() == self.r.blocks[bi].ops.len() {
            self.fast_suffix.unwrap_or("")
        } else {
            ""
        };
        let raw = || format!("%b{bi}_p{P_FLAGS}{suffix}");
        // Share the expression only for genuine copies of the same
        // backedge. Each copy supplies its own unmodified input flags.
        if latch
            && e.poll.is_none()
            && e.args.iter().map(|&v| self.val(v)).eq(args.iter().cloned())
            && let Some(plan) = self.late.get_mut(&to)
            && plan.source == self.bi
            && plan.back.args == e.args
            && plan.input.is_none()
            && plan.masked.is_none()
        {
            plan.edges.push((self.cur.clone(), raw()));
            return;
        }
        if self.tail.is_some()
            || e.poll.is_some()
            || self
                .late
                .get(&to)
                .is_some_and(|plan| !latch || plan.source >= to)
        {
            return;
        }
        let target = &self.r.blocks[to].ops;
        let passed_flags = |v: V| matches!(target[v as usize], Op::Param(P_FLAGS));
        // Forward edges are registered before the exit is emitted.
        // Other entries and alternate predecessors supply a full word.
        let returning = to > self.bi
            && self.guarded_return
            && self.r.blocks.len() >= 3
            && returns_flags(target)
            // A guarded integer helper often branches straight to RET
            // after a test. Rebuild its flags on a redirect. Avoid
            // selecting an unconditional join after the nested call,
            // which would only move work off the slow path.
            && (self.integer_leaf
                || guarded(self.r)
                    && self.r.blocks[self.bi]
                        .ops
                        .iter()
                        .any(|op| matches!(op, Op::BrIf(..))));
        // A forward call can need incoming flags only on a depth
        // failure or a miss in the dispatch cache.
        let forward = to > self.bi && self.late_call_flags.get(to) == Some(&true);
        // A checked divide in an x87 self-loop can need the incoming
        // flags only at the error handler. Carry the preserved bits,
        // then reconstruct the arithmetic bits from the edge operands.
        let divide_loop = to == self.bi
            && !self.fixed_tops.is_empty()
            && self.divisor_source.is_none()
            && target.iter().any(|op| matches!(op, Op::DivError { .. }));
        if to >= self.bi && !returning && !forward && !divide_loop {
            return;
        }
        let masked_exit = returning || self.div_merges.contains(&to);
        if !masked_exit && !forward && !divide_loop {
            let Some(Op::Call(c)) = target.last() else {
                return;
            };
            let inline = match target[c.exit.pc as usize] {
                Op::Const(pc) => self.leaves.iter().any(|l| l.pc == pc && eligible(l)),
                _ => latch,
            };
            if !self.can_forward || !inline || !passed_flags(c.exit.state[P_FLAGS as usize]) {
                return;
            }
        }
        if !e.args.iter().map(|&v| self.val(v)).eq(args.iter().cloned()) {
            return;
        }
        if let Some((code, input)) = replay(
            &self.r.blocks[self.bi].ops,
            e,
            masked_exit || forward,
            "",
            divide_loop,
        ) {
            // Mask before the PHI so InstCombine can remove bits set by
            // the comparison. A handler can change every bit on resume.
            let masked = masked_exit.then(|| {
                let value = format!("%{}", self.fresh("preserved"));
                let keep = if returning {
                    self.return_flags_mask()
                } else {
                    !division::ARITHMETIC_FLAGS as i32
                };
                let _ = writeln!(
                    self.body,
                    "  {value} = and i32 {}, {}",
                    args[P_FLAGS as usize], keep
                );
                value
            });
            self.late.insert(
                to,
                LateFlags {
                    returning,
                    edges: vec![(self.cur.clone(), raw())],
                    source: self.bi,
                    input: input.map(|v| self.val(v)),
                    masked,
                    back: e.clone(),
                    code,
                },
            );
        }
    }
}

/// Clone only pure integer operations with defined results on every
/// incoming edge. Loads are never repeated: every nonconstant input must
/// be carried by the edge. A loop testing against a memory operand
/// may need one additional PHI for the value read before the branch.
fn replay(
    ops: &[Op],
    e: &Edge,
    allow_load: bool,
    tag: &str,
    divide_loop: bool,
) -> Option<(String, Option<V>)> {
    // A full CMP materializes five flags in about 20 operations. The
    // slice at a looped call can span two instructions: a DEC after
    // stack cleanup preserves ADD's carry. The other ADD flags fall out
    // once LLVM sees the mask.
    let max_ops = if allow_load { 32 } else { 48 };
    let mut input = None;
    let flags = e.args[P_FLAGS as usize];
    let Op::Bin(Bin::Or, preserved, _) = ops[flags as usize] else {
        return None;
    };
    let prefix = format!("%b{}", e.to);

    let mut code = String::new();
    let mut used = vec![flags];
    let mut copy = std::collections::BTreeSet::new();
    let mut names = HashMap::new();
    if divide_loop {
        input = Some(preserved);
        names.insert(preserved, format!("{prefix}_saved"));
    }
    while let Some(v) = used.pop() {
        if names.contains_key(&v) {
            continue;
        }
        let name = if let Op::Const(x) = ops[v as usize] {
            (x as i32).to_string()
        } else if let Some(k) = e.args[..P_FLAGS as usize].iter().position(|&x| x == v) {
            format!("{prefix}_p{k}")
        } else if matches!(ops[v as usize], Op::Param(P_FLAGS)) {
            format!("{prefix}_raw")
        } else if allow_load && input.is_none() && matches!(ops[v as usize], Op::Load { .. }) {
            input = Some(v);
            format!("{prefix}_saved")
        } else if let Op::Param(_) | Op::Select(..) = ops[v as usize] {
            let k = match ops[v as usize] {
                Op::Param(k) => k,
                // The selected old value can be recovered exactly from
                // the updated counter, even after a resumed fault.
                _ if divide_loop => e.args[..P_FLAGS as usize].iter().position(
                    |&x| matches!(ops[x as usize], Op::Bin(Bin::Sub | Bin::Add, a, _) if a == v),
                )? as u32,
                _ => return None,
            };
            // A loop counter or argument cleanup carries the new value,
            // while carry/overflow also use the old one. Invert a constant
            // add or subtract modulo 2^32.
            let Op::Bin(op @ (Bin::Sub | Bin::Add), a, b) = ops[e.args[k as usize] as usize] else {
                return None;
            };
            let Op::Const(delta) = ops[b as usize] else {
                return None;
            };
            if a != v {
                return None;
            }
            let delta = if op == Bin::Sub {
                delta
            } else {
                delta.wrapping_neg()
            };
            let name = format!("{prefix}{tag}_old{v}");
            let _ = writeln!(code, "  {name} = add i32 {prefix}_p{k}, {}", delta as i32);
            name
        } else {
            if copy.len() >= max_ops {
                return None;
            }
            match ops[v as usize] {
                Op::Bin(_, a, b) => used.extend([a, b]),
                Op::Popcnt(x) | Op::Eqz(x) => used.push(x),
                _ => return None,
            }
            copy.insert(v);
            format!("{prefix}{tag}_late{v}")
        };
        names.insert(v, name);
    }
    if copy.len() < 8 {
        return None;
    }
    for v in copy {
        let me = &names[&v];
        let x = |v| &names[&v];
        use Bin::*;
        match ops[v as usize] {
            Op::Bin(k, a, b) => {
                let op = match k {
                    Eq => "eq",
                    Ne => "ne",
                    LtU => "ult",
                    Add => "add",
                    Sub => "sub",
                    Xor => "xor",
                    Or => "or",
                    And => "and",
                    Shl if matches!(ops[b as usize], Op::Const(0..=31)) => "shl",
                    _ => return None,
                };
                let (a, b) = (x(a), x(b));
                if matches!(k, Eq | Ne | LtU) {
                    let _ = writeln!(
                        code,
                        "  {me}c = icmp {op} i32 {a}, {b}\n  {me} = zext i1 {me}c to i32"
                    );
                } else {
                    let _ = writeln!(code, "  {me} = {op} i32 {a}, {b}");
                }
            }
            Op::Eqz(a) => {
                let _ = writeln!(
                    code,
                    "  {me}c = icmp eq i32 {}, 0\n  {me} = zext i1 {me}c to i32",
                    x(a)
                );
            }
            Op::Popcnt(a) => {
                let _ = writeln!(code, "  {me} = call i32 @llvm.ctpop.i32(i32 {})", x(a));
            }
            _ => return None,
        }
    }
    let _ = writeln!(
        code,
        "  {prefix}{tag}_p{P_FLAGS} = select i1 {prefix}_back, i32 {}, i32 {prefix}_raw",
        names[&flags]
    );
    Some((code, input))
}
