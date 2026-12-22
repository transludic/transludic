//! Recover native-width divides from x86 high:low operand pairs.
use super::*;

impl Lx<'_> {
    /// CDQ sign-extends the low half. The only quotient overflow is
    /// INT_MIN / -1. Never feed that pair or zero to sdiv or srem:
    /// on the exceptional path keep the old wrapped quotient and zero
    /// remainder. LLVM can share the guard with the DivError branch.
    pub(super) fn signed_div32(&mut self, me: &str, part: DivPart, lo: V, d: V) {
        let (x, d) = (self.val(lo), self.val(d));
        let _ = writeln!(
            self.body,
            "  {me}min = icmp eq i32 {x}, -2147483648
  {me}minus = icmp eq i32 {d}, -1
  {me}overflow = and i1 {me}min, {me}minus
  {me}zero = icmp eq i32 {d}, 0
  {me}bad = or i1 {me}zero, {me}overflow"
        );
        if part == DivPart::Ok {
            let _ = writeln!(
                self.body,
                "  {me}ok = xor i1 {me}bad, true
  {me} = zext i1 {me}ok to i32"
            );
        } else {
            let (op, fallback) = if part == DivPart::Quot {
                ("sdiv", x.as_str())
            } else {
                ("srem", "0")
            };
            let before = self.cur.clone();
            let (run, join) = (self.fresh("divide"), self.fresh("divided"));
            let _ = writeln!(self.body, "  br i1 {me}bad, label %{join}, label %{run}");
            self.label(run.clone());
            let _ = writeln!(self.body, "  {me}q = {op} i32 {x}, {d}\n  br label %{join}");
            self.label(join);
            let _ = writeln!(
                self.body,
                "  {me} = phi i32 [ {fallback}, %{before} ], [ {me}q, %{run} ]"
            );
        }
    }
}

/// Follow register reload selects on the success path. No other values
/// are assumed to be known at the continuation.
fn normal(ops: &[Op], mut v: V, flags: &[V]) -> V {
    while let Op::Select(c, _, x) = ops[v as usize] {
        if !flags.contains(&c) {
            break;
        }
        v = x;
    }
    v
}

struct Limb {
    fault: usize,
    bad: V,
    high: V,
    low: V,
    divisor: V,
    q: V,
    rem: V,
}

fn limb(ops: &[Op], fault: usize) -> Option<Limb> {
    let Op::DivError { bad, op: 4, .. } = ops[fault] else {
        return None;
    };
    let Op::Eqz(ok) = ops[bad as usize] else {
        return None;
    };
    let Op::Div {
        signed: false,
        part: DivPart::Ok,
        hi,
        lo,
        d,
    } = ops[ok as usize]
    else {
        return None;
    };
    for (i, part) in [(ok + 1, DivPart::Quot), (ok + 2, DivPart::Rem)] {
        if i as usize >= fault
            || !matches!(ops[i as usize], Op::Div { signed: false, part: p, hi: h, lo: l, d: a } if (p, h, l, a) == (part, hi, lo, d))
        {
            return None;
        }
    }
    Some(Limb {
        fault,
        bad,
        high: hi,
        low: lo,
        divisor: d,
        q: ok + 1,
        rem: ok + 2,
    })
}

fn pair(ops: &[Op]) -> Option<(&Edge, Limb, Limb)> {
    let Op::Br(Target::Block(e)) = ops.last()? else {
        return None;
    };
    if e.poll.is_some() {
        return None;
    }
    let mut faults = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| matches!(op, Op::DivError { .. }).then_some(i));
    let a = limb(ops, faults.next()?)?;
    let b = limb(ops, faults.next()?)?;
    let zero = matches!(ops[a.high as usize], Op::Const(0))
        || matches!(ops[a.high as usize], Op::Bin(Bin::Xor | Bin::Sub, x, y) if x == y);
    if !zero
        || faults.next().is_some()
        || normal(ops, b.high, &[a.bad]) != a.rem
        || normal(ops, b.divisor, &[a.bad]) != a.divisor
        || b.q as usize <= a.fault + 1
    {
        return None;
    }
    if ops[a.fault + 1..ops.len() - 1].iter().any(|op| {
        !matches!(
            op,
            Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Load { .. }
                | Op::LoadState(_)
                | Op::Select(..)
                | Op::Div { .. }
                | Op::DivError { .. }
        )
    }) {
        return None;
    }
    Some((e, a, b))
}

/// Repeated integer helper with a fusible division pair. It can still
/// fault or unwind, so keep the ordinary full call and depth protocol.
pub(super) fn inline_pair(r: &Region) -> bool {
    !r.split
        && r.entries.iter().any(|&(pc, _)| pc == r.pc)
        && r.blocks.len() <= 20
        && vec_mask(r) == 0
        && !r
            .blocks
            .iter()
            .flat_map(|b| &b.ops)
            .any(|op| matches!(op, Op::Call(_) | Op::Count(_)))
        && r.blocks.iter().any(|b| pair(&b.ops).is_some())
}

/// Keep a short, straight or sign-correcting return sequence separate
/// from exceptional continuations. Their possibly replaced ESP and GPRs
/// prevent LLVM from forwarding saved registers through the stack pops.
pub(super) fn return_copy(r: &Region) -> Option<(usize, Region)> {
    let (source, first) = r.blocks.iter().enumerate().find_map(|(i, b)| {
        let (e, _, _) = pair(&b.ops)?;
        let first = e.to as usize;
        (first > i && r.blocks.len() - first <= 3).then_some((i, first))
    })?;
    let tail = &r.blocks[first..];
    if tail.iter().map(|b| b.ops.len()).sum::<usize>() > 192 {
        return None;
    }
    let mut copy = r.clone();
    for (i, mut b) in tail.iter().cloned().enumerate() {
        for op in &mut b.ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                    if e.poll.is_none() && e.to as usize > first + i =>
                {
                    e.to += tail.len() as B;
                }
                Op::Br(Target::Out(x)) if x.kind == EXIT_RET => {}
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Load { .. }
                | Op::Select(..) => {}
                _ => return None,
            }
        }
        copy.blocks.push(b);
    }
    Some((source, copy))
}

impl Lx<'_> {
    pub(super) fn pair_divide(&mut self, copied_return: Option<B>) -> Option<()> {
        let ops = &self.r.blocks[self.bi].ops;
        let (e, a, b) = pair(ops)?;
        // The first fault predicate is true exactly for d == 0. Stay
        // in the original sequence then: a handler can change registers
        // or memory, even the second divisor. Never replay a guest load.
        self.ops(0..a.fault, None);
        let bad = self.val(a.bad);
        let name = self.fresh("wide");
        let _ = writeln!(
            self.body,
            "  %{name}ok = icmp eq i32 {bad}, 0\n  br i1 %{name}ok, label %{name}, label %{name}fault, !prof !5"
        );
        self.label(name.clone());
        self.fast = a.fault + 1..ops.len() - 1;
        self.ops(a.fault + 1..b.q as usize - 1, None);
        // (high % d) < d, so the second div cannot overflow. The first
        // quotient supplies the upper 32 bits of the combined quotient.
        // Use the second div's names for the low half and remainder.
        let ok = self.val(b.q - 1);
        let low = self.val(b.q);
        let rem = self.val(b.rem);
        let (hi, lo, d) = (self.val(a.low), self.val(b.low), self.val(a.divisor));
        let _ = writeln!(
            self.body,
            "  %{name}h = zext i32 {hi} to i64
  %{name}s = shl i64 %{name}h, 32
  %{name}l = zext i32 {lo} to i64
  %{name}x = or i64 %{name}s, %{name}l
  %{name}d = zext i32 {d} to i64
  %{name}q = udiv i64 %{name}x, %{name}d
  %{name}r = urem i64 %{name}x, %{name}d
  %{name}up = lshr i64 %{name}q, 32
  %{name}high = trunc i64 %{name}up to i32
  {ok} = add i32 0, 1
  {low} = trunc i64 %{name}q to i32
  {rem} = trunc i64 %{name}r to i32"
        );
        self.ops(b.rem as usize + 1..b.fault, None);
        self.ops(b.fault + 1..ops.len() - 1, None);
        let args = e
            .args
            .iter()
            .map(|&v| match normal(ops, v, &[a.bad, b.bad]) {
                x if x == a.q => format!("%{name}high"),
                x => self.val(x),
            })
            .collect();
        self.edge(copied_return.unwrap_or(e.to), args);
        self.fast = 0..0;
        self.label(format!("{name}fault"));
        self.ops(a.fault..ops.len(), None);
        Some(())
    }
}
