//! Recover a direct floating predicate from an x87 comparison followed by
//! status-word and flag operations. Evaluate outgoing flags from the same
//! predicate when fully known. Preserve observable AX and x87 status.

use super::*;

/// Bits definitely one and definitely zero. All other bits (including
/// incoming flags and the TOP field of FNSTSW) are unconstrained.
#[derive(Clone, Copy, Default)]
struct Bits(u32, u32);

impl Bits {
    fn exact(x: u32) -> Self {
        Self(x, !x)
    }
    fn value(self) -> Option<u32> {
        (self.0 == !self.1).then_some(self.0)
    }
    fn condition(self) -> Option<bool> {
        (self.0 != 0 || self.1 == u32::MAX).then_some(self.0 != 0)
    }
    fn binary(self, op: Bin, b: Self) -> Self {
        match op {
            Bin::And => Self(self.0 & b.0, self.1 | b.1),
            Bin::Or => Self(self.0 | b.0, self.1 & b.1),
            Bin::Xor => Self(self.0 & b.1 | self.1 & b.0, self.0 & b.0 | self.1 & b.1),
            Bin::Shl | Bin::ShrU if b.value().is_some() && b.0 < 32 => {
                if op == Bin::Shl {
                    Self(self.0 << b.0, !(!self.1 << b.0))
                } else {
                    Self(self.0 >> b.0, !(!self.1 >> b.0))
                }
            }
            Bin::Eq | Bin::Ne if self.value().is_some() && b.value().is_some() => {
                Self::exact(((self.0 == b.0) == (op == Bin::Eq)) as u32)
            }
            _ => Self::default(),
        }
    }
}

/// Evaluate the straight-line suffix for one of the four possible results.
/// A state load may depend on the comparison only via an explicit FCC store.
fn outcome(ops: &[Op], cmp: usize, value: V, status: u32) -> Option<Bits> {
    let mut values = Vec::with_capacity(ops.len() - cmp);
    values.push(Bits::exact(status));
    let mut fcc = Bits::default();
    for op in &ops[cmp + 1..] {
        let get = |v: V| match ops[v as usize] {
            Op::Const(c) => Bits::exact(c),
            _ if v as usize >= cmp => values[v as usize - cmp],
            _ => Bits::default(),
        };
        let result = match *op {
            Op::StoreState(S_FCC, x) => {
                fcc = get(x);
                Bits::default()
            }
            Op::LoadState(S_FCC) => fcc,
            Op::Bin(op, x, y) => get(x).binary(op, get(y)),
            Op::Eqz(x) => get(x).binary(Bin::Eq, Bits::exact(0)),
            Op::Popcnt(x) => Bits::exact(get(x).value()?.count_ones()),
            // FSTP ST(i) after FNSTSW can drop another temporary before
            // TEST AH. The stack assignment and pop leave the FCC intact.
            Op::Param(_) | Op::Const(_) | Op::LoadState(_) | Op::X87(X87::Pop | X87::SetSt(_)) => {
                Bits::default()
            }
            _ => return None,
        };
        values.push(result);
    }
    values.get((value as usize).checked_sub(cmp)?).copied()
}

/// Prove that a boolean survives packing into and extracting from flags.
/// Leave all other inputs unconstrained for each of the two values.
pub(super) fn passes_bit(ops: &[Op], cmp: usize, value: V) -> bool {
    cmp <= value as usize
        && [0, 1].into_iter().all(|bit| {
            outcome(&ops[..=value as usize], cmp, value, bit).and_then(Bits::value) == Some(bit)
        })
}

fn comparison(ops: &[Op]) -> Option<(usize, [u32; 4])> {
    let cmp = (ops.len().saturating_sub(128)..ops.len())
        .rev()
        .find(|&i| matches!(ops[i], Op::X87(X87::Com(_) | X87::Comi(_))))?;
    Some((
        cmp,
        match ops[cmp] {
            Op::X87(X87::Com(_)) => [0x100, 0x4000, 0x4500, 0],
            _ => [1, 64, 69, 0],
        },
    ))
}

fn directions(ops: &[Op], cmp: usize, cond: V, codes: [u32; 4]) -> Option<[bool; 4]> {
    let [lt, eq, un, gt] = codes.map(|code| outcome(ops, cmp, cond, code)?.condition());
    Some([lt?, eq?, un?, gt?])
}

/// If the next branch tests less-than or its inverse, return whether
/// unordered belongs with less-than. This only chooses a select order.
/// The full packed x87 status remains available on either path.
pub(super) fn less_branch(ops: &[Op], cmp: usize) -> Option<bool> {
    let n = ops[cmp + 1..]
        .iter()
        .take(128)
        .position(|op| matches!(op, Op::BrIf(..)))?;
    let end = cmp + 1 + n;
    let Op::BrIf(cond, _) = ops[end] else {
        return None;
    };
    let (at, codes) = comparison(&ops[..end])?;
    if at != cmp {
        return None;
    }
    let [lt, eq, un, gt] = directions(&ops[..end], cmp, cond, codes)?;
    (lt != gt && eq == gt).then_some(lt == un)
}

const FCC_MASK: u32 = 0x4500;

pub(super) enum Status {
    Known(u32),
    /// FLD / FCOMP followed by an ordered <= or its complement.
    Pair {
        cmp: V,
        ordered: bool,
    },
}

/// FCC and the status bits copied to AX are often the only observations
/// of an FCOM on a taken edge. Prove both values independently. Retain
/// TOP, the high word, and any other potentially unknown bits of EAX.
fn taken_status(ops: &[Op], cmp: usize, target: &Target, code: u32) -> Option<u32> {
    let Target::Block(edge) = target else {
        return None;
    };
    if !matches!(ops[cmp], Op::X87(X87::Com(FSrc::F32(_)))) || edge.poll.is_some() {
        return None;
    }
    let last = ops[cmp + 1..].iter().rev().find_map(|op| match *op {
        Op::StoreState(S_FCC, v) => Some(v),
        _ => None,
    })?;
    if last as usize != cmp {
        return None;
    }
    let Bits(ones, zeros) = outcome(ops, cmp, edge.args[0], code)?;
    ((ones | zeros) & FCC_MASK == FCC_MASK && ones & FCC_MASK == code).then_some(code)
}

impl Lx<'_> {
    pub(super) fn apply_status(&mut self, eax: &mut String, status: Status) {
        let fcc = match status {
            Status::Known(code) => code.to_string(),
            Status::Pair { cmp, ordered } => {
                let bit = self.val(cmp);
                // The ordered path excludes NaN so unordered-or-equal
                // tests equality alone. The other path needs just UNO.
                let (test, yes, no) = if ordered {
                    ("ueq", 0x4000, 0x100)
                } else {
                    ("un", FCC_MASK, 0)
                };
                let name = self.fresh("pair_fcc");
                let _ = writeln!(
                    self.body,
                    "  %{name} = select i1 {bit}{test}, i32 {yes}, i32 {no}"
                );
                format!("%{name}")
            }
        };
        self.store_state(S_FCC, &fcc);
        let name = self.fresh("known_fcc");
        let _ = writeln!(
            self.body,
            "  %{name}keep = and i32 {eax}, {}\n  %{name} = or i32 %{name}keep, {fcc}",
            !FCC_MASK as i32
        );
        *eax = format!("%{name}");
    }

    /// TEST AH after FNSTSW can leave parity and zero flags live on a
    /// return edge. Reuse the direct comparison bits instead of rebuilding
    /// them from the packed status. Require a constant update for every
    /// outcome, including unordered, and keep the incoming flags mask.
    pub(super) fn flag_update(&mut self, end: usize, kept: V, update: V) -> Option<String> {
        let ops = &self.r.blocks[self.bi].ops[..end];
        let Op::Bin(Bin::And, old, _) = ops[kept as usize] else {
            return None;
        };
        if !matches!(ops[old as usize], Op::Param(P_FLAGS)) {
            return None;
        }
        let (cmp, codes) = comparison(ops)?;
        if !ops[cmp..].iter().any(|op| matches!(op, Op::Popcnt(_))) {
            return None;
        }
        let [lt, eq, un, gt] = codes.map(|code| outcome(ops, cmp, update, code)?.value());
        let gt = gt?;
        let cases = [("un", un?), ("eq", eq?), ("lt", lt?)];
        if cases.iter().all(|&(_, n)| n != gt) {
            return None;
        }
        let mut value = (gt as i32).to_string();
        for (suffix, n) in cases {
            if n != gt {
                let bit = self.val(cmp as V);
                let next = self.fresh("fflags");
                let _ = writeln!(
                    self.body,
                    "  %{next} = select i1 {bit}{suffix}, i32 {}, i32 {value}",
                    n as i32
                );
                value = format!("%{next}");
            }
        }
        Some(value)
    }

    /// Return the predicate and any known statuses on the taken and
    /// fallthrough edges. Called only in a fixed block, where the comparison dominates the branch
    /// and its i1 results don't have to cross a slow-window join.
    pub(super) fn predicate(
        &mut self,
        end: usize,
        cond: V,
        target: &Target,
    ) -> Option<(String, Option<Status>, Option<Status>)> {
        let ops = &self.r.blocks[self.bi].ops[..end];
        let (cmp, codes) = comparison(ops)?;
        // Greater has no set condition bits. If it succeeds, construct
        // the complementary predicate and invert it once.
        let taken = directions(ops, cmp, cond, codes)?;
        let invert = taken[3];
        let mut result = None;
        for (suffix, yes) in ["lt", "eq", "un"].into_iter().zip(taken) {
            if yes == invert {
                continue;
            }
            let bit = format!("{}{suffix}", self.val(cmp as V));
            result = Some(match result {
                None => bit,
                Some(old) => {
                    let merged = self.fresh("fcond");
                    let _ = writeln!(self.body, "  %{merged} = or i1 {old}, {bit}");
                    format!("%{merged}")
                }
            });
        }
        let value = result?;
        let mut matching = codes.into_iter().zip(taken).filter(|&(_, yes)| yes);
        // An ordered <= branch splits the four outcomes into two
        // pairs. Each path needs one select. Require adjacent branches
        // and prove both the stored condition code and AX on both edges.
        let tail = &self.r.blocks[self.bi].ops[end + 1..];
        let next = tail.first();
        let (status, other) = match (matching.next(), matching.next(), next) {
            (Some((code, _)), None, _) => (
                taken_status(ops, cmp, target, code).map(Status::Known),
                None,
            ),
            (Some(_), Some(_), Some(Op::Br(other)))
                if matches!(
                    taken,
                    [true, true, false, false] | [false, false, true, true]
                ) && codes.into_iter().zip(taken).all(|(code, yes)| {
                    taken_status(ops, cmp, if yes { target } else { other }, code).is_some()
                }) =>
            {
                let pair = |ordered| {
                    Some(Status::Pair {
                        cmp: cmp as V,
                        ordered,
                    })
                };
                (pair(taken[0]), pair(!taken[0]))
            }
            _ => {
                // A branch on three outcomes determines the fourth on
                // fallthrough. The frontend can materialize integer flags
                // between the two branches. Require FCC and the AX value
                // to come from before the split, with no intervening effects.
                let mut missed = codes.into_iter().zip(taken).filter(|&(_, yes)| !yes);
                let other = match (missed.next(), missed.next(), tail) {
                    (Some((code, _)), None, [flags @ .., Op::Br(other)])
                        if flags.iter().all(|op| {
                            matches!(
                                op,
                                Op::Param(_)
                                    | Op::Const(_)
                                    | Op::Bin(..)
                                    | Op::Eqz(_)
                                    | Op::Popcnt(_)
                            )
                        }) =>
                    {
                        taken_status(ops, cmp, other, code).map(Status::Known)
                    }
                    _ => None,
                };
                (None, other)
            }
        };
        if !invert {
            return Some((value, status, other));
        }
        let inv = self.fresh("fcond");
        let _ = writeln!(self.body, "  %{inv} = xor i1 {value}, true");
        Some((format!("%{inv}"), status, other))
    }
}

/// A tree walk often compares a floating key, then loads one of two
/// fields of the same node. Selecting the field offset first makes the
/// next node depend on the entire floating-point computation. Leave the
/// loads on their original edges so a predicted path can start earlier.
pub(super) fn successor_load(r: &Region, bi: usize, branch: usize) -> bool {
    let [Op::BrIf(_, Target::Block(a)), Op::Br(Target::Block(b))] = &r.blocks[bi].ops[branch..]
    else {
        return false;
    };
    let arm = |e: &Edge| {
        let [body @ .., Op::Br(Target::Block(join))] = &r.blocks[e.to as usize].ops[..] else {
            return None;
        };
        if e.poll.is_some() || join.poll.is_some() {
            return None;
        }
        let mut load = None;
        for (i, op) in body.iter().enumerate() {
            match op {
                Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) => {}
                Op::Load { addr, size: 4, .. } if load.is_none() => {
                    let (base, off) = ranges::displacement(body, *addr)?;
                    let reg = join.args.iter().position(|&v| v as usize == i)?;
                    load = Some((e.args[base as usize], off, reg, join.to));
                }
                // If the edge also saves the direction, let LLVM
                // combine that store with the address selection.
                _ => return None,
            }
        }
        load
    };
    let (Some((x, left, k, join)), Some((y, right, l, other))) = (arm(a), arm(b)) else {
        return false;
    };
    if x != y || left == right || k != l || join != other {
        return false;
    }
    let ops = &r.blocks[join as usize].ops;
    ops.iter().any(|op| match op {
        Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => {
            e.poll.is_none()
                && e.to as usize <= bi
                && matches!(ops[e.args[k] as usize], Op::Param(p) if p as usize == k)
        }
        _ => false,
    })
}

/// An unrolled sequence of FCOM / conditional replacement diamonds. A
/// strict update keeps the earlier operand on a tie (including ±0) or
/// unordered. Starting a partial reduction at -∞ (+∞ for minimum) skips
/// NaNs in the inputs. Merging into the original ST(0) with the same
/// predicate preserves an initial NaN, including its sign and payload.
#[derive(Clone, Copy)]
pub(super) struct Extremum {
    index: usize,
    last: bool,
    max: bool,
    pub(super) high_eax: bool,
}

/// The retained operand must preserve all of EAX[31:16] and the
/// replacement must contribute no bits there. This admits both AX and AL.
fn carries_high_eax(ops: &[Op], value: V) -> bool {
    match ops[value as usize] {
        Op::Param(0) => true,
        Op::Bin(Bin::Or, hi, lo) => {
            matches!(ops[hi as usize], Op::Bin(Bin::And, v, m)
                if matches!(ops[v as usize], Op::Param(0))
                && matches!(ops[m as usize], Op::Const(keep) if keep & 0xffff_0000 == 0xffff_0000))
                && matches!(ops[lo as usize], Op::Bin(Bin::And, _, m)
                    if matches!(ops[m as usize], Op::Const(mask) if mask <= 0xffff))
        }
        _ => false,
    }
}

/// The primary entry can initialize EAX before a comparison loop. Walk
/// backwards from the header. Every path must either carry the high word
/// or start with the same definition in the entry block. A call after the
/// loop is harmless, a continuation into the loop invalidates the proof.
pub(super) fn loop_eax(r: &Region, entry: usize, header: usize) -> Option<(usize, V)> {
    let ops = &r.blocks[header].ops;
    if header == entry
        || r.blocks.len() > 32
        || !ops.iter().any(|op| matches!(op, Op::X87(X87::Com(_))))
        || !ops.iter().any(|op| {
            matches!(*op, Op::Bin(Bin::And, x, y)
            if matches!(ops[x as usize], Op::Param(0))
                && matches!(ops[y as usize], Op::Const(0xffff_0000)))
        })
    {
        return None;
    }
    let mut seen = vec![false; r.blocks.len()];
    let mut todo = vec![header];
    let mut source = None;
    let mut cycle = false;
    seen[header] = true;
    while let Some(to) = todo.pop() {
        for (from, b) in r.blocks.iter().enumerate() {
            for op in &b.ops {
                let e = match op {
                    Op::Call(c) if c.cont == Some(to as B) => return None,
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                        if e.to as usize == to =>
                    {
                        e
                    }
                    _ => continue,
                };
                if e.poll.is_some() {
                    return None;
                }
                if from == entry {
                    if to != header || source.replace((from, e.args[0])).is_some() {
                        return None;
                    }
                } else {
                    if !carries_high_eax(&b.ops, e.args[0]) {
                        return None;
                    }
                    cycle |= from == header;
                    if !seen[from] {
                        seen[from] = true;
                        todo.push(from);
                    }
                }
            }
        }
    }
    source.filter(|_| cycle)
}

/// Prove EAX[31:16] invariant over the entire fixed path. The only
/// entrance is the primary entry and uninterrupted() excludes calls.
/// Every edge must pass EAX unchanged or replace only its low word.
fn high_eax(r: &Region) -> bool {
    r.blocks.iter().all(|b| {
        let ops = &b.ops;
        ops.iter().all(|op| {
            let (Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))) = op else {
                return true;
            };
            carries_high_eax(ops, e.args[0])
        })
    })
}

// Require a pure compare and a reload of the very same wrapping address.
// The true and false edges may be laid out in either order.
fn replacement(r: &Region, i: usize, incoming: &[usize]) -> Option<(usize, bool)> {
    let [
        ops @ ..,
        Op::BrIf(cond, Target::Block(yes)),
        Op::Br(Target::Block(no)),
    ] = r.blocks[i].ops.as_slice()
    else {
        return None;
    };
    let (at, codes) = comparison(ops)?;
    let Op::X87(X87::Com(FSrc::Mem64(a))) = ops[at] else {
        return None;
    };
    let (base, offset) = ranges::displacement(ops, a)?;
    if !ops.iter().enumerate().all(|(idx, op)| {
        idx == at
            || matches!(
                op,
                Op::Param(_)
                    | Op::Const(_)
                    | Op::Bin(..)
                    | Op::Eqz(_)
                    | Op::Popcnt(_)
                    | Op::LoadState(S_FTOP | S_FCC)
                    | Op::StoreState(S_FCC, _)
            )
    }) {
        return None;
    }
    let [lt, eq, un, gt] = codes.map(|code| outcome(ops, at, *cond, code)?.condition());
    if eq? != un? || lt? == gt? {
        return None;
    }
    let (reload, keep) = if eq? { (no, yes) } else { (yes, no) };
    let to = keep.to as usize;
    let load = reload.to as usize;
    if to <= i
        || load == to
        || incoming[to] != 2
        || incoming[load] != 1
        || !matches!(ops[reload.args[base as usize] as usize], Op::Param(k) if k == base)
    {
        return None;
    }
    let ops = &r.blocks[load].ops;
    let mut body = ops
        .iter()
        .filter(|op| !matches!(op, Op::Param(_) | Op::Const(_) | Op::Bin(..)));
    if !matches!(body.next(), Some(Op::X87(X87::SetSt(0))))
        || !matches!(body.next(), Some(Op::X87(X87::Pop)))
        || !matches!(body.next(), Some(Op::X87(X87::LoadF64(v))) if ranges::displacement(ops, *v) == Some((base, offset)))
        || !matches!(body.next(), Some(Op::Br(Target::Block(e))) if e.to == keep.to)
        || body.next().is_some()
    {
        return None;
    }
    Some((to, lt? != eq?))
}

/// The fixed primary entry can test for concurrent guests just once if
/// no helper or poll can run between that test and the loop.
pub(super) fn uninterrupted(r: &Region, entry: usize) -> Option<Vec<usize>> {
    let mut incoming = vec![0; r.blocks.len()];
    incoming[entry] += 1;
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        match op {
            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {
                incoming[e.to as usize] += 1;
            }
            Op::Br(Target::Block(_))
            | Op::BrIf(_, Target::Block(_))
            | Op::Call(_)
            | Op::Spin(_)
            | Op::Barrier
            | Op::DivError { .. } => return None,
            op if op.is_helper() => return None,
            _ => {}
        }
    }
    Some(incoming)
}

/// Reject any other path into the interior of the comparison chain.
pub(super) fn extrema(r: &Region, entry: usize) -> Vec<Option<Extremum>> {
    let Some(incoming) = uninterrupted(r, entry) else {
        return Vec::new();
    };
    let mut seen = vec![false; incoming.len()];
    for first in 0..incoming.len() {
        if seen[first] {
            continue;
        }
        let mut chain = Vec::new();
        let mut i = first;
        let mut direction = None;
        while let Some((next, max)) = replacement(r, i, &incoming) {
            if *direction.get_or_insert(max) != max {
                break;
            }
            seen[i] = true;
            chain.push(i);
            i = next;
        }
        if chain.len() >= 4 {
            let mut steps = vec![None; incoming.len()];
            let high_eax = high_eax(r);
            for (index, &i) in chain.iter().enumerate() {
                steps[i] = Some(Extremum {
                    index,
                    last: index + 1 == chain.len(),
                    max: direction.unwrap(),
                    high_eax,
                });
            }
            return steps;
        }
    }
    Vec::new()
}

impl Extremum {
    /// Compute the same ST(0) along an independent dependency chain.
    /// Leave the original comparisons in place for any observable flags,
    /// status or integer outputs. LLVM drops their unused results.
    pub(super) fn fold(self, body: &mut String, a: &str, b: &str) -> Option<String> {
        let op = if self.max { "olt" } else { "ogt" };
        let i = self.index;
        let (prior, next) = if self.last {
            ("%ext_initial".to_owned(), format!("%ext{}", i - 1))
        } else if i == 0 {
            let _ = writeln!(
                body,
                "  %ext_initial = select i1 true, double {a}, double {a}"
            );
            let seed = if self.max {
                "0xFFF0000000000000"
            } else {
                "0x7FF0000000000000"
            };
            (seed.to_owned(), b.to_owned())
        } else {
            (format!("%ext{}", i - 1), b.to_owned())
        };
        let _ = writeln!(
            body,
            "  %ext_cmp{i} = fcmp {op} double {prior}, {next}\n  %ext{i} = select i1 %ext_cmp{i}, double {next}, double {prior}"
        );
        self.last.then(|| format!("%ext{i}"))
    }
}
