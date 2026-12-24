//! Recover native-width divides from x86 high:low operand pairs.
use super::*;

/// Registers still equal to the CPU at a single terminal divide. On
/// the ordinary edge the parameter survives unchanged. After a fault,
/// after_divide_error instead forwards the CPU's own value. A handler
/// can change any register, so neither a pre-fault load nor an original
/// parameter alone is enough to omit the return store.
pub(super) fn resumed_registers(block: &Block, index: usize) -> u32 {
    let [ops @ .., Op::Br(Target::Out(ret))] = block.ops.as_slice() else {
        return 0;
    };
    if ret.kind != EXIT_RET
        || ops.iter().enumerate().any(|(i, op)| match op {
            Op::DivError { .. } => i != index,
            Op::Call(_) | Op::Br(_) | Op::BrIf(..) => true,
            _ => false,
        })
    {
        return 0;
    }
    let Op::DivError { bad, ref state, .. } = ops[index] else {
        return 0;
    };
    let mut clean = 0;
    for k in 0..8 {
        let param = |v: V| matches!(ops[v as usize], Op::Param(p) if p == k as u32);
        if let Op::Select(cond, fault, normal) = ops[ret.state[k] as usize]
            && cond == bad
            && fault as usize > index
            && matches!(ops[fault as usize], Op::LoadState(off) if off == param_off(k as u32))
            && param(state[k])
            && param(normal)
        {
            clean |= 1 << k;
        }
    }
    clean
}

#[derive(Clone, Copy)]
pub(super) enum Checked {
    Copy(usize),
    Input(u32),
}

/// A full-width positive multiplier costs a register on x86-64. Amortize
/// it only across repeated IDIVs where rounding up at the shorter shift
/// does not give the required error bound.
pub(super) fn repeated_divisor(r: &Region) -> Option<u32> {
    let mut prev = None;
    for b in &r.blocks {
        for op in &b.ops {
            let Op::Div {
                signed: true,
                part: DivPart::Rem,
                d,
                ..
            } = *op
            else {
                continue;
            };
            let Op::Const(d @ 3..=0x7fff_ffff) = b.ops[d as usize] else {
                continue;
            };
            let high = 1u64 << d.ilog2();
            let den = u64::from(d);
            if d.is_power_of_two() || den - ((high << 31) % den) <= high {
                continue;
            }
            if prev.replace(d) == Some(d) {
                return Some(d);
            }
        }
    }
    None
}

/// Recognize a signed remainder carried through a multiply and add. Once
/// the remainder is nonnegative the next dividend fits 0..=INT_MAX, so
/// the sign test stays predictable. The first iteration and side entries
/// may still start with arbitrary bits.
fn carried_remainder(ops: &[Op], bi: usize, v: V, lo: V, d: V) -> Option<u32> {
    let Op::Const(den @ 3..=0x7fff_ffff) = ops[d as usize] else {
        return None;
    };
    let Op::Bin(Bin::Add, product, offset) = ops[lo as usize] else {
        return None;
    };
    let Op::Bin(Bin::Mul, input, scale) = ops[product as usize] else {
        return None;
    };
    let (Op::Param(k), Op::Const(a), Op::Const(b)) = (
        &ops[input as usize],
        &ops[scale as usize],
        &ops[offset as usize],
    ) else {
        return None;
    };
    if den.is_power_of_two() || u64::from(den - 1) * u64::from(*a) + u64::from(*b) > i32::MAX as u64
    {
        return None;
    }
    ops.iter().any(|op| {
        matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == bi && e.args[*k as usize] == v)
    }).then_some(den)
}

impl Lx<'_> {
    /// For positive non-powers of two, m = ceil(2^p / d) is strictly
    /// between 2^31 and 2^32. Its product with any signed dword fits i64.
    /// The quotient error is strictly below 2^31 / 2^p < 1/d, so it
    /// cannot cross an integer except at an exact negative multiple.
    /// Arithmetic shift rounds down, and adding the input sign bit
    /// therefore gives truncation toward zero even for exact multiples.
    fn constant_div32(&mut self, me: &str, part: DivPart, x: &str, d: u32) {
        if part == DivPart::Ok {
            let _ = writeln!(self.body, "  {me} = add i32 0, 1");
            return;
        }
        let shift = 32 + d.ilog2();
        let m = (1u64 << shift).div_ceil(u64::from(d));
        let _ = writeln!(
            self.body,
            "  {me}x = sext i32 {x} to i64
  {me}prod = mul nsw i64 {me}x, {m}
  {me}high = ashr i64 {me}prod, {shift}
  {me}base = trunc i64 {me}high to i32
  {me}sign = lshr i32 {x}, 31"
        );
        if part == DivPart::Quot {
            let _ = writeln!(self.body, "  {me} = add i32 {me}base, {me}sign");
        } else {
            let _ = writeln!(
                self.body,
                "  {me}quot = add i32 {me}base, {me}sign
  {me}scaled = mul i32 {me}quot, -{d}
  {me} = add i32 {me}scaled, {x}"
            );
        }
    }

    /// CDQ sign-extends the low half. The only quotient overflow is
    /// INT_MIN / -1. Never feed that pair or zero to sdiv or srem:
    /// on the exceptional path keep the old wrapped quotient and zero
    /// remainder. LLVM can share the guard with the DivError branch.
    pub(super) fn signed_div32(&mut self, me: &str, v: V, part: DivPart, lo: V, d: V) {
        let x = self.val(lo);
        if let Some(source) = self.divisor_source {
            // Use exactly the SSA value tested on the dominating edge.
            let d = match source {
                Checked::Copy(block) => self.val_at(block, d),
                Checked::Input(k) => format!("%b{}_p{k}", self.bi),
            };
            let op = match part {
                DivPart::Quot => "sdiv",
                DivPart::Rem => "srem",
                DivPart::Ok => {
                    let _ = writeln!(self.body, "  {me} = add i32 0, 1");
                    return;
                }
            };
            let _ = writeln!(self.body, "  {me} = {op} i32 {x}, {d}");
            return;
        }
        if let Some(den) = self.repeated_divisor
            && matches!(self.r.blocks[self.bi].ops[d as usize], Op::Const(n) if n == den)
        {
            self.constant_div32(me, part, &x, den);
            return;
        }
        if part == DivPart::Rem
            && let Some(den) = carried_remainder(&self.r.blocks[self.bi].ops, self.bi, v, lo, d)
        {
            // Both operations are defined for a positive denominator.
            // Test the actual wrapping result, including on the first trip.
            let _ = writeln!(
                self.body,
                "  {me}sign = icmp sge i32 {x}, 0
  {me}pos = urem i32 {x}, {den}
  {me}neg = srem i32 {x}, {den}
  {me} = select i1 {me}sign, i32 {me}pos, i32 {me}neg"
            );
            return;
        }
        let d = self.val(d);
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

/// A wide quotient can be multiplied back by a single-word divisor to
/// recover the remainder. Find the two live halves of that product and
/// both multipliers. The latter can be separate loads from the stack.
fn product(ops: &[Op], e: &Edge, a: &Limb, b: &Limb) -> Option<(usize, usize, V, V)> {
    let value = |v| normal(ops, v, &[a.bad, b.bad]);
    let factor = |v, kind, q| match ops[value(v) as usize] {
        Op::Bin(k, x, y) if k == kind && value(x) == q => Some(y),
        Op::Bin(k, x, y) if k == kind && value(y) == q => Some(x),
        _ => None,
    };
    for (hi, &v) in e.args.iter().enumerate() {
        let Op::Bin(Bin::Add, x, y) = ops[value(v) as usize] else {
            continue;
        };
        for (x, y) in [(x, y), (y, x)] {
            if let Some(d) = factor(x, Bin::MulHU, b.q)
                && let Some(upper) = factor(y, Bin::Mul, a.q)
                && let Some(lo) = e
                    .args
                    .iter()
                    .position(|&l| factor(l, Bin::Mul, b.q) == Some(d))
            {
                return Some((lo, hi, d, upper));
            }
        }
    }
    None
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
        // The successful first check proves a nonzero u32 divisor.
        // With a zero high limb the quotient and remainder also fit in
        // u32. Keep each pair together so one native DIV produces both.
        let _ = writeln!(
            self.body,
            "  %{name}h = zext i32 {hi} to i64
  %{name}s = shl i64 %{name}h, 32
  %{name}l = zext i32 {lo} to i64
  %{name}x = or i64 %{name}s, %{name}l
  %{name}d = zext i32 {d} to i64
  %{name}small = icmp ule i64 %{name}x, 4294967295
  br i1 %{name}small, label %{name}short, label %{name}divide
{name}short:
  %{name}n = trunc i64 %{name}x to i32
  %{name}d32 = trunc i64 %{name}d to i32
  %{name}q32 = udiv i32 %{name}n, %{name}d32
  %{name}r32 = urem i32 %{name}n, %{name}d32
  %{name}shortq = zext i32 %{name}q32 to i64
  %{name}shortr = zext i32 %{name}r32 to i64
  br label %{name}done
{name}divide:
  %{name}bigq = udiv i64 %{name}x, %{name}d
  %{name}bigr = urem i64 %{name}x, %{name}d
  br label %{name}done"
        );
        self.label(format!("{name}done"));
        let _ = writeln!(
            self.body,
            "  %{name}q = phi i64 [ %{name}shortq, %{name}short ], [ %{name}bigq, %{name}divide ]
  %{name}r = phi i64 [ %{name}shortr, %{name}short ], [ %{name}bigr, %{name}divide ]
  %{name}up = lshr i64 %{name}q, 32
  %{name}high = trunc i64 %{name}up to i32
  {ok} = add i32 0, 1
  {low} = trunc i64 %{name}q to i32
  {rem} = trunc i64 %{name}r to i32"
        );
        self.ops(b.rem as usize + 1..b.fault, None);
        // A helper may use the saved high quotient after the second
        // divide (e.g. to recover the remainder by multiplication). Rewrite
        // its register reloads too, or the first divide stays live even
        // though the edge argument below uses the combined result.
        let mut start = b.fault + 1;
        for i in start..ops.len() - 1 {
            if let Op::Select(c, _, x) = ops[i]
                && c == b.bad
                && normal(ops, x, &[a.bad]) == a.q
            {
                self.ops(start..i, None);
                let reload = self.val(i as V);
                let _ = writeln!(self.body, "  {reload} = add i32 %{name}high, 0");
                start = i + 1;
            }
        }
        self.ops(start..ops.len() - 1, None);
        let mut args: Vec<_> = e
            .args
            .iter()
            .map(|&v| match normal(ops, v, &[a.bad, b.bad]) {
                x if x == a.q => format!("%{name}high"),
                x => self.val(x),
            })
            .collect();
        if let Some((l, h, dl, dh)) = product(ops, e, &a, &b) {
            // q*d = x-r, with r fitting one word. Express the high
            // borrow as (r != 0) - (low_product < lo): subtracting a
            // nonzero r decreases lo exactly when there is no borrow.
            // This exposes the same carry and negation used by the
            // following subtract. Preserve both actual reloads if the
            // multipliers differ. LLVM can fold the tests on equal loads.
            let _ = writeln!(
                self.body,
                "  %{name}eqlo = icmp eq i32 {}, {d}
  %{name}eqhi = icmp eq i32 {}, {d}
  %{name}same = and i1 %{name}eqlo, %{name}eqhi
  %{name}product_low = sub i32 {lo}, {rem}
  %{name}less = icmp ult i32 %{name}product_low, {lo}
  %{name}carry = zext i1 %{name}less to i32
  %{name}nz = icmp ne i32 {rem}, 0
  %{name}neg = zext i1 %{name}nz to i32
  %{name}sum = add i32 {hi}, %{name}carry
  %{name}product_high = sub i32 %{name}sum, %{name}neg
  %{name}prodlo = select i1 %{name}same, i32 %{name}product_low, i32 {}
  %{name}prodhi = select i1 %{name}same, i32 %{name}product_high, i32 {}",
                self.val(dl),
                self.val(dh),
                args[l],
                args[h]
            );
            args[l] = format!("%{name}prodlo");
            args[h] = format!("%{name}prodhi");
        }
        self.edge(copied_return.unwrap_or(e.to), args);
        self.fast = 0..0;
        self.label(format!("{name}fault"));
        self.ops(a.fault..ops.len(), None);
        Some(())
    }
}

/// All divide errors in a mixed x87 self-loop can be excluded together
/// when their predicates test CDQ/IDIV with the same incoming register.
/// Follow only success arms whose earlier errors have already been proved
/// impossible. A guest load is never a substitute for the register.
pub(super) fn x87_divisor(r: &Region, i: usize) -> Option<u32> {
    let b = &r.blocks[i];
    let ops = &b.ops;
    // Initialization can compute several remainders before entering
    // the inner loop. Guard this block at its own entry, before any
    // effects. The loop still checks its actual incoming divisor on
    // every iteration, even when the setup used the same register.
    let self_loop = |index: usize| {
        r.blocks[index]
            .ops
            .iter()
            .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == index))
    };
    let setup = matches!(ops.last(), Some(Op::Br(Target::Block(e)))
        if e.poll.is_none() && e.to as usize != i && self_loop(e.to as usize))
        && !ops.iter().any(|op| matches!(op, Op::BrIf(..)));
    if r.split
        || r.slots != 0
        || !r.entries.contains(&(b.pc, i as B))
        || !ops.iter().any(|op| matches!(op, Op::X87(_)))
        || !(setup || self_loop(i))
    {
        return None;
    }
    let mut divisor = None;
    let mut flags = Vec::new();
    for op in ops {
        match *op {
            Op::Div {
                signed, hi, lo, d, ..
            } => {
                let Op::Bin(Bin::ShrS, x, n) = ops[hi as usize] else {
                    return None;
                };
                let Op::Param(k) = ops[normal(ops, d, &flags) as usize] else {
                    return None;
                };
                if !signed
                    || x != lo
                    || !matches!(ops[n as usize], Op::Const(31))
                    || *divisor.get_or_insert(k) != k
                {
                    return None;
                }
            }
            Op::DivError { bad, op, .. } => {
                let Op::Eqz(ok) = ops[bad as usize] else {
                    return None;
                };
                if op != 0x104
                    || !matches!(
                        ops[ok as usize],
                        Op::Div {
                            part: DivPart::Ok,
                            ..
                        }
                    )
                {
                    return None;
                }
                flags.push(bad);
            }
            _ => {}
        }
    }
    divisor
}

/// A read-only self-loop can keep its divide-error edges outside the
/// steady state. The normal back edge must preserve each divisor. Follow
/// the register reload selects only under a guard that no handler ran.
fn stable_divisors(ops: &[Op], edge: &Edge) -> Option<(Vec<V>, Vec<V>)> {
    let mut bad = Vec::new();
    for op in ops {
        if let Op::DivError {
            bad: x, op: 0x104, ..
        } = *op
        {
            let Op::Eqz(ok) = ops[x as usize] else {
                return None;
            };
            if !matches!(
                ops[ok as usize],
                Op::Div {
                    part: DivPart::Ok,
                    ..
                }
            ) {
                return None;
            }
            bad.push(x);
        }
    }
    if bad.is_empty() || bad.len() > 8 {
        return None;
    }
    let mut stable = vec![false; ops.len()];
    let mut divisors = Vec::new();
    for (v, op) in ops.iter().enumerate() {
        stable[v] = match *op {
            Op::Param(k) => matches!(
                ops[normal(ops, edge.args[k as usize], &bad) as usize],
                Op::Param(reg) if k == reg
            ),
            Op::Const(_) => true,
            Op::Bin(Bin::Add | Bin::Sub | Bin::Shl | Bin::ShrS | Bin::And, a, b) => {
                stable[a as usize] && stable[b as usize]
            }
            // Even at an invariant address, another guest thread can
            // replace the divisor between iterations.
            Op::Load { .. } => false,
            Op::Select(c, _, value) if bad.contains(&c) => stable[value as usize],
            Op::Div {
                signed: true,
                hi,
                lo,
                d,
                ..
            } => {
                let Op::Bin(Bin::ShrS, x, n) = ops[hi as usize] else {
                    return None;
                };
                if !stable[d as usize] || x != lo || !matches!(ops[n as usize], Op::Const(31)) {
                    return None;
                }
                if !divisors.contains(&d) {
                    divisors.push(d);
                }
                false
            }
            Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Bin(..)
            | Op::LoadState(_)
            | Op::Select(..)
            | Op::DivError { op: 0x104, .. } => false,
            _ => return None,
        };
    }
    Some((bad, divisors))
}

/// Run the first iteration with the ordinary handlers. Only enter the
/// clone if none fired and every divisor excludes both 0 and -1. Require
/// each divisor to depend only on constants and unchanged registers.
/// No loads are speculated before the first iteration or replayed on error.
pub(super) fn loop_copy(r: &Region) -> Option<(usize, Region)> {
    let (i, bad, divisors) = r.blocks.iter().enumerate().find_map(|(i, block)| {
        let [body @ .., Op::BrIf(_, Target::Block(e)), Op::Br(_)] = &block.ops[..] else {
            return None;
        };
        if e.to as usize != i || e.poll.is_some() || body.len() > 384 {
            return None;
        }
        let (bad, divisors) = stable_divisors(body, e)?;
        Some((i, bad, divisors))
    })?;
    let mut copy = r.clone();
    let to = copy.blocks.len() as B;
    let mut body = r.blocks[i].clone();
    for op in &mut body.ops {
        match op {
            Op::Div {
                part: DivPart::Ok, ..
            } => *op = Op::Const(1),
            Op::DivError { .. } => *op = Op::Const(0),
            Op::BrIf(_, Target::Block(e)) => e.to = to,
            _ => {}
        }
    }
    let ops = &mut copy.blocks[i].ops;
    let exit = ops.pop()?;
    let back = ops.pop()?;
    let Op::BrIf(cond, Target::Block(ref edge)) = back else {
        return None;
    };
    let mut add = |op| {
        ops.push(op);
        (ops.len() - 1) as V
    };
    let one = add(Op::Const(1));
    let mut skip = add(Op::Eqz(cond));
    for v in bad {
        skip = add(Op::Bin(Bin::Or, skip, v));
    }
    for d in divisors {
        let next = add(Op::Bin(Bin::Add, d, one));
        let special = add(Op::Bin(Bin::LeU, next, one));
        skip = add(Op::Bin(Bin::Or, skip, special));
    }
    let fast = add(Op::Eqz(skip));
    add(Op::BrIf(fast, Target::Block(Edge { to, ..edge.clone() })));
    ops.extend([back, exit]);
    copy.blocks.push(body);
    Some((i, copy))
}

pub(super) const ARITHMETIC_FLAGS: u32 = 0x8c5; // OF, SF, ZF, PF, CF

/// The exception handler receives the original flag word. After it
/// resumes, the selected word can use the masked incoming flags on
/// the nonfaulting edge only if every consumer masks out those bits.
pub(super) fn masked_flags(ops: &[Op], selected: V) -> bool {
    let mut seen = false;
    for op in &ops[selected as usize + 1..] {
        if let Op::Bin(Bin::And, a, b) = *op
            && a == selected
            && matches!(ops[b as usize], Op::Const(k) if k & ARITHMETIC_FLAGS == 0)
        {
            seen = true;
            continue;
        }
        let mut used = false;
        x87win::inputs(op, |v| used |= v == selected);
        if used {
            return false;
        }
    }
    seen
}

/// Dropping the arithmetic part of a packed word also requires a proof
/// about its producer. In particular an OR can set DF or other live bits.
/// Accept the bounded tree of shifted predicates used by SUB/CMP.
pub(super) fn preserved_part(ops: &[Op], value: V) -> Option<V> {
    fn subset(ops: &[Op], v: V, mask: u32, depth: usize) -> bool {
        if depth == 0 {
            return false;
        }
        match ops[v as usize] {
            Op::Bin(Bin::Or, a, b) => {
                subset(ops, a, mask, depth - 1) && subset(ops, b, mask, depth - 1)
            }
            Op::Bin(Bin::Shl, a, k) => {
                matches!(ops[k as usize], Op::Const(n) if n < 32 && subset(ops, a, mask >> n, depth - 1))
            }
            Op::Eqz(_) | Op::Bin(Bin::Eq | Bin::Ne | Bin::LtU, ..) => mask & 1 != 0,
            Op::Const(c) => c & !mask == 0,
            _ => false,
        }
    }
    let Op::Bin(Bin::Or, kept, set) = ops[value as usize] else {
        return None;
    };
    let Op::Bin(Bin::And, _, mask) = ops[kept as usize] else {
        return None;
    };
    (matches!(ops[mask as usize], Op::Const(m) if m == !ARITHMETIC_FLAGS)
        && subset(ops, set, ARITHMETIC_FLAGS, 7))
    .then_some(kept)
}

#[test]
fn tc_divide_nonarithmetic_update() {
    // An OR is not by itself enough to identify a flag update in hand-written IR.
    let mut ops = [
        Op::Param(P_FLAGS),
        Op::Const(!ARITHMETIC_FLAGS),
        Op::Bin(Bin::And, 0, 1),
        Op::Eqz(0),
        Op::Const(11),
        Op::Bin(Bin::Shl, 3, 4),
        Op::Bin(Bin::Or, 2, 5),
    ];
    assert_eq!(preserved_part(&ops, 6), Some(2)); // OF
    ops[4] = Op::Const(10); // DF
    assert_eq!(preserved_part(&ops, 6), None);
    ops[4] = Op::Const(11);
    ops[3] = Op::Param(0); // Can affect bits above OF.
    assert_eq!(preserved_part(&ops, 6), None);
}
