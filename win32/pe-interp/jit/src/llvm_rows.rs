//! Float matrix loops sometimes spill a row pointer between iterations.
//! Prove that loading it before this iteration's reads is safe, then share
//! one widened guest base for the loads at consecutive displacements.
//! The matrix data can alias the spills, the counter or any other input.

use super::*;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Source {
    Reg(u32),
    Slot(i32),
}

type Rows = BTreeMap<Source, Vec<(V, i32)>>;

fn ordinary(op: &Op) -> bool {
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
                    | X87::PushF32(_)
                    | X87::PushSt(_)
                    | X87::Pop
                    | X87::SetSt(_)
                    | X87::Xch(_)
                    | X87::Arith(_, _, FSrc::St(_) | FSrc::F32(_))
            )
    )
}

fn plan(l: &Lx<'_>, fixed: &x87win::Fixed) -> Option<Rows> {
    let i = l.bi;
    let ops = &l.r.blocks[i].ops;
    if !matches!(l.frame, Some(Frame::Offset { scope: None, .. }))
        || l.linear_bases & (1 << P_ESP) == 0
        || l.loops.get(i)?.is_some()
        || fixed.entry == i
        || fixed.directed
        || !fixed.plain_edges(l.r)
        || ops.len() > 384
    {
        return None;
    }
    let [before_exit @ .., Op::Br(Target::Block(exit))] = ops.as_slice() else {
        return None;
    };
    let branch = before_exit
        .iter()
        .rposition(|op| matches!(op, Op::BrIf(..)))?;
    let Op::BrIf(_, Target::Block(back)) = &ops[branch] else {
        return None;
    };
    let body = &ops[..branch];
    if back.to as usize != i
        || back.poll.is_some()
        || exit.poll.is_some()
        || exit.to == back.to
        // Both copies branch to the exit, whose loop checks would be written twice.
        || l.loops.get(exit.to as usize)?.is_some()
        || !stationary_stack(&l.r.blocks[i], back)
        || !body.iter().all(ordinary)
        || !before_exit[branch + 1..]
            .iter()
            .all(|op| matches!(op, Op::Const(_) | Op::Param(_) | Op::Bin(..)))
        || !body
            .iter()
            .any(|op| matches!(op, Op::X87(X87::Arith(FOp::Mul, ..))))
    {
        return None;
    }

    // Before the first store every reload of a given slot reads the same
    // bits in serial mode. Keep later accesses in their original order.
    let mut rows = Rows::new();
    for op in body.iter().take_while(|op| !matches!(op, Op::Store { .. })) {
        let Op::Load { addr, size: 4, .. } = *op else {
            continue;
        };
        let (root, offset) = base_offset(body, addr);
        let source = match body[root as usize] {
            Op::Param(k) if l.linear_bases & (1 << k) == 0 => Source::Reg(k),
            Op::Load {
                addr: slot,
                size: 4,
                ..
            } => {
                let Some((P_ESP, d)) = displacement(body, slot) else {
                    continue;
                };
                Source::Slot(d)
            }
            _ => continue,
        };
        rows.entry(source).or_default().push((addr, offset));
    }
    // A versioned loop needs enough consecutive reads to pay for its
    // branches. Require a four-dword run from at least four row pointers.
    rows.retain(|_, uses| {
        uses.len() >= 4
            && uses
                .windows(2)
                .all(|w| w[0].1.checked_add(4) == Some(w[1].1))
    });
    if rows.len() < 4 || !rows.keys().any(|s| matches!(s, Source::Slot(_))) {
        return None;
    }

    // The preheader and the latch each wrote all four bytes at the same
    // stack address. No other incoming edge, call or poll can intervene.
    // Check readability only. The current values come from fresh loads.
    let mut pred = None;
    for (j, b) in l.r.blocks.iter().enumerate() {
        for op in &b.ops {
            match op {
                Op::Br(Target::Block(e)) if e.to as usize == i => {
                    if e.poll.is_some()
                        || pred.replace(j).is_some()
                        || displacement(&b.ops, e.args[P_ESP as usize]) != Some((P_ESP, 0))
                    {
                        return None;
                    }
                }
                Op::BrIf(_, Target::Block(e)) if e.to as usize == i && j != i => return None,
                Op::Call(c) if c.cont == Some(i as B) => return None,
                _ => (),
            }
        }
    }
    let [pre @ .., Op::Br(_)] = l.r.blocks[pred?].ops.as_slice() else {
        return None;
    };
    if !pre.iter().all(ordinary) {
        return None;
    }
    for source in rows.keys() {
        if let Source::Slot(off) = source {
            for ops in [pre, body] {
                if !ops.iter().any(|op| {
                    matches!(op, Op::Store { addr, size: 4, .. }
                    if displacement(ops, *addr) == Some((P_ESP, *off)))
                }) {
                    return None;
                }
            }
        }
    }
    Some(rows)
}

impl Lx<'_> {
    pub(in super::super) fn check_rows(
        &mut self,
        fixed: &x87win::Fixed,
    ) -> Option<BTreeMap<V, (usize, i32)>> {
        let rows = plan(self, fixed)?;
        let bi = self.bi;
        let _ = writeln!(
            self.body,
            "  %b{bi}_mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %b{bi}_serial = icmp eq i8 %b{bi}_mode, 0
  br i1 %b{bi}_serial, label %b{bi}_rows, label %b{bi}_ordered, !prof !5"
        );
        self.label(format!("b{bi}_rows"));
        let mut ok = "true".to_string();
        let mut addresses = BTreeMap::new();
        for (k, (source, uses)) in rows.into_iter().enumerate() {
            let row = format!("%b{bi}_row{k}");
            let value = match source {
                Source::Reg(p) => format!("%b{bi}_p{p}"),
                Source::Slot(off) => {
                    let _ = writeln!(
                        self.body,
                        "  {row}p = getelementptr i8, ptr %b{bi}_base6, i64 {off}
  {row}v = load i32, ptr {row}p, align 1, !tbaa !4"
                    );
                    format!("{row}v")
                }
            };
            // Include zero in the checked span so its base and every
            // access start can use the same zero-extended guest address.
            let lo = uses[0].1.min(0);
            let hi = uses.last().unwrap().1.max(0);
            let limit = u32::MAX - hi.abs_diff(lo);
            let _ = writeln!(
                self.body,
                "  {row}low = add i32 {value}, {lo}
  {row}fits = icmp ule i32 {row}low, {limit}
  {row}ok = and i1 {ok}, {row}fits
  {row}z = zext i32 {value} to i64
  {row} = getelementptr i8, ptr %mem, i64 {row}z"
            );
            ok = format!("{row}ok");
            addresses.extend(uses.into_iter().map(|(addr, off)| (addr, (k, off))));
        }
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %b{bi}_scoped, label %b{bi}_ordered, !prof !5"
        );
        Some(addresses)
    }
}
