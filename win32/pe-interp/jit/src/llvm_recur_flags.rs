//! Two recursive continuations often compare the same register just
//! before choosing another self call or a common epilogue. Carry the
//! preserved bits and rebuild the shared expression at the consumer.
//! The depth guard and checked return can then sink it onto cold paths.
use super::*;

const FLAGS_SLOT: usize = P_FLAGS as usize;

fn edge(op: &Op) -> Option<&Edge> {
    match op {
        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => Some(e),
        _ => None,
    }
}

/// Reconstruct exactly one expression for all incoming edges. An input
/// can have different definitions on each edge, but must be carried in
/// the same register. Never reload guest memory or invert an update.
fn shared(
    sources: &[(&[Op], &Edge)],
    values: Vec<V>,
    ops: &mut Vec<Op>,
    memo: &mut HashMap<Vec<V>, V>,
    budget: &mut usize,
) -> Option<V> {
    if let Some(&v) = memo.get(&values) {
        return Some(v);
    }
    *budget = budget.checked_sub(1)?;
    let nodes = || {
        sources
            .iter()
            .zip(&values)
            .map(|((block, _), &v)| &block[v as usize])
    };
    let op = if let Some(k) = (0..FLAGS_SLOT).find(|&k| {
        sources
            .iter()
            .zip(&values)
            .all(|((_, e), &v)| e.args[k] == v)
    }) {
        Op::Param(k as u32)
    } else {
        let first = nodes().next()?;
        let (mut lhs, mut rhs) = (Vec::new(), Vec::new());
        for op in nodes() {
            match (first, op) {
                (Op::Const(n), Op::Const(m)) if n == m => {}
                (Op::Eqz(_), Op::Eqz(v)) | (Op::Popcnt(_), Op::Popcnt(v)) => lhs.push(*v),
                (Op::Bin(k, ..), Op::Bin(other, a, b)) if k == other => {
                    lhs.push(*a);
                    rhs.push(*b);
                }
                _ => return None,
            }
        }
        let mut sub = |values| shared(sources, values, ops, memo, budget);
        use Bin::*;
        match *first {
            Op::Const(n) => Op::Const(n),
            Op::Eqz(_) => Op::Eqz(sub(lhs)?),
            Op::Popcnt(_) => Op::Popcnt(sub(lhs)?),
            Op::Bin(k @ (Add | Sub | And | Or | Xor | Eq | Ne | LtU | Shl), ..) => {
                Op::Bin(k, sub(lhs)?, sub(rhs)?)
            }
            _ => return None,
        }
    };
    let v = ops.len() as V;
    ops.push(op);
    memo.insert(values, v);
    Some(v)
}

/// Keep a short shared pop/RET sequence with this predecessor so the
/// compared register is still available before the pop replaces it.
fn epilogue(r: &Region, ops: &mut Vec<Op>) -> Option<()> {
    let Some(Op::Br(Target::Block(e))) = ops.last() else {
        return Some(());
    };
    let [body @ .., Op::Br(Target::Out(exit))] = &r.blocks[e.to as usize].ops[..] else {
        return None;
    };
    if body.len() > 24
        || e.poll.is_some()
        || !matches!(ops[e.args[FLAGS_SLOT] as usize], Op::Param(P_FLAGS))
    {
        return None;
    }
    let args = e.args;
    ops.pop();
    let mut map = Vec::<V>::new();
    for op in body {
        let remap = match *op {
            Op::Param(k) => {
                map.push(args[k as usize]);
                continue;
            }
            Op::Const(n) => Op::Const(n),
            Op::Bin(k @ (Bin::Add | Bin::Sub), a, b) => {
                Op::Bin(k, map[a as usize], map[b as usize])
            }
            Op::Load { addr, size, signed } => Op::Load {
                addr: map[addr as usize],
                size,
                signed,
            },
            _ => return None,
        };
        map.push(ops.len() as V);
        ops.push(remap);
    }
    let mut exit = exit.clone();
    exit.pc = map[exit.pc as usize];
    exit.state = exit.state.map(|v| map[v as usize]);
    ops.push(Op::Br(Target::Out(exit)));
    Some(())
}

type Branch = (usize, usize);

fn delay(r: &Region, bi: usize, from: &[Branch]) -> Option<(Vec<Op>, Vec<V>)> {
    let mut ops = r.blocks[bi].ops.clone();
    epilogue(r, &mut ops)?;
    let mut last = ops.pop()?;
    let state = match &last {
        Op::Br(Target::Out(x)) if x.kind == EXIT_RET => &x.state,
        Op::Call(c) => &c.exit.state,
        _ => return None,
    };
    let raw = state[FLAGS_SLOT];
    if !matches!(ops[raw as usize], Op::Param(P_FLAGS))
        || ops.iter().any(|op| matches!(op, Op::BrIf(..)))
    {
        return None;
    }
    // Flags must not feed another result, even via a different Param.
    let mut uses = 0;
    for op in ops.iter().chain([&last]) {
        x87win::inputs(op, |v| {
            uses += usize::from(matches!(ops[v as usize], Op::Param(P_FLAGS)))
        });
    }
    if uses != 1 {
        return None;
    }
    let mut sources = Vec::new();
    let mut carry = Vec::new();
    let mut bits = Vec::new();
    for &(b, i) in from {
        let body = &r.blocks[b].ops[..];
        let e = edge(&body[i])?;
        let Op::Bin(Bin::Or, x, y) = body[e.args[FLAGS_SLOT] as usize] else {
            return None;
        };
        let Op::Bin(Bin::And, _, mask) = body[x as usize] else {
            return None;
        };
        if !matches!(body[mask as usize], Op::Const(n) if n == !FLAGS) {
            return None;
        }
        sources.push((body, e));
        carry.push(x);
        bits.push(y);
    }
    // Bound code growth and leave small expressions to LLVM.
    let mut memo = HashMap::new();
    let bits = shared(&sources, bits, &mut ops, &mut memo, &mut 48)?;
    if memo.len() < 8 {
        return None;
    }
    let result = ops.len() as V;
    ops.push(Op::Bin(Bin::Or, raw, bits));
    let x = match &mut last {
        Op::Br(Target::Out(x)) => x,
        Op::Call(c) => &mut c.exit,
        _ => unreachable!(),
    };
    x.state[FLAGS_SLOT] = result;
    ops.push(last);
    Some((ops, carry))
}

impl SelfLoop {
    pub(in super::super) fn deferred(self, r: &Region) -> Option<Region> {
        if !self.multiple || !self.dead_flags {
            return None;
        }
        // Only the private primary body has this complete predecessor set.
        // A root call, a recursive descent or a resumed continuation can
        // supply arbitrary flags, so exclude their entry blocks.
        let mut start = vec![false; r.blocks.len()];
        start[self.entry as usize] = true;
        let mut incoming = vec![Vec::new(); r.blocks.len()];
        for (bi, b) in r.blocks.iter().enumerate() {
            for (i, op) in b.ops.iter().enumerate() {
                if let Some(e) = edge(op) {
                    incoming[e.to as usize].push((bi, i));
                } else if let Op::Call(c) = op {
                    start[c.cont? as usize] = true;
                }
            }
        }
        let mut changed = None;
        for (bi, preds) in incoming.iter().enumerate() {
            if start[bi] || preds.len() < 2 {
                continue;
            }
            let mut inputs = preds.clone();
            // Look through a private, single-predecessor identity jump.
            for slot in &mut inputs {
                let (src, i) = *slot;
                let ops = &r.blocks[src].ops;
                if !start[src]
                    && incoming[src].len() == 1
                    && i + 1 == ops.len()
                    && ops[..i]
                        .iter()
                        .all(|op| matches!(op, Op::Param(_) | Op::Const(_)))
                    && edge(&ops[i])?
                        .args
                        .iter()
                        .enumerate()
                        .all(|(k, &v)| matches!(ops[v as usize], Op::Param(n) if n as usize == k))
                {
                    *slot = incoming[src][0];
                }
            }
            let Some((ops, carry)) = delay(r, bi, &inputs) else {
                continue;
            };
            let copy = changed.get_or_insert_with(|| r.clone());
            copy.blocks[bi].ops = ops;
            for ((src, i), v) in inputs.into_iter().zip(carry) {
                match &mut copy.blocks[src].ops[i] {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        e.args[FLAGS_SLOT] = v
                    }
                    _ => unreachable!(),
                }
            }
        }
        debug_assert!(
            changed
                .as_ref()
                .is_none_or(|copy| crate::ir::verify(copy).is_ok())
        );
        changed
    }
}
