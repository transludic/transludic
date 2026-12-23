//! An unrolled loop may repeatedly load a scalar between array stores,
//! or repeatedly store an accumulator between array loads. A checked
//! interval for each conflicting stream makes the intervening accesses
//! redundant, even for unaligned operands.
use super::*;

pub(super) struct Scalar {
    reg: u32,
    offset: i32,
    size: u8,
    // Last byte touched per stream, relative to its biased low endpoint.
    conflicts: BTreeMap<u32, u64>,
    loads: Vec<usize>,
    stores: Vec<usize>,
    group: Option<Group>,
}

impl Scalar {
    pub(super) fn analyze(ops: &[Op], back: &Edge, streams: &BTreeMap<u32, Span>) -> Option<Self> {
        let mut accesses = Vec::new();
        // Every iteration executes the whole prefix. No helper, early
        // exit, extra store or barrier may precede the unique back edge.
        for (i, op) in ops.iter().enumerate() {
            let (addr, size, write) = match *op {
                Op::Load { addr, size: 4, .. } => (addr, 4, false),
                Op::Store { addr, size, .. } => (addr, size, true),
                Op::X87(X87::LoadF64(a) | X87::Arith(_, _, FSrc::Mem64(a))) => (a, 8, false),
                Op::X87(X87::StoreF64(a)) => (a, 8, true),
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::X87(
                    X87::PushF32(_)
                    | X87::PushSt(_)
                    | X87::SetSt(_)
                    | X87::St0F32
                    | X87::Arith(..)
                    | X87::Pop
                    | X87::Xch(_),
                ) => continue,
                Op::BrIf(_, Target::Block(ref e)) if e.to == back.to => break,
                _ => return None,
            };
            accesses.push((i, addr, size, write));
        }
        let mut slot = Self::select(ops, back, streams, &accesses, false)
            .or_else(|| Self::select(ops, back, streams, &accesses, true))?;
        slot.group = Group::analyze(ops, back, streams, &accesses, &slot);
        Some(slot)
    }

    fn select(
        ops: &[Op],
        back: &Edge,
        streams: &BTreeMap<u32, Span>,
        accesses: &[(usize, V, u8, bool)],
        stores: bool,
    ) -> Option<Self> {
        let mut slot = None;
        let mut selected = Vec::new();
        let mut conflicts = BTreeMap::new();
        let mut crossed = false;
        let mut reloads = 0;
        for &(i, addr, size, write) in accesses {
            if write != stores {
                // Before the first scalar store any read is harmless.
                if stores && selected.is_empty() {
                    continue;
                }
                let (k, offset) = displacement(ops, addr)?;
                let span = streams.get(&k)?;
                let last = u64::from(offset.abs_diff(span.lo)) + u64::from(size - 1);
                let end = conflicts.entry(k).or_insert(0);
                *end = last.max(*end);
                crossed = !selected.is_empty();
            } else if let Some((k, offset)) = displacement(ops, addr)
                && displacement(ops, back.args[k as usize]) == Some((k, 0))
                && *slot.get_or_insert((k, offset, size)) == (k, offset, size)
            {
                selected.push(i);
                reloads += usize::from(crossed);
                crossed = false;
            } else if stores {
                // Every store must overwrite exactly the same bytes.
                return None;
            }
        }
        // Adjacent accesses already fold. A single reuse seldom
        // amortizes the guard on short loops.
        let (reg, offset, size) = slot?;
        if reloads < 2 {
            return None;
        }
        let (loads, stores) = if stores {
            // Preserve the last store on every trip, including rounding
            // before a scalar reload in the following iteration.
            selected.pop();
            (Vec::new(), selected)
        } else {
            (selected, Vec::new())
        };
        Some(Self {
            loads,
            stores,
            reg,
            offset,
            size,
            conflicts,
            group: None,
        })
    }

    pub(super) fn forwarded(&self, i: usize, bi: usize) -> Option<String> {
        if self.loads.contains(&i) {
            return Some(format!("%range{bi}_held"));
        }
        self.group.as_ref()?.loads.get(&i)?;
        Some(format!("%b{bi}_group{i}"))
    }

    pub(super) fn preload(&self, out: &mut String, bi: usize) {
        let Some(group) = &self.group else {
            return;
        };
        let ty = if self.size == 4 { "i32" } else { "double" };
        for (&i, &(k, offset)) in &group.loads {
            let name = format!("%b{bi}_group{i}");
            let _ = writeln!(
                out,
                "  {name}ptr = getelementptr i8, ptr %b{bi}_base{k}, i64 {offset}
  {name} = load {ty}, ptr {name}ptr, align 1, !tbaa !4"
            );
        }
    }

    pub(super) fn redundant_store(&self, i: usize) -> bool {
        self.stores.contains(&i)
    }

    pub(super) fn load(&self, out: &mut String, tag: &str) {
        if self.loads.is_empty() {
            return;
        }
        let ty = if self.size == 4 { "i32" } else { "double" };
        let _ = writeln!(
            out,
            "  %{tag}_ptr = getelementptr i8, ptr %mem, i64 %{tag}_begin
  %{tag}_held = load {ty}, ptr %{tag}_ptr, align 1, !tbaa !4"
        );
    }

    pub(super) fn check(&self, lx: &mut Lx, tag: &str, e: &Edge, fits: String) -> String {
        let reg = lx.val(e.args[self.reg as usize]);
        // Only use the fast path when guest threads take turns and
        // no call or spin check can hand the turn to another writer.
        // In parallel mode a disjoint guest store is not enough.
        let _ = writeln!(
            lx.body,
            "  %{tag}_parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{tag}_turns = icmp eq i8 %{tag}_parallel, 0
  %{tag}_serial = and i1 %{tag}_turns, {fits}"
        );
        let mut fits = format!("%{tag}_serial");
        // Wrap the starting address exactly as the guest does, then test
        // closed byte intervals in i64 so an unaligned tail cannot wrap.
        let _ = writeln!(
            lx.body,
            "  %{tag}_word = add i32 {reg}, {}
  %{tag}_begin = zext i32 %{tag}_word to i64
  %{tag}_lastbyte = add i64 %{tag}_begin, {}",
            self.offset,
            self.size - 1
        );
        for (k, last) in &self.conflicts {
            let ptr = format!("%{tag}stream{k}");
            let _ = writeln!(
                lx.body,
                "  {ptr}lastbyte = add i64 {ptr}end, {last}
  {ptr}below = icmp ult i64 {ptr}lastbyte, %{tag}_begin
  {ptr}above = icmp ugt i64 {ptr}start, %{tag}_lastbyte
  {ptr}apart = or i1 {ptr}below, {ptr}above
  {ptr}safe = and i1 {fits}, {ptr}apart"
            );
            fits = format!("{ptr}safe");
        }
        if let Some(group) = &self.group {
            fits = group.check(lx, tag, e, fits);
        }
        fits
    }
}

/// Gather an unrolled map's lane inputs before its stores. Each lane
/// writes only its own output and does not read any preceding output.
/// This lets SLP pack the original operations, with no reassociation.
struct Group {
    from: u32,
    to: u32,
    stride: i32,
    loads: BTreeMap<usize, (u32, i32)>,
    // A compiler may substitute dst + (src - dst) for a source address.
    relation: Option<(u32, i32)>,
}

impl Group {
    fn analyze(
        ops: &[Op],
        back: &Edge,
        streams: &BTreeMap<u32, Span>,
        accesses: &[(usize, V, u8, bool)],
        slot: &Scalar,
    ) -> Option<Self> {
        if slot.loads.len() < 4 || streams.len() != 2 || slot.conflicts.len() != 1 {
            return None;
        }
        let &to = slot.conflicts.keys().next()?;
        let &from = streams.keys().find(|&&k| k != to)?;
        let stride = streams[&to].stride;
        let step = i32::from(slot.size);
        if streams.values().any(|span| {
            span.stride != stride
                || span
                    .hi
                    .checked_sub(span.lo)
                    .and_then(|n| n.checked_add(step))
                    != Some(stride)
        }) {
            return None;
        }
        let mut loads = BTreeMap::new();
        let mut relation = None;
        let mut lane = 0;
        for &(i, addr, size, write) in accesses {
            if slot.loads.contains(&i) {
                continue;
            }
            if size != slot.size || lane > stride - step {
                return None;
            }
            let dst = (to, streams[&to].lo + lane);
            let src = (from, streams[&from].lo + lane);
            let place = displacement(ops, addr);
            if write {
                if place != Some(dst) {
                    return None;
                }
                lane += step;
            } else if place == Some(dst) || place == Some(src) {
                loads.insert(i, place?);
            } else {
                // Both bases advance equally. A checked identity on the
                // first trip holds modulo 2^32 on all following trips.
                let Op::Bin(Bin::Add, a, b) = ops[addr as usize] else {
                    return None;
                };
                let ((k, x), (l, y)) = (displacement(ops, a)?, displacement(ops, b)?);
                let delta = if k == to {
                    l
                } else if l == to {
                    k
                } else {
                    return None;
                };
                if displacement(ops, back.args[delta as usize]) != Some((delta, 0)) {
                    return None;
                }
                let test = (delta, x.wrapping_add(y).wrapping_sub(src.1));
                if *relation.get_or_insert(test) != test {
                    return None;
                }
                loads.insert(i, src);
            }
        }
        (lane == stride).then_some(Self {
            from,
            to,
            stride,
            loads,
            relation,
        })
    }

    fn check(&self, lx: &mut Lx, tag: &str, e: &Edge, mut fits: String) -> String {
        let (from, to, stride) = (self.from, self.to, self.stride);
        if let Some((k, bias)) = self.relation {
            let arg = |k: u32| lx.val(e.args[k as usize]);
            let (a, b, c) = (arg(k), arg(to), arg(from));
            let _ = writeln!(
                lx.body,
                "  %{tag}_index = add i32 {a}, {b}
  %{tag}_address = add i32 %{tag}_index, {bias}
  %{tag}_same = icmp eq i32 %{tag}_address, {c}
  %{tag}_related = and i1 {fits}, %{tag}_same"
            );
            fits = format!("%{tag}_related");
        }
        // The two checked streams have the same stride. Only the
        // ordering within one trip changes, so test one pair of chunks.
        let _ = writeln!(
            lx.body,
            "  %{tag}_src_end = add i64 %{tag}stream{from}start, {stride}
  %{tag}_dst_end = add i64 %{tag}stream{to}start, {stride}
  %{tag}_before = icmp ule i64 %{tag}_src_end, %{tag}stream{to}start
  %{tag}_after = icmp ule i64 %{tag}_dst_end, %{tag}stream{from}start
  %{tag}_apart = or i1 %{tag}_before, %{tag}_after
  %{tag}_group = and i1 {fits}, %{tag}_apart"
        );
        format!("%{tag}_group")
    }
}
