//! A jump table after a counted dot product selects the first of several
//! fall-through terms. Check the two indexed bases once before dispatch.
//! The two input streams can alias, and no loads move ahead of a branch.

use super::*;

pub(in super::super) struct Remainder {
    dispatch: usize,
    bases: [u32; 2],
    index: u32,
    count: usize,
}

fn address(ops: &[Op], v: V) -> Option<(u32, u32, i32)> {
    let Op::Bin(Bin::Add, base, shift) = ops[v as usize] else {
        return None;
    };
    let Op::Bin(Bin::Shl, index, scale) = ops[shift as usize] else {
        return None;
    };
    let Op::Param(i) = ops[index as usize] else {
        return None;
    };
    let (k, off) = ranges::displacement(ops, base)?;
    matches!(ops[scale as usize], Op::Const(2)).then_some((k, i, off))
}

// All registers, including the index and both bases, pass through unchanged.
fn term(b: &Block, next: usize) -> Option<[V; 2]> {
    let [ops @ .., Op::Br(Target::Block(e))] = b.ops.as_slice() else {
        return None;
    };
    if ops.len() > 32
        || e.to as usize != next
        || e.poll.is_some()
        || !e
            .args
            .iter()
            .enumerate()
            .all(|(k, &v)| matches!(ops[v as usize], Op::Param(p) if p as usize == k))
    {
        return None;
    }
    let work: Vec<_> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| {
            !matches!(
                op,
                Op::Const(_) | Op::Param(_) | Op::Bin(Bin::Add | Bin::Shl, ..)
            )
        })
        .collect();
    let [
        (
            x,
            Op::Load {
                size: 4, addr: a, ..
            },
        ),
        (_, Op::X87(X87::PushF32(u))),
        (
            y,
            Op::Load {
                size: 4, addr: b, ..
            },
        ),
        (_, Op::X87(X87::Arith(FOp::Mul, 0, FSrc::F32(v)))),
        (_, Op::X87(X87::Arith(FOp::Add, _, FSrc::St(0)))),
        (_, Op::X87(X87::Pop)),
    ] = work.as_slice()
    else {
        return None;
    };
    (*x as V == *u && *y as V == *v).then_some([*a, *b])
}

impl Fixed {
    pub(in super::super) fn dot_remainder(&self, r: &Region) -> Option<Remainder> {
        if self.relative() || self.directed || self.recursive || r.split || r.slots != 0 {
            return None;
        }
        (0..r.blocks.len()).find_map(|d| self.remainder_at(r, d))
    }

    fn remainder_at(&self, r: &Region, d: usize) -> Option<Remainder> {
        let dispatch = &r.blocks[d];
        let first = d + 1;
        if !dispatch
            .ops
            .iter()
            .any(|op| matches!(op, Op::BrIf(_, Target::Block(e)) if e.to as usize == first))
            || !r.entries.contains(&(dispatch.pc, d as B))
        {
            return None;
        }
        let b = r.blocks.get(first)?;
        let [a, b_addr] = term(b, first + 1)?;
        let (x, index, hi) = address(&b.ops, a)?;
        let (y, _, _) = address(&b.ops, b_addr)?;
        if !(12..=28).contains(&hi) || hi % 4 != 0 || x == y {
            return None;
        }
        let count = 1 + hi as usize / 4;
        let arms = first..first + count;
        if arms.contains(&self.entry) {
            return None;
        }
        for (n, i) in arms.clone().enumerate() {
            let b = r.blocks.get(i)?;
            let pair = term(b, i + 1)?;
            for (k, v) in [x, y].into_iter().zip(pair) {
                if address(&b.ops, v)? != (k, index, hi - 4 * n as i32) {
                    return None;
                }
            }
        }
        // Every way into the suffix must carry the checked bases. Other
        // tables may name these PCs, but a recovery edge exits to windows.
        let mut reached = vec![false; count];
        for (i, b) in r.blocks.iter().enumerate() {
            for op in &b.ops {
                let e = match op {
                    Op::Call(c) if c.cont.is_some_and(|to| arms.contains(&(to as usize))) => {
                        return None;
                    }
                    Op::BrIf(_, Target::Block(e)) if self.resumes(i, e.to) => continue,
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => e,
                    _ => continue,
                };
                let to = e.to as usize;
                if !arms.contains(&to) || arms.contains(&i) {
                    continue;
                }
                if i != d
                    || e.poll.is_some()
                    || ![x, y, index].iter().all(
                        |&k| matches!(b.ops[e.args[k as usize] as usize], Op::Param(p) if p == k),
                    )
                {
                    return None;
                }
                reached[to - first] = true;
            }
        }
        reached.into_iter().all(|hit| hit).then_some(Remainder {
            dispatch: d,
            bases: [x, y],
            index,
            count,
        })
    }
}

impl Remainder {
    /// The block after the last term.
    pub(in super::super) fn end(&self) -> usize {
        self.dispatch + 1 + self.count
    }

    /// Put each suffix in a single block so SLP sees adjacent products.
    /// At most eight terms. Each term restores TOP and passes every
    /// parameter unchanged, with no poll or other exit between terms.
    /// Only this fixed copy changes. Public entries still run the original.
    pub(in super::super) fn expand(&self, r: &Region) -> Region {
        let mut copy = r.clone();
        let first = self.dispatch + 1;
        let end = self.end();
        for i in first..end - 1 {
            let ops = &mut copy.blocks[i].ops;
            let Some(Op::Br(Target::Block(mut e))) = ops.pop() else {
                unreachable!()
            };
            for next in &r.blocks[i + 1..end] {
                let offset = ops.len() as V;
                for mut op in next.ops.iter().cloned() {
                    match &mut op {
                        Op::Param(_) | Op::Const(_) => (),
                        Op::Bin(_, a, b) => {
                            *a += offset;
                            *b += offset;
                        }
                        Op::Load { addr: v, .. }
                        | Op::X87(X87::PushF32(v) | X87::Arith(_, _, FSrc::F32(v))) => *v += offset,
                        Op::X87(X87::Arith(_, _, FSrc::St(_)) | X87::Pop) => (),
                        Op::Br(Target::Block(step)) => {
                            e.to = step.to;
                            e.count = e.count.saturating_add(step.count);
                            continue;
                        }
                        _ => unreachable!("unrecognized dot term"),
                    }
                    ops.push(op);
                }
            }
            ops.push(Op::Br(Target::Block(e)));
        }
        copy
    }

    /// A table can name entries from a neighboring switch at a different
    /// stack depth. Put the local suffixes first. On a miss, both n and
    /// left = n - index are still needed for the guest state, so recover
    /// index there instead of carrying three registers through the switch.
    pub(super) fn local_cases(&self, l: &mut Lx<'_>, plan: &Fixed) -> Option<()> {
        let d = self.dispatch;
        if l.bi != d || plan.resume.is_empty() || l.index_alias.is_some() {
            return None;
        }
        let [ops @ .., Op::Br(Target::Out(exit))] = l.r.blocks[d].ops.as_slice() else {
            return None;
        };
        let Op::Load { size: 4, addr, .. } = ops[exit.pc as usize] else {
            return None;
        };
        let Op::Bin(Bin::Add, table, shift) = ops[addr as usize] else {
            return None;
        };
        let Op::Bin(Bin::Shl, left, scale) = ops[shift as usize] else {
            return None;
        };
        let Op::Bin(Bin::Sub, n, index) = ops[left as usize] else {
            return None;
        };
        if exit.kind != EXIT_JUMP
            || !matches!(ops[table as usize], Op::Const(_))
            || !matches!(ops[scale as usize], Op::Const(2))
            || !matches!(ops[n as usize], Op::Load { size: 4, .. })
            || !matches!(ops[index as usize], Op::Param(k) if k == self.index)
        {
            return None;
        }

        // Only reorder disjoint equality tests on a single loaded PC.
        // Hoist pure masks and comparisons, never a load or a poll.
        let mut local = Vec::new();
        let mut foreign = Vec::new();
        let mut prev = None;
        let mut end = 0;
        for (i, op) in ops.iter().enumerate() {
            match op {
                Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) => {}
                Op::Load { .. } if end == 0 => {}
                Op::BrIf(cond, target @ Target::Block(edge)) if edge.poll.is_none() => {
                    let Op::Bin(Bin::Eq, pc, k) = ops[*cond as usize] else {
                        return None;
                    };
                    let Op::Const(addr) = ops[k as usize] else {
                        return None;
                    };
                    if pc != exit.pc
                        || prev.is_some_and(|v| addr <= v)
                        || l.r.blocks[edge.to as usize].pc != addr
                    {
                        return None;
                    }
                    prev = Some(addr);
                    end = i + 1;
                    if plan.resumes(d, edge.to) {
                        foreign.push((*cond, edge));
                    } else if edge.to as usize == d + 1 + local.len() {
                        local.push((*cond, target));
                    } else {
                        return None;
                    }
                }
                _ => return None,
            }
        }
        if local.len() != self.count + 1 || foreign.is_empty() {
            return None;
        }
        let mut start = 0;
        for (i, op) in ops[..end].iter().enumerate() {
            if matches!(op, Op::BrIf(..)) {
                l.ops(start..i, None);
                start = i + 1;
            }
        }
        l.store_state(S_FTOP, &(8 + plan.tops[d]).to_string());
        // Model the nonempty suffixes as equally likely. Leave the
        // final comparison (empty suffix vs recovery) unweighted.
        for (i, (cond, target)) in local.into_iter().enumerate() {
            let value = l.val(cond);
            let (yes, no) = (l.fresh("term"), l.fresh("miss"));
            let _ = write!(
                l.body,
                "  %{yes}c = icmp ne i32 {value}, 0\n  br i1 %{yes}c, label %{yes}, label %{no}"
            );
            if i < self.count {
                let other = 16 * (self.count - i) + 1;
                let _ = write!(
                    l.body,
                    ", !prof !{{!\"branch_weights\", i32 16, i32 {other}}}"
                );
            }
            l.body.push('\n');
            l.label(yes);
            l.target(target, None);
            l.label(no);
        }
        // The difference used as a table index is already defined.
        // Freeze prevents InstCombine from folding n - (n - i) back to i.
        let (n, left) = (l.val(n), l.val(left));
        let _ = writeln!(
            l.body,
            "  %rem_left = freeze i32 {left}\n  %b{d}_rem_index = sub i32 {n}, %rem_left"
        );
        l.index_alias = Some((self.index, "rem_index"));
        for (cond, edge) in foreign {
            l.conditional_resume(cond, edge);
        }
        l.ops(end..ops.len() + 1, None);
        l.index_alias = None;
        Some(())
    }

    pub(in super::super) fn prepare(&self, l: &mut Lx<'_>) {
        let i = l.bi;
        let hi = 4 * (self.count - 1) as i32;
        if i == self.dispatch {
            let [x, y] = self.bases;
            let index = self.index;
            let limit = u32::MAX - hi as u32;
            let _ = writeln!(
                l.body,
                "  %rem_scaled = shl i32 %b{i}_p{index}, 2
  %rem_x = add i32 %b{i}_p{x}, %rem_scaled
  %rem_y = add i32 %b{i}_p{y}, %rem_scaled
  %rem_xok = icmp ule i32 %rem_x, {limit}
  %rem_yok = icmp ule i32 %rem_y, {limit}
  %rem_fits = and i1 %rem_xok, %rem_yok
  br i1 %rem_fits, label %rem_ok, label %rem_wrap, !prof !5"
            );
            l.label("rem_wrap".into());
            l.resume_block("rem", "rem");
            l.label("rem_ok".into());
            l.body +=
                "  %rem_base0 = zext i32 %rem_x to i64\n  %rem_base1 = zext i32 %rem_y to i64\n";
        } else if let Some(n) = i.checked_sub(self.dispatch + 1)
            && n < self.count
        {
            for k in 0..2 {
                let _ = writeln!(
                    l.body,
                    "  %b{i}_row{k} = getelementptr i8, ptr %mem, i64 %rem_base{k}"
                );
            }
            let mut load = 0;
            for op in &l.r.blocks[i].ops {
                if let Op::Load { addr, .. } = op {
                    let off = hi - 4 * (n + load / 2) as i32;
                    l.rows.insert(*addr, (load % 2, off));
                    load += 1;
                }
            }
            assert_eq!(load, 2 * (self.count - n));
        }
    }
}
