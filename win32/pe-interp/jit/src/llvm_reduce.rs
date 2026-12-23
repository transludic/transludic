//! Hint short dot products, vectorize repeated word fills, and recover
//! contiguous reductions from guest loops unrolled by the source compiler.
//! A checked prefix leaves a scalar tail to restore guest state.
use super::*;
use ranges::displacement;

/// A variable bit test which also carries the one-hot mask to a successor.
/// For a test alone, LLVM can use BT. With the second use that can leave
/// both BT and a variable shift through CL in the loop.
pub(super) fn word_mask(ops: &[Op]) -> Option<(V, V)> {
    let [.., Op::Br(Target::Block(out))] = ops else {
        return None;
    };
    let (cond, taken) = ops.iter().rev().find_map(|op| match op {
        Op::BrIf(c, Target::Block(edge)) => Some((*c, edge)),
        _ => None,
    })?;
    let test = match ops[cond as usize] {
        Op::Eqz(v) => v,
        Op::Bin(Bin::Eq | Bin::Ne, v, z) if matches!(ops[z as usize], Op::Const(0)) => v,
        _ => return None,
    };
    let Op::Bin(Bin::And, a, b) = ops[test as usize] else {
        return None;
    };
    let mask = match (&ops[a as usize], &ops[b as usize]) {
        (Op::Load { size: 4, .. }, _) => b,
        (_, Op::Load { size: 4, .. }) => a,
        _ => return None,
    };
    let Op::Bin(Bin::Shl, one, mut index) = ops[mask as usize] else {
        return None;
    };
    if !matches!(ops[one as usize], Op::Const(1))
        || !(taken.args.contains(&mask) || out.args.contains(&mask))
    {
        return None;
    }
    // Register BTS uses the low five bits, exactly like a dword SHL.
    // A narrower source mask changes those bits and must be retained.
    while let Op::Bin(Bin::And, src, bits) = ops[index as usize] {
        if !matches!(ops[bits as usize], Op::Const(m) if m & 31 == 31) {
            return None;
        }
        index = src;
    }
    matches!(ops[index as usize], Op::Param(_)).then_some((mask, index))
}

pub(super) fn register_spin(ops: &[Op]) -> bool {
    ops.len() <= 128
        && matches!(ops.first(), Some(Op::Spin(false)))
        && ops[1..].iter().all(|op| {
            matches!(
                op,
                Op::Const(_)
                    | Op::Param(_)
                    | Op::Bin(..)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::Select(..)
                    | Op::BrIf(_, Target::Block(_))
                    | Op::Br(Target::Block(_))
            )
        })
}

/// A register pair advanced by ADD low, immediate and ADC high, 0.
/// LLVM sees separate recurrences through the carry, so neither a final
/// result nor a periodic handoff is enough to move the sum out of the loop.
pub(super) struct WideSum {
    parts: [usize; 2],
    count: Option<usize>,
    step: u32,
    back: usize,
}

impl WideSum {
    pub(super) fn find(ops: &[Op], bi: usize, inc: &[(String, Vec<String>)]) -> Option<Self> {
        if inc.len() < 2 || !register_spin(ops) {
            return None;
        }
        let (branch, cond, e) = ops.iter().enumerate().find_map(|(i, op)| match op {
            Op::BrIf(c, Target::Block(e)) if e.to as usize == bi && e.poll.is_none() => {
                Some((i, *c, e))
            }
            _ => None,
        })?;
        for (hi, &next) in e.args[..P_FLAGS as usize].iter().enumerate() {
            let Op::Bin(Bin::Add, h, carry) = ops[next as usize] else {
                continue;
            };
            if !matches!(ops[h as usize], Op::Param(k) if k as usize == hi) {
                continue;
            }
            for (i, op) in ops[..=carry as usize].iter().enumerate() {
                let Op::Bin(Bin::LtU, sum, old) = *op else {
                    continue;
                };
                let Op::Bin(Bin::Add, left, imm) = ops[sum as usize] else {
                    continue;
                };
                let (Op::Param(lo), Op::Const(step)) = (&ops[old as usize], &ops[imm as usize])
                else {
                    continue;
                };
                let lo = *lo as usize;
                if lo >= P_FLAGS as usize
                    || lo == hi
                    || left != old
                    || e.args[lo] != sum
                    || !predicate::passes_bit(ops, i, carry)
                {
                    continue;
                }
                // Only replace an edge carrying those actual SSA values.
                let low = format!("%b{bi}_v{sum}");
                let high = format!("%b{bi}_v{next}");
                let back = inc
                    .iter()
                    .position(|(_, a)| a[lo] == low && a[hi] == high)?;
                let parts = [lo, hi];
                let count = Self::batch_count(&ops[..branch], cond, e, parts).filter(|&n| {
                    // A rewritten edge may have synthetic arguments.
                    inc[back].1.iter().enumerate().all(|(k, arg)| {
                        parts.contains(&k)
                            || if k == n {
                                *arg == format!("%b{bi}_v{}", e.args[k])
                            } else {
                                *arg == format!("%b{bi}_p{k}")
                            }
                    })
                });
                return Some(Self {
                    parts,
                    count,
                    step: *step,
                    back,
                });
            }
        }
        None
    }

    pub(super) fn replaces(&self, k: usize) -> bool {
        self.parts.contains(&k) || self.count == Some(k)
    }

    /// Skip only register arithmetic with a single decrement-and-test
    /// backedge. Besides the count and the proven wide sum, every input
    /// (including the flags) must be passed back unchanged.
    fn batch_count(ops: &[Op], cond: V, edge: &Edge, pair: [usize; 2]) -> Option<usize> {
        use Bin::*;
        if !ops[1..].iter().all(|op| {
            matches!(
                op,
                Op::Param(_)
                    | Op::Const(_)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::Bin(Add | Sub | And | Or | Xor | Shl | Eq | Ne | LtU, _, _)
            )
        }) {
            return None;
        }
        let n = decrement(ops, cond, edge)? as usize;
        if n >= P_FLAGS as usize || pair.contains(&n) {
            return None;
        }
        edge.args
            .iter()
            .enumerate()
            .all(|(k, &v)| {
                k == n
                    || pair.contains(&k)
                    || matches!(ops[v as usize], Op::Param(p) if p as usize == k)
            })
            .then_some(n)
    }

    /// Carry the entry registers unchanged and advance a single wrapping
    /// i64 delta from zero. Reset it on all other incoming edges. The
    /// last trip always executes the original body for the outgoing state.
    pub(super) fn emit(&self, out: &mut String, bi: usize, inc: &[(String, Vec<String>)]) {
        let p = format!("%b{bi}_wide");
        for (name, kind, src) in [
            ("lo", "i32", Some(self.parts[0])),
            ("hi", "i32", Some(self.parts[1])),
            ("delta", "i64", None),
        ] {
            let _ = write!(out, "  {p}{name} = phi {kind} ");
            for (i, (label, args)) in inc.iter().enumerate() {
                let sep = if i == 0 { "" } else { ", " };
                let val = match (i == self.back, src) {
                    (true, Some(_)) => format!("{p}{name}"),
                    (true, None) => format!("{p}next"),
                    (false, Some(k)) => args[k].clone(),
                    (false, None) => "0".into(),
                };
                let _ = write!(out, "{sep}[ {val}, %{label} ]");
            }
            out.push('\n');
        }
        let [lo, hi] = self.parts;
        let step = self.step;
        let mut delta = format!("{p}delta");
        if let Some(n) = self.count {
            let list: Vec<_> = inc
                .iter()
                .map(|(label, args)| format!("[ {}, %{label} ]", args[n]))
                .collect();
            // Advance only to the next handoff or last iteration, whichever
            // comes first. Both limits exclude the trip that performs the
            // check or exits. A zero guest count means 2^32 iterations.
            let _ = writeln!(
                out,
                "  {p}count = phi i32 {}
  {p}spin = load i32, ptr %spins, align 4
  {p}neg = xor i32 {p}spin, -1
  {p}until = and i32 {p}neg, 4095
  {p}last = sub i32 {p}count, 1
  {p}short = icmp ult i32 {p}last, {p}until
  {p}skip = select i1 {p}short, i32 {p}last, i32 {p}until
  {p}sp = add i32 {p}spin, {p}skip
  store i32 {p}sp, ptr %spins, align 4
  %b{bi}_p{n} = sub i32 {p}count, {p}skip
  {p}n = zext i32 {p}skip to i64
  {p}by = mul i64 {p}n, {step}
  {p}at = add i64 {p}delta, {p}by",
                list.join(", ")
            );
            delta = format!("{p}at");
        }
        let _ = writeln!(
            out,
            "  {p}next = add i64 {delta}, {step}\n  {p}base = zext i32 {p}lo to i64\n  {p}sum = add i64 {p}base, {delta}\n  {p}carry = lshr i64 {p}sum, 32\n  {p}upper = trunc i64 {p}carry to i32\n  %b{bi}_p{lo} = trunc i64 {p}sum to i32\n  %b{bi}_p{hi} = add i32 {p}hi, {p}upper"
        );
    }
}

/// Short integer dot products can contain a gather (a load selecting
/// another load). LLVM often leaves the wrapping guest addresses scalar.
/// Expose independent loads from later iterations without promising any
/// alignment, disjointness, or non-wrapping address arithmetic.
pub(super) fn load_product(block: &Block, to: B) -> bool {
    let ops = &block.ops;
    if ops.len() > 128 {
        return false;
    }
    let mut back = None;
    let mut loads = 0;
    for op in ops {
        match op {
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => {}
            Op::Load { size: 4, .. } if loads < 3 => loads += 1,
            Op::BrIf(_, Target::Block(e)) if back.is_none() && e.to == to && e.poll.is_none() => {
                back = Some(e);
            }
            Op::Br(Target::Block(e)) if e.to != to && e.poll.is_none() => {}
            _ => return false,
        }
    }
    let Some(edge) = back else {
        return false;
    };
    let load = |v: V| matches!(ops[v as usize], Op::Load { .. });
    let product = |v: V| matches!(ops[v as usize], Op::Bin(Bin::Mul, a, b) if load(a) && load(b));
    edge.args[..P_FLAGS as usize]
        .iter()
        .enumerate()
        .any(|(k, &v)| {
            let acc = |v: V| matches!(ops[v as usize], Op::Param(p) if p as usize == k);
            matches!(ops[v as usize], Op::Bin(Bin::Add, a, b)
            if acc(a) && product(b) || acc(b) && product(a))
        })
}

/// One m64 pair per trip, accumulated in ST(1). Expose independent loads
/// and products to LLVM without changing the order of additions, the
/// final popped slot or guest address arithmetic. Skip stores and polls.
pub(super) fn x87_dot(ops: &[Op], to: B) -> bool {
    ops.len() <= 128 && dot_terms(ops, to) == Some(1)
}

fn dot_body(ops: &[Op]) -> impl Iterator<Item = &Op> {
    ops.iter().filter(|op| {
        !matches!(
            op,
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
        )
    })
}

fn dot_terms(ops: &[Op], to: B) -> Option<usize> {
    let mut body = dot_body(ops).peekable();
    let mut terms = 0;
    while matches!(body.peek(), Some(Op::X87(X87::LoadF64(_)))) {
        body.next();
        if !matches!(
            body.next(),
            Some(Op::X87(X87::Arith(FOp::Mul, 0, FSrc::Mem64(_))))
        ) || !matches!(
            body.next(),
            Some(Op::X87(X87::Arith(FOp::Add, 1, FSrc::St(0))))
        ) || !matches!(body.next(), Some(Op::X87(X87::Pop)))
        {
            return None;
        }
        terms += 1;
    }
    (terms > 0
        && matches!(body.next(), Some(Op::BrIf(_, Target::Block(e))) if e.to == to && e.poll.is_none())
        && matches!(body.next(), Some(Op::Br(Target::Block(e))) if e.to != to && e.poll.is_none())
        && body.next().is_none()).then_some(terms)
}

/// A repeated FADDP can carry a pending quieting operation to the
/// latch. Select only its last add so SLP can still group products.
pub(super) fn dot_tail(ops: &[Op], bi: usize) -> Option<usize> {
    if ops.len() > 256 || dot_terms(ops, bi as B)? < 2 {
        return None;
    }
    ops.iter()
        .rposition(|op| matches!(op, Op::X87(X87::Arith(FOp::Add, 1, FSrc::St(0)))))
}

/// Expose independent columns to LLVM's loop vectorizer. Require a
/// preheader that seeds the accumulator and a latch that stores it,
/// with no other memory operations. The hint changes no alias facts.
/// Cap full unrolling at 64 products and one such loop per function.
pub(super) fn nested_dot(r: &Region, entry: usize) -> Option<usize> {
    let incoming = predicate::uninterrupted(r, entry)?;
    r.blocks.iter().enumerate().find_map(|(i, b)| {
        let ops = &b.ops;
        if i == entry || incoming[i] != 2 || ops.len() > 256 {
            return None;
        }
        let terms = dot_terms(ops, i as B)?;
        let [
            ..,
            Op::BrIf(c, Target::Block(back)),
            Op::Br(Target::Block(out)),
        ] = &ops[..]
        else {
            return None;
        };
        let Op::Bin(Bin::Ne, next, zero) = ops[*c as usize] else {
            return None;
        };
        let (count, -1) = displacement(ops, next)? else {
            return None;
        };
        if !matches!(ops[zero as usize], Op::Const(0)) || back.args[count as usize] != next {
            return None;
        }
        let latch = dot_body(&r.blocks[out.to as usize].ops)
            .take(5)
            .collect::<Vec<_>>();
        let [
            Op::X87(X87::StoreF64(_)),
            Op::X87(X87::Pop),
            Op::BrIf(_, Target::Block(outer)),
            Op::Br(_),
        ] = &latch[..]
        else {
            return None;
        };
        let header = &r.blocks[outer.to as usize].ops;
        let seed = dot_body(header).take(3).collect::<Vec<_>>();
        let [
            Op::X87(X87::LoadF64(_) | X87::PushF32(_)),
            Op::Br(Target::Block(start)),
        ] = &seed[..]
        else {
            return None;
        };
        if start.to as usize != i {
            return None;
        }
        let Op::Const(trips @ 2..=64) = header[start.args[count as usize] as usize] else {
            return None;
        };
        (terms * trips as usize <= 64 && ops.len() * trips as usize <= 4096).then_some(i)
    })
}

/// A short compare and conditional exchange followed by a separate loop
/// latch. A pair amortizes pointer and branch overhead without replicating
/// the data-dependent branch many times. The hint alone permits no change
/// to the guest loads and stores when adjacent pairs overlap.
pub(super) fn conditional_pair(r: &Region, latch: usize, head: B) -> bool {
    let [step @ .., Op::Br(_)] = &r.blocks[latch].ops[..] else {
        return false;
    };
    let [
        compare @ ..,
        Op::BrIf(_, Target::Block(skip)),
        Op::Br(Target::Block(take)),
    ] = &r.blocks[head as usize].ops[..]
    else {
        return false;
    };
    if skip.to as usize != latch
        || take.to == head
        || take.to == skip.to
        || skip.poll.is_some()
        || take.poll.is_some()
    {
        return false;
    }
    let [swap @ .., Op::Br(Target::Block(join))] = &r.blocks[take.to as usize].ops[..] else {
        return false;
    };
    if join.to != skip.to || join.poll.is_some() || step.len() + compare.len() + swap.len() > 128 {
        return false;
    }
    let pure = |op: &Op| {
        matches!(
            op,
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
        )
    };
    // Keep the final flag computations on the branch's fallthrough.
    let mut branches = step.iter().filter(|op| !pure(op));
    if !matches!(branches.next(), Some(Op::BrIf(_, Target::Block(e))) if e.to == head && e.poll.is_none())
        || branches.next().is_some()
    {
        return false;
    }
    let mut loads = compare.iter().filter(|op| !pure(op));
    let mut stores = swap.iter().filter(|op| !pure(op));
    let mut first = None;
    for _ in 0..2 {
        let (Some(Op::Load { size: 4, .. }), Some(Op::Store { size: 4, val, .. })) =
            (loads.next(), stores.next())
        else {
            return false;
        };
        let Op::Param(reg) = swap[*val as usize] else {
            return false;
        };
        let source = take.args[reg as usize];
        if Some(source) == first || !matches!(compare.get(source as usize), Some(Op::Load { .. })) {
            return false;
        }
        first = Some(source);
    }
    loads.next().is_none() && stores.next().is_none()
}

/// A conditional exchange can leave its last dword in a register for
/// the next comparison. Both paths must define that word, either by
/// reading it without intervening writes or by storing it last.
#[derive(Clone, Copy)]
pub(super) struct Exchange {
    pub head: usize,
    pub preheader: usize,
    pub load: usize,
    pub unchanged: V,
    pub stored: V,
}

impl Exchange {
    pub(super) fn find(r: &Region, entry: usize) -> Option<Self> {
        if r.split || r.blocks.len() > 32 {
            return None;
        }
        for (latch, block) in r.blocks.iter().enumerate() {
            for op in &block.ops {
                if let Op::BrIf(_, Target::Block(back)) = op
                    && (back.to as usize) < latch
                    && conditional_pair(r, latch, back.to)
                    && let Some(plan) = Self::check(r, entry, latch, back)
                {
                    return Some(plan);
                }
            }
        }
        None
    }

    // Express a guest dword address as (register << shift) + displacement.
    // All arithmetic, including the induction step, wraps at 32 bits.
    fn address(ops: &[Op], addr: V) -> Option<(u32, u32, i32)> {
        let (base, mut off) = ranges::base_offset(ops, addr);
        let shift = match ops[base as usize] {
            Op::Param(k) => return Some((k, 0, off)),
            Op::Bin(Bin::Add, a, b) => {
                let Op::Const(n) = ops[a as usize] else {
                    return None;
                };
                off = off.wrapping_add(n as i32);
                b
            }
            _ => base,
        };
        let Op::Bin(Bin::Shl, i, bits) = ops[shift as usize] else {
            return None;
        };
        let Op::Param(k) = ops[i as usize] else {
            return None;
        };
        matches!(ops[bits as usize], Op::Const(2)).then_some((k, 2, off))
    }

    fn check(r: &Region, entry: usize, latch: usize, back: &Edge) -> Option<Self> {
        let head = back.to as usize;
        let ops = &r.blocks[head].ops;
        let [
            ..,
            Op::BrIf(_, Target::Block(skip)),
            Op::Br(Target::Block(take)),
        ] = ops.as_slice()
        else {
            return None;
        };
        let swap = take.to as usize;
        let writes = &r.blocks[swap].ops;
        let Op::Br(Target::Block(join)) = writes.last()? else {
            return None;
        };
        let mut reads = ops.iter().enumerate().filter_map(|(i, op)| match op {
            Op::Load { addr, .. } => Some((i, *addr)),
            _ => None,
        });
        let (unchanged, right) = reads.next()?;
        let (load, left) = reads.next()?;
        let (k, shift, off) = Self::address(ops, right)?;
        let slot = k as usize;
        let (dst, val) = writes.iter().rev().find_map(|op| match *op {
            Op::Store { addr, val, .. } => Some((addr, val)),
            _ => None,
        })?;
        let Op::Param(src) = writes[val as usize] else {
            return None;
        };
        if Self::address(ops, left)? != (k, shift, off.wrapping_sub(4))
            || Self::address(writes, dst)? != (k, shift, off)
            || displacement(ops, skip.args[slot]) != Some((k, 0))
            || displacement(ops, take.args[slot]) != Some((k, 0))
            || displacement(writes, join.args[slot]) != Some((k, 0))
            || displacement(&r.blocks[latch].ops, back.args[slot]) != Some((k, 4 >> shift))
        {
            return None;
        }
        // Only the primary copy has a single entry. Exclude any side
        // entrance, call continuation or poll between comparisons.
        let inside = |b| [head, swap, latch].contains(&b);
        if inside(entry) {
            return None;
        }
        let mut pre = None;
        for (bi, b) in r.blocks.iter().enumerate() {
            for op in &b.ops {
                match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e))
                        if inside(e.to as usize)
                            && ![back, skip, take, join]
                                .iter()
                                .any(|&edge| std::ptr::eq(e, edge)) =>
                    {
                        if inside(bi)
                            || !matches!(op, Op::Br(_))
                            || e.to as usize != head
                            || e.poll.is_some()
                            || pre.replace(bi).is_some()
                        {
                            return None;
                        }
                    }
                    Op::Call(c) if c.cont.is_some_and(|b| inside(b as usize)) => return None,
                    _ => {}
                }
            }
        }
        Some(Self {
            head,
            preheader: pre?,
            load,
            unchanged: unchanged as V,
            stored: take.args[src as usize],
        })
    }
}

/// Direct addresses that advance by four modulo 2^32 on the only backedge.
/// The second stream may be a wrapping sum of an advancing pointer and
/// an invariant delta. An indirect load in the same product still uses
/// the original i32 address on every trip.
fn stream(ops: &[Op], back: &Edge, addr: V) -> Option<(u32, Option<u32>)> {
    let stride = |k: u32| {
        let (reg, step) = displacement(ops, back.args[k as usize])?;
        (reg == k).then_some(step)
    };
    match ops[addr as usize] {
        Op::Param(k) if stride(k) == Some(4) => Some((k, None)),
        Op::Bin(Bin::Add, a, b) => {
            let (Op::Param(x), Op::Param(y)) = (&ops[a as usize], &ops[b as usize]) else {
                return None;
            };
            match (stride(*x)?, stride(*y)?) {
                (0, 4) | (4, 0) => Some((*x, Some(*y))),
                _ => None,
            }
        }
        _ => None,
    }
}

/// A direct caller can pass a small constant length on the stack.
/// Treat this as a hint since the callee may change the length or use an
/// unrelated argument. Check the header register on every entry and keep
/// the original loop on a mismatch. Bound the fully unrolled copy to 32
/// trips and decline conflicting constant arguments.
fn suggested_count(caller: &Region, leaf: &Region) -> Option<u32> {
    let mut hint = None;
    for b in &caller.blocks {
        if let Some(inputs) = args::inputs(b, leaf) {
            for (_, v) in inputs {
                if let Op::Const(n @ 2..=32) = b.ops[v as usize]
                    && hint.replace(n).is_some_and(|old| old != n)
                {
                    return None;
                }
            }
        }
    }
    hint
}

impl Lx<'_> {
    /// Give LLVM a single host-width induction variable for two streams.
    /// Duplicate only the loop, keeping its original register, flag and
    /// control-flow computations in both copies. Each first address wraps
    /// as usual. A full byte-range check makes subsequent offsets linear.
    pub(super) fn product_loop(&mut self, caller: &Region) -> Option<()> {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        if caller.pc == self.r.pc || self.values.is_some() || !load_product(b, bi as B) {
            return None;
        }
        let ops = &b.ops;
        let branch = ops.iter().position(|op| matches!(op, Op::BrIf(..)))?;
        let [
            Op::BrIf(cond, Target::Block(back)),
            ..,
            Op::Br(Target::Block(exit)),
        ] = &ops[branch..]
        else {
            return None;
        };
        let Op::Bin(Bin::Ne, next, zero) = ops[*cond as usize] else {
            return None;
        };
        let (count, -1) = displacement(ops, next)? else {
            return None;
        };
        if !matches!(ops[zero as usize], Op::Const(0)) || back.args[count as usize] != next {
            return None;
        }
        let mut streams = Vec::new();
        for (v, op) in ops[..branch].iter().enumerate() {
            if let Op::Load { addr, .. } = *op
                && let Some((x, y)) = stream(ops, back, addr)
            {
                streams.push((v, x, y));
            }
        }
        if streams.len() != 2 {
            return None;
        }
        let hint = suggested_count(caller, self.r)?;
        let tag = self.fresh("product");
        let t = format!("%{tag}");
        let _ = writeln!(
            self.body,
            "  {t}n = zext i32 %b{bi}_p{count} to i64
  {t}bytes = shl i64 {t}n, 2
  {t}match = icmp eq i64 {t}n, {hint}"
        );
        let mut checked = format!("{t}match");
        for &(v, x, y) in &streams {
            let q = y.map_or_else(|| "0".to_string(), |k| format!("%b{bi}_p{k}"));
            let _ = writeln!(
                self.body,
                "  {t}s{v} = add i32 %b{bi}_p{x}, {q}
  {t}a{v} = zext i32 {t}s{v} to i64
  {t}end{v} = add i64 {t}a{v}, {t}bytes
  {t}fits{v} = icmp ule i64 {t}end{v}, 4294967296
  {t}ok{v} = and i1 {t}fits{v}, {checked}
  {t}mem{v} = getelementptr i8, ptr %mem, i64 {t}a{v}"
            );
            checked = format!("{t}ok{v}");
        }
        let _ = writeln!(
            self.body,
            "  {t}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  {t}serial = icmp eq i8 {t}mode, 0
  {t}safe = and i1 {t}serial, {checked}
  br i1 {t}safe, label {t}linear, label {t}ordered, !prof !5"
        );
        let entry = self.cur.clone();
        self.fast = 0..ops.len();
        for (suffix, linear) in [("ordered", false), ("linear", true)] {
            let id = format!("{tag}{suffix}");
            self.fast_suffix = Some(suffix);
            self.label(id.clone());
            for (k, &v) in back.args.iter().enumerate() {
                let next = self.val(v);
                let first = if linear && k == count as usize {
                    hint.to_string()
                } else {
                    format!("%b{bi}_p{k}")
                };
                let _ = writeln!(
                    self.body,
                    "  %b{bi}_p{k}{suffix} = phi i32 [ {first}, %{entry} ], [ {next}, %{id}back ]"
                );
            }
            let unroll = if linear {
                let _ = writeln!(
                    self.body,
                    "  {t}i = phi i64 [ 0, %{entry} ], [ {t}next, %{id}back ]
  {t}next = add i64 {t}i, 1"
                );
                let mut start = 0;
                for &(v, ..) in &streams {
                    self.ops(start..v, None);
                    let me = self.val(v as V);
                    let _ = writeln!(
                        self.body,
                        "  {me}p = getelementptr i32, ptr {t}mem{v}, i64 {t}i
  {me} = load i32, ptr {me}p, align 1, !tbaa !4"
                    );
                    start = v + 1;
                }
                self.ops(start..branch, None);
                ", !llvm.loop !16"
            } else {
                self.preserve_accesses = true;
                self.ops(0..branch, None);
                ""
            };
            let test = self.val(*cond);
            let _ = writeln!(
                self.body,
                "  %{id}again = icmp ne i32 {test}, 0
  br i1 %{id}again, label %{id}back, label %{id}done
{id}back:
  br label %{id}{unroll}"
            );
            self.label(format!("{id}done"));
            self.ops(branch + 1..ops.len() - 1, None);
            self.edge(exit.to, exit.args.iter().map(|&v| self.val(v)).collect());
            self.preserve_accesses = false;
        }
        self.fast = 0..0;
        self.fast_suffix = None;
        Some(())
    }
}

struct Reduction {
    count: u32,
    acc: u32,
    op: &'static str,
    lanes: usize,
    base: (u32, i32),
    index: Option<(u32, i32)>,
}

/// The offsets must cover exactly one stride, with no gaps or duplicates.
fn series(ops: &[Op], edge: &Edge, entries: &mut [(u32, i32)], width: i32) -> Option<(u32, i32)> {
    entries.sort_unstable();
    let &(reg, first) = entries.first()?;
    for (i, &pair) in entries.iter().enumerate() {
        if pair != (reg, first.checked_add(i as i32 * width)?) {
            return None;
        }
    }
    let step = entries.len() as i32 * width;
    (displacement(ops, edge.args[reg as usize])? == (reg, step)).then_some((reg, first))
}

fn countdown(ops: &[Op], to: B) -> Option<(u32, &[Op], &Edge)> {
    let [body @ .., Op::BrIf(c, Target::Block(edge)), Op::Br(_)] = ops else {
        return None;
    };
    if edge.to != to || edge.poll.is_some() || body.len() > 256 {
        return None;
    }
    Some((decrement(ops, *c, edge)?, body, edge))
}

fn decrement(ops: &[Op], cond: V, edge: &Edge) -> Option<u32> {
    let Op::Bin(Bin::Ne, next, zero) = ops[cond as usize] else {
        return None;
    };
    let (count, -1) = displacement(ops, next)? else {
        return None;
    };
    if !matches!(ops[zero as usize], Op::Const(0)) || edge.args[count as usize] != next {
        return None;
    }
    Some(count)
}

/// A pair of descending streams, one updated by adding the other.
/// Interleave independent vectors to amortize both wrapping address
/// updates and the backedge. LLVM still checks for overlap and wrap.
pub(super) fn descending_add(ops: &[Op], to: B) -> bool {
    let Some(i) = ops.iter().position(|op| matches!(op, Op::BrIf(..))) else {
        return false;
    };
    let Op::BrIf(cond, Target::Block(back)) = &ops[i] else {
        return false;
    };
    if back.to != to || back.poll.is_some() || decrement(ops, *cond, back).is_none() {
        return false;
    }
    let mut loads = 0;
    let mut update = None;
    for op in &ops[..i] {
        match *op {
            Op::Const(_) | Op::Param(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => {}
            Op::Load { size: 4, .. } => loads += 1,
            Op::Store { size: 4, addr, val } if loads == 2 && update.is_none() => {
                update = Some((addr, val))
            }
            _ => return false,
        }
    }
    let Some((dest, val)) = update else {
        return false;
    };
    let Op::Bin(Bin::Add, x, y) = ops[val as usize] else {
        return false;
    };
    let (Op::Load { addr: a, .. }, Op::Load { addr: b, .. }) = (&ops[x as usize], &ops[y as usize])
    else {
        return false;
    };
    let source = if *a == dest {
        *b
    } else if *b == dest {
        *a
    } else {
        return false;
    };
    let (Op::Param(k), Op::Bin(Bin::Add, a, b)) = (&ops[dest as usize], &ops[source as usize])
    else {
        return false;
    };
    loads == 2
        && displacement(ops, back.args[*k as usize]) == Some((*k, -4))
        && [(*a, *b), (*b, *a)].into_iter().any(|(base, offset)| {
            base == dest
                && matches!(ops[offset as usize], Op::Param(delta)
                if displacement(ops, back.args[delta as usize]) == Some((delta, 0)))
        })
}

fn recognize(block: &Block, to: B) -> Option<Reduction> {
    let ops = &block.ops;
    let (count, body, edge) = countdown(ops, to)?;
    let mut loads = Vec::new();
    for (v, op) in body.iter().enumerate() {
        match op {
            Op::Load { size: 4, .. } => loads.push(v as V),
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => (),
            _ => return None,
        }
    }
    if loads.is_empty() || loads.len() > 16 {
        return None;
    }
    for (k, &root) in edge.args.iter().enumerate() {
        let Op::Bin(bin, ..) = ops[root as usize] else {
            continue;
        };
        let op = match bin {
            Bin::Xor => "xor",
            Bin::Or => "or",
            Bin::And => "and",
            Bin::Add => "add",
            _ => continue,
        };
        let acc = k as u32;
        let mut words = Vec::new();
        let mut indices = Vec::new();
        let mut unseen = loads.clone();
        let mut seen_acc = false;
        let mut todo = vec![root];
        // Stop at each affine term. Bound expansion even for a shared DAG.
        let mut budget = 4 * loads.len() + 1;
        while let Some(v) = todo.pop() {
            if budget == 0 {
                return None;
            }
            budget -= 1;
            match ops[v as usize] {
                Op::Param(p) if p == acc && !seen_acc => seen_acc = true,
                Op::Load { addr, .. } => {
                    unseen.swap_remove(unseen.iter().position(|&x| x == v)?);
                    words.push(displacement(ops, addr)?);
                }
                Op::Bin(b, l, r) if b == bin && displacement(ops, v).is_none() => {
                    todo.extend([l, r]);
                }
                _ => indices.push(displacement(ops, v)?),
            }
        }
        if !seen_acc || !unseen.is_empty() {
            continue;
        }
        let base = series(ops, edge, &mut words, 4)?;
        let index = if indices.is_empty() {
            None
        } else if indices.len() == words.len() {
            Some(series(ops, edge, &mut indices, 1)?)
        } else {
            return None;
        };
        let mut regs = vec![count, acc, base.0];
        if let Some((reg, _)) = index {
            regs.push(reg);
        }
        regs.sort_unstable();
        if regs.windows(2).any(|w| w[0] == w[1]) {
            return None;
        }
        // Every other input must be invariant. Other outputs are dead on
        // entry and are reconstructed by the final scalar guest iteration.
        for op in body {
            if let Op::Param(k) = *op
                && !regs.contains(&k)
                && !matches!(ops[edge.args[k as usize] as usize], Op::Param(p) if p == k)
            {
                return None;
            }
        }
        return Some(Reduction {
            count,
            acc,
            op,
            lanes: words.len(),
            base,
            index,
        });
    }
    None
}

impl Lx<'_> {
    pub(super) fn reduce_prefix(&mut self, to: B, args: &mut [String]) {
        if self.tc.is_none() || to as usize == self.bi {
            return;
        }
        if let Some(plan) = descending(&self.r.blocks[to as usize], to) {
            self.descending_prefix(plan, args);
            return;
        }
        if let Some(plan) = fill(&self.r.blocks[to as usize], to) {
            self.fill_prefix(plan, args);
            return;
        }
        let Some(Reduction {
            count,
            acc,
            op,
            lanes,
            base: (ptr, offset),
            index,
        }) = recognize(&self.r.blocks[to as usize], to)
        else {
            return;
        };
        let tag = self.fresh("reduce");
        let t = format!("%{tag}");
        let start = &self.cur;
        let p = &args[ptr as usize];
        let n = &args[count as usize];
        let seed = &args[acc as usize];
        // Compute the first address *with* guest wrap, then require all
        // bytes of the prefix to fit contiguously in the guest address space.
        let _ = writeln!(
            self.body,
            r#"  {t}first = add i32 {p}, {offset}
  {t}addr = zext i32 {t}first to i64
  {t}prev = sub i32 {n}, 1
  {t}trips = zext i32 {t}prev to i64
  {t}words = mul i64 {t}trips, {lanes}
  {t}bytes = shl i64 {t}words, 2
  {t}end = add i64 {t}addr, {t}bytes
  {t}fits = icmp ule i64 {t}end, 4294967296
  {t}many = icmp ugt i32 {n}, 1
  {t}ok = and i1 {t}fits, {t}many
  {t}mem = getelementptr i8, ptr %mem, i64 {t}addr
  br i1 {t}ok, label {t}, label {t}join
{tag}:
  {t}i = phi i64 [ 0, %{start} ], [ {t}next, {t} ]
  {t}sum = phi i32 [ {seed}, %{start} ], [ {t}result, {t} ]
  {t}a = getelementptr i32, ptr {t}mem, i64 {t}i
  {t}x = load i32, ptr {t}a, align 1, !tbaa !4"#
        );
        let value = if let Some((k, first)) = index {
            let idx = &args[k as usize];
            let _ = writeln!(
                self.body,
                r#"  {t}j = trunc i64 {t}i to i32
  {t}base = add i32 {idx}, {first}
  {t}idx = add i32 {t}base, {t}j
  {t}term = {op} i32 {t}x, {t}idx"#
            );
            format!("{t}term")
        } else {
            format!("{t}x")
        };
        let _ = writeln!(
            self.body,
            r#"  {t}result = {op} i32 {t}sum, {value}
  {t}next = add nuw i64 {t}i, 1
  {t}done = icmp eq i64 {t}next, {t}words
  {t}delta = trunc i64 {t}bytes to i32
  {t}ptr = add i32 {p}, {t}delta"#
        );
        if let Some((k, _)) = index {
            let idx = &args[k as usize];
            let _ = writeln!(
                self.body,
                "  {t}di = trunc i64 {t}words to i32\n  {t}index = add i32 {idx}, {t}di"
            );
        }
        let _ = writeln!(
            self.body,
            "  br i1 {t}done, label {t}join, label {t}\n{tag}join:"
        );
        let mut merge = |k: u32, val: String| {
            let old = &mut args[k as usize];
            let _ = writeln!(
                self.body,
                "  {t}p{k} = phi i32 [ {old}, %{start} ], [ {val}, {t} ]"
            );
            *old = format!("{t}p{k}");
        };
        merge(acc, format!("{t}result"));
        merge(count, "1".into());
        merge(ptr, format!("{t}ptr"));
        if let Some((k, _)) = index {
            merge(k, format!("{t}index"));
        }
        self.cur = format!("{tag}join");
    }

    /// Skip only full, aligned vectors in a serial guest. Keep the word
    /// reads and writes in order on every other path, including a final
    /// scalar trip to rebuild the architectural state. No vector crosses
    /// a page and the source must not overlap even one byte of a store.
    fn fill_prefix(&mut self, plan: Fill, args: &mut [String]) {
        let tag = self.fresh("fill");
        let t = format!("%{tag}");
        let start = &self.cur;
        let src = &args[plan.src as usize];
        let dst = &args[plan.dst as usize];
        let count = &args[plan.count as usize];
        let _ = writeln!(
            self.body,
            r#"  {t}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  {t}serial = icmp eq i8 {t}mode, 0
  {t}in = zext i32 {src} to i64
  {t}last = add i64 {t}in, 4
  {t}out = zext i32 {dst} to i64
  {t}n = sub i32 {count}, 1
  {t}words = and i32 {t}n, -4
  {t}n64 = zext i32 {t}words to i64
  {t}bytes = shl i64 {t}n64, 2
  {t}end = add i64 {t}out, {t}bytes
  {t}fit = icmp ule i64 {t}end, 4294967296
  {t}left = icmp ule i64 {t}last, {t}out
  {t}right = icmp ule i64 {t}end, {t}in
  {t}apart = or i1 {t}left, {t}right
  {t}range = and i1 {t}apart, {t}fit
  {t}low = and i32 {dst}, 15
  {t}aligned = icmp eq i32 {t}low, 0
  {t}enough = icmp ugt i32 {count}, 4
  {t}long = and i1 {t}aligned, {t}enough
  {t}safe = and i1 {t}long, {t}range
  {t}srcfits = icmp ule i32 {src}, -4
  {t}valid = and i1 {t}safe, {t}srcfits
  {t}can = and i1 {t}serial, {t}valid
  br i1 {t}can, label {t}read, label {t}done
{tag}read:
  {t}input = getelementptr i8, ptr %mem, i64 {t}in
  {t}v = load volatile i32, ptr {t}input, align 1, !tbaa !4
  {t}lane = insertelement <4 x i32> poison, i32 {t}v, i32 0
  {t}all = shufflevector <4 x i32> {t}lane, <4 x i32> poison, <4 x i32> zeroinitializer
  br label {t}
{tag}:
  {t}pos = phi i64 [ {t}out, {t}read ], [ {t}next, {t} ]
  {t}target = getelementptr i8, ptr %mem, i64 {t}pos
  store volatile <4 x i32> {t}all, ptr {t}target, align 1, !tbaa !4
  {t}next = add i64 {t}pos, 16
  {t}again = icmp ne i64 {t}next, {t}end
  br i1 {t}again, label {t}, label {t}done
{tag}done:
  {t}skip = phi i32 [ 0, %{start} ], [ {t}words, {t} ]
  {t}step = shl i32 {t}skip, 2
  {t}ptr = add i32 {dst}, {t}step
  {t}rest = sub i32 {count}, {t}skip"#
        );
        args[plan.dst as usize] = format!("{t}ptr");
        args[plan.count as usize] = format!("{t}rest");
        self.cur = format!("{tag}done");
    }
}

pub(super) struct Fill {
    src: u32,
    dst: u32,
    count: u32,
}

/// A repeated read of a fixed word followed by a store at an advancing
/// pointer. Only the pointer and count may change among live inputs. The
/// original scalar tail reconstructs the last loaded value and flags.
pub(super) fn fill(block: &Block, to: B) -> Option<Fill> {
    let ops = &block.ops;
    let (count, body, edge) = countdown(ops, to)?;
    let mut load = None;
    let mut store = None;
    for (v, op) in body.iter().enumerate() {
        match *op {
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => {}
            Op::Load { size: 4, addr, .. } if load.is_none() => load = Some((v as V, addr)),
            Op::Store { size: 4, addr, val } if store.is_none() && load?.0 == val => {
                store = Some(addr)
            }
            _ => return None,
        }
    }
    let Op::Param(src) = ops[load?.1 as usize] else {
        return None;
    };
    let Op::Param(dst) = ops[store? as usize] else {
        return None;
    };
    if [src, dst, count].iter().any(|&p| p >= P_FLAGS)
        || [dst, count].contains(&src)
        || displacement(ops, edge.args[dst as usize])? != (dst, 4)
    {
        return None;
    }
    for op in body {
        if let Op::Param(k) = *op
            && k != count
            && k != dst
            && !matches!(ops[edge.args[k as usize] as usize], Op::Param(p) if p == k)
        {
            return None;
        }
    }
    Some(Fill { src, dst, count })
}

/// A descending fill loop. The backedge carries the start index of the
/// next group of stores. The original last trip computes final flags and
/// register state. A leading read of the last word is a memory probe.
pub(super) struct Descending {
    base: u32,
    index: u32,
    value: u32,
    lanes: usize,
    probe: bool,
}

pub(super) fn descending(b: &Block, to: B) -> Option<Descending> {
    // A final trip can have more work after the branch, for instance
    // materializing the flags needed at an immediate RET.
    let at = b.ops.iter().position(|op| matches!(op, Op::BrIf(..)))?;
    let Op::BrIf(cond, Target::Block(back)) = &b.ops[at] else {
        return None;
    };
    let ops = &b.ops[..at];
    if back.to != to || back.poll.is_some() || ops.len() > 192 {
        return None;
    }
    let Op::Bin(Bin::GeS, cur, step) = ops[*cond as usize] else {
        return None;
    };
    let Op::Param(index) = ops[cur as usize] else {
        return None;
    };
    let Op::Const(lanes @ (4 | 8 | 12 | 16)) = ops[step as usize] else {
        return None;
    };
    if index >= P_FLAGS || displacement(ops, back.args[index as usize])? != (index, -(lanes as i32))
    {
        return None;
    }
    for (k, &v) in back.args.iter().enumerate() {
        if k != index as usize && !matches!(ops[v as usize], Op::Param(p) if p as usize == k) {
            return None;
        }
    }
    let mut base = None;
    let mut value = None;
    let mut words = 0;
    let mut probe = false;
    for op in ops {
        let (addr, expected) = match *op {
            Op::Load { size: 4, addr, .. } if words == 0 && !probe => {
                probe = true;
                (addr, (lanes - 1) * 4)
            }
            Op::Store { size: 4, addr, val } => {
                let Op::Param(p) = ops[val as usize] else {
                    return None;
                };
                if p >= P_FLAGS || p == index || *value.get_or_insert(p) != p {
                    return None;
                }
                words += 1;
                (addr, (words - 1) * 4)
            }
            Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => continue,
            _ => return None,
        };
        let Op::Bin(Bin::Add, left, scale) = ops[addr as usize] else {
            return None;
        };
        let Op::Bin(Bin::Shl, i, shift) = ops[scale as usize] else {
            return None;
        };
        let (p, off) = displacement(ops, left)?;
        if p >= P_FLAGS
            || p == index
            || *base.get_or_insert(p) != p
            || off != expected as i32
            || !matches!(ops[i as usize], Op::Param(k) if k == index)
            || !matches!(ops[shift as usize], Op::Const(2))
        {
            return None;
        }
    }
    (words == lanes).then_some(Descending {
        base: base?,
        index,
        value: value?,
        lanes: lanes as usize,
        probe,
    })
}

impl Lx<'_> {
    fn descending_prefix(&mut self, plan: Descending, args: &mut [String]) {
        let tag = self.fresh("desc");
        let t = format!("%{tag}");
        let start = &self.cur;
        let base = &args[plan.base as usize];
        let index = &args[plan.index as usize];
        let value = &args[plan.value as usize];
        let lanes = plan.lanes;
        // Leave one- and two-trip fills in the original scalar loop.
        let minimum = lanes * 2;
        // Check the highest byte in 64-bit arithmetic, including the
        // guest and host page offsets. A serial guest may widen stores
        // only on a single page. Keep the original scalar loop otherwise.
        let _ = writeln!(
            self.body,
            r#"  {t}long = icmp uge i32 {index}, {minimum}
  br i1 {t}long, label {t}check, label {t}done
{tag}check:
  {t}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  {t}serial = icmp eq i8 {t}mode, 0
  {t}base = zext i32 {base} to i64
  {t}ptr = getelementptr i8, ptr %mem, i64 {t}base
  {t}host = ptrtoint ptr {t}ptr to i64
  {t}lo = and i64 {t}base, 4095
  {t}off = and i64 {t}host, 4095
  {t}more = icmp ugt i64 {t}lo, {t}off
  {t}max = select i1 {t}more, i64 {t}lo, i64 {t}off
  {t}n = zext i32 {index} to i64
  {t}bytes = shl i64 {t}n, 2
  {t}last = add i64 {t}bytes, {t}max
  {t}fits = icmp ule i64 {t}last, {}
  {t}can = and i1 {t}serial, {t}fits
  br i1 {t}can, label {t}read, label {t}done
{tag}read:
  {t}lane = insertelement <4 x i32> poison, i32 {value}, i32 0
  {t}splat = shufflevector <4 x i32> {t}lane, <4 x i32> poison, <4 x i32> zeroinitializer
  br label {t}
{tag}:
  {t}pos = phi i32 [ {index}, {t}read ], [ {t}next, {t} ]
  {t}z = zext i32 {t}pos to i64
  {t}dest = getelementptr i32, ptr {t}ptr, i64 {t}z"#,
            4096 - 4 * lanes
        );
        if plan.probe {
            let _ = writeln!(
                self.body,
                "  {t}probe = getelementptr i32, ptr {t}dest, i64 {}
  {t}readback = load volatile i32, ptr {t}probe, align 1, !tbaa !4",
                lanes - 1
            );
        }
        for i in (0..lanes).step_by(4) {
            let _ = writeln!(
                self.body,
                "  {t}w{i} = getelementptr i32, ptr {t}dest, i64 {i}
  store volatile <4 x i32> {t}splat, ptr {t}w{i}, align 1, !tbaa !4"
            );
        }
        let _ = writeln!(
            self.body,
            "  {t}next = sub i32 {t}pos, {lanes}
  {t}again = icmp uge i32 {t}next, {lanes}
  br i1 {t}again, label {t}, label {t}done
{tag}done:
  {t}rem = phi i32 [ {index}, %{start} ], [ {index}, {t}check ], [ {t}next, {t} ]"
        );
        args[plan.index as usize] = format!("{t}rem");
        self.cur = format!("{tag}done");
    }
}
