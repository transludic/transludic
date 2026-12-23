//! Fuse a run of byte stores fed by subwords of a freshly stored double.
//! A scalar read of any other address, overlap or crossing a page keeps
//! the original access order in the existing cold terminal implementation.
use super::*;

type Address = (u32, Option<u32>, i32);

fn address(ops: &[Op], addr: V) -> Option<Address> {
    let (base, off) = ranges::base_offset(ops, addr);
    match ops[base as usize] {
        Op::Param(a) => Some((a, None, off)),
        Op::Bin(Bin::Add, x, y) => {
            let (a, u) = ranges::displacement(ops, x)?;
            let (b, v) = ranges::displacement(ops, y)?;
            Some((a, Some(b), off.wrapping_add(u).wrapping_add(v)))
        }
        _ => None,
    }
}

/// Require every load between the double store and last byte store
/// to be covered by the double, even when used only for live-outs.
fn subword(ops: &[Op], addr: V, size: u8, src: Address) -> Option<i32> {
    let (a, b, c) = address(ops, addr)?;
    let offset = c.wrapping_sub(src.2);
    (matches!(size, 1 | 2 | 4)
        && (a, b) == (src.0, src.1)
        && (0..=8 - size as i32).contains(&offset))
    .then_some(offset)
}

type Step = (&'static str, u8);

/// Trace just the low byte. A byte register update ORs in the unchanged
/// high bits. Ignore that term only if its entire low byte is masked off.
fn lane(ops: &[Op], mut v: V, store: usize, src: Address) -> Option<(i32, Vec<Step>)> {
    let mut steps = Vec::new();
    let mut offset = 0;
    while let Op::Bin(kind, x, y) = ops[v as usize] {
        if kind == Bin::Or
            && let Op::Bin(Bin::And, _, k) = ops[x as usize]
            && matches!(ops[k as usize], Op::Const(c) if c & 255 == 0)
        {
            v = y;
            continue;
        }
        let Op::Const(c) = ops[y as usize] else {
            return None;
        };
        v = x;
        if kind == Bin::ShrU && c <= 24 && c % 8 == 0 {
            offset = (c / 8) as i32;
            break;
        }
        let op = match kind {
            Bin::And if c & 255 == 255 => continue,
            Bin::Add => "add",
            Bin::Sub => "sub",
            Bin::And => "and",
            Bin::Or => "or",
            Bin::Xor => "xor",
            _ => return None,
        };
        steps.push((op, c as u8));
    }
    let Op::Load { size, addr, .. } = ops[v as usize] else {
        return None;
    };
    let start = subword(ops, addr, size, src)?;
    (v as usize > store && offset < size as i32).then_some((start + offset, steps))
}

pub(super) struct Pack {
    src: Address,
    dst: Address,
    store: usize,
    last: usize,
    lanes: Vec<i32>,
    steps: Vec<Step>,
}

impl Pack {
    pub(super) fn find(ops: &[Op]) -> Option<Self> {
        if !byte_transfer(ops) {
            return None;
        }
        let store = ops
            .iter()
            .position(|op| matches!(op, Op::X87(X87::StoreF64(_))))?;
        let Op::X87(X87::StoreF64(addr)) = ops[store] else {
            unreachable!()
        };
        let src = address(ops, addr)?;
        let first = ops.iter().position(|op| matches!(op, Op::Store { .. }))?;
        let last = ops.iter().rposition(|op| matches!(op, Op::Store { .. }))?;
        if first <= store {
            return None;
        }
        let Op::Store { addr, val, .. } = ops[first] else {
            unreachable!()
        };
        let dst = address(ops, addr)?;
        let (_, steps) = lane(ops, val, store, src)?;
        let mut lanes = Vec::new();
        for op in &ops[store + 1..=last] {
            match *op {
                Op::Param(_)
                | Op::Const(_)
                | Op::Bin(..)
                | Op::Select(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::X87(X87::Pop) => {}
                Op::Load { addr, size, .. } => {
                    subword(ops, addr, size, src)?;
                }
                Op::Store { size: 1, addr, val } => {
                    if address(ops, addr)? != (dst.0, dst.1, dst.2.wrapping_add(lanes.len() as i32))
                    {
                        return None;
                    }
                    let (index, other) = lane(ops, val, store, src)?;
                    if other != steps {
                        return None;
                    }
                    lanes.push(index);
                }
                _ => return None,
            }
        }
        matches!(lanes.len(), 8 | 16).then_some(Self {
            src,
            dst,
            store,
            last,
            lanes,
            steps,
        })
    }

    pub(super) fn guard(&self, lx: &mut Lx, id: &str, guard: &str) {
        let bi = lx.bi;
        for (name, (a, b, d)) in [("in", self.src), ("out", self.dst)] {
            let rhs = b.map_or("0".to_string(), |k| format!("%b{bi}_p{k}"));
            let _ = writeln!(
                lx.body,
                "  %{id}{name}b = add i32 %b{bi}_p{a}, {rhs}
  %{id}{name} = add i32 %{id}{name}b, {d}
  %{id}{name}off = and i32 %{id}{name}, 4095"
            );
        }
        // Relative starts in [1-n, 7] overlap. Bias so this is one
        // unsigned comparison, including wrap at the guest address limit.
        let n = self.lanes.len();
        let _ = writeln!(
            lx.body,
            "  %{id}outok = icmp ule i32 %{id}outoff, {}
  %{id}inok = icmp ule i32 %{id}inoff, 4088
  %{id}delta = sub i32 %{id}out, %{id}in
  %{id}bias = add i32 %{id}delta, {}
  %{id}apart = icmp ugt i32 %{id}bias, {}
  %{id}parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}serial = icmp eq i8 %{id}parallel, 0
  %{id}pages = and i1 %{id}outok, %{id}inok
  %{id}valid = and i1 %{id}serial, %{id}apart
  %{id}both = and i1 %{id}valid, %{id}pages
  %{id}fastbytes = and i1 %{id}both, %{id}{guard}",
            4096 - n,
            n - 1,
            n + 6
        );
    }

    pub(super) fn emit(&self, lx: &mut Lx, stack: &mut Stack, id: &str, end: usize) {
        lx.ops(0..self.store + 1, Some(stack));
        // StoreF64 just quieted this LoadF64 and replaced the physical
        // slot with that exact value. Keep all scalar live-outs, including
        // modified byte registers, flags and the final return address.
        let source = stack.get(lx, 0);
        let n = self.lanes.len();
        // Each scalar reload here reads a subword of the same store.
        // Its value can escape the vector computation in the final GPRs.
        let _ = writeln!(lx.body, "  %{id}bits = bitcast double {source} to i64");
        let ops = &lx.r.blocks[lx.bi].ops;
        let mut start = self.store + 1;
        for (i, op) in ops.iter().enumerate().take(self.last + 1).skip(start) {
            if !matches!(op, Op::Store { .. } | Op::Load { .. }) {
                continue;
            }
            lx.ops(start..i, Some(stack));
            start = i + 1;
            if let Op::Load { addr, size, signed } = *op {
                let shift = 8 * subword(ops, addr, size, self.src).unwrap();
                let me = lx.val(i as V);
                let _ = writeln!(lx.body, "  {me}word = lshr i64 %{id}bits, {shift}");
                if size == 4 {
                    let _ = writeln!(lx.body, "  {me} = trunc i64 {me}word to i32");
                } else {
                    let ext = if signed { "sext" } else { "zext" };
                    let bits = size * 8;
                    let _ = writeln!(
                        lx.body,
                        "  {me}lo = trunc i64 {me}word to i{bits}\n  {me} = {ext} i{bits} {me}lo to i32"
                    );
                }
            }
        }
        let lanes = self
            .lanes
            .iter()
            .map(|k| format!("i32 {k}"))
            .collect::<Vec<_>>()
            .join(", ");
        let ty = format!("<{n} x i8>");
        let _ = writeln!(
            lx.body,
            "  %{id}bytes = bitcast double {source} to <8 x i8>
  %{id}pack0 = shufflevector <8 x i8> %{id}bytes, <8 x i8> poison, <{n} x i32> <{lanes}>"
        );
        for (i, (op, c)) in self.steps.iter().rev().enumerate() {
            let values = vec![format!("i8 {c}"); n].join(", ");
            let _ = writeln!(
                lx.body,
                "  %{id}pack{} = {op} {ty} %{id}pack{i}, <{values}>",
                i + 1
            );
        }
        let _ = writeln!(
            lx.body,
            "  %{id}dst = zext i32 %{id}out to i64
  %{id}ptr = getelementptr i8, ptr %mem, i64 %{id}dst
  store {ty} %{id}pack{}, ptr %{id}ptr, align 1, !tbaa !4",
            self.steps.len()
        );
        lx.ops(start..end, Some(stack));
    }
}
