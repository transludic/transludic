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
}

impl Scalar {
    pub(super) fn analyze(ops: &[Op], back: &Edge, streams: &BTreeMap<u32, Span>) -> Option<Self> {
        Self::select(ops, back, streams, false).or_else(|| Self::select(ops, back, streams, true))
    }

    fn select(
        ops: &[Op],
        back: &Edge,
        streams: &BTreeMap<u32, Span>,
        stores: bool,
    ) -> Option<Self> {
        let mut slot = None;
        let mut selected = Vec::new();
        let mut conflicts = BTreeMap::new();
        let mut crossed = false;
        let mut reloads = 0;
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
        })
    }

    pub(super) fn forwards(&self, i: usize) -> bool {
        self.loads.contains(&i)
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
        fits
    }
}
