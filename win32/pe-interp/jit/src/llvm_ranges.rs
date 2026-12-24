//! Guest addresses are computed modulo 2^32. Share the host pointer only
//! where the guest additions are proved not to cross zero.
use super::*;
use std::collections::BTreeMap;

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

    /// Share the base only for address operands covered by check_displacements.
    /// Keep the short scalar operand names stable in unchanged modules.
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
            let a = self.val(addr);
            let _ = writeln!(
                self.body,
                "  {me}{index} = zext i32 {a} to i64\n  {me}{ptr} = getelementptr i8, ptr %mem, i64 {me}{index}"
            );
        }
        format!("{me}{ptr}")
    }
}
