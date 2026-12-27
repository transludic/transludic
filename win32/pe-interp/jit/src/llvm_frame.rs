//! The words of a function's own frame, for LLVM (facts_frame.rs finds them; deusex-web issue
//! 3098, 3044). Every guest access is off one base, `%mem`, so without this a store through any
//! pointer counts as one to every local and argument, and each is loaded again after it.
//!
//! - **Against the rest of memory** each function has an alias scope: an access to a hidden word
//!   is in it (`!alias.scope`), one through a value that is no stack address isn't
//!   (`!noalias`). The scope is of one activation. LLVM's inliner gives each copy of a body
//!   its own scopes, so a callee's accesses say nothing of its caller's frame: a callee whose
//!   own frame escapes may read its arguments, the caller's pushed words, through a pointer.
//!   That is also why this is no type in the TBAA tree, which all functions share. Calls and
//!   whatever else touches guest memory have neither mark. A scope a loop leaves and enters
//!   again would need `llvm.experimental.noalias.scope.decl`; the function's holds throughout.
//! - **Against each other** by their addresses: `[ebp-8]` and `[esp+4]` are two unrelated sums
//!   to LLVM, and `zext(r - 4)` is no known distance from `zext(r) - 32`, since the first may
//!   wrap. So a word at a known offset is always addressed off the function's `%esp` with the
//!   constant outside the 32-bit sum (`Addresses::Flat`). Behind a call that would keep `%esp`
//!   over it, so there it is off the esp the block starts with: words of such a block are told
//!   apart, and those of two blocks with a call between them needn't be.
//! - **Local slot promotion** (`Promote`, deusex-web ticket 3044): in a primary body whose locals
//!   never escape (`Frame::hides_locals`) and have no unknown-offset stack access (`!has_any`),
//!   uniform non-overlapping local slots `[entry_esp + d]` (`-4096 < d`, `d + size <= 0`) that are
//!   definitely initialized before every load and stay clear of proved callee outgoing-argument
//!   areas are promoted to LLVM entry-block `alloca`s (`%fslot_{id}`). LLVM `mem2reg` turns them
//!   into host SSA registers (x86-64/ARM64) or Wasm SSA locals (Wasm32). Cold exits, refused
//!   calls, divide errors, safepoints, unknown-arity calls and middle-body bailouts materialize
//!   live initialized slots back into guest `%mem` at `[%mem + zext(%esp + d)]`; normal returns
//!   and tail jumps with `ESP >= entry_esp` leave freed local slots unmaterialized.

use super::*;
use crate::facts::frame::{BlockScan, Frame, MidFrame, Touch};
use std::collections::{BTreeMap, BTreeSet};

/// The first number LLVM's own names for the nodes don't reach; a function's scope has its pc.
const FIRST: u32 = 64;
/// Maximum promoted local slots per function (bitmask width).
const MAX_SLOTS: usize = 64;
/// Stay strictly within one Win32 guard page of `[entry_esp]` so removing stores never skips a
/// stack guard probe.
const GUARD_PAGE: i32 = 4096;

/// One promoted local stack slot `[entry_esp + offset]` of uniform width `size` bytes.
#[derive(Clone, Copy, Debug)]
pub(super) struct LocalSlot {
    pub id: usize,
    pub offset: i32,
    pub size: u8,
    /// True if any materialization or reload point sees this slot as conditionally initialized,
    /// requiring a dynamic `i1` `%finit_{id}` flag.
    pub needs_init_flag: bool,
}

impl LocalSlot {
    pub(super) fn llvm_ty(&self) -> &'static str {
        match self.size {
            1 => "i8",
            2 => "i16",
            4 => "i32",
            8 => "i64",
            _ => unreachable!("unexpected promoted slot width {}", self.size),
        }
    }
}

/// Spill/reload masks: `(definitely_initialized, maybe_only_initialized)` bitsets over `slots`.
pub(super) type SpillMasks = (u64, u64);

/// What a promoted body must do around one `Op::Call`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct CallPlan {
    /// Materialize before calling (non-zero only for unknown-arity calls).
    pub pre_spill: SpillMasks,
    /// Reload on the normal continuation (non-zero only for unknown-arity calls where live).
    pub post_reload: SpillMasks,
    /// Materialize on `full:` (refused call) and `cold:` (abnormal return) and no-cont fallthrough.
    /// Non-zero only for proved-`arg_reach` direct calls.
    pub cold_spill: SpillMasks,
    /// When `Some(post_esp)`, `come_back` must verify `regs[ESP] == %esp + post_esp` before
    /// continuing in the promoted body (guards against stack switch / `longjmp` returning to
    /// `next` on a different activation).
    pub check_esp: Option<i32>,
}

/// What a promoted body must materialize before one `Target::Out` exit.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct ExitPlan {
    pub spill: SpillMasks,
}

/// What a promoted body must materialize/reload around one `Op::DivError`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct DivPlan {
    pub spill: SpillMasks,
    pub reload: SpillMasks,
}

/// What a promoted body must materialize/reload around one `Op::Barrier` safepoint.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct BarrierPlan {
    pub spill: SpillMasks,
    pub reload: SpillMasks,
}

/// Function-wide promotion plan for a primary register-form body.
#[derive(Clone, Debug)]
pub(super) struct Promote {
    pub slots: Vec<LocalSlot>,
    op_slot: Vec<BTreeMap<usize, usize>>,
    calls: Vec<BTreeMap<usize, CallPlan>>,
    exits: Vec<BTreeMap<usize, ExitPlan>>,
    divs: Vec<BTreeMap<usize, DivPlan>>,
    barriers: Vec<BTreeMap<usize, BarrierPlan>>,
    poll_plans: Vec<BarrierPlan>,
    enter_mid_spill: Vec<SpillMasks>,
}

/// A function's frame, as one body of it sees it.
pub(super) struct Words<'a> {
    of: &'a Frame,
    pc: u32,
    /// The esp the function was entered with is `%esp`, in these blocks.
    entry: Vec<bool>,
    /// Joined states for bodies that have at least one middle entry (`b.pc != r.pc`).
    mid: Option<MidFrame>,
    pub promote: Option<Promote>,
}

/// The accesses and promotion actions of one block, by op.
#[derive(Default)]
pub(super) struct Tags {
    marks: BTreeMap<usize, String>,
    /// Ops proved to access a non-escaping hidden frame slot (`Frame::hides`), safe for plain
    /// loads/stores even under ARM64 software TSO (`#2847` Layer 2).
    hidden: BTreeSet<usize>,
    /// The base and the distance from it.
    slots: BTreeMap<usize, (V, i32)>,
    base: String,
    promoted_slots: Vec<LocalSlot>,
    op_slot: BTreeMap<usize, usize>,
    calls: BTreeMap<usize, CallPlan>,
    exits: BTreeMap<usize, ExitPlan>,
    divs: BTreeMap<usize, DivPlan>,
    barriers: BTreeMap<usize, BarrierPlan>,
    poll_plan: BarrierPlan,
    enter_mid_spill: SpillMasks,
}

/// Whether `r` would have at least one promoted local slot in a primary register-form body.
pub(super) fn will_promote(
    of: Option<&Frame>,
    r: &Region,
    live: &[bool],
    caller_saved_abi: bool,
) -> bool {
    let Some(of) = of else {
        return false;
    };
    let no_polls = BTreeSet::new();
    Promote::build(of, r, live, &[], &[], caller_saved_abi, &no_polls).is_some()
}

fn is_mem_store(op: &Op) -> bool {
    matches!(
        op,
        Op::Store { .. }
            | Op::Store64(..)
            | Op::Store128(..)
            | Op::X87(X87::StoreF64(_))
            | Op::MaskMov { .. }
            | Op::Swap { .. }
            | Op::Locked { .. }
            | Op::CmpXchg { .. }
            | Op::CmpXchg8 { .. }
            | Op::RepStr { .. }
    )
}

/// Maximum IR ops in `mid_reached` blocks allowed for loop-driven `!mid_apart` splitting
/// (`worth_wasm_split` rules (a) and (b), H533) so duplicating huge functions into
/// `internal @tm_` cannot exceed the per-program code-size budget.
const MAX_WASM_SPLIT_MID_OPS: usize = 384;

/// Intra-region branch successors of `op`, excluding `Op::Call` continuation edges so SCCs
/// identify strictly call-free loops (including call-free inner loops nested inside outer
/// call-bearing loops).
fn next_no_call(op: &Op) -> Option<B> {
    match op {
        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => Some(e.to),
        _ => None,
    }
}

/// Strongly connected component id for each block of `r` that lies on a directed call-free cycle
/// (SCC size > 1 or self-edge), or `None` for acyclic / call-bearing-only cycles. Iterative
/// Tarjan SCC.
fn call_free_loop_sccs(r: &Region) -> Vec<Option<usize>> {
    let n = r.blocks.len();
    let succs: Vec<Vec<usize>> = r
        .blocks
        .iter()
        .map(|b| {
            b.ops
                .iter()
                .filter_map(next_no_call)
                .filter_map(|to| ((to as usize) < n).then_some(to as usize))
                .collect()
        })
        .collect();
    let mut index = 0usize;
    let mut disc = vec![0usize; n];
    let mut low = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut tarjan = Vec::new();
    let mut scc_of = vec![None; n];
    let mut next_scc = 0usize;
    let mut dfs: Vec<(usize, usize)> = Vec::new();
    for start in 0..n {
        if disc[start] != 0 {
            continue;
        }
        index += 1;
        disc[start] = index;
        low[start] = index;
        tarjan.push(start);
        on_stack[start] = true;
        dfs.push((start, 0));
        while let Some(&mut (u, ref mut ei)) = dfs.last_mut() {
            if *ei < succs[u].len() {
                let v = succs[u][*ei];
                *ei += 1;
                if disc[v] == 0 {
                    index += 1;
                    disc[v] = index;
                    low[v] = index;
                    tarjan.push(v);
                    on_stack[v] = true;
                    dfs.push((v, 0));
                } else if on_stack[v] {
                    low[u] = low[u].min(disc[v]);
                }
            } else {
                dfs.pop();
                if let Some(&(p, _)) = dfs.last() {
                    low[p] = low[p].min(low[u]);
                }
                if low[u] == disc[u] {
                    let mut comp = Vec::new();
                    while let Some(w) = tarjan.pop() {
                        on_stack[w] = false;
                        comp.push(w);
                        if w == u {
                            break;
                        }
                    }
                    if comp.len() > 1 || succs[u].contains(&u) {
                        for w in comp {
                            scc_of[w] = Some(next_scc);
                        }
                        next_scc += 1;
                    }
                }
            }
        }
    }
    scc_of
}

/// Whether a `!row.mid_apart` body (e.g. `wasm32`) should split its start (`@tr_X`) from an
/// internal middle-entry body (`internal @tm_X`) so the ordinary start path keeps full frame
/// facts (local promotion, `Touch::Slot` addressing, or `!alias.scope`/`!noalias` inside a
/// call-free loop within the `mid_ops` size budget).
pub(super) fn worth_wasm_split(
    of: Option<&Frame>,
    r: &Region,
    kept_mid: &[usize],
    live: &[bool],
    caller_saved_abi: bool,
) -> bool {
    if will_promote(of, r, live, caller_saved_abi) {
        return true;
    }
    if kept_mid.is_empty() {
        return false;
    }
    let Some(of) = of else {
        return false;
    };
    let mut entries = Vec::with_capacity(kept_mid.len() + 1);
    entries.push(body::start(r) as usize);
    entries.extend_from_slice(kept_mid);
    let Some(mid) = of.mid_frame(r, &entries) else {
        return false;
    };
    let mid_ops: usize = r
        .blocks
        .iter()
        .enumerate()
        .filter(|&(bi, _)| live.get(bi).copied().unwrap_or(false) && mid.reached(bi))
        .map(|(_, b)| b.ops.len())
        .sum();
    if mid_ops > MAX_WASM_SPLIT_MID_OPS {
        return false;
    }
    let scc_of = call_free_loop_sccs(r);
    let check_alias = of.any() && r.pc >= FIRST;
    // Per loop SCC: (has_hidden, has_other, has_store) across live mid_reached blocks.
    let mut scc_alias: BTreeMap<usize, (bool, bool, bool)> = BTreeMap::new();
    for (bi, b) in r.blocks.iter().enumerate() {
        let Some(scc) = scc_of[bi] else {
            continue;
        };
        if !live.get(bi).copied().unwrap_or(false) || !mid.reached(bi) {
            continue;
        }
        let orig = of.accesses(r, bi);
        // (a) A live mid_reached loop block loses a `Touch::Slot` with known `of.esp(b.pc)`.
        if of.esp(b.pc).is_some() {
            let orig_slots: Vec<V> = orig
                .iter()
                .filter_map(|&(v, _, t)| matches!(t, Touch::Slot(..)).then_some(v))
                .collect();
            if !orig_slots.is_empty() {
                if mid.esp(bi).is_none() {
                    return true;
                }
                let mid_accesses = mid.accesses(r, bi);
                if orig_slots.iter().any(|&v| {
                    !mid_accesses
                        .iter()
                        .any(|&(mv, _, mt)| mv == v && matches!(mt, Touch::Slot(..)))
                }) {
                    return true;
                }
            }
        }
        // (b) When `of.any() && r.pc >= FIRST`, the mid_reached loop blocks contain a hidden
        // access, a `Touch::Other`, and a memory store.
        if check_alias {
            let entry = scc_alias.entry(scc).or_default();
            for &(_, _, touch) in &orig {
                if of.hides(touch) {
                    entry.0 = true;
                } else if matches!(touch, Touch::Other) {
                    entry.1 = true;
                }
            }
            if b.ops.iter().any(is_mem_store) {
                entry.2 = true;
            }
            if entry.0 && entry.1 && entry.2 {
                return true;
            }
        }
    }
    false
}

fn promotable_access(op: &Op) -> Option<(bool, u8)> {
    match op {
        Op::Load { size, .. } if matches!(*size, 1 | 2 | 4) => Some((false, *size)),
        Op::Store { size, .. } if matches!(*size, 1 | 2 | 4) => Some((true, *size)),
        Op::Load64(_) => Some((false, 8)),
        Op::Store64(..) => Some((true, 8)),
        Op::X87(X87::LoadF64(_) | X87::Arith(_, _, FSrc::Mem64(_)) | X87::Com(FSrc::Mem64(_))) => {
            Some((false, 8))
        }
        Op::X87(X87::StoreF64(_)) => Some((true, 8)),
        _ => None,
    }
}

fn intervals_overlap(a: i32, an: i32, b: i32, bn: i32) -> bool {
    let ahi = a.saturating_add(an);
    let bhi = b.saturating_add(bn);
    a < bhi && b < ahi
}

fn mask_above(slots: &[LocalSlot], min_d: i32) -> u64 {
    let mut m = 0u64;
    for s in slots {
        if s.offset >= min_d {
            m |= 1u64 << s.id;
        }
    }
    m
}

fn mask_below_or_eq_end(slots: &[LocalSlot], call_d: i32) -> u64 {
    let mut m = 0u64;
    for s in slots {
        if s.offset.saturating_add(s.size as i32) <= call_d {
            m |= 1u64 << s.id;
        }
    }
    m
}

fn all_mask(n: usize) -> u64 {
    if n >= 64 { !0u64 } else { (1u64 << n) - 1 }
}

impl Promote {
    fn build(
        of: &Frame,
        r: &Region,
        live: &[bool],
        preserve_blocks: &[bool],
        skip_ops: &[(usize, usize)],
        caller_saved_abi: bool,
        polled: &BTreeSet<usize>,
    ) -> Option<Promote> {
        if !of.hides_locals() || of.has_any() || r.split || r.dos || r.blocks.is_empty() {
            return None;
        }
        let nb = r.blocks.len();
        let mut scans: Vec<Option<BlockScan>> = vec![None; nb];
        let mut poisoned: Vec<(i32, i32)> = Vec::new();
        // (offset, size) -> (loads, stores, ops: Vec<(bi, op_idx, is_store)>)
        let mut cands: BTreeMap<(i32, u8), (u32, u32, Vec<(usize, usize, bool)>)> = BTreeMap::new();
        for bi in 0..nb {
            if !live[bi] {
                continue;
            }
            let scan = of.scan(r, bi)?;
            if scan.stacky_mem {
                return None;
            }
            let ops = &r.blocks[bi].ops;
            let preserve = preserve_blocks.get(bi).copied().unwrap_or(false);
            for &(v, _addr, touch) in &scan.touch {
                match touch {
                    Touch::Any => return None,
                    Touch::Other => {}
                    Touch::Slot(d, n) => {
                        let hi = d.checked_add(n)?;
                        if d < 0 && hi > 0 {
                            return None;
                        }
                        if hi <= 0 {
                            let vi = v as usize;
                            let ok_op = promotable_access(&ops[vi])
                                .filter(|&(_, sz)| sz as i32 == n)
                                .filter(|_| {
                                    !preserve && d > -GUARD_PAGE && !skip_ops.contains(&(bi, vi))
                                });
                            if let Some((is_store, sz)) = ok_op {
                                let entry = cands.entry((d, sz)).or_default();
                                if is_store {
                                    entry.1 += 1;
                                } else {
                                    entry.0 += 1;
                                }
                                entry.2.push((bi, vi, is_store));
                            } else {
                                poisoned.push((d, n));
                            }
                        }
                    }
                }
            }
            scans[bi] = Some(scan);
        }
        if cands.is_empty() {
            return None;
        }
        // Uniformity: reject any candidate overlapping a poisoned range or another distinct
        // candidate interval.
        let keys: Vec<(i32, u8)> = cands.keys().copied().collect();
        let mut bad_keys: BTreeSet<(i32, u8)> = BTreeSet::new();
        for &(d, sz) in &keys {
            let n = sz as i32;
            if poisoned
                .iter()
                .any(|&(pd, pn)| intervals_overlap(d, n, pd, pn))
            {
                bad_keys.insert((d, sz));
            }
        }
        for i in 0..keys.len() {
            let (d1, s1) = keys[i];
            for &(d2, s2) in &keys[i + 1..] {
                if intervals_overlap(d1, s1 as i32, d2, s2 as i32) {
                    bad_keys.insert((d1, s1));
                    bad_keys.insert((d2, s2));
                }
            }
        }
        // Require at least 1 load and 1 store for every promoted slot (excludes store-only
        // outgoing argument pushes and load-only slots).
        for (&k, &(loads, stores, _)) in &cands {
            if loads == 0 || stores == 0 {
                bad_keys.insert(k);
            }
        }
        // Inspect every call site in live blocks: exclude outgoing argument ranges for proved
        // callees, and require known call ESP (plus known continuation ESP for open calls).
        let mut call_esps: Vec<BTreeMap<usize, i32>> = vec![BTreeMap::new(); nb];
        let mut exit_esps: Vec<BTreeMap<usize, Option<i32>>> = vec![BTreeMap::new(); nb];
        let mut div_esps: Vec<BTreeMap<usize, Option<i32>>> = vec![BTreeMap::new(); nb];
        for bi in 0..nb {
            let Some(scan) = &scans[bi] else { continue };
            let ops = &r.blocks[bi].ops;
            for &(v, esp) in &scan.op_esp {
                let vi = v as usize;
                match &ops[vi] {
                    Op::Call(c) => {
                        let call_d = esp?;
                        let info = of.call_info(c.exit.at);
                        if let Some(reach) = info.arg_reach {
                            if reach > 0 {
                                for &(d, sz) in &keys {
                                    if intervals_overlap(d, sz as i32, call_d, reach) {
                                        bad_keys.insert((d, sz));
                                    }
                                }
                            }
                        }
                        if info.closed_cleanup.is_none()
                            && let Some(to) = c.cont
                            && of.esp(r.blocks[to as usize].pc).is_none()
                        {
                            return None;
                        }
                        call_esps[bi].insert(vi, call_d);
                    }
                    Op::Br(Target::Out(_)) | Op::BrIf(_, Target::Out(_)) => {
                        exit_esps[bi].insert(vi, esp);
                    }
                    Op::DivError { .. } => {
                        div_esps[bi].insert(vi, esp);
                    }
                    _ => {}
                }
            }
        }
        let mut kept: Vec<((i32, u8), u32, Vec<(usize, usize, bool)>)> = cands
            .into_iter()
            .filter(|(k, _)| !bad_keys.contains(k))
            .map(|(k, (l, s, ops))| (k, l + s, ops))
            .collect();
        if kept.is_empty() {
            return None;
        }
        // Cap at MAX_SLOTS by access count descending, then order by offset descending
        // (-4, -8, -12, ...).
        if kept.len() > MAX_SLOTS {
            kept.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.0.cmp(&a.0.0)));
            kept.truncate(MAX_SLOTS);
        }
        kept.sort_by(|a, b| b.0.0.cmp(&a.0.0));
        let mut cand_slots: Vec<LocalSlot> = kept
            .iter()
            .enumerate()
            .map(|(id, &((offset, size), _, _))| LocalSlot {
                id,
                offset,
                size,
                needs_init_flag: false,
            })
            .collect();
        let mut cand_op_slot: Vec<BTreeMap<usize, (usize, bool)>> = vec![BTreeMap::new(); nb];
        let mut cand_accesses: Vec<u32> = Vec::with_capacity(kept.len());
        for (id, (_, cnt, ops)) in kept.into_iter().enumerate() {
            cand_accesses.push(cnt);
            for (bi, vi, is_store) in ops {
                cand_op_slot[bi].insert(vi, (id, is_store));
            }
        }
        let entry_b = body::start(r) as usize;
        if !live.get(entry_b).copied().unwrap_or(false) {
            return None;
        }
        // Forward dataflow: definitely-initialized (`def_in`) and may-initialized (`may_in`),
        // disqualifying any slot with a possible read-before-write.
        let full = all_mask(cand_slots.len());
        let mut reached = vec![false; nb];
        let mut def_in = vec![full; nb];
        let mut may_in = vec![0u64; nb];
        reached[entry_b] = true;
        def_in[entry_b] = 0;
        let mut work = vec![entry_b];
        while let Some(bi) = work.pop() {
            let mut cur_def = def_in[bi];
            let mut cur_may = may_in[bi];
            let ops = &r.blocks[bi].ops;
            for (vi, op) in ops.iter().enumerate() {
                if let Some(&(id, true)) = cand_op_slot[bi].get(&vi) {
                    cur_def |= 1u64 << id;
                    cur_may |= 1u64 << id;
                }
                match op {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        let to = e.to as usize;
                        if live[to] {
                            let nd = if reached[to] {
                                def_in[to] & cur_def
                            } else {
                                cur_def
                            };
                            let nm = may_in[to] | cur_may;
                            if !reached[to] || nd != def_in[to] || nm != may_in[to] {
                                reached[to] = true;
                                def_in[to] = nd;
                                may_in[to] = nm;
                                work.push(to);
                            }
                        }
                    }
                    Op::Call(c) => {
                        let call_d = call_esps[bi][&vi];
                        let below = mask_below_or_eq_end(&cand_slots, call_d);
                        let after_def = cur_def & !below;
                        let after_may = cur_may & !below;
                        if let Some(to) = c.cont {
                            let to = to as usize;
                            if live[to] {
                                let nd = if reached[to] {
                                    def_in[to] & after_def
                                } else {
                                    after_def
                                };
                                let nm = may_in[to] | after_may;
                                if !reached[to] || nd != def_in[to] || nm != may_in[to] {
                                    reached[to] = true;
                                    def_in[to] = nd;
                                    may_in[to] = nm;
                                    work.push(to);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        // Disqualify any slot with a load where it is not definitely initialized (including any
        // load in a block unreachable from entry_b).
        let mut active = full;
        for bi in 0..nb {
            if !live[bi] {
                continue;
            }
            if !reached[bi] {
                for &(id, is_store) in cand_op_slot[bi].values() {
                    if !is_store {
                        active &= !(1u64 << id);
                    }
                }
                continue;
            }
            let mut cur_def = def_in[bi];
            for (vi, _) in r.blocks[bi].ops.iter().enumerate() {
                if let Some(&(id, is_store)) = cand_op_slot[bi].get(&vi) {
                    if is_store {
                        cur_def |= 1u64 << id;
                    } else if cur_def & (1u64 << id) == 0 {
                        active &= !(1u64 << id);
                    }
                }
            }
        }
        if active == 0 {
            return None;
        }
        // Backward liveness: which slots may be read on any path starting at block `bi` before
        // being overwritten or killed by a call below them.
        let mut live_in = vec![0u64; nb];
        let mut changed = true;
        while std::mem::take(&mut changed) {
            for bi in (0..nb).rev() {
                if !live[bi] {
                    continue;
                }
                let mut cur = 0u64;
                let ops = &r.blocks[bi].ops;
                for (vi, op) in ops.iter().enumerate().rev() {
                    match op {
                        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                            let to = e.to as usize;
                            if live[to] {
                                cur |= live_in[to];
                            }
                        }
                        Op::Call(c) => {
                            let call_d = call_esps[bi][&vi];
                            let below = mask_below_or_eq_end(&cand_slots, call_d);
                            if let Some(to) = c.cont
                                && live[to as usize]
                            {
                                cur |= live_in[to as usize] & !below;
                            }
                        }
                        _ => {}
                    }
                    if let Some(&(id, is_store)) = cand_op_slot[bi].get(&vi)
                        && active & (1u64 << id) != 0
                    {
                        if is_store {
                            cur &= !(1u64 << id);
                        } else {
                            cur |= 1u64 << id;
                        }
                    }
                }
                if cur != live_in[bi] {
                    live_in[bi] = cur;
                    changed = true;
                }
            }
        }
        // Profitability check (PERF-GAP.design-07 §2): reject any slot whose hot unknown-call
        // spill/reload cost or repeated cold-exit materializations exceed its own saved uses.
        // On caller-saved register ABIs (`x86_regcallcc "no_callee_saved_registers"` /
        // `preserve_nonecc`), a slot live across a call must still be spilled/reloaded on the
        // host stack across the call, so promoting a 2-access save/restore (1 push + 1 pop)
        // across a call saves zero memory traffic while adding cold materialization code; on
        // Wasm32, locals survive calls natively with zero spills.
        let mut unknown_cost = vec![0u32; cand_slots.len()];
        let mut exit_mats = vec![0u32; cand_slots.len()];
        let mut has_call_cold = 0u64;
        let mut live_across_call = 0u64;
        for bi in 0..nb {
            if !live[bi] || !reached[bi] {
                continue;
            }
            let mut cur_may = may_in[bi] & active;
            for (vi, op) in r.blocks[bi].ops.iter().enumerate() {
                if let Some(&(id, true)) = cand_op_slot[bi].get(&vi)
                    && active & (1u64 << id) != 0
                {
                    cur_may |= 1u64 << id;
                }
                match op {
                    Op::Call(c) => {
                        let call_d = call_esps[bi][&vi];
                        let info = of.call_info(c.exit.at);
                        let above = mask_above(&cand_slots, call_d);
                        if let Some(to) = c.cont {
                            live_across_call |= cur_may & above & live_in[to as usize];
                        }
                        if let Some(reach) = info.arg_reach {
                            let cold_above = mask_above(&cand_slots, call_d.saturating_add(reach));
                            has_call_cold |= cur_may & cold_above;
                        } else {
                            let pre = cur_may & above;
                            let post = c.cont.map_or(0, |to| pre & live_in[to as usize]);
                            for id in 0..cand_slots.len() {
                                if pre & (1u64 << id) != 0 {
                                    unknown_cost[id] += 1;
                                }
                                if post & (1u64 << id) != 0 {
                                    unknown_cost[id] += 1;
                                }
                            }
                        }
                    }
                    Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => {
                        let esp = exit_esps[bi].get(&vi).copied().flatten();
                        let above = match (x.kind, esp) {
                            (EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK, Some(e)) if e >= 0 => 0,
                            (_, Some(e)) => mask_above(&cand_slots, e),
                            (_, None) => full,
                        };
                        let m = cur_may & above;
                        for id in 0..cand_slots.len() {
                            if m & (1u64 << id) != 0 {
                                exit_mats[id] += 1;
                            }
                        }
                    }
                    Op::DivError { .. } => {
                        let esp = div_esps[bi].get(&vi).copied().flatten();
                        let above = esp.map_or(full, |e| mask_above(&cand_slots, e));
                        let m = cur_may & above;
                        for id in 0..cand_slots.len() {
                            if m & (1u64 << id) != 0 {
                                exit_mats[id] += 2;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        for id in 0..cand_slots.len() {
            let bit = 1u64 << id;
            if active & bit != 0 {
                // One shared call-cold block per function costs 1 cold store per slot.
                let cold_cost = exit_mats[id] + u32::from(has_call_cold & bit != 0);
                let spans_call = live_across_call & bit != 0;
                let too_costly = if caller_saved_abi {
                    (spans_call && cand_accesses[id] <= 2)
                        || (unknown_cost[id] > 0 && unknown_cost[id] * 2 + 4 > cand_accesses[id])
                        || (cold_cost > 0 && cold_cost * 2 >= cand_accesses[id])
                } else {
                    unknown_cost[id] >= cand_accesses[id] || cold_cost > cand_accesses[id]
                };
                if too_costly {
                    active &= !bit;
                }
            }
        }
        if active == 0 {
            return None;
        }
        // Compact surviving slots to contiguous ids 0..final_slots.len().
        let mut old_to_new: Vec<Option<usize>> = vec![None; cand_slots.len()];
        let mut slots: Vec<LocalSlot> = Vec::new();
        for s in cand_slots.drain(..) {
            if active & (1u64 << s.id) != 0 {
                let nid = slots.len();
                old_to_new[s.id] = Some(nid);
                slots.push(LocalSlot {
                    id: nid,
                    offset: s.offset,
                    size: s.size,
                    needs_init_flag: false,
                });
            }
        }
        let remap = |m: u64| -> u64 {
            let mut out = 0u64;
            for (old, &new) in old_to_new.iter().enumerate() {
                if let Some(nid) = new
                    && m & (1u64 << old) != 0
                {
                    out |= 1u64 << nid;
                }
            }
            out
        };
        let mut op_slot: Vec<BTreeMap<usize, usize>> = vec![BTreeMap::new(); nb];
        let mut op_is_store: Vec<BTreeMap<usize, (usize, bool)>> = vec![BTreeMap::new(); nb];
        for bi in 0..nb {
            for (&vi, &(old, is_store)) in &cand_op_slot[bi] {
                if let Some(nid) = old_to_new[old] {
                    op_slot[bi].insert(vi, nid);
                    op_is_store[bi].insert(vi, (nid, is_store));
                }
            }
        }
        // Reachability of any promoted op from each block `bi` (for `check_esp` at open calls).
        let mut any_after: Vec<bool> = (0..nb)
            .map(|bi| live[bi] && !op_slot[bi].is_empty())
            .collect();
        let mut changed = true;
        while std::mem::take(&mut changed) {
            for bi in 0..nb {
                if !live[bi] || any_after[bi] {
                    continue;
                }
                let reaches = r.blocks[bi].ops.iter().any(|op| match op {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        any_after[e.to as usize]
                    }
                    Op::Call(c) => c.cont.is_some_and(|to| any_after[to as usize]),
                    _ => false,
                });
                if reaches {
                    any_after[bi] = true;
                    changed = true;
                }
            }
        }
        // Build exact per-op spill/reload plans.
        let mut calls: Vec<BTreeMap<usize, CallPlan>> = vec![BTreeMap::new(); nb];
        let mut exits: Vec<BTreeMap<usize, ExitPlan>> = vec![BTreeMap::new(); nb];
        let mut divs: Vec<BTreeMap<usize, DivPlan>> = vec![BTreeMap::new(); nb];
        let mut barriers: Vec<BTreeMap<usize, BarrierPlan>> = vec![BTreeMap::new(); nb];
        let mut poll_plans: Vec<BarrierPlan> = vec![BarrierPlan::default(); nb];
        let mut enter_mid_spill: Vec<SpillMasks> = vec![(0, 0); nb];
        let full_new = all_mask(slots.len());
        let mut any_maybe = 0u64;
        let mut note = |m: SpillMasks| -> SpillMasks {
            any_maybe |= m.1;
            m
        };
        for bi in 0..nb {
            if !live[bi] || !reached[bi] {
                continue;
            }
            let init_def = remap(def_in[bi]);
            let init_may = remap(may_in[bi]);
            let mut cur_def = init_def;
            let mut cur_may = init_may;
            let block_above = of
                .esp(r.blocks[bi].pc)
                .map_or(full_new, |e| mask_above(&slots, e));
            if polled.contains(&bi) {
                let spill = note((init_def & block_above, (init_may & !init_def) & block_above));
                let lm = remap(live_in[bi]) & block_above;
                let reload = note((init_def & lm, (init_may & !init_def) & lm));
                poll_plans[bi] = BarrierPlan { spill, reload };
            }
            for (vi, op) in r.blocks[bi].ops.iter().enumerate() {
                if let Some(&(nid, true)) = op_is_store[bi].get(&vi) {
                    cur_def |= 1u64 << nid;
                    cur_may |= 1u64 << nid;
                }
                match op {
                    Op::Call(c) => {
                        let call_d = call_esps[bi][&vi];
                        let info = of.call_info(c.exit.at);
                        let above = mask_above(&slots, call_d);
                        let (pre_spill, post_reload, cold_spill) =
                            if let Some(reach) = info.arg_reach {
                                let cold_above = mask_above(&slots, call_d.saturating_add(reach));
                                let cold =
                                    note((cur_def & cold_above, (cur_may & !cur_def) & cold_above));
                                ((0, 0), (0, 0), cold)
                            } else {
                                let pre = note((cur_def & above, (cur_may & !cur_def) & above));
                                let post = if let Some(to) = c.cont {
                                    let lm = remap(live_in[to as usize]) & above;
                                    note((cur_def & lm, (cur_may & !cur_def) & lm))
                                } else {
                                    (0, 0)
                                };
                                (pre, post, (0, 0))
                            };
                        let check_esp = if info.closed_cleanup.is_none()
                            && let Some(to) = c.cont
                            && any_after[to as usize]
                        {
                            of.esp(r.blocks[to as usize].pc)
                        } else {
                            None
                        };
                        calls[bi].insert(
                            vi,
                            CallPlan {
                                pre_spill,
                                post_reload,
                                cold_spill,
                                check_esp,
                            },
                        );
                    }
                    Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) => {
                        let esp = exit_esps[bi].get(&vi).copied().flatten();
                        let above = match (x.kind, esp) {
                            (EXIT_RET | EXIT_JUMP | EXIT_NEXT | EXIT_CHUNK, Some(e)) if e >= 0 => 0,
                            (_, Some(e)) => mask_above(&slots, e),
                            (_, None) => full_new,
                        };
                        let spill = note((cur_def & above, (cur_may & !cur_def) & above));
                        exits[bi].insert(vi, ExitPlan { spill });
                    }
                    Op::DivError { .. } => {
                        let esp = div_esps[bi].get(&vi).copied().flatten();
                        let above = esp.map_or(full_new, |e| mask_above(&slots, e));
                        let m = note((cur_def & above, (cur_may & !cur_def) & above));
                        divs[bi].insert(
                            vi,
                            DivPlan {
                                spill: m,
                                reload: m,
                            },
                        );
                    }
                    Op::Barrier if !polled.contains(&bi) => {
                        let m = note((cur_def & block_above, (cur_may & !cur_def) & block_above));
                        barriers[bi].insert(
                            vi,
                            BarrierPlan {
                                spill: m,
                                reload: m,
                            },
                        );
                    }
                    _ => {}
                }
            }
            enter_mid_spill[bi] =
                note((init_def & block_above, (cur_may & !init_def) & block_above));
        }
        for s in &mut slots {
            s.needs_init_flag = (any_maybe & (1u64 << s.id)) != 0;
        }
        Some(Promote {
            slots,
            op_slot,
            calls,
            exits,
            divs,
            barriers,
            poll_plans,
            enter_mid_spill,
        })
    }

    /// Entry-block LLVM `alloca` declarations for all promoted slots (and init flags where needed).
    pub(super) fn allocas(&self) -> String {
        let mut s = String::new();
        for slot in &self.slots {
            let _ = writeln!(
                s,
                "  %fslot_{} = alloca {}, align {}",
                slot.id,
                slot.llvm_ty(),
                slot.size
            );
            if slot.needs_init_flag {
                let _ = writeln!(
                    s,
                    "  %finit_{} = alloca i1, align 1\n  store i1 false, ptr %finit_{}, align 1",
                    slot.id, slot.id
                );
            }
        }
        s
    }
}

impl<'a> Words<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        of: &'a Frame,
        r: &Region,
        middle: bool,
        entries: &[usize],
        bodies_form: bool,
        caller_saved_abi: bool,
        live: &[bool],
        preserve_blocks: &[bool],
        skip_ops: &[(usize, usize)],
        polled: &BTreeSet<usize>,
    ) -> Words<'a> {
        let mid = of.mid_frame(r, entries);
        // Everything a call or middle entry may come before.
        let mut entry: Vec<bool> = (0..r.blocks.len())
            .map(|bi| !middle && !mid.as_ref().is_some_and(|m| m.reached(bi)))
            .collect();
        let mut todo: Vec<B> = (r.blocks.iter())
            .filter_map(|b| match b.ops.last() {
                Some(Op::Call(c)) => c.cont,
                _ => None,
            })
            .collect();
        while let Some(b) = todo.pop() {
            if std::mem::replace(&mut entry[b as usize], false) {
                todo.extend(r.blocks[b as usize].ops.iter().flat_map(next));
            }
        }
        let promote = if bodies_form && !middle && mid.is_none() {
            Promote::build(
                of,
                r,
                live,
                preserve_blocks,
                skip_ops,
                caller_saved_abi,
                polled,
            )
        } else {
            None
        };
        Words {
            of,
            pc: r.pc,
            entry,
            mid,
            promote,
        }
    }

    pub(super) fn tags(&self, r: &Region, bi: usize) -> Tags {
        let mut t = Tags::default();
        let mid_reached = self.mid.as_ref().is_some_and(|m| m.reached(bi));
        let below = if self.entry[bi] {
            t.base = "%esp".into();
            Some(0)
        } else {
            t.base = format!("%b{bi}_p{P_ESP}");
            if mid_reached {
                self.mid.as_ref().and_then(|m| m.esp(bi))
            } else {
                self.of.esp(r.blocks[bi].pc)
            }
        };
        let accesses = if mid_reached {
            self.mid
                .as_ref()
                .map_or_else(Vec::new, |m| m.accesses(r, bi))
        } else {
            self.of.accesses(r, bi)
        };
        for (v, addr, touch) in accesses {
            let v = v as usize;
            if let (Touch::Slot(d, _), Some(e)) = (touch, below) {
                t.slots.insert(v, (addr, d.wrapping_sub(e)));
            }
            // A block reachable from a middle entry may be entered with a shifted `esp` or from
            // another activation, so ordinary-path zone/alias proofs (`LOCALS` vs `ARGS`,
            // `!alias.scope`, `!noalias`, TSO `hidden`) do not hold there.
            if mid_reached {
                continue;
            }
            if self.of.hides(touch) {
                t.hidden.insert(v);
            }
            let mark = match touch {
                _ if !self.of.any() || self.pc < FIRST => continue,
                _ if self.of.hides(touch) => "alias.scope",
                Touch::Other => "noalias",
                _ => continue,
            };
            t.marks.insert(v, format!(", !{mark} !{{!{}}}", self.pc));
        }
        if let Some(p) = &self.promote {
            t.promoted_slots = p.slots.clone();
            t.op_slot = p.op_slot[bi].clone();
            t.calls = p.calls[bi].clone();
            t.exits = p.exits[bi].clone();
            t.divs = p.divs[bi].clone();
            t.barriers = p.barriers[bi].clone();
            t.poll_plan = p.poll_plans[bi];
            t.enter_mid_spill = p.enter_mid_spill[bi];
        }
        t
    }
}

impl Tags {
    /// What the access at op `v` says besides its type.
    pub(super) fn of(&self, v: usize) -> String {
        self.marks.get(&v).cloned().unwrap_or_default()
    }

    /// Whether op `v` accesses a non-escaping hidden frame slot (`Frame::hides`).
    pub(super) fn is_hidden(&self, v: usize) -> bool {
        self.hidden.contains(&v)
    }

    /// Where the address `addr` of the access at op `v` is, if that is a word of the frame.
    pub(super) fn slot(&self, v: usize, addr: V) -> Option<(&str, i32)> {
        let &(a, d) = self.slots.get(&v)?;
        (a == addr).then_some((self.base.as_str(), d))
    }

    /// Whether this function has any promoted local slots.
    pub(super) fn has_promoted(&self) -> bool {
        !self.promoted_slots.is_empty()
    }

    /// All promoted slots of this function.
    pub(super) fn promoted_slots(&self) -> &[LocalSlot] {
        &self.promoted_slots
    }

    /// The promoted local slot for op `v`, if promoted.
    pub(super) fn promoted(&self, v: usize) -> Option<LocalSlot> {
        let &id = self.op_slot.get(&v)?;
        Some(self.promoted_slots[id])
    }

    pub(super) fn call_plan(&self, v: usize) -> CallPlan {
        self.calls.get(&v).copied().unwrap_or_default()
    }

    pub(super) fn exit_plan(&self, v: usize) -> ExitPlan {
        self.exits.get(&v).copied().unwrap_or_default()
    }

    pub(super) fn div_plan(&self, v: usize) -> DivPlan {
        self.divs.get(&v).copied().unwrap_or_default()
    }

    pub(super) fn barrier_plan(&self, v: usize) -> BarrierPlan {
        self.barriers.get(&v).copied().unwrap_or_default()
    }

    pub(super) fn poll_plan(&self) -> BarrierPlan {
        self.poll_plan
    }

    pub(super) fn enter_mid_spill(&self) -> SpillMasks {
        self.enter_mid_spill
    }
}

/// Emit materialization (alloca -> guest `%mem`) or reload (guest `%mem` -> alloca) for the
/// selected slots in `masks`. Updates `cur` when conditional init-flag branches are emitted.
/// Under `Addresses::Flat`, computes `base = %mem + zext(%esp)` once and addresses each slot by
/// a constant offset off `base` (folding disp8 directly into host load/store instructions).
/// Under `Addresses::Folded`, masks each slot's effective address with `FOLD_MASK` (`0x1fff_ffff`).
pub(super) fn emit_transfer(
    body: &mut String,
    cur: &mut String,
    slots: &[LocalSlot],
    masks: SpillMasks,
    reload: bool,
    addresses: super::Addresses,
    tag: &str,
) {
    let (def_m, may_m) = masks;
    let both = def_m | may_m;
    if both == 0 {
        return;
    }
    let flat = addresses == super::Addresses::Flat;
    let folded = addresses.is_folded();
    if flat {
        let _ = writeln!(
            body,
            "  %{tag}_ez = zext i32 %esp to i64\n  %{tag}_eb = getelementptr i8, ptr %mem, i64 %{tag}_ez"
        );
    }
    for slot in slots {
        let bit = 1u64 << slot.id;
        if both & bit == 0 {
            continue;
        }
        let cond = may_m & bit != 0;
        let t = format!("{tag}_s{}", slot.id);
        let ty = slot.llvm_ty();
        let al = slot.size;
        if cond {
            let _ = writeln!(
                body,
                "  %{t}ok = load i1, ptr %finit_{}, align 1\n  br i1 %{t}ok, label %{t}do, label %{t}no\n{t}do:",
                slot.id
            );
        }
        if flat {
            let _ = writeln!(
                body,
                "  %{t}p = getelementptr i8, ptr %{tag}_eb, i64 {}",
                slot.offset
            );
        } else if folded {
            let mask = super::ranges::FOLD_MASK;
            let _ = writeln!(
                body,
                "  %{t}a = add i32 %esp, {}\n  %{t}f = and i32 %{t}a, {mask}\n  %{t}z = zext i32 %{t}f to i64\n  %{t}p = getelementptr i8, ptr %mem, i64 %{t}z",
                slot.offset
            );
        } else {
            let _ = writeln!(
                body,
                "  %{t}a = add i32 %esp, {}\n  %{t}z = zext i32 %{t}a to i64\n  %{t}p = getelementptr i8, ptr %mem, i64 %{t}z",
                slot.offset
            );
        }
        if reload {
            let _ = writeln!(
                body,
                "  %{t}v = load {ty}, ptr %{t}p, align 1, !tbaa !4\n  store {ty} %{t}v, ptr %fslot_{}, align {al}",
                slot.id
            );
        } else {
            let _ = writeln!(
                body,
                "  %{t}v = load {ty}, ptr %fslot_{}, align {al}\n  store {ty} %{t}v, ptr %{t}p, align 1, !tbaa !4",
                slot.id
            );
        }
        if cond {
            let _ = writeln!(body, "  br label %{t}no\n{t}no:");
            *cur = format!("{t}no");
        }
    }
}

/// The blocks an op goes on to in the region.
fn next(op: &Op) -> Vec<B> {
    match op {
        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => vec![e.to],
        Op::Call(c) => c.cont.into_iter().collect(),
        _ => vec![],
    }
}

/// The definitions of the scopes `text` names.
pub(super) fn scopes(text: &str) -> String {
    let used: BTreeSet<u32> = ["!alias.scope !{!", "!noalias !{!"]
        .iter()
        .flat_map(|m| text.split(m).skip(1))
        .filter_map(|t| t.split_once('}')?.0.parse().ok())
        .filter(|&n| n >= FIRST)
        .collect();
    let mut s = String::new();
    if !used.is_empty() {
        s += "!28 = distinct !{!28}\n";
    }
    for n in used {
        let _ = writeln!(s, "!{n} = distinct !{{!{n}, !28}}");
    }
    s
}
