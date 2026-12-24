//! Guest addresses are computed modulo 2^32. Share the host pointer only
//! where the guest additions are proved not to cross zero.
use super::*;
use std::collections::{BTreeMap, HashSet};

/// Peel constant displacements in the same wrapping arithmetic as the guest.
pub(super) fn base_offset(ops: &[Op], mut v: V) -> (V, i32) {
    let mut offset = 0i32;
    while let Op::Bin(op @ (Bin::Add | Bin::Sub), base, c) = ops[v as usize]
        && let Op::Const(n) = ops[c as usize]
    {
        offset = if op == Bin::Add {
            offset.wrapping_add(n as i32)
        } else {
            offset.wrapping_sub(n as i32)
        };
        v = base;
    }
    (v, offset)
}

/// A block parameter and an i32 displacement. Ignore dynamic indices
/// and non-affine terms.
pub(super) fn displacement(ops: &[Op], v: V) -> Option<(u32, i32)> {
    let (base, offset) = base_offset(ops, v);
    let Op::Param(k) = ops[base as usize] else {
        return None;
    };
    Some((k, offset))
}

/// The largest constant, of either sign, that Addresses::Flat adds outside
/// the 32-bit sum. The runtime reserves NATIVE_GUARD bytes on both sides of
/// the guest's 4 GiB; 64 of them are for the widest access.
pub(super) const FLAT_MAX: i32 = (64 << 10) - 64;
const _: () = assert!(FLAT_MAX as usize + 64 <= runtime::NATIVE_GUARD);

/// Addresses::Checked: the wrapping and the flat index of one access.
const ADDR_SAME: &str =
    "define internal void @tcir_addr_same(i64 %wrapping, i64 %flat) alwaysinline {
  %same = icmp eq i64 %wrapping, %flat
  br i1 %same, label %ok, label %differ
differ:
  call void @llvm.trap()
  unreachable
ok:
  ret void
}";

/// What a flat address widens: a value, or the 32-bit sum of it and a
/// second one shifted left (an index and its scale).
pub(super) type Root = (V, Option<(V, u32)>);

/// A guest address as a root and a constant, modulo 2^32. The constant
/// includes those under either operand of the outermost sum, where
/// `[base + index * scale + c]` keeps its own: (base + c) + index * scale.
/// The index is named by its operand and shift: each instruction scales
/// it anew, and their roots are one.
pub(super) fn root_offset(ops: &[Op], addr: V) -> (Root, i32) {
    let (v, c) = base_offset(ops, addr);
    let Op::Bin(Bin::Add, l, r) = ops[v as usize] else {
        return ((v, None), c);
    };
    let ((l, cl), (r, cr)) = (base_offset(ops, l), base_offset(ops, r));
    let scaled = |v: V| match ops[v as usize] {
        Op::Bin(Bin::Shl, x, n) => match ops[n as usize] {
            Op::Const(n @ 1..=3) => Some((x, n)),
            _ => None,
        },
        _ => None,
    };
    let constant = |v: V| matches!(ops[v as usize], Op::Const(_));
    if constant(l) || constant(r) {
        return ((v, None), c);
    }
    let c = c.wrapping_add(cl).wrapping_add(cr);
    match (scaled(l), scaled(r)) {
        (Some(index), None) => ((r, Some(index)), c),
        (_, index) => ((l, Some(index.unwrap_or((r, 0)))), c),
    }
}

/// A block's addresses that keep the wrapping form (neighbours_apart).
pub(super) type Apart = HashSet<(Root, i32)>;

/// The register values an op hands on: to the state struct (an exit, a
/// call, a fallback) or to another block's parameters.
fn states(op: &Op) -> Vec<&[V; NP]> {
    fn target(t: &Target) -> Vec<&[V; NP]> {
        match t {
            Target::Block(e) => {
                let mut v = vec![&e.args];
                v.extend(e.poll.as_deref().map(|x| &x.state));
                v
            }
            Target::Out(x) => vec![&x.state],
        }
    }
    match op {
        Op::Fallback { state, .. } | Op::Ext { state, .. } => vec![state],
        Op::BrIf(_, t) | Op::Br(t) => target(t),
        Op::Call(c) => vec![&c.exit.state],
        _ => Vec::new(),
    }
}

/// The register struct and the guest stack hold the same pairs of words:
/// `push esi; push edi` stores two neighbouring registers to neighbouring
/// guest words, `pop edi; pop esi` (or arguments read back before a call)
/// loads them again. Each is two 4-byte loads feeding two 4-byte stores,
/// one side in the struct and one in guest memory. Where LLVM can prove
/// both sides adjacent, its SLP vectorizer makes them one 8-byte load and
/// one 8-byte store. The words it loads were written as two 4-byte stores
/// a moment before (the pushes of the prologue or of the caller; the
/// caller's stores to the struct before the call), so the wide load can't
/// be forwarded from the store buffer and waits for both to retire: about
/// a dozen cycles at every call or return. The struct's fields are always
/// adjacent; the flat form is what lets LLVM see the guest words as
/// adjacent too. So one address of each such pair keeps the wrapping form
/// (for every access of the block to it: a store and a load of one word
/// stay one expression):
///  - two registers that are neighbours in the struct, handed on by the
///    block as unchanged 4-byte loads of neighbouring words;
///  - the incoming values of two such registers stored to neighbouring
///    words.
/// Only a choice of form; either is right for any address.
pub(super) fn neighbours_apart(b: &Block) -> Apart {
    type At = (Root, i32);
    let pair = |(r0, c0): At, (r1, c1): At| {
        (r0 == r1 && c0.wrapping_sub(c1).unsigned_abs() == 4).then(|| (r0, c0.min(c1), c0.max(c1)))
    };
    let mut pairs = Vec::new();
    let word = |v: V| match b.ops[v as usize] {
        Op::Load { size: 4, addr, .. } => Some(root_offset(&b.ops, addr)),
        _ => None,
    };
    for state in b.ops.iter().flat_map(states) {
        // The eight registers; the flags word after them is no reload.
        for w in state[..8].windows(2) {
            if let (Some(at0), Some(at1)) = (word(w[0]), word(w[1])) {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    let pushed: Vec<(u32, At)> = b
        .ops
        .iter()
        .filter_map(|op| match *op {
            Op::Store { size: 4, addr, val } => match b.ops[val as usize] {
                Op::Param(k) if k < 8 => Some((k, root_offset(&b.ops, addr))),
                _ => None,
            },
            _ => None,
        })
        .collect();
    for (i, &(k0, at0)) in pushed.iter().enumerate() {
        for &(k1, at1) in &pushed[i + 1..] {
            if k0.abs_diff(k1) == 1 {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    // A run of neighbours (three pops) needs only every second one.
    pairs.sort_unstable_by_key(|&(_, lo, _)| lo);
    let mut apart = Apart::new();
    for (root, lo, hi) in pairs {
        if !apart.contains(&(root, lo)) {
            apart.insert((root, hi));
        }
    }
    apart
}

/// A loop follows a link and retains the successor in a field or
/// a register. Predict that value to shorten the next dependent load
/// chain. Arbitrary dispatch entries and aliasing stores require both
/// the original guest load and the exact equality check.
#[derive(Clone, Copy)]
pub(super) struct Link {
    pub load: usize,
    source: Prediction,
}

#[derive(Clone, Copy)]
enum Prediction {
    Store(usize),
    Register(usize),
}

impl Link {
    pub(super) fn store(self) -> Option<usize> {
        match self.source {
            Prediction::Store(i) => Some(i),
            Prediction::Register(_) => None,
        }
    }
}

pub(super) fn link(r: &Region, bi: usize) -> Option<Link> {
    let ops = &r.blocks[bi].ops;
    if ops.len() > 128 {
        return None;
    }
    let mut access = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, Op::Load { .. } | Op::Store { .. }));
    let (load, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let field = displacement(ops, *addr)?;
    let (next, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let (base, offset) = base_offset(ops, *addr);
    if base as usize != load {
        return None;
    }
    // A traversal can read the next link to test for the end, then
    // carry both that address and its contents around the loop.
    // Predict from the saved register if they reach this load again.
    // The comparison still catches incoming dispatch, a changed
    // pointer and writes through aliases between the two loads.
    let reg = field.0 as usize;
    for op in ops {
        if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
            && (bi.saturating_sub(1)..=bi).contains(&(e.to as usize))
            && base_offset(ops, e.args[reg]) == (base, offset.wrapping_sub(field.1))
            && let Some(k) = e.args[..P_FLAGS as usize]
                .iter()
                .position(|&v| v as usize == next)
        {
            let middle = &r.blocks[e.to as usize];
            if e.to as usize == bi || middle.ops.iter().any(|op| {
                matches!(op, Op::Br(Target::Block(out)) | Op::BrIf(_, Target::Block(out))
                    if out.to as usize == bi && changed_args(middle, &out.args) & ((1 << reg) | (1 << k)) == 0)
            }) {
                return Some(Link { load, source: Prediction::Register(k) });
            }
        }
    }
    let (store, _) = access.find(|&(_, op)| {
        matches!(op, Op::Store { addr, size: 4, val }
            if displacement(ops, *addr) == Some(field) && *val as usize == next)
    })?;
    // Profitability only. A nearby backedge with the same base is
    // likely to reload this pointer. Dispatch can still enter anywhere.
    for (i, b) in r.blocks.iter().enumerate().skip(bi).take(4) {
        for op in &b.ops {
            if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
                && (i.saturating_sub(3)..=bi).contains(&(e.to as usize))
                && matches!(b.ops[e.args[field.0 as usize] as usize], Op::Param(n) if n == field.0)
            {
                return Some(Link {
                    load,
                    source: Prediction::Store(store),
                });
            }
        }
    }
    None
}

impl Lx<'_> {
    pub(super) fn predict_link(&mut self, me: &str, link: Link) {
        let miss = self.fresh("changed");
        let ready = self.fresh("linked");
        let from = self.cur.clone();
        let guess = match link.source {
            Prediction::Register(k) => format!("%b{}_p{k}", self.bi),
            Prediction::Store(_) => {
                let _ = writeln!(
                    self.body,
                    "  {me}guess = load i32, ptr %b{}_link, align 4",
                    self.bi
                );
                format!("{me}guess")
            }
        };
        let _ = writeln!(
            self.body,
            "  {me}hit = icmp eq i32 {me}l, {guess}
  br i1 {me}hit, label %{ready}, label %{miss}, !prof !5"
        );
        self.label(miss.clone());
        let _ = writeln!(self.body, "  br label %{ready}");
        self.label(ready);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {guess}, %{from} ], [ {me}l, %{miss} ]"
        );
    }
}

/// Return the one edge worth fully unrolling in a single-entry copy.
pub(super) fn lookup_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    byte_lookup_loop(r, entry)
        .map(|i| (i, i))
        .or_else(|| indexed_loop(r, entry))
}

/// A branchy loop over a small, fixed set of dword addresses. Arbitrary
/// resume entries obscure the initial index and introduce side entries
/// into the loop. In the primary copy LLVM can fold each address into
/// its memory operand. No memory is assumed disjoint or reordered here.
fn indexed_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    let edges = || {
        r.blocks.iter().enumerate().flat_map(|(i, b)| {
            b.ops.iter().filter_map(move |op| match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => Some((i, e)),
                _ => None,
            })
        })
    };
    for (latch, block) in r.blocks.iter().enumerate() {
        for op in &block.ops {
            let Op::BrIf(c, Target::Block(back)) = op else {
                continue;
            };
            let head = back.to as usize;
            if head >= latch || (head..=latch).contains(&entry) || back.poll.is_some() {
                continue;
            }
            let Op::Bin(cmp @ (Bin::GtS | Bin::LtS | Bin::Ne), next, limit) =
                block.ops[*c as usize]
            else {
                continue;
            };
            let (Some((reg, step)), Op::Const(end)) =
                (displacement(&block.ops, next), &block.ops[limit as usize])
            else {
                continue;
            };
            let k = reg as usize;
            if back.args[k] != next || step == 0 || step % 4 != 0 {
                continue;
            }
            // Require a single initial value and an unchanged index on
            // every internal edge except for the increment on the latch.
            let mut start = None;
            if !edges().all(|(i, edge)| {
                let to = edge.to as usize;
                if !(head..=latch).contains(&to) || std::ptr::eq(edge, back) {
                    return true;
                }
                let ops = &r.blocks[i].ops;
                let arg = edge.args[k];
                if (head..=latch).contains(&i) {
                    return i < to && matches!(ops[arg as usize], Op::Param(p) if p == reg);
                }
                to == head
                    && matches!(ops[arg as usize], Op::Const(n) if *start.get_or_insert(n) == n)
            }) {
                continue;
            }
            let Some(start) = start else { continue };
            let span = i64::from(*end as i32) - i64::from(start as i32);
            let trips = span / i64::from(step);
            if !(2..=4).contains(&trips)
                || trips * i64::from(step) != span
                || cmp == Bin::GtS && step > 0
                || cmp == Bin::LtS && step < 0
            {
                continue;
            }
            let body = &r.blocks[head..=latch];
            let cost: usize = body.iter().map(|b| b.ops.len()).sum();
            let mut indexed = body.iter().filter(|b| {
                b.ops.iter().any(|op| match *op {
                    Op::Load { addr, size: 4, .. } | Op::Store { addr, size: 4, .. } => {
                        displacement(&b.ops, addr).is_some_and(|(p, _)| p == reg)
                    }
                    _ => false,
                })
            });
            if cost * trips as usize <= 2048 && indexed.nth(1).is_some() {
                return Some((latch as B, back.to));
            }
        }
    }
    None
}

/// A byte lookup with a small constant trip count. Removing the dispatch
/// input lets LLVM see the induction variable without asserting that the
/// loads, stores, or lookup table are independent. Only hint one loop per
/// function, bounding the cost of unrolling and the cold entry copy.
fn byte_lookup_loop(r: &Region, entry: usize) -> Option<B> {
    for (i, b) in r.blocks.iter().enumerate() {
        if i == entry || b.ops.len() > 128 {
            continue;
        }
        let [
            ..,
            Op::BrIf(cond, Target::Block(back)),
            Op::Br(Target::Block(exit)),
        ] = b.ops.as_slice()
        else {
            continue;
        };
        if back.to as usize != i || exit.to == back.to || back.poll.is_some() {
            continue;
        }
        let Op::Bin(Bin::Ne, next, zero) = b.ops[*cond as usize] else {
            continue;
        };
        let Some((param, -1)) = displacement(&b.ops, next) else {
            continue;
        };
        if back.args[param as usize] != next || !matches!(b.ops[zero as usize], Op::Const(0)) {
            continue;
        }
        let mut reads = 0;
        let mut writes = 0;
        if !b.ops[..b.ops.len() - 2].iter().all(|op| match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Load { size: 4, .. } => true,
            Op::Load { size: 1, .. } => {
                reads += 1;
                true
            }
            Op::Store { size: 1, .. } => {
                writes += 1;
                true
            }
            _ => false,
        }) || reads != 2
            || writes != 1
        {
            continue;
        }
        let mut inputs = r
            .blocks
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .flat_map(|(_, block)| {
                block.ops.iter().filter_map(move |op| match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.to == back.to => {
                        Some(&block.ops[e.args[param as usize] as usize])
                    }
                    _ => None,
                })
            });
        if matches!(inputs.next(), Some(Op::Const(4..=16))) && inputs.next().is_none() {
            return Some(back.to);
        }
    }
    None
}

/// Two descending byte streams. Express each address as a constant
/// host base plus the remaining count. The bounds check covers the
/// subtraction forming that base, including the unused count-zero
/// address. The table lookup can depend on earlier stores as usual.
#[derive(Clone, Copy)]
pub(super) struct ByteBases {
    head: B,
    count: u32,
    streams: [(V, u32, Option<u32>); 2],
}

impl ByteBases {
    /// Only byte_lookup_loop returns a self edge. It proves one input
    /// with a small positive constant count, decremented until zero.
    pub(super) fn find(r: &Region, (head, latch): (B, B)) -> Option<Self> {
        let b = &r.blocks[head as usize];
        if head != latch
            || r.split
            || !r.entries.contains(&(b.pc, head))
            || r.blocks
                .iter()
                .any(|b| matches!(b.ops.last(), Some(Op::Call(_))))
        {
            return None;
        }
        // A specialized divide or a second loop could emit several
        // versions of its outgoing edge. Require a single straight-line
        // predecessor so the two base definitions dominate every use.
        if !r.blocks.iter().any(|from| {
            matches!(&from.ops[..], [ops @ .., Op::Br(Target::Block(e))]
                if e.to == head && ops.iter().all(|op| matches!(op,
                    Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
                    | Op::Load { .. } | Op::Store { .. })))
        }) {
            return None;
        }
        let [.., Op::BrIf(cond, Target::Block(back)), _] = &b.ops[..] else {
            return None;
        };
        let ops = &b.ops;
        let Op::Bin(Bin::Ne, next, _) = ops[*cond as usize] else {
            return None;
        };
        let (count, _) = displacement(ops, next)?;
        let step = |v: V| {
            let Op::Param(k) = ops[v as usize] else {
                return None;
            };
            let (root, step) = displacement(ops, back.args[k as usize])?;
            (root == k).then_some((k, step))
        };
        let stream = |addr: V| {
            if let Some((i, -1)) = step(addr) {
                return Some((addr, i, None));
            }
            let Op::Bin(Bin::Add, a, b) = ops[addr as usize] else {
                return None;
            };
            match (step(a)?, step(b)?) {
                ((i, -1), (k, 0)) | ((k, 0), (i, -1)) => Some((addr, i, Some(k))),
                _ => None,
            }
        };
        let source = ops.iter().find_map(|op| match op {
            Op::Load { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        let dest = ops.iter().find_map(|op| match op {
            Op::Store { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        Some(Self {
            head,
            count,
            streams: [source, dest],
        })
    }

    fn guard(self, c: &mut Lx<'_>, args: &[String]) {
        let n = &args[self.count as usize];
        for (j, (_, k, extra)) in self.streams.iter().enumerate() {
            let top = &args[*k as usize];
            let other = extra.map_or("0", |p| &args[p as usize]);
            let _ = writeln!(
                c.body,
                "  %lookup{j}top = add i32 {top}, {other}
  %lookup{j}fits = icmp uge i32 %lookup{j}top, {n}
  %lookup{j}base = sub i32 %lookup{j}top, {n}
  %lookup{j}offset = zext i32 %lookup{j}base to i64
  %lookup{j} = getelementptr i8, ptr %mem, i64 %lookup{j}offset"
            );
        }
        c.body += "  %lookup_fits = and i1 %lookup0fits, %lookup1fits
  br i1 %lookup_fits, label %lookup_start, label %lookup_wrap, !prof !5\n";
        c.label("lookup_wrap".into());
        // The predecessor may have written memory already. Continue at
        // the first iteration, with its actual incoming register values.
        let pc = c.r.blocks[self.head as usize].pc;
        if c.row.is_some() {
            c.enter_mid(args, pc);
            c.label("lookup_start".into());
            return;
        }
        for (k, arg) in args.iter().enumerate() {
            c.store_state(param_off(k as u32), arg);
        }
        let pc = c.r.blocks[self.head as usize].pc;
        let _ = writeln!(
            c.body,
            "  %lookup_resume = tail call i64 @t_{:x}_resume(ptr %st, ptr %mem, i32 {pc})
  ret i64 %lookup_resume",
            c.r.pc
        );
        c.label("lookup_start".into());
    }
}

/// A short scalar loop carrying a product across successive byte reads.
/// This is a cost hint only. Keep every guest load, test and wrapping
/// pointer update in the loop and leave copies and polled loops alone.
pub(super) fn byte_product(b: &Block, id: B) -> bool {
    if b.ops.len() > 128 {
        return false;
    }
    let (mut byte, mut back) = (None, None);
    for op in &b.ops {
        match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..) => {}
            Op::Load { size: 1, addr, .. } if byte.is_none() => byte = Some(*addr),
            Op::BrIf(_, Target::Block(e)) if back.is_none() && e.poll.is_none() && e.to == id => {
                back = Some(e)
            }
            Op::Br(Target::Block(e)) if e.poll.is_none() && e.to != id => {}
            _ => return false,
        }
    }
    let (Some(addr), Some(back)) = (byte, back) else {
        return false;
    };
    let Some((ptr, _)) = displacement(&b.ops, addr) else {
        return false;
    };
    displacement(&b.ops, back.args[ptr as usize]) == Some((ptr, 1))
        && back.args[..P_FLAGS as usize]
            .iter()
            .any(|&v| matches!(b.ops[v as usize], Op::Bin(Bin::Mul, ..)))
}

const MIN_ACCESSES: usize = 5;

fn ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    repeated_ranges(b, MIN_ACCESSES)
}

fn repeated_ranges(b: &Block, minimum: usize) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = all_ranges(b);
    // Amortise the check over several distinct accesses.
    ranges.retain(|_, (lo, hi, count)| *count >= minimum && *lo < *hi);
    ranges
}

/// Guest accesses that participate in the displacement proof. Include
/// both operands of a possible alias, including absolute stores.
fn memory(op: &Op) -> Option<(V, u32)> {
    match *op {
        Op::X87(
            X87::LoadF64(a)
            | X87::StoreF64(a)
            | X87::Arith(_, _, FSrc::Mem64(a))
            | X87::Com(FSrc::Mem64(a)),
        ) => Some((a, 8)),
        Op::Load { addr, size, .. } | Op::Store { addr, size, .. } => Some((addr, u32::from(size))),
        _ => None,
    }
}

fn all_ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = BTreeMap::new();
    for (a, _) in b.ops.iter().filter_map(memory) {
        if let Some((k, offset)) = displacement(&b.ops, a) {
            let (lo, hi, count) = ranges.entry(k).or_insert((offset, offset, 0));
            *lo = offset.min(*lo);
            *hi = offset.max(*hi);
            *count += 1;
        }
    }
    ranges
}

/// Amortize a single ESP guard over a wrapper that both saves registers
/// and accesses arguments. Other bases would require additional checks.
pub(super) fn stack_frame(b: &Block) -> bool {
    let ranges = ranges(b);
    ranges.len() == 1 && ranges.get(&6).is_some_and(|r| r.2 >= 7)
}

impl Lx<'_> {
    pub(super) fn guest_volatile(&self) -> &'static str {
        if self.preserve_accesses {
            "volatile "
        } else {
            ""
        }
    }
    pub(super) fn check_displacements(&mut self) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        let ranges = ranges(b);
        if ranges.is_empty() {
            return;
        }
        if !self.r.entries.contains(&(b.pc, bi as B)) {
            return;
        }
        let mut ok = "true".to_string();
        for (&k, &(lo, hi, _)) in &ranges {
            let (lo, hi) = (lo.min(0), hi.max(0));
            let name = format!("%b{bi}_base{k}");
            // lo <= 0 <= hi. In unsigned arithmetic the accepted interval
            // is [-lo, UINT_MAX-hi]. Bias its lower bound down to zero.
            let limit = u32::MAX - hi.wrapping_sub(lo) as u32;
            let _ = writeln!(
                self.body,
                "  {name}low = add i32 %b{bi}_p{k}, {lo}\n  {name}fits = icmp ule i32 {name}low, {limit}\n  {name}ok = and i1 {ok}, {name}fits"
            );
            ok = format!("{name}ok");
        }
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %b{bi}_linear, label %b{bi}_wrap, !prof !5"
        );
        self.label(format!("b{bi}_wrap"));
        self.resume_block(&format!("b{bi}"), &format!("wrap{bi}"));
        self.label(format!("b{bi}_linear"));
        for &k in ranges.keys() {
            self.linear_base(k);
        }
    }

    pub(super) fn resume_block(&mut self, name: &str, _tag: &str) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        if self.row.is_some() {
            let args: Vec<_> = (0..NP).map(|k| format!("%b{bi}_p{k}")).collect();
            return self.enter_mid(&args, b.pc);
        }
        for k in 0..NP as u32 {
            if self.dirty & (1 << k) != 0 {
                self.store_state(param_off(k), &format!("%b{bi}_p{k}"));
            }
        }
        // The cold copy has the function's own parameters.
        let mut params = "ptr %st".to_string();
        if self.private_regs {
            params += ", ptr %leaf_regs";
        }
        if self.borrowed_check {
            params += ", ptr %checked";
        }
        let _ = writeln!(
            self.body,
            "  %{name}_resume = tail call i64 @t_{:x}_resume({params}, ptr %mem, i32 {})\n  ret i64 %{name}_resume",
            self.r.pc, b.pc
        );
    }

    fn linear_base(&mut self, k: u32) {
        let bi = self.bi;
        self.linear_bases |= 1 << k;
        let _ = writeln!(
            self.body,
            "  %b{bi}_base{k}z = zext i32 %b{bi}_p{k} to i64\n  %b{bi}_base{k} = getelementptr i8, ptr %mem, i64 %b{bi}_base{k}z"
        );
    }

    pub(super) fn check_byte_bases(&mut self, to: B, args: &[String]) {
        if let Some(plan) = self.byte_bases
            && to == plan.head
            && self.bi != to as usize
        {
            plan.guard(self, args);
        }
    }

    /// The guest address `addr + below` as a root and the constant that
    /// Addresses::Flat adds outside the 32-bit sum, if it takes that form.
    /// (`apart` is of the block being emitted; for a callback's latch in
    /// its caller's block it only picks another form.)
    fn flat(&self, addr: V, below: i32) -> Option<(Root, i32)> {
        if self.addresses == Addresses::Wrapping {
            return None;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, c) = root_offset(ops, addr);
        let c = c.wrapping_add(below);
        let flat = !matches!(ops[root.0 as usize], Op::Const(_))
            && c != 0
            && (-FLAT_MAX..=FLAT_MAX).contains(&c)
            && !self.apart.contains(&(root, c));
        flat.then_some((root, c))
    }

    /// The host pointer `{me}{ptr}` of the guest address `addr + below`,
    /// in the form guest_ptr documents, and nothing but that form: no
    /// check made for other accesses applies. `exact` is the guest's own
    /// 32-bit sum.
    fn plain_ptr(&mut self, addr: V, below: i32, exact: &str, names: [&str; 3]) -> String {
        let [me, index, ptr] = names;
        if below == 0
            && self.fast.is_empty()
            && self.addresses != Addresses::Wrapping
            && let Some((base, d)) = self.frame.slot(self.at, addr)
            && (-FLAT_MAX..=FLAT_MAX).contains(&d)
        {
            let base = base.to_string();
            self.flat_ptr(&base, d, exact, names);
        } else if let Some((root, c)) = self.flat(addr, below) {
            let mut base = self.val(root.0);
            if let Some((x, shift)) = root.1 {
                let mut other = self.val(x);
                if shift != 0 {
                    let _ = writeln!(self.body, "  {me}{index}s = shl i32 {other}, {shift}");
                    other = format!("{me}{index}s");
                }
                let _ = writeln!(self.body, "  {me}{index}r = add i32 {base}, {other}");
                base = format!("{me}{index}r");
            }
            self.flat_ptr(&base, c, exact, names);
        } else {
            let _ = writeln!(
                self.body,
                "  {me}{index} = zext i32 {exact} to i64\n  {me}{ptr} = getelementptr i8, ptr %mem, i64 {me}{index}"
            );
        }
        format!("{me}{ptr}")
    }

    /// Where a call's return address goes: `{me}sp`, four below the
    /// outgoing ESP `sp`. The same form as guest_ptr's, so that another
    /// access to the slot is visibly the same address.
    pub(super) fn return_slot(&mut self, sp: V, me: &str) -> String {
        self.plain_ptr(sp, -4, &format!("{me}sp"), [me, "spz", "spp"])
    }

    /// The operand of an 8- or 16-byte integer access, which the
    /// displacement checks behind guest_ptr's other forms leave out.
    pub(super) fn wide_ptr(&mut self, addr: V, me: &str) -> String {
        let exact = self.val(addr);
        self.plain_ptr(addr, 0, &exact, [me, "a", "p"])
    }

    /// `%mem + zext(base) + d` as `{me}{ptr}`. `exact` is the guest's own
    /// 32-bit sum, compared first under Addresses::Checked. No `inbounds`
    /// or `nuw` on either step: where the sum wraps, a 32-bit target must
    /// wrap with it (wasm folds only a non-wrapping constant into the
    /// access's offset, which does not wrap).
    fn flat_ptr(&mut self, base: &str, d: i32, exact: &str, [me, index, ptr]: [&str; 3]) {
        let _ = writeln!(
            self.body,
            "  {me}{index} = zext i32 {base} to i64\n  {me}{ptr}flat = getelementptr i8, ptr %mem, i64 {me}{index}"
        );
        if self.addresses == Addresses::Checked {
            // A call, not a branch: callers name their own blocks in PHIs.
            self.declare("declare void @llvm.trap()".into());
            self.declare(ADDR_SAME.into());
            let _ = writeln!(
                self.body,
                "  {me}{index}w = zext i32 {exact} to i64\n  {me}{index}f = add i64 {me}{index}, {d}\n  call void @tcir_addr_same(i64 {me}{index}w, i64 {me}{index}f)"
            );
        }
        let _ = writeln!(
            self.body,
            "  {me}{ptr} = getelementptr i8, ptr {me}{ptr}flat, i64 {d}"
        );
    }

    /// Share the base only for address operands covered by check_displacements.
    /// Keep the short scalar operand names stable in unchanged modules.
    ///
    /// Otherwise, under Addresses::Flat, an address `r + c` with a constant
    /// 0 < |c| <= FLAT_MAX is `%mem + zext(r) + c`, which a host addressing
    /// mode holds: the wrapping form costs an instruction to form r + c
    /// first. A field or stack slot is then one expression in every block
    /// that has the same r. r is a value or the 32-bit sum of two
    /// (root_offset: a base and a scaled index, whose sum can wrap and so
    /// stays 32-bit; several fields then share it).
    ///
    /// The two forms differ only where r + c leaves the 32-bit range: the
    /// wrapping form then touches the other end of the guest (its first
    /// 64 KiB going up, its last going down), this one the bytes the
    /// runtime reserves beyond the end that was crossed. tc asks for it
    /// only where neither end is memory the program has (tc tcir.rs
    /// flat_addresses):
    ///  - a 32-bit Windows image. Windows maps nothing in the first 64 KiB
    ///    (the null page and the rest of its allocation unit) or the last
    ///    (the kernel's), nor does the runtime (mapping.rs LOWEST_AUTO, the
    ///    image's own mappings checked by tc), so a program that runs on
    ///    Windows forms such an address only for an access that faults.
    ///    The runtime raises no exception for one in either form, and the
    ///    reserve in front has the protection of the guest's top
    ///    (runtime memory.rs NATIVE_GUARD, winapi crash.rs guard_guest). A
    ///    null pointer's own field, [0 + c] with c > 0, crosses nothing:
    ///    one address in both forms;
    ///  - not a DOS program: its first 64 KiB hold the BIOS data area and
    ///    the interrupt vectors, and a real mode or flat pointer may wrap
    ///    into them on purpose;
    ///  - no runtime feature that gives meaning to an access there:
    ///    null_page_check reports accesses in the null page, guest-fold
    ///    maps high addresses onto low ones. IR mode refuses to build
    ///    with either (runtime ir_mode_check!), and this depends on it.
    ///
    /// On a 32-bit target (wasm32) the host pointer itself wraps, both
    /// forms are the same address and nothing is reserved (flat_ptr keeps
    /// it so). No step of a guest address carries `inbounds` or `nuw`, here
    /// or anywhere else in the shared text: with either flag llc for wasm32
    /// folds the constant into the access's offset operand, which is added
    /// without wrapping, and the access traps where the guest's sum wraps
    /// (tests_tcexec_addr.rs guest_steps_may_wrap and
    /// wasm32_adds_the_constant_before_the_access).
    ///
    /// The JIT keeps Addresses::Wrapping, and so does one of two
    /// neighbouring words that hold neighbouring registers
    /// (neighbours_apart).
    pub(super) fn guest_ptr(&mut self, addr: V, me: &str, wide: bool) -> String {
        let (index, ptr) = if wide { ("addr", "mem") } else { ("a", "p") };
        if let Some(plan) = self.byte_bases
            && plan.head as usize == self.bi
            && let Some(j) = plan.streams.iter().position(|&(v, ..)| v == addr)
        {
            let _ = writeln!(
                self.body,
                "  {me}{index} = zext i32 %b{}_p{} to i64
  {me}{ptr} = getelementptr i8, ptr %lookup{j}, i64 {me}{index}",
                self.bi, plan.count
            );
        } else if self.linear_bases != 0
            && let Some((k, offset)) = displacement(&self.r.blocks[self.bi].ops, addr)
            && self.linear_bases & (1 << k) != 0
        {
            let _ = writeln!(
                self.body,
                "  {me}{ptr} = getelementptr i8, ptr %b{}_base{k}, i64 {offset}",
                self.bi
            );
        } else {
            let exact = self.val(addr);
            return self.plain_ptr(addr, 0, &exact, [me, index, ptr]);
        }
        format!("{me}{ptr}")
    }
}
