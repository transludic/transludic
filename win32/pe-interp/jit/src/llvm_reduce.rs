//! Hint short dot products and recover contiguous reductions from guest
//! loops unrolled by the source compiler. Widen only the checked prefix
//! of a contiguous reduction. LLVM chooses the host width and the tail.
use super::*;
use ranges::displacement;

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

fn recognize(block: &Block, to: B) -> Option<Reduction> {
    let ops = &block.ops;
    let [body @ .., Op::BrIf(c, Target::Block(edge)), Op::Br(_)] = &ops[..] else {
        return None;
    };
    if edge.to != to || edge.poll.is_some() || body.len() > 256 {
        return None;
    }
    let Op::Bin(Bin::Ne, next, zero) = ops[*c as usize] else {
        return None;
    };
    let (count, -1) = displacement(ops, next)? else {
        return None;
    };
    if !matches!(ops[zero as usize], Op::Const(0)) || edge.args[count as usize] != next {
        return None;
    }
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
}
