//! Guest addresses are computed modulo 2^32. Share the host pointer only
//! where the guest additions are proved not to cross zero.
use super::*;
use std::collections::{BTreeMap, HashSet};

#[path = "llvm_rows.rs"]
mod rows;
#[path = "llvm_scalar.rs"]
mod scalar;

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

/// Which of a block's addresses can't be flat.
#[derive(Default)]
pub(super) struct Kept {
    /// The x87 windows windowed_block emits as functions of their own: a
    /// value defined in one exists outside it only as one of its outputs.
    pub(super) windows: Vec<std::ops::Range<usize>>,
    /// Addresses that keep the wrapping form so that LLVM can't prove them
    /// next to their neighbour (neighbours_apart).
    apart: HashSet<(Root, i32)>,
}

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
fn neighbours_apart(b: &Block) -> HashSet<(Root, i32)> {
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
    let mut apart = HashSet::new();
    for (root, lo, hi) in pairs {
        if !apart.contains(&(root, lo)) {
            apart.insert((root, hi));
        }
    }
    apart
}

impl Kept {
    pub(super) fn of(b: &Block) -> Self {
        Kept {
            windows: Vec::new(),
            apart: neighbours_apart(b),
        }
    }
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
        for (k, arg) in args.iter().enumerate() {
            c.store_state(param_off(k as u32), arg);
        }
        let pc = c.r.blocks[self.head as usize].pc;
        let _ = writeln!(
            c.body,
            "  %lookup_resume = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 {pc})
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

impl Lx<'_> {
    /// Give LLVM the opportunity to combine four adjacent, nonvolatile
    /// byte reads. This is only used as a zero test, so the order of the
    /// lanes in the bitcast is immaterial. Keep the original byte values
    /// and the exact read addresses for the ordinary arithmetic.
    fn byte_word(&mut self, me: &str, bytes: &[V]) -> Option<String> {
        let bytes = bytes.first_chunk::<4>()?;
        let ops = &self.r.blocks[self.bi].ops;
        let address = |v: V| match ops[v as usize] {
            Op::Load { size: 1, addr, .. } => displacement(ops, addr),
            _ => None,
        };
        let (base, offset) = address(bytes[0])?;
        for (lane, &v) in bytes.iter().enumerate().skip(1) {
            if address(v)? != (base, offset.checked_add(lane as i32)?) {
                return None;
            }
        }
        let mut lanes = "poison".to_owned();
        for (i, &v) in bytes.iter().enumerate() {
            let _ = writeln!(
                self.body,
                "  {me}byte{i} = trunc i32 {} to i8\n  {me}lane{i} = insertelement <4 x i8> {lanes}, i8 {me}byte{i}, i32 {i}",
                self.val(v)
            );
            lanes = format!("{me}lane{i}");
        }
        let _ = writeln!(self.body, "  {me}word = bitcast <4 x i8> {lanes} to i32");
        Some(format!("{me}word"))
    }

    /// In a long read-only byte loop, a run of zeros turns
    /// `((acc ^ byte0) * k0 ^ byte1) * k1 ...` into `acc * (k0 * k1 * ...)`.
    /// Match one iteration at a time, so the scalar prologue, remainder
    /// and alternate loop entries keep exactly the original trip count.
    /// Test the original SSA loads. There are no extra reads, even on
    /// unaligned inputs, and no change to guest addresses, flags or polls.
    pub(super) fn zero_product(&mut self, result: V, me: &str) -> Option<()> {
        if self.loops.get(self.bi)?.as_ref()?.unroll != Some(Unroll::Bytes)
            || !self.guest_volatile().is_empty()
            || !self.fast.is_empty()
            || self.copy_flags.is_some()
        {
            return None;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let back = ops.iter().find_map(|op| match op {
            Op::BrIf(_, Target::Block(e)) if e.to as usize == self.bi => Some(e),
            _ => None,
        })?;
        if !back.args[..P_FLAGS as usize].contains(&result) {
            return None;
        }
        let load = |v: V| matches!(ops[v as usize], Op::Load { size: 1, .. });
        let mut inputs = Vec::new();
        let mut scale = 1u32;
        let mut seed = result;
        while let Op::Bin(Bin::Mul, x, k) = ops[seed as usize] {
            let Op::Const(k) = ops[k as usize] else {
                return None;
            };
            let Op::Bin(Bin::Xor, a, b) = ops[x as usize] else {
                return None;
            };
            let (byte, rest) = if load(a) { (a, b) } else { (b, a) };
            if !load(byte) || inputs.len() == 8 {
                return None;
            }
            inputs.push(byte);
            scale = scale.wrapping_mul(k);
            seed = rest;
        }
        // Pay for a branch only to break a long dependency chain.
        let Op::Param(p) = ops[seed as usize] else {
            return None;
        };
        if inputs.len() < 5 || back.args[p as usize] != result {
            return None;
        }
        let Op::Bin(_, x, y) = ops[result as usize] else {
            return None;
        };
        let _ = writeln!(
            self.body,
            "  {me}full = mul i32 {}, {}",
            self.val(x),
            self.val(y)
        );
        inputs.reverse();
        let (mut any, tail) = if let Some(word) = self.byte_word(me, &inputs) {
            (word, &inputs[4..])
        } else {
            (self.val(inputs[0]), &inputs[1..])
        };
        for (i, &byte) in tail.iter().enumerate() {
            let _ = writeln!(self.body, "  {me}or{i} = or i32 {any}, {}", self.val(byte));
            any = format!("{me}or{i}");
        }
        let zero = self.fresh("zero_bytes");
        let other = self.fresh("nonzero_bytes");
        let done = self.fresh("product");
        let _ = writeln!(
            self.body,
            "  {me}clear = icmp eq i32 {any}, 0\n  br i1 {me}clear, label %{zero}, label %{other}"
        );
        self.label(zero.clone());
        let _ = writeln!(
            self.body,
            "  {me}short = mul i32 {}, {scale}\n  br label %{done}",
            self.val(seed)
        );
        self.label(other.clone());
        // Keep this diamond as control flow. A select would make the
        // next iteration depend on all multiplies even for zero bytes.
        self.declare("declare void @llvm.sideeffect()".into());
        let _ = writeln!(
            self.body,
            "  call void @llvm.sideeffect()\n  br label %{done}"
        );
        self.label(done);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {me}short, %{zero} ], [ {me}full, %{other} ]"
        );
        Some(())
    }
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

/// Exclusive upper bound for constant-address guest operands. Reject
/// addresses whose final byte could cross the end of guest memory.
fn absolute_end(b: &Block) -> Option<u32> {
    let mut end = None;
    for (addr, width) in b.ops.iter().filter_map(memory) {
        if let Op::Const(base) = b.ops[addr as usize] {
            end = Some(base.checked_add(width)?.max(end.unwrap_or(0)));
        }
    }
    end
}

/// Each guarded execution starts a fresh scope separating two groups
/// of accesses. Members of the same group can still alias each other.
/// The absolute-address guard uses end. Aligned frames use a static
/// displacement proof and need only the scope metadata.
#[derive(Clone, Copy)]
pub(super) struct StackScope {
    end: u32,
    list: usize,
    base: u32,
    stream: Option<u32>,
}

impl StackScope {
    fn new(end: u32, decls: &mut Vec<String>) -> Self {
        // Leave fixed metadata IDs (including !100 for PIC) undisturbed.
        let domain = 200 + decls.len();
        let scope = domain + 1;
        let list = domain + 2;
        decls.push(format!("!{domain} = distinct !{{!{domain}}}"));
        decls.push(format!("!{scope} = distinct !{{!{scope}, !{domain}}}"));
        decls.push(format!("!{list} = !{{!{scope}}}"));
        Self {
            end,
            list,
            base: P_ESP,
            stream: None,
        }
    }

    fn declare(self, body: &mut String) {
        let _ = writeln!(
            body,
            "  call void @llvm.experimental.noalias.scope.decl(metadata !{})",
            self.list
        );
    }
}

/// The primary prologue establishes EBP = esp_in - 4 and
/// ESP = (esp_in - n) & -align. Thus [ESP, ESP + n - 4) cannot
/// overlap the saved EBP or the pushed return PC, even at a 32-bit
/// wrap. The maximum separation is n + align + 3, far below 2^32.
/// Nothing here asserts that two locals or two saved words differ.
#[derive(Clone, Copy)]
pub(super) struct Aligned {
    entry: usize,
    base: V,
    bytes: i32,
}

impl Aligned {
    pub(super) fn plan(r: &Region) -> Option<Self> {
        let entry = r.entries.iter().find(|&&(pc, _)| pc == r.pc)?.1 as usize;
        let mut base = None;
        for (i, b) in r.blocks.iter().enumerate() {
            for op in &b.ops {
                let e = match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => e,
                    Op::Call(_) => return None,
                    _ => continue,
                };
                if e.to as usize == entry || e.poll.is_some() {
                    return None;
                }
                if i == entry {
                    if *base.get_or_insert(e.args[6]) != e.args[6]
                        || displacement(&b.ops, e.args[7]) != Some((6, -4))
                    {
                        return None;
                    }
                } else if displacement(&b.ops, e.args[6]) != Some((6, 0))
                    || displacement(&b.ops, e.args[7]) != Some((7, 0))
                {
                    return None;
                }
            }
        }
        let ops = &r.blocks[entry].ops;
        let base = base?;
        let Op::Bin(Bin::And, sp, mask) = ops[base as usize] else {
            return None;
        };
        let Op::Const(mask) = ops[mask as usize] else {
            return None;
        };
        let align = mask.wrapping_neg();
        if !align.is_power_of_two() || !(8..=4096).contains(&align) {
            return None;
        }
        let (6, d @ -4096..=-8) = displacement(ops, sp)? else {
            return None;
        };
        Some(Self {
            entry,
            base,
            bytes: -d - 4,
        })
    }

    pub(super) fn begin(
        r: &Region,
        entry: &mut String,
        decls: &mut Vec<String>,
    ) -> Option<(Self, StackScope)> {
        // Check the actual emitted CFG again after splitting shared returns.
        let plan = Self::plan(r)?;
        let scope = StackScope::new(0, decls);
        scope.declare(entry);
        Some((plan, scope))
    }

    /// Adjacent halves of an aligned FIST m64 in the same straight-line
    /// range. The serial caller also checked the host base, so neither the
    /// guest nor the host can fault on just one of the two dwords.
    pub(super) fn paired_fist(self, ops: &[Op], bi: usize, v: usize) -> Option<V> {
        if bi != self.entry {
            return None;
        }
        let [
            Op::X87(X87::St0I64Lo),
            Op::X87(X87::St0I64Hi),
            Op::Store {
                size: 4,
                addr,
                val: lo,
            },
            Op::Const(4),
            Op::Bin(Bin::Add, base, step),
            Op::Store {
                size: 4,
                addr: upper,
                val: hi,
            },
        ] = ops.get(v.checked_sub(2)?..v + 4)?
        else {
            return None;
        };
        let (root, offset) = base_offset(ops, *addr);
        (root == self.base
            && offset & 7 == 0
            && (0..=self.bytes - 8).contains(&offset)
            && base == addr
            && *step as usize == v + 1
            && *upper as usize == v + 2
            && *lo as usize == v - 2
            && *hi as usize == v - 1)
            .then_some(*hi)
    }

    fn alias(&self, ops: &[Op], bi: usize, addr: V, width: u8, scope: StackScope) -> String {
        let (base, off) = base_offset(ops, addr);
        let saved = if bi == self.entry {
            matches!(ops[base as usize], Op::Param(6)) && off == -4
        } else {
            matches!(ops[base as usize], Op::Param(7)) && matches!(off, 0 | 4)
        };
        if saved && width <= 4 {
            return format!(", !alias.scope !{}", scope.list);
        }
        let local = if bi == self.entry {
            base == self.base
        } else {
            matches!(ops[base as usize], Op::Param(6))
        };
        if local && off >= 0 && off <= self.bytes - i32::from(width) {
            return format!(", !noalias !{}", scope.list);
        }
        String::new()
    }
}

/// Amortize a single ESP guard over a wrapper that both saves registers
/// and accesses arguments. Other bases would require additional checks.
pub(super) fn stack_frame(b: &Block) -> bool {
    let ranges = ranges(b);
    ranges.len() == 1 && ranges.get(&6).is_some_and(|r| r.2 >= 7)
}

/// Will local_ranges guard every ESP-relative access for the whole loop?
pub(super) fn stationary_stack(b: &Block, back: &Edge) -> bool {
    displacement(&b.ops, back.args[6]) == Some((6, 0)) && ranges(b).contains_key(&6)
}

#[derive(Clone, Copy)]
pub(super) enum Frame {
    Arguments,
    Check {
        lo: i32,
        hi: i32,
        scope: Option<StackScope>,
    },
    Offset {
        root: usize,
        delta: i32,
        scope: Option<StackScope>,
    },
}

// Version only substantial straight-line accumulators. Guest loads from
// constant addresses can otherwise depend on every intervening stack write.
fn accumulator_end(b: &Block) -> Option<u32> {
    let (mut reads, mut writes) = (0, 0);
    for op in &b.ops {
        match *op {
            Op::X87(X87::Arith(_, _, FSrc::Mem64(a)))
                if matches!(b.ops[a as usize], Op::Const(_)) =>
            {
                reads += 1
            }
            Op::X87(X87::StoreF64(a)) | Op::Store { addr: a, .. }
                if matches!(displacement(&b.ops, a), Some((6, _))) =>
            {
                writes += 1
            }
            Op::BrIf(_, Target::Block(ref e)) | Op::Br(Target::Block(ref e))
                if e.poll.is_none() => {}
            _ if x87win::barrier(op) => return None,
            _ => {}
        }
    }
    if reads < 4 || writes < 4 {
        return None;
    }
    absolute_end(b)
}

// The block supplying the guard and the current register's i32 offset.
type FrameOrigin = (usize, i32);

// Carry a checked register and its wrapping displacement through all
// incoming edges. An independent call continuation has no proof.
fn frame_inputs(
    r: &Region,
    entry: usize,
    reg: usize,
    fixed: Option<&x87win::Fixed>,
    start: impl Fn(usize, Option<FrameOrigin>) -> Option<FrameOrigin>,
) -> Vec<Option<FrameOrigin>> {
    // A block starts unvisited. Its first incoming edge can provide a
    // proof. Disagreement permanently drops it, in which case the block
    // can still start a new frame with its own check.
    let mut input = vec![None::<Option<FrameOrigin>>; r.blocks.len()];
    let mut work = vec![(entry, None)];
    while let Some((i, incoming)) = work.pop() {
        let known = match input[i] {
            None => incoming,
            Some(old) if old.is_none() || old == incoming => continue,
            _ => None,
        };
        input[i] = Some(known);
        let base = start(i, known);
        let ops = &r.blocks[i].ops;
        for op in ops {
            match op {
                // These taken jump-table edges return through the general
                // copy. They never enter the target's fixed block.
                Op::BrIf(_, Target::Block(e)) if fixed.is_some_and(|p| p.resumes(i, e.to)) => {}
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => {
                    let next = base.and_then(|(root, offset)| {
                        let (k, step) = displacement(ops, e.args[reg])?;
                        (k as usize == reg).then_some((root, offset.wrapping_add(step)))
                    });
                    work.push((e.to as usize, next));
                }
                Op::Call(c) => {
                    if let Some(to) = c.cont {
                        work.push((to as usize, None));
                    }
                }
                _ => {}
            }
        }
    }
    input.into_iter().map(Option::flatten).collect()
}

const EBP: u32 = 7;

#[derive(Clone, Copy)]
pub(super) struct EbpFrame {
    root: usize,
    lo: i32,
    hi: i32,
}

/// A counted dot product consumes most of the host registers. Surrounding
/// setup and tail blocks can otherwise spill a pointer per EBP slot.
/// Widen an existing guard only. Reuse it for unchanged EBP on every
/// incoming edge, without reusing any value in guest memory.
pub(super) fn ebp_frames(
    r: &Region,
    fixed: &x87win::Fixed,
    end: usize,
    loops: &[Option<Loop>],
) -> Vec<Option<EbpFrame>> {
    let bounds: Vec<_> = r
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            // A counted loop can use a predecessor's proof on its ordered
            // path, but cannot supply one. It skips the block's guard.
            if i >= end || loops[i].as_ref().is_some_and(|l| !l.counted_dot()) {
                return None;
            }
            let &(lo, hi, n) = all_ranges(b).get(&EBP)?;
            let guard = loops[i].is_none()
                && n >= MIN_ACCESSES
                && lo < hi
                && r.entries.contains(&(b.pc, i as B));
            Some((lo.min(0), hi.max(0), guard))
        })
        .collect();
    let mut input = frame_inputs(r, fixed.entry, EBP as usize, Some(fixed), |i, known| {
        if matches!(bounds[i], Some((_, _, true))) {
            Some((i, 0))
        } else {
            known
        }
    });
    // Keep the shared pointer live only on paths leading to the
    // countdown. Stop at changes of EBP, a fresh check or a conflict.
    let mut preds = vec![Vec::new(); r.blocks.len()];
    let mut work = Vec::new();
    for (i, b) in r.blocks.iter().enumerate() {
        if !matches!(input[i], Some((_, 0))) || matches!(bounds[i], Some((_, _, true))) {
            continue;
        }
        if loops[i]
            .as_ref()
            .is_some_and(|l| l.counted_dot() && l.input == EBP)
        {
            work.push(i);
        }
        for op in &b.ops {
            if let Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) = op
                && input[e.to as usize] == input[i]
            {
                preds[e.to as usize].push(i);
            }
        }
    }
    let mut frames = vec![None; r.blocks.len()];
    while let Some(i) = work.pop() {
        let Some((root, _)) = input[i].take() else {
            continue;
        };
        work.append(&mut preds[i]);
        let Some((lo, hi, false)) = bounds[i] else {
            continue;
        };
        let (start, last, _) = bounds[root].unwrap();
        let check = frames[root].get_or_insert(EbpFrame {
            root,
            lo: start,
            hi: last,
        });
        check.lo = check.lo.min(lo);
        check.hi = check.hi.max(hi);
        frames[i] = Some(EbpFrame { root, lo, hi });
    }
    frames
}

/// Share one ESP check among blocks with the same stack frame. Only a
/// guarded Fixed function has a single primary entry. Every continuation
/// starts over, even if another predecessor reaches it with a known ESP.
pub(super) fn frames(
    r: &Region,
    entry: usize,
    loops: &[Option<Loop>],
    decls: &mut Vec<String>,
    inlined: bool,
) -> Vec<Option<Frame>> {
    const ESP: usize = 6;
    if r.blocks.len() < 2 {
        return Vec::new();
    }
    // Match the caller's wrapping i32 push addresses. LLVM can then
    // forward argument values across the inlined call up to a potential
    // alias, including a write through one of the arguments. Do not
    // share an ESP base with the epilogue when omitting the entry check.
    let ops = &r.blocks[entry].ops;
    if inlined
        && r.blocks.len() <= 4
        && loops[entry].is_none()
        && loops.iter().flatten().any(|plan| plan.scalar.is_some())
        && ops
            .iter()
            .filter(|op| {
                matches!(op, Op::Load { size: 4, addr, .. }
                    if matches!(displacement(ops, *addr), Some((P_ESP, 4..))))
            })
            .nth(3)
            .is_some()
    {
        let mut frames = vec![None; r.blocks.len()];
        frames[entry] = Some(Frame::Arguments);
        return frames;
    }
    let bounds: Vec<_> = r
        .blocks
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if loops[i]
                .as_ref()
                .is_some_and(|plan| !matches!(plan.bounds, Bounds::Pairs(_)))
                || !r.entries.contains(&(b.pc, i as B))
            {
                return None;
            }
            // An isolated access can share another block's guard.
            let &(lo, hi, n) = all_ranges(b).get(&(ESP as u32))?;
            Some((lo.min(0), hi.max(0), n >= MIN_ACCESSES && lo < hi))
        })
        .collect();
    if !bounds.iter().flatten().any(|&(_, _, guarded)| guarded) {
        return Vec::new();
    }
    let input = frame_inputs(r, entry, ESP, None, |i, known| {
        known.or_else(|| bounds[i].map(|_| (i, 0)))
    });
    // A smaller block can start a frame when a descendant's existing
    // guard can be moved up to cover earlier stack traffic. Require
    // at least one existing guard in the group.
    let mut guarded = vec![false; r.blocks.len()];
    for (i, state) in input.iter().enumerate() {
        if let Some((lo, hi, true)) = bounds[i] {
            let (root, delta) = state.unwrap_or((i, 0));
            if delta.checked_add(lo).is_some() && delta.checked_add(hi).is_some() {
                guarded[root] = true;
            }
        }
    }
    let mut frames = vec![None; r.blocks.len()];
    for (i, state) in input.into_iter().enumerate() {
        let (Some((root, delta)), Some((lo, hi, _))) = (state, bounds[i]) else {
            continue;
        };
        if !guarded[root] {
            continue;
        }
        let (Some(begin), Some(end)) = (delta.checked_add(lo), delta.checked_add(hi)) else {
            continue;
        };
        let (start, last, _) = bounds[root].unwrap();
        let Frame::Check { lo, hi, .. } = frames[root].get_or_insert(Frame::Check {
            lo: start,
            hi: last,
            scope: None,
        }) else {
            unreachable!()
        };
        *lo = (*lo).min(begin);
        *hi = (*hi).max(end);
        frames[i] = Some(Frame::Offset {
            root,
            delta,
            scope: None,
        });
    }
    // All the offsets are now known. Version at most one accumulator
    // per frame and include the last byte of an m64 in its bound.
    let planned: Vec<_> = loops.iter().map(Option::is_some).collect();
    for (i, b) in r.blocks.iter().enumerate() {
        if let Some(Frame::Offset { root, delta, .. }) = frames[i]
            && let Some(end) = accumulator_end(b)
            && !enters_loop(r, i, &planned)
            && let Some(Frame::Check { lo, hi, scope }) = &mut frames[root]
            && scope.is_none()
            && end
                .checked_add(hi.abs_diff(*lo))
                .and_then(|n| n.checked_add(7))
                .is_some()
        {
            *scope = Some(StackScope::new(end, decls));
            frames[i] = Some(Frame::Offset {
                root,
                delta,
                scope: *scope,
            });
        }
    }
    frames
}

/// A self loop whose existing wrap checks can share one bound.
/// Single-base checks are cheap locally. Hoist those only for loops
/// with a long, statically known trip count.
pub(super) struct Loop {
    /// Incoming trip count for moving ranges, base address for a stationary range.
    input: u32,
    version: Version,
    bounds: Bounds,
    scalar: Option<scalar::Scalar>,
    forwarded: BTreeMap<usize, V>,
    spill: Option<(u32, i32)>,
    pub(super) unroll: Option<Unroll>,
    update: Option<Update>,
    pub(super) scope: Option<StackScope>,
}

impl Loop {
    /// An instruction that reads the guest operand directly must not
    /// bypass a promoted slot or remove a load used by a later operation.
    pub(super) fn plain_reads(&self) -> bool {
        matches!(self.version, Version::Original)
            && self.scalar.is_none()
            && self.forwarded.is_empty()
    }

    pub(super) fn counted_dot(&self) -> bool {
        matches!(self.bounds, Bounds::Counted(_))
    }

    pub(super) fn stream_phi(&self, out: &mut String, bi: usize) {
        if self.counted_dot() {
            let tag = format!("b{bi}_stream");
            let _ = writeln!(
                out,
                "  %{tag}offset = phi i64 [ 0, %{tag}entry ], [ %{tag}next, %{tag}step ]"
            );
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unroll {
    Bytes,
    Accumulator,
}

enum Version {
    Original,
    Reuse { ordinary: B },
    Ordinary { source: usize },
}

#[path = "llvm_counted.rs"]
mod counted;

#[derive(Clone)]
enum Bounds {
    Counted(counted::Counted),
    Pairs([Pair; 2]),
    // A single envelope, relative to the predecessor's register.
    Shared {
        root: u32,
        span: Span,
    },
    // Independent advancing pointers, using the incoming edge's values.
    Streams(BTreeMap<u32, Span>),
    /// A fixed byte range and the intervals of starting addresses that
    /// could overlap an absolute operand.
    Stationary {
        lo: i32,
        width: u32,
        conflicts: Vec<(u32, u32)>,
        stream: Option<(u32, u32)>,
    },
}

#[derive(Clone)]
struct Span {
    lo: i32,
    hi: i32,
    stride: i32,
}

fn advancing(block: &Block, back: &Edge, minimum: usize) -> BTreeMap<u32, Span> {
    repeated_ranges(block, minimum)
        .into_iter()
        .filter_map(|(k, (lo, hi, _))| {
            let (root, stride) = displacement(&block.ops, back.args[k as usize])?;
            (root == k && stride > 0).then_some((
                k,
                Span {
                    lo: lo.min(0),
                    hi: hi.max(0),
                    stride,
                },
            ))
        })
        .collect()
}

// Unrolled y += a*x. The stack depth returns to its original value after
// every element and the same popped slot receives all the results. No
// other memory operations, side exits or uses of the products are allowed.
#[derive(Clone, Copy)]
pub(super) struct Axpy {
    pub(super) first: usize,
    pub(super) scale: u32,
    pub(super) src: u32,
    pub(super) dst: u32,
    pub(super) bytes: i32,
}

#[derive(Clone, Copy)]
enum Update {
    Axpy(Axpy),
    Divide(Quotients),
}

#[derive(Clone, Copy)]
struct Quotients {
    src: u32,
    dst: u32,
    bytes: i32,
    indexed: Option<Indexed>,
}

// One denominator may be addressed as dst + (src - dst) + displacement.
// Prove equality on entry. Both base registers then advance in lockstep.
#[derive(Clone, Copy)]
struct Indexed {
    addr: V,
    delta: u32,
    displacement: i32,
    offset: i32,
}

fn update_terms(ops: &[Op]) -> Option<(&Edge, impl Iterator<Item = (usize, &Op)>)> {
    // Permit address and flag arithmetic, including the fallthrough
    // flag reconstruction between the conditional edge and the exit.
    let mut terms = ops.iter().enumerate().filter(|(_, op)| {
        !matches!(
            op,
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) | Op::Select(..)
        )
    });
    if !matches!(terms.next_back()?.1, Op::Br(Target::Block(_))) {
        return None;
    }
    let Op::BrIf(_, Target::Block(back)) = terms.next_back()?.1 else {
        return None;
    };
    Some((back, terms))
}

/// Two adjacent dwords loaded through a pointer or a scaled index.
/// Each stream advances by eight bytes modulo 2^32 on the backedge.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pair {
    Indexed(u32, u32),
    Pointer(u32),
}

fn pair_address(ops: &[Op], back: &Edge, addr: V) -> Option<(Pair, i32)> {
    let step = |k: u32| displacement(ops, back.args[k as usize]);
    let (root, off) = base_offset(ops, addr);
    let (stream, offset) = match ops[root as usize] {
        Op::Param(k) if step(k) == Some((k, 8)) => (Pair::Pointer(k), off),
        Op::Bin(Bin::Add, base, scale) => {
            let Op::Bin(Bin::Shl, index, bits) = ops[scale as usize] else {
                return None;
            };
            let (k, d) = displacement(ops, base)?;
            let (j, i) = displacement(ops, index)?;
            if !matches!(ops[bits as usize], Op::Const(3))
                || step(k) != Some((k, 0))
                || step(j) != Some((j, 1))
            {
                return None;
            }
            (
                Pair::Indexed(k, j),
                off.wrapping_add(d).wrapping_add(i.wrapping_mul(8)),
            )
        }
        _ => return None,
    };
    matches!(offset, 0 | 4).then_some((stream, offset))
}

// Reuse adjacent input pairs across exactly one intervening store.
// The next trip may read that store, so do not attach noalias metadata.
fn pair_reloads(r: &Region, i: usize) -> Option<Loop> {
    let b = &r.blocks[i];
    if !r.entries.contains(&(b.pc, i as B))
        || b.ops.len() > 384
        || !matches!(b.ops.last(), Some(Op::Br(Target::Block(e))) if e.to as usize != i && e.poll.is_none())
    {
        return None;
    }
    let (back, terms) = update_terms(&b.ops)?;
    if back.to as usize != i || back.poll.is_some() {
        return None;
    }
    let mut plan = None;
    let mut previous = BTreeMap::new();
    let mut current = BTreeMap::new();
    let mut store = None;
    let mut repeated = BTreeMap::new();
    for (v, op) in terms {
        match *op {
            Op::Load { addr, size: 4, .. } => {
                if let Some(key) = pair_address(&b.ops, back, addr) {
                    current.insert(key, v as V);
                    if let Some(&old) = previous.get(&key) {
                        repeated.insert(key, (v, old));
                    }
                }
            }
            Op::Store { addr, size: 4, .. } => {
                if plan.is_none()
                    && let Some(input) = store
                    && repeated.len() == 4
                    && let [(a, 0), (b, 4), (c, 0), (d, 4)] =
                        repeated.keys().copied().collect::<Vec<_>>()[..]
                    && a == b
                    && c == d
                {
                    plan = Some(Loop {
                        input,
                        version: Version::Original,
                        bounds: Bounds::Pairs([a, c]),
                        scalar: None,
                        forwarded: repeated.values().copied().collect(),
                        spill: None,
                        unroll: None,
                        update: None,
                        scope: None,
                    });
                }
                store = match pair_address(&b.ops, back, addr) {
                    Some((Pair::Pointer(k), 0)) => Some(k),
                    _ => None,
                };
                previous = std::mem::take(&mut current);
                repeated.clear();
            }
            Op::X87(
                X87::Arith(_, _, FSrc::F32(_) | FSrc::St(_))
                | X87::PushF32(_)
                | X87::St0F32
                | X87::Pop
                | X87::SetSt(_),
            ) => {}
            _ => return None,
        }
    }
    plan
}

impl Lx<'_> {
    // A dword at dst overlaps a pair at src only for dst - src in
    // [-3, 7]. Relative offsets are invariant even across guest wrap.
    fn pair_guard(&mut self, e: &Edge, dst: &str, pairs: &[Pair; 2]) {
        let tag = format!("%b{}_pair", e.to);
        let _ = writeln!(
            self.body,
            "  {tag}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  {tag}serial = icmp eq i8 {tag}mode, 0"
        );
        let mut ok = format!("{tag}serial");
        for (i, &pair) in pairs.iter().enumerate() {
            let src = match pair {
                Pair::Pointer(k) => self.val(e.args[k as usize]),
                Pair::Indexed(base, index) => {
                    let _ = writeln!(
                        self.body,
                        "  {tag}scaled{i} = shl i32 {}, 3
  {tag}src{i} = add i32 {}, {tag}scaled{i}",
                        self.val(e.args[index as usize]),
                        self.val(e.args[base as usize])
                    );
                    format!("{tag}src{i}")
                }
            };
            let _ = writeln!(
                self.body,
                "  {tag}diff{i} = sub i32 {dst}, {src}
  {tag}low{i} = add i32 {tag}diff{i}, 3
  {tag}apart{i} = icmp uge i32 {tag}low{i}, 11
  {tag}ok{i} = and i1 {ok}, {tag}apart{i}"
            );
            ok = format!("{tag}ok{i}");
        }
    }
}

// Match contiguous dst[i] /= src[i]. Preserve scalar x87 lowering,
// including NaN quieting and the popped slot. Only expose the disjoint
// accesses to LLVM's SLP vectorizer on the checked, serial edge.
fn quotients(ops: &[Op], streams: &BTreeMap<u32, Span>) -> Option<Quotients> {
    let (back, mut terms) = update_terms(ops)?;
    let mut pair = None;
    let mut indexed = None;
    let mut bytes = 0;
    while let Some((_, op)) = terms.next() {
        let Op::X87(X87::LoadF64(x)) = *op else {
            return None;
        };
        let Op::X87(X87::Arith(FOp::Div, 0, FSrc::Mem64(y))) = *terms.next()?.1 else {
            return None;
        };
        let Op::X87(X87::StoreF64(out)) = *terms.next()?.1 else {
            return None;
        };
        let (dst, off) = displacement(ops, x)?;
        if !matches!(terms.next()?.1, Op::X87(X87::Pop)) || displacement(ops, out)? != (dst, off) {
            return None;
        }
        if bytes == 0 {
            let (src, _) = displacement(ops, y)?;
            if src == dst {
                return None;
            }
            pair = Some((src, dst));
        }
        let (src, base) = pair?;
        let offset = streams.get(&src)?.lo.checked_add(bytes)?;
        if dst != base || off != streams.get(&dst)?.lo.checked_add(bytes)? {
            return None;
        }
        if displacement(ops, y) != Some((src, offset)) {
            let Op::Bin(Bin::Add, a, b) = ops[y as usize] else {
                return None;
            };
            let (delta, d) = displacement(ops, a)?;
            let (root, k) = displacement(ops, b)?;
            if root != dst
                || indexed.is_some()
                || displacement(ops, back.args[delta as usize]) != Some((delta, 0))
            {
                return None;
            }
            indexed = Some(Indexed {
                addr: y,
                delta,
                displacement: d.wrapping_add(k),
                offset,
            });
        }
        bytes += 8;
        if bytes > 64 {
            return None;
        }
    }
    let (src, dst) = pair?;
    if bytes < 32 || bytes % 16 != 0 {
        return None;
    }
    for k in [src, dst] {
        let span = streams.get(&k)?;
        if span.stride != bytes || span.hi.checked_sub(span.lo)? != bytes - 8 {
            return None;
        }
    }
    Some(Quotients {
        src,
        dst,
        bytes,
        indexed,
    })
}

fn axpy(ops: &[Op], streams: &BTreeMap<u32, Span>) -> Option<Axpy> {
    let (_, mut terms) = update_terms(ops)?;
    let mut group = None;
    let mut bytes = 0;
    while let Some((i, op)) = terms.next() {
        let Op::X87(X87::PushSt(k)) = *op else {
            return None;
        };
        let Op::X87(X87::Arith(FOp::Mul, 0, FSrc::Mem64(x))) = *terms.next()?.1 else {
            return None;
        };
        let Op::X87(X87::Arith(FOp::Add, 0, FSrc::Mem64(y))) = *terms.next()?.1 else {
            return None;
        };
        let Op::X87(X87::StoreF64(out)) = *terms.next()?.1 else {
            return None;
        };
        let (src, a) = displacement(ops, x)?;
        let (dst, b) = displacement(ops, y)?;
        let (_, scale, left, right) = *group.get_or_insert((i, k, src, dst));
        if !matches!(terms.next()?.1, Op::X87(X87::Pop))
            || (k, src, dst) != (scale, left, right)
            || src == dst
            || a != bytes
            || b != bytes
            || displacement(ops, out)? != (dst, bytes)
        {
            return None;
        }
        bytes += 8;
    }
    let (first, scale, src, dst) = group?;
    if !(32..=64).contains(&bytes) || bytes % 16 != 0 {
        return None;
    }
    for base in [src, dst] {
        let span = streams.get(&base)?;
        if (span.lo, span.hi, span.stride) != (0, bytes - 8, bytes) {
            return None;
        }
    }
    Some(Axpy {
        first,
        scale,
        src,
        dst,
        bytes,
    })
}

/// Does this block branch to another one with a plan? The branch checks the
/// loop's entry, so there can't be two copies of it.
fn enters_loop(r: &Region, bi: usize, planned: &[bool]) -> bool {
    r.blocks[bi].ops.iter().any(|op| {
        matches!(op, Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e))
            if e.to as usize != bi && planned[e.to as usize])
    })
}

pub(super) fn loops(
    r: &Region,
    fixed: &x87win::Fixed,
    decls: &mut Vec<String>,
    native_sse: bool,
) -> (Vec<Option<Loop>>, Option<Region>) {
    let entry = fixed.entry;
    let packed = native_sse && !fixed.directed;
    let divide = !fixed.directed && fixed.plain_edges(r);
    let mut incoming = vec![None; r.blocks.len()];
    let mut exclude = vec![false; r.blocks.len()];
    exclude[entry] = true;
    for (i, b) in r.blocks.iter().enumerate() {
        // A loop barrier heads the block: no versioned copy, each round's accesses as written.
        exclude[i] |= b.ops.contains(&Op::Barrier);
        for op in &b.ops {
            match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.to as usize != i => {
                    let to = e.to as usize;
                    exclude[to] |= incoming[to].replace((b, e)).is_some();
                }
                // Continuations reload arbitrary state and bypass ordinary edges.
                Op::Call(c) => {
                    if let Some(to) = c.cont {
                        exclude[to as usize] = true;
                    }
                }
                _ => {}
            }
        }
    }
    let mut plans: Vec<_> = incoming
        .iter()
        .copied()
        .enumerate()
        .map(|(i, pred)| {
            if exclude[i] {
                return None;
            }
            let (from, edge) = pred?;
            let mut plan = loop_range(r, i, from, edge).or_else(|| stationary(r, i, from, edge))?;
            if (packed || divide)
                && plan.scalar.is_none()
                && let Bounds::Streams(streams) = &plan.bounds
            {
                let ops = &r.blocks[i].ops;
                plan.update = if packed && let Some(a) = axpy(ops, streams) {
                    Some(Update::Axpy(a))
                } else if divide {
                    quotients(ops, streams).map(Update::Divide)
                } else {
                    None
                };
            }
            Some(plan)
        })
        .collect();
    let copies = ordinary_copies(r, &mut plans);
    if copies.is_none() && !r.split && !fixed.directed {
        let planned: Vec<_> = plans.iter().map(Option::is_some).collect();
        for (i, plan) in plans.iter_mut().enumerate() {
            if plan.is_none() && !enters_loop(r, i, &planned) {
                *plan = counted::plan(r, i, fixed, decls);
            }
        }
    }
    // A unique ordinary predecessor defines the check for a pair
    // loop. Neither endpoint may be cloned by a second range proof.
    if divide && copies.is_none() && plans.iter().all(Option::is_none) {
        for (i, pred) in incoming.into_iter().enumerate() {
            if !exclude[i]
                && let Some((from, _)) = pred
                && let Some(plan) = pair_reloads(r, i)
                && accumulator_end(from).is_none()
            {
                plans[i] = Some(plan);
                break;
            }
        }
    }
    // Use an existing ordinary copy for parallel execution and aliases.
    // A stationary ESP stays in the original checked interval. A moving
    // stream or an additional spill needs a different proof.
    for (b, plan) in r.blocks.iter().zip(&mut plans) {
        if let Some(plan) = plan
            && matches!(plan.update, Some(Update::Divide(_)))
        {
            plan.scope = Some(StackScope::new(0, decls));
            continue;
        }
        if let Some(plan) = plan
            && matches!(plan.version, Version::Reuse { .. })
            && let Bounds::Stationary { stream, .. } = plan.bounds
        {
            plan.scope = Some(StackScope {
                base: plan.input,
                stream: stream.map(|(k, _)| k),
                ..StackScope::new(0, decls)
            });
            continue;
        }
        if let Some(plan) = plan
            && matches!(plan.version, Version::Reuse { .. })
            && plan.spill.is_none()
            && let Bounds::Shared { span, .. } = &plan.bounds
            && span.stride == 0
            && ranges(b).contains_key(&6)
            && let Some(end) = absolute_end(b)
            && end
                .checked_add(span.hi.abs_diff(span.lo))
                .and_then(|hi| hi.checked_add(7))
                .is_some()
        {
            plan.scope = Some(StackScope::new(end, decls));
        }
    }
    (plans, copies)
}

/// A guest load is not invariant across another thread's writes. Keep the
/// address proof and the fixed x87 stack in both versions, but issue each
/// memory operation in guest order in the ordinary version. Copy only the
/// loop block, not the surrounding graph or the multi-entry fallback.
fn ordinary_copies(r: &Region, plans: &mut Vec<Option<Loop>>) -> Option<Region> {
    let mut copies = None;
    for (i, b) in r.blocks.iter().enumerate() {
        let Some(plan) = &plans[i] else { continue };
        if plan.scalar.is_none()
            && plan.forwarded.is_empty()
            && plan.update.is_none()
            && !matches!(plan.bounds, Bounds::Stationary { .. })
        {
            continue;
        }
        // Never duplicate a second guard's unique incoming edge, a call
        // continuation or a jump-table dispatch with per-edge recovery.
        let simple = b.ops.iter().all(|op| match op {
            Op::BrIf(_, Target::Block(e)) => e.to as usize == i && e.poll.is_none(),
            Op::Br(Target::Block(e)) => plans[e.to as usize].is_none(),
            Op::BrIf(..) | Op::Call(_) => false,
            _ => true,
        });
        let plan = plans[i].as_mut().unwrap();
        if !simple {
            plan.version = Version::Ordinary { source: i };
            plan.update = None;
            plan.unroll = None;
            plan.scalar = None;
            plan.forwarded.clear();
            plan.spill = None;
            continue;
        }
        let copy = copies.get_or_insert_with(|| r.clone());
        let ordinary = copy.blocks.len() as B;
        let mut block = b.clone();
        for op in &mut block.ops {
            if let Op::BrIf(_, Target::Block(e)) = op {
                e.to = ordinary;
            }
        }
        copy.blocks.push(block);
        plan.version = Version::Reuse { ordinary };
        let plain = Loop {
            input: plan.input,
            bounds: plan.bounds.clone(),
            version: Version::Ordinary { source: i },
            scalar: None,
            forwarded: BTreeMap::new(),
            unroll: None,
            update: None,
            spill: None,
            scope: None,
        };
        plans.push(Some(plain));
    }
    copies
}

/// A single double stream can stop on pointer equality. Require the
/// compared increment on the back edge and an invariant end pointer.
fn double_stream(b: &Block, i: usize) -> Option<(u32, u32)> {
    let (c, e) = b.ops.iter().find_map(|op| match op {
        Op::BrIf(c, Target::Block(e)) if e.to as usize == i => Some((*c, e)),
        _ => None,
    })?;
    let Op::Bin(Bin::Ne, next, limit) = b.ops[c as usize] else {
        return None;
    };
    let (k, 8) = displacement(&b.ops, next)? else {
        return None;
    };
    let (end, 0) = displacement(&b.ops, limit)? else {
        return None;
    };
    (k < P_FLAGS
        && end < P_FLAGS
        && e.args[k as usize] == next
        && displacement(&b.ops, e.args[end as usize]) == Some((end, 0)))
    .then_some((k, end))
}

/// Repeated updates to a small record can carry its fields in registers
/// when the record misses the globals and any advancing input stream.
/// The record base must be unchanged on the only back edge. Absolute
/// operands alone need no trip count, even with a counter in memory.
fn stationary(r: &Region, i: usize, from: &Block, edge: &Edge) -> Option<Loop> {
    let b = &r.blocks[i];
    if !r.entries.contains(&(b.pc, i as B))
        || !matches!(from.ops.last(), Some(Op::Br(Target::Block(e))) if std::ptr::eq(e, edge))
    {
        return None;
    }
    let mut back = None;
    let mut reg = None;
    let (mut reads, mut writes) = (0, 0);
    let (mut lo, mut hi) = (0, 0);
    let mut globals = Vec::new();
    let cursor = double_stream(b, i);
    let mut stream = None;
    for op in &b.ops {
        match op {
            Op::BrIf(_, Target::Block(e))
                if e.to as usize == i && e.poll.is_none() && back.is_none() =>
            {
                back = Some(e);
                continue;
            }
            Op::Br(Target::Block(e)) if e.to as usize != i && e.poll.is_none() => continue,
            Op::Br(Target::Out(_)) => continue,
            _ if x87win::barrier(op) => return None,
            _ => {}
        }
        let Some((addr, size)) = memory(op) else {
            continue;
        };
        let last = size.checked_sub(1)?;
        if let Op::Const(a) = b.ops[addr as usize] {
            globals.push((a, a.checked_add(last)?));
            continue;
        }
        let (k, d) = displacement(&b.ops, addr)?;
        if matches!(op, Op::X87(X87::LoadF64(_)))
            && d == 0
            && cursor.is_some_and(|(ptr, _)| k == ptr)
        {
            stream = cursor;
            continue;
        }
        if *reg.get_or_insert(k) != k || k >= P_FLAGS {
            return None;
        }
        lo = lo.min(d);
        hi = hi.max(d.checked_add(last as i32)?);
        match op {
            Op::X87(X87::StoreF64(_)) => writes += 1,
            Op::Store { .. } => {}
            _ => reads += 1,
        }
    }
    let input = reg?;
    if writes < 3
        || reads < 3
        || (globals.is_empty() && stream.is_none())
        || displacement(&b.ops, back?.args[input as usize]) != Some((input, 0))
    {
        return None;
    }
    // With inclusive endpoints [start, start + width] intersects [a, z]
    // iff start is in [a - width, z]. Preserve gaps between globals.
    let width = hi.abs_diff(lo);
    globals.sort_unstable();
    let mut conflicts: Vec<(u32, u32)> = Vec::new();
    for (a, z) in globals {
        let low = a.saturating_sub(width);
        if let Some((_, last)) = conflicts.last_mut()
            && low <= last.saturating_add(1)
        {
            *last = (*last).max(z);
        } else {
            conflicts.push((low, z));
        }
    }
    if conflicts.len() > 3 {
        return None;
    }
    Some(Loop {
        input,
        version: Version::Original,
        bounds: Bounds::Stationary {
            lo,
            width,
            conflicts,
            stream,
        },
        scalar: None,
        forwarded: BTreeMap::new(),
        spill: None,
        unroll: None,
        update: None,
        scope: None,
    })
}

fn loop_range(r: &Region, i: usize, from: &Block, edge: &Edge) -> Option<Loop> {
    let b = &r.blocks[i];
    let mut back = None;
    for op in &b.ops {
        match op {
            Op::BrIf(c, Target::Block(e)) if e.to as usize == i && back.is_none() => {
                back = Some((*c, e))
            }
            Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.to as usize == i => {
                return None;
            }
            _ => {}
        }
    }
    let (c, e) = back?;
    let Op::Bin(Bin::Ne, next, zero) = b.ops[c as usize] else {
        return None;
    };
    let (count, -1) = displacement(&b.ops, next)? else {
        return None;
    };
    if !matches!(b.ops[zero as usize], Op::Const(0))
        || e.args[count as usize] != next
        || !r.entries.contains(&(b.pc, i as B))
    {
        return None;
    }
    shared_range(b, from, edge, e, count).or_else(|| {
        if !b.ops.iter().any(|op| matches!(op, Op::X87(X87::Arith(..)))) {
            return None;
        }
        let streams = advancing(b, e, 3);
        // One base can be cheaper to check directly on each trip.
        if streams.len() < 2 {
            return None;
        }
        let scalar = scalar::Scalar::analyze(&b.ops, e, &streams);
        // Only the disjoint copy can discard intermediate stores. A
        // small fixed number of trips exposes all its products to SLP.
        // Keep f32 updates and larger bodies rolled to limit register pressure.
        let short_sum = scalar.is_some()
            && b.ops.len() <= 192
            && matches!(
                from.ops[edge.args[count as usize] as usize],
                Op::Const(2..=4)
            )
            && x87win::sum_loop(&b.ops, i);
        Some(Loop {
            input: count,
            version: Version::Original,
            bounds: Bounds::Streams(streams),
            scalar,
            forwarded: BTreeMap::new(),
            unroll: short_sum.then_some(Unroll::Accumulator),
            update: None,
            spill: None,
            scope: None,
        })
    })
}

fn shared_range(b: &Block, from: &Block, edge: &Edge, e: &Edge, count: u32) -> Option<Loop> {
    let bases = ranges(b);
    if bases.len() < 2
        && !matches!(
            from.ops[edge.args[count as usize] as usize],
            Op::Const(16..)
        )
    {
        return None;
    }
    // Pure byte loops expose several dependent operations per iteration.
    // Amortize the pointer update after removing the per-trip range guard.
    // Bound code growth and leave loops with stores, polls and helpers alone.
    let unroll_bytes = bases.len() == 1
        && b.ops.len() <= 384
        && b.ops.iter().all(|op| {
            matches!(
                op,
                Op::Param(_)
                    | Op::Const(_)
                    | Op::Bin(..)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::Select(..)
                    | Op::Load { size: 1, .. }
                    | Op::Br(Target::Block(Edge { poll: None, .. }))
                    | Op::BrIf(_, Target::Block(Edge { poll: None, .. }))
            )
        });
    // All initial pointer values are displacements of the same predecessor
    // parameter. Include the bases themselves, since guest_ptr widens them
    // before adding each field offset. Mixed directions need two bounds.
    let mut root = None;
    let (mut lo, mut hi, mut stride) = (0, 0, 0i32);
    let mut paths = BTreeMap::new();
    for (k, (first, last, _)) in bases {
        let (reg, step) = displacement(&b.ops, e.args[k as usize])?;
        let (base, offset) = displacement(&from.ops, edge.args[k as usize])?;
        if reg != k
            || *root.get_or_insert(base) != base
            || (step != 0 && stride != 0 && step.signum() != stride.signum())
        {
            return None;
        }
        paths.insert(k, (offset, step));
        lo = lo.min(offset.checked_add(first.min(0))?);
        hi = hi.max(offset.checked_add(last.max(0))?);
        if step.unsigned_abs() > stride.unsigned_abs() {
            stride = step;
        }
    }
    let mut plan = Loop {
        input: count,
        version: Version::Original,
        scalar: None,
        bounds: Bounds::Shared {
            root: root?,
            span: Span { lo, hi, stride },
        },
        unroll: unroll_bytes.then_some(Unroll::Bytes),
        update: None,
        forwarded: BTreeMap::new(),
        spill: None,
        scope: None,
    };
    forward_loads(&b.ops, &paths, e, &mut plan);
    Some(plan)
}

/// The entry check proves every starting address is root + first + t*step
/// without wrap. Two byte ranges that start disjoint and move apart remain
/// disjoint in every trip. Reuse within one trip only, never across a back edge.
fn forward_loads(ops: &[Op], paths: &BTreeMap<u32, (i32, i32)>, back: &Edge, plan: &mut Loop) {
    let address = |v| {
        let (k, disp) = displacement(ops, v)?;
        let &(start, step) = paths.get(&k)?;
        Some((i64::from(start) + i64::from(disp), step))
    };
    let mut seen = BTreeMap::new();
    // One extra invariant qword (typically an x87 spill) can be checked
    // against the same envelope. Count only reuses across stores, since
    // LLVM already eliminates adjacent reloads.
    let mut spill = None;
    let mut cached = None;
    let mut crossed_store = false;
    let mut reloads = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        if x87win::barrier(op) {
            seen.clear();
            cached = None;
            continue;
        }
        match *op {
            Op::X87(
                X87::LoadF64(a) | X87::Arith(_, _, FSrc::Mem64(a)) | X87::Com(FSrc::Mem64(a)),
            ) => {
                if let Some(key) = address(a) {
                    let prev = *seen.entry(key).or_insert(i as V);
                    if prev != i as V {
                        plan.forwarded.insert(i, prev);
                    }
                } else if let Some(slot @ (k, _)) = displacement(ops, a)
                    && displacement(ops, back.args[k as usize]) == Some((k, 0))
                    && *spill.get_or_insert(slot) == slot
                {
                    if let Some(prev) = cached
                        && crossed_store
                    {
                        reloads.push((i, prev));
                    }
                    cached.get_or_insert(i as V);
                    crossed_store = false;
                }
            }
            Op::X87(X87::StoreF64(a)) | Op::Store { addr: a, .. } => {
                let size = match *op {
                    Op::Store { size, .. } => i64::from(size),
                    _ => 8,
                };
                if let Some((dst, inc)) = address(a) {
                    if size > 8 {
                        cached = None;
                    }
                    crossed_store = true;
                    seen.retain(|&(src, step), _| {
                        (src + 8 <= dst && step <= inc) || (dst + size <= src && inc <= step)
                    });
                } else {
                    seen.clear();
                    cached = None;
                }
            }
            Op::Const(_)
            | Op::Param(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Load { .. }
            | Op::LoadState(_)
            | Op::StoreState(..)
            | Op::X87(
                X87::Arith(..)
                | X87::Pop
                | X87::PushSt(_)
                | X87::SetSt(_)
                | X87::Un(_)
                | X87::Xch(_),
            ) => {}
            _ => {
                seen.clear();
                cached = None;
            }
        }
    }
    if reloads.len() >= 2
        && let Bounds::Shared { span, .. } = &plan.bounds
        && span.stride >= 0
        && span.hi.abs_diff(span.lo) <= u32::MAX - 15
    {
        plan.spill = spill;
        plan.forwarded.extend(reloads);
    }
}

impl Lx<'_> {
    /// On a balanced x87 fast loop there is a preheader and an exact
    /// fallback in the same function. For a countdown, guard each
    /// advancing stream once, with the same biased span as check_loop_entry.
    pub(super) fn local_ranges(
        &mut self,
        id: &str,
        guard: &str,
        cond: V,
        back: &Edge,
    ) -> Option<()> {
        let bi = self.bi;
        let block = &self.r.blocks[bi];
        let ops = &block.ops;
        let counted = (|| {
            let Op::Bin(Bin::Ne, next, zero) = ops[cond as usize] else {
                return None;
            };
            let (counter, -1) = displacement(ops, next)? else {
                return None;
            };
            (matches!(ops[zero as usize], Op::Const(0)) && back.args[counter as usize] == next)
                .then_some(counter)
        })();
        let mut streams = BTreeMap::new();
        if counted.is_some() {
            streams = advancing(block, back, 4);
        }
        // A stationary base, e.g. the stack pointer for local spills,
        // needs no trip-count proof. Guard once for all iterations.
        for (k, (lo, hi, _)) in ranges(block) {
            if displacement(ops, back.args[k as usize]) == Some((k, 0)) {
                streams.insert(
                    k,
                    Span {
                        lo: lo.min(0),
                        hi: hi.max(0),
                        stride: 0,
                    },
                );
            }
        }
        if streams.is_empty() {
            return None;
        }
        let count = counted.map_or_else(|| "1".to_string(), |k| format!("%b{bi}_p{k}"));
        let ok = self.stream_check(id, &streams, &count, None);
        for &k in streams.keys() {
            self.linear_bases |= 1 << k;
        }
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %{id}body, label %{guard}slow, !prof !5"
        );
        Some(())
    }

    /// Include the current base as well as each displacement so widening
    /// a wrapping induction variable never changes the guest address.
    /// Independent bounds ensure linear addresses, not disjoint memory.
    fn stream_check(
        &mut self,
        id: &str,
        streams: &BTreeMap<u32, Span>,
        count: &str,
        incoming: Option<&Edge>,
    ) -> String {
        let mut ok = String::from("true");
        for (&k, &Span { lo, hi, stride }) in streams {
            let base = match incoming {
                Some(e) => self.val(e.args[k as usize]),
                None => format!("%b{}_p{k}", self.bi),
            };
            let limit = u32::MAX - hi.abs_diff(lo);
            let tag = format!("%{id}stream{k}");
            let _ = writeln!(
                self.body,
                "  {tag}n = sub i32 {count}, 1
  {tag}last = zext i32 {tag}n to i64
  {tag}lower = add i32 {base}, {lo}
  {tag}start = zext i32 {tag}lower to i64
  {tag}size = mul i64 {tag}last, {stride}
  {tag}end = add i64 {tag}start, {tag}size
  {tag}fits = icmp ule i64 {tag}end, {limit}
  {tag}ok = and i1 {ok}, {tag}fits"
            );
            ok = format!("{tag}ok");
        }
        ok
    }

    pub(super) fn packed_axpy(&self) -> Option<Axpy> {
        match self.loops.get(self.bi)?.as_ref()?.update? {
            Update::Axpy(a) => Some(a),
            Update::Divide(_) => None,
        }
    }

    fn quotients(&self) -> Option<Quotients> {
        match self.loops.get(self.bi)?.as_ref()?.update? {
            Update::Divide(d) => Some(d),
            Update::Axpy(_) => None,
        }
    }

    pub(super) fn divide_streams(&self) -> bool {
        self.quotients().is_some()
    }

    fn indexed_denominator(&self, addr: V) -> Option<(u32, i32)> {
        let q = self.quotients()?;
        let indexed = q.indexed?;
        (indexed.addr == addr).then_some((q.src, indexed.offset))
    }

    pub(super) fn ordinary_source(&self) -> Option<usize> {
        match self.loops.get(self.bi)?.as_ref()?.version {
            Version::Ordinary { source } => Some(source),
            _ => None,
        }
    }

    pub(super) fn counted(&self) -> Option<counted::Counted> {
        match &self.loops.get(self.bi)?.as_ref()?.bounds {
            Bounds::Counted(c) => Some(*c),
            _ => None,
        }
    }

    /// Preserve the original accesses through LLVM's own LICM, DSE and
    /// vectorization as well. CPU-private state needs no such restriction.
    pub(super) fn guest_volatile(&self) -> &'static str {
        if self.preserve_accesses || self.spill_slow || self.ordinary_source().is_some() {
            "volatile "
        } else {
            ""
        }
    }

    pub(super) fn reducing_f64(&self, i: usize) -> bool {
        self.loops
            .get(self.bi)
            .and_then(Option::as_ref)
            .filter(|plan| matches!(plan.version, Version::Reuse { .. }))
            .and_then(|plan| plan.scalar.as_ref())
            .is_some_and(|slot| slot.reducing_f64(i))
    }

    pub(super) fn redundant_store(&self, i: usize) -> bool {
        self.loops
            .get(self.bi)
            .and_then(Option::as_ref)
            .and_then(|plan| plan.scalar.as_ref())
            .is_some_and(|slot| slot.redundant_store(i))
    }

    // Preserve all volatile accesses and the SSA values of reused
    // loads. An element update can use a block-local displacement check
    // when the loop has no separate serial and ordinary copies.
    pub(super) fn fold_x87_read(&self, i: usize, addr: V, scale: Option<FSrc>) -> bool {
        let update = scale.is_some();
        let checked = match self.loops.get(self.bi) {
            Some(Some(plan)) => {
                // A duplicated scale times a memory term also occurs in
                // plain advancing streams. Keep the same reuse checks.
                (matches!(plan.version, Version::Reuse { .. })
                    || matches!(plan.version, Version::Original)
                        && matches!(scale, Some(FSrc::Mem64(_))))
                    && plan
                        .scalar
                        .as_ref()
                        .is_none_or(|slot| update && slot.forwarded(i, self.bi).is_none())
                    && !plan.forwarded.contains_key(&i)
                    && !plan.forwarded.values().any(|&v| v as usize == i)
            }
            Some(None) => update,
            None => false,
        };
        checked
            && self.guest_volatile().is_empty()
            && !self.paired_words.iter().any(|&(op, _, _)| op == i)
            && displacement(&self.r.blocks[self.bi].ops, addr)
                .is_some_and(|(k, _)| self.linear_bases & (1 << k) != 0)
    }

    pub(super) fn forwarded_load(&self, i: usize) -> Option<String> {
        let plan = self.loops.get(self.bi)?.as_ref()?;
        if let Some(value) = plan
            .scalar
            .as_ref()
            .and_then(|slot| slot.forwarded(i, self.bi))
        {
            return Some(value);
        }
        let source = *plan.forwarded.get(&i)?;
        // The raw SSA load is available only inside one straight-line
        // run of a Fixed block. A cloned window has its own value names.
        assert!(self.fast.is_empty() && (source as usize) < i);
        assert!(
            !self.r.blocks[self.bi].ops[source as usize..i]
                .iter()
                .any(x87win::barrier)
        );
        if matches!(plan.bounds, Bounds::Pairs(_)) {
            return Some(self.val(source));
        }
        Some(format!("{}src", self.val(source)))
    }

    /// At trip t all addresses are within [root + lo, root + hi] extended
    /// by t * |stride| in the stride direction. Bias the first endpoint
    /// into [0, MAX - width], measuring from MAX for descending loops.
    /// Bias wrap itself gives a value above the allowed interval. The
    /// last trip has unsigned index (count - 1) mod 2^32, even for count
    /// zero. The widened product plus the bias always fits in u64.
    fn shared_check(&mut self, tag: &str, count: &str, root: u32, span: &Span) -> String {
        let base = format!("%b{}_p{}", self.bi, root);
        let bias = if span.stride < 0 {
            format!("sub i32 {}, {base}", !span.hi)
        } else {
            format!("add i32 {base}, {}", span.lo)
        };
        let width = span.hi.abs_diff(span.lo);
        let limit = u32::MAX - width;
        let step = span.stride.unsigned_abs();
        let _ = writeln!(
            self.body,
            "  %{tag}_n = sub i32 {count}, 1\n  %{tag}_last = zext i32 %{tag}_n to i64\n  %{tag}_low = {bias}\n  %{tag}_base = zext i32 %{tag}_low to i64\n  %{tag}_delta = mul i64 %{tag}_last, {step}\n  %{tag}_end = add i64 %{tag}_base, %{tag}_delta\n  %{tag}_fits = icmp ule i64 %{tag}_end, {limit}"
        );
        format!("%{tag}_fits")
    }

    fn reuse_check(&mut self, plan: &Loop, tag: &str, e: &Edge) -> String {
        let _ = writeln!(
            self.body,
            "  %{tag}_parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{tag}_turns = icmp eq i8 %{tag}_parallel, 0"
        );
        let turns = format!("%{tag}_turns");
        if let Bounds::Stationary {
            conflicts,
            stream,
            width,
            ..
        } = &plan.bounds
        {
            let mut ok = turns;
            if let Some((ptr, end)) = *stream {
                // Limiting the positive distance to a multiple of eight
                // proves termination without wrap and covers every byte
                // in [start, limit). The record's high byte is inclusive.
                let start = self.val(e.args[ptr as usize]);
                let limit = self.val(e.args[end as usize]);
                let _ = writeln!(
                    self.body,
                    "  %{tag}_bytes = sub i32 {limit}, {start}
  %{tag}_tail = and i32 %{tag}_bytes, 7
  %{tag}_exact = icmp eq i32 %{tag}_tail, 0
  %{tag}_forward = icmp ult i32 {start}, {limit}
  %{tag}_linear = and i1 %{tag}_exact, %{tag}_forward
  %{tag}_high = add i32 %{tag}_low, {width}
  %{tag}_before = icmp ule i32 {limit}, %{tag}_low
  %{tag}_after = icmp ugt i32 {start}, %{tag}_high
  %{tag}_apart = or i1 %{tag}_before, %{tag}_after
  %{tag}_safe = and i1 %{tag}_linear, %{tag}_apart
  %{tag}_reuse = and i1 %{tag}_safe, {ok}"
                );
                ok = format!("%{tag}_reuse");
            }
            for (i, (low, high)) in conflicts.iter().enumerate() {
                let name = format!("%{tag}_gap{i}");
                let _ = writeln!(
                    self.body,
                    "  {name}d = sub i32 %{tag}_low, {low}\n  {name}apart = icmp ugt i32 {name}d, {}\n  {name} = and i1 {ok}, {name}apart",
                    high - low
                );
                ok = name;
            }
            return ok;
        }
        if let Some(update) = plan.update {
            let (src, dst, bytes, indexed) = match update {
                Update::Axpy(a) => (a.src, a.dst, a.bytes, None),
                Update::Divide(q) => (q.src, q.dst, q.bytes, q.indexed),
            };
            let mut turns = turns;
            if let Some(index) = indexed {
                let [a, b, d] = [dst, src, index.delta].map(|k| self.val(e.args[k as usize]));
                let _ = writeln!(
                    self.body,
                    "  %{tag}_sum = add i32 {a}, {d}
  %{tag}_indexed = add i32 %{tag}_sum, {}
  %{tag}_expected = add i32 {b}, {}
  %{tag}_same = icmp eq i32 %{tag}_indexed, %{tag}_expected
  %{tag}_aligned = and i1 {turns}, %{tag}_same",
                    index.displacement, index.offset
                );
                turns = format!("%{tag}_aligned");
            }
            // stream_check has bounded every starting address. Include
            // all bytes of the last elements before testing separation.
            let last = bytes - 1;
            let _ = writeln!(
                self.body,
                "  %{tag}_xlast = add i64 %{tag}stream{src}end, {last}
  %{tag}_ylast = add i64 %{tag}stream{dst}end, {last}
  %{tag}_xfirst = icmp ult i64 %{tag}_xlast, %{tag}stream{dst}start
  %{tag}_yfirst = icmp ult i64 %{tag}_ylast, %{tag}stream{src}start
  %{tag}_apart = or i1 %{tag}_xfirst, %{tag}_yfirst
  %{tag}_last = or i64 %{tag}_xlast, %{tag}_ylast
  %{tag}_room = icmp ule i64 %{tag}_last, 4294967295
  %{tag}_safe = and i1 %{tag}_room, %{tag}_apart
  %{tag}_reuse = and i1 %{tag}_safe, {turns}"
            );
            return format!("%{tag}_reuse");
        }
        if let (Some(scope), Bounds::Shared { span, .. }) = (plan.scope, &plan.bounds) {
            // The original bound covers the starting addresses. Reserve
            // seven more bytes for the tail of a double at the upper end.
            let limit = u32::MAX - span.hi.abs_diff(span.lo) - 7;
            let _ = writeln!(
                self.body,
                "  %{tag}_above = icmp uge i32 %{tag}_low, {}
  %{tag}_below = icmp ule i64 %{tag}_end, {limit}
  %{tag}_apart = and i1 %{tag}_above, %{tag}_below
  %{tag}_reuse = and i1 %{tag}_apart, {turns}",
                scope.end
            );
            return format!("%{tag}_reuse");
        }
        if let Some(slot) = &plan.scalar {
            return slot.check(self, tag, e, turns);
        }
        if let (Some((k, offset)), Bounds::Shared { span, .. }) = (plan.spill, &plan.bounds) {
            // A qword can overlap a store of up to eight bytes when its
            // start lies in [low - 7, high + delta + 7]. The biased unsigned
            // distance tests both ends, including wrap. The tighter limit
            // guarantees delta + width fits u32 before truncation.
            let ptr = self.val(e.args[k as usize]);
            let last = offset.wrapping_add(7);
            let width = span.hi.abs_diff(span.lo) + 15;
            let limit = u32::MAX - width;
            let _ = writeln!(
                self.body,
                "  %{tag}_spill = add i32 {ptr}, {last}
  %{tag}_dist = sub i32 %{tag}_spill, %{tag}_low
  %{tag}_span = add i64 %{tag}_delta, {width}
  %{tag}_size = trunc i64 %{tag}_span to i32
  %{tag}_apart = icmp uge i32 %{tag}_dist, %{tag}_size
  %{tag}_room = icmp ule i64 %{tag}_end, {limit}
  %{tag}_safe = and i1 %{tag}_room, %{tag}_apart
  %{tag}_reuse = and i1 %{tag}_safe, {turns}"
            );
            return format!("%{tag}_reuse");
        }
        turns
    }

    pub(super) fn check_loop_entry(&mut self, e: &Edge) {
        let to = e.to as usize;
        if to == self.bi {
            return;
        }
        let Some(Some(plan)) = self.loops.get(to) else {
            return;
        };
        let input = self.val(e.args[plan.input as usize]);
        let tag = format!("range{to}");
        let fits = match &plan.bounds {
            Bounds::Counted(c) => return c.guard(self, e),
            Bounds::Pairs(pairs) => return self.pair_guard(e, &input, pairs),
            Bounds::Streams(streams) => self.stream_check(&tag, streams, &input, Some(e)),
            Bounds::Shared { root, span } => self.shared_check(&tag, &input, *root, span),
            Bounds::Stationary { lo, width, .. } => {
                let _ = writeln!(
                    self.body,
                    "  %{tag}_low = add i32 {input}, {lo}\n  %{tag}_fits = icmp ule i32 %{tag}_low, {}",
                    u32::MAX - width
                );
                format!("%{tag}_fits")
            }
        };
        let _ = writeln!(
            self.body,
            "  br i1 {fits}, label %{tag}_ok, label %{tag}_wrap, !prof !5"
        );
        self.label(format!("{tag}_wrap"));
        self.commit_state(&e.args);
        vec_copy(&mut self.body, self.vmask, false, &tag);
        let _ = writeln!(
            self.body,
            "  %{tag}_resume = tail call i64 @t_{:x}_windows(ptr %st, ptr %mem, i32 {})\n  ret i64 %{tag}_resume",
            self.r.pc, self.r.blocks[to].pc as i32
        );
        self.label(format!("{tag}_ok"));
        if let Version::Reuse { ordinary } = plan.version {
            let reuse = self.reuse_check(plan, &tag, e);
            let _ = writeln!(
                self.body,
                "  br i1 {reuse}, label %{tag}_serial, label %{tag}_ordinary, !prof !5"
            );
            self.label(format!("{tag}_ordinary"));
            self.edge(ordinary, e.args.iter().map(|&a| self.val(a)).collect());
            self.label(format!("{tag}_serial"));
            if let Some(scope) = plan.scope {
                scope.declare(&mut self.body);
            }
        }
        if let Some(slot) = &plan.scalar {
            slot.load(&mut self.body, &tag);
        }
    }

    /// Several memory operands with one base can share an address calculation
    /// if their displacements don't wrap the guest address space. Check at
    /// block entry, before any effects. The normal multi-entry function can
    /// resume at this exact PC on failure, including on later iterations.
    pub(super) fn check_displacements(&mut self) {
        if self.counted().is_some() {
            return;
        }
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        // Only widen bases covered by the plan. A third register may
        // advance irregularly or have no usable bound at all.
        if let Some(Some(Loop {
            bounds: Bounds::Streams(streams),
            scalar,
            ..
        })) = self.loops.get(bi)
        {
            for &k in streams.keys() {
                self.linear_base(k);
            }
            if let Some(slot) = scalar {
                slot.preload(&mut self.body, bi);
            }
            return;
        }
        let mut ranges = ranges(b);
        if let Some(EbpFrame { root, lo, hi }) = self.ebp_frame
            && bi == root
        {
            ranges.insert(EBP, (lo, hi, 0));
        }
        match self.frame {
            Some(Frame::Arguments) => {
                ranges.remove(&P_ESP);
            }
            Some(Frame::Check { lo, hi, .. }) => {
                ranges.insert(6, (lo, hi, 0));
            }
            Some(Frame::Offset { root, delta, .. }) => {
                ranges.remove(&6);
                self.linear_bases |= 1 << 6;
                let _ = writeln!(
                    self.body,
                    "  %b{bi}_base6 = getelementptr i8, ptr %b{root}_base6, i64 {delta}"
                );
                // A loop repeatedly reading and updating a pair of doubles
                // needs only one wrapping add. Keep the inherited ESP proof,
                // but avoid a per-iteration guard just to widen that add.
                if ranges.len() == 1
                    && self.ebp_frame.is_none_or(|f| f.root != bi)
                    && let Some((&k, &(0, 8, _))) = ranges.first_key_value()
                    && b.ops.iter().any(
                        |op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi),
                    )
                    && b.ops.iter().filter_map(memory).all(|(a, size)| {
                        !matches!(displacement(&b.ops, a), Some((base, offset))
                            if base == k && (size != 8 || !matches!(offset, 0 | 8)))
                    })
                {
                    return;
                }
            }
            None => {}
        }
        let pairs = matches!(
            self.loops.get(bi),
            Some(Some(Loop {
                bounds: Bounds::Pairs(_),
                ..
            }))
        );
        if ranges.is_empty() && !pairs {
            return;
        }
        if pairs || !matches!(self.loops.get(bi), Some(Some(_))) {
            if !self.r.entries.contains(&(b.pc, bi as B)) {
                return;
            }
            let mut ok = if pairs {
                format!("%b{bi}_pairok1")
            } else {
                "true".to_string()
            };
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
            if let Some(Frame::Check {
                lo,
                hi,
                scope: Some(scope),
            }) = self.frame
            {
                let limit = u32::MAX - hi.abs_diff(lo) - 7;
                let end = scope.end;
                let _ = writeln!(
                    self.body,
                    "  %b{bi}_above = icmp uge i32 %b{bi}_base6low, {end}\n  %b{bi}_whole = icmp ule i32 %b{bi}_base6low, {limit}\n  %b{bi}_apart = and i1 %b{bi}_above, %b{bi}_whole\n  %b{bi}_parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1\n  %b{bi}_serial = icmp eq i8 %b{bi}_parallel, 0\n  %b{bi}_separate = and i1 %b{bi}_serial, %b{bi}_apart"
                );
                scope.declare(&mut self.body);
            }
        }
        for &k in ranges.keys() {
            self.linear_base(k);
        }
    }

    // In a counted dot product, successive addresses can feed x87
    // accumulators in descending stack order. SLP seeds the opposite lane
    // order from adjacent CPU stores on the cold exits. Keep these stores
    // in one helper so product pairs stay in address order on every trip.
    pub(super) fn resume_vectors(&mut self, tag: &str) {
        let depth = (self.vmask & TC_DEPTH_MASK) >> TC_DEPTH;
        if depth < 3
            || self.vmask & !(TC_X87 | TC_CHECK_CW | TC_DEPTH_MASK) != 0
            || !self.loops.iter().flatten().any(Loop::counted_dot)
        {
            vec_copy(&mut self.body, self.vmask, false, tag);
            return;
        }

        // TOP, status and control go back as usual. Pass the same private
        // slots, including popped values, without arithmetic or conversion.
        // Passing their address would prevent promotion of the local frame.
        vec_copy(&mut self.body, self.vmask & !TC_DEPTH_MASK, false, tag);
        let name = format!("@x87_commit_slots{depth}");
        let mut call = format!("  call void {name}(ptr %st");
        let mut args = format!("define internal void {name}(ptr %st");
        let mut stores = String::new();
        for k in 8 - depth..8 {
            let v = format!("%{tag}_slot{k}");
            let _ = writeln!(
                self.body,
                "  {v}p = getelementptr double, ptr %vst, i64 {k}
  {v} = load double, ptr {v}p, align 4, !tbaa !2"
            );
            let _ = write!(call, ", double {v}");
            let _ = write!(args, ", double %v{k}");
            let offset = TC_FPU_ST + 8 * k;
            let _ = writeln!(
                stores,
                "  %s{k} = getelementptr inbounds i8, ptr %st, i64 {offset}
  store double %v{k}, ptr %s{k}, align 8, !tbaa !2"
            );
        }
        let _ = writeln!(self.body, "{call})");
        self.declare(format!("{args}) noinline cold {{\n{stores}  ret void\n}}"));
    }

    pub(super) fn resume_block(&mut self, name: &str, tag: &str) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        for k in 0..NP as u32 {
            if self.dirty & (1 << k) != 0 {
                self.store_state(param_off(k), &format!("%b{bi}_p{k}"));
            }
        }
        self.resume_vectors(tag);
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
            "  %{name}_resume = tail call i64 @t_{:x}_windows({params}, ptr %mem, i32 {})\n  ret i64 %{name}_resume",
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

    pub(super) fn stack_alias(&self, addr: V, width: u8) -> String {
        if self.linear_bases != 0
            && let Some(c) = self.counted()
        {
            return c.alias(&self.r.blocks[self.bi].ops, addr);
        }
        if let Some((layout, scope)) = self.aligned {
            return layout.alias(&self.r.blocks[self.bi].ops, self.bi, addr, width, scope);
        }
        let Some(scope) = self.stack_scope else {
            return String::new();
        };
        let ops = &self.r.blocks[self.bi].ops;
        if let Some(q) = self.quotients() {
            let base = self
                .indexed_denominator(addr)
                .or_else(|| displacement(ops, addr));
            return match base {
                Some((k, _)) if k == q.dst => format!(", !alias.scope !{}", scope.list),
                Some((k, _)) if k == q.src => format!(", !noalias !{}", scope.list),
                _ => String::new(),
            };
        }
        if matches!(ops[addr as usize], Op::Const(_))
            || scope
                .stream
                .is_some_and(|k| displacement(ops, addr) == Some((k, 0)))
        {
            format!(", !alias.scope !{}", scope.list)
        } else if self.linear_bases & (1 << scope.base) != 0
            && matches!(displacement(ops, addr), Some((k, _)) if k == scope.base)
        {
            format!(", !noalias !{}", scope.list)
        } else {
            String::new()
        }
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
    /// (`kept` is of the block being emitted. A callback's latch emitted in
    /// its caller's block names every op, and `apart` only picks a form.)
    fn flat(&self, addr: V, below: i32) -> Option<(Root, i32)> {
        if self.addresses == Addresses::Wrapping {
            return None;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, c) = root_offset(ops, addr);
        // The address itself exists here; what it was computed from need
        // not, past the end of an x87 window's own function.
        let named = |v: V| {
            let i = v as usize;
            matches!(ops[i], Op::Param(_))
                || self.fast.contains(&i)
                || !self.kept.windows.iter().any(|w| w.contains(&i))
        };
        let c = c.wrapping_add(below);
        let flat = !matches!(ops[root.0 as usize], Op::Const(_))
            && named(root.0)
            && root.1.is_none_or(|(x, _)| named(x))
            && c != 0
            && (-FLAT_MAX..=FLAT_MAX).contains(&c)
            && !self.kept.apart.contains(&(root, c));
        flat.then_some((root, c))
    }

    /// The host pointer `{me}{ptr}` of the guest address `addr + below`,
    /// in the form guest_ptr documents, and nothing but that form: no
    /// check made for other accesses applies. `exact` is the guest's own
    /// 32-bit sum.
    fn plain_ptr(&mut self, addr: V, below: i32, exact: &str, names: [&str; 3]) -> String {
        let [me, index, ptr] = names;
        if let Some((root, c)) = self.flat(addr, below) {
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
        } else if let Some(&(k, offset)) = self.rows.get(&addr) {
            let _ = writeln!(
                self.body,
                "  {me}{ptr} = getelementptr i8, ptr %b{}_row{k}, i64 {offset}",
                self.bi
            );
        } else if let Some(EbpFrame { root, lo, hi }) = self.ebp_frame
            && root != self.bi
            && let Some((EBP, offset)) = displacement(&self.r.blocks[self.bi].ops, addr)
            && (lo..=hi).contains(&offset)
        {
            let _ = writeln!(
                self.body,
                "  {me}{ptr} = getelementptr i8, ptr %b{root}_base7, i64 {offset}"
            );
        } else if self.linear_bases != 0
            && let Some((k, offset)) = self
                .counted()
                .and_then(|c| c.pointer(addr))
                .or_else(|| self.indexed_denominator(addr))
                .or_else(|| displacement(&self.r.blocks[self.bi].ops, addr))
            && self.linear_bases & (1 << k) != 0
        {
            let _ = writeln!(
                self.body,
                "  {me}{ptr} = getelementptr i8, ptr %b{}_base{k}, i64 {offset}",
                self.bi
            );
        } else if let Some((layout, _)) = self.aligned
            && self.bi == layout.entry
            && let ops = &self.r.blocks[self.bi].ops
            && let Op::Bin(Bin::Add, lo, four) = ops[addr as usize]
            && matches!(ops[four as usize], Op::Const(4))
            && let (base, off) = base_offset(ops, lo)
            && base == layout.base
            && off & 7 == 0
        {
            // A dword at +4 from an eight-byte-aligned guest address
            // cannot wrap. Keep the two stores and their order intact.
            let a = self.val(lo);
            let _ = writeln!(
                self.body,
                "  {me}{index} = zext i32 {a} to i64\n  {me}lo = getelementptr i8, ptr %mem, i64 {me}{index}\n  {me}{ptr} = getelementptr i8, ptr {me}lo, i64 4"
            );
        } else {
            let exact = self.val(addr);
            return self.plain_ptr(addr, 0, &exact, [me, index, ptr]);
        }
        format!("{me}{ptr}")
    }
}
