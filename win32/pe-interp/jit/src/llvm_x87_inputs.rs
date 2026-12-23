//! Reuse repeated x87 m64 inputs in straight-line windows. An address
//! is a live-in plus a wrapping i32 displacement. A single checked run
//! may reuse input values across stores, including integer spills.

use super::*;

struct Span {
    root: String,
    base: String,
    lo: i64,
    end: i64,
    write: bool,
}

pub(super) struct Plan {
    spans: Vec<Span>,
    offsets: BTreeMap<V, (usize, i64)>,
    saved: BTreeMap<(usize, i64), String>,
}

fn address(lx: &Lx<'_>, first: usize, addr: V) -> Option<(String, i64)> {
    let ops = &lx.r.blocks[lx.bi].ops;
    let (v, d) = ranges::base_offset(ops, addr);
    // A stack pointer aligned before the window is also a valid base.
    (matches!(ops[v as usize], Op::Param(_) | Op::Const(_)) || (v as usize) < first)
        .then(|| (lx.val(v), i64::from(d)))
}

impl Plan {
    pub(super) fn analyze(lx: &Lx<'_>, w: &Window, id: &str) -> Option<Box<Self>> {
        if w.range.len() < 64 || !lx.guest_volatile().is_empty() || lx.linear_bases != 0 {
            return None;
        }
        let mut spans = Vec::<Span>::new();
        let mut offsets = BTreeMap::new();
        let mut seen = std::collections::BTreeSet::new();
        let (mut writes, mut repeated) = (0, 0);
        for op in &lx.r.blocks[lx.bi].ops[w.range.clone()] {
            let (addr, size, write) = match *op {
                Op::X87(X87::LoadF64(a) | X87::Arith(_, _, FSrc::Mem64(a))) => (a, 8, false),
                Op::X87(X87::StoreF64(a)) => (a, 8, true),
                Op::Store { addr, size, .. } => (addr, size, true),
                Op::Param(_)
                | Op::Const(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::X87(X87::Pop | X87::Arith(_, _, FSrc::St(_))) => continue,
                _ => return None,
            };
            let (root, d) = address(lx, w.range.start, addr)?;
            let k = spans
                .iter()
                .position(|s| s.root == root)
                .unwrap_or(spans.len());
            if k == spans.len() {
                if k >= 4 || write && spans.iter().any(|s| s.write) {
                    return None;
                }
                spans.push(Span {
                    root,
                    base: format!("%{id}mem{k}"),
                    lo: d,
                    end: d,
                    write,
                });
            }
            let span = &mut spans[k];
            if span.write != write {
                return None;
            }
            span.lo = span.lo.min(d);
            span.end = span.end.max(d + i64::from(size));
            offsets.insert(addr, (k, d));
            if write {
                writes += 1;
            } else if !seen.insert((k, d)) {
                repeated += 1;
            }
        }
        // Amortize a second copy and its guards over several saved reads.
        (writes >= 4 && repeated >= 8).then(|| {
            Box::new(Self {
                spans,
                offsets,
                saved: BTreeMap::new(),
            })
        })
    }

    pub(super) fn guard(&self, lx: &mut Lx<'_>, id: &str) {
        let mut ok = "true".to_owned();
        for span in &self.spans {
            let Span {
                base,
                root,
                lo,
                end,
                ..
            } = span;
            // Compute the first address modulo 2^32, then check the
            // entire byte interval before forming linear pointers.
            let _ = writeln!(
                lx.body,
                "  {base}lo = add i32 {root}, {lo}
  {base}start = zext i32 {base}lo to i64
  {base}end = add i64 {base}start, {}
  {base}fits = icmp ule i64 {base}end, 4294967296
  {base}ok = and i1 {base}fits, {ok}
  {base} = getelementptr i8, ptr %mem, i64 {base}start",
                end - lo
            );
            ok = format!("{base}ok");
        }
        let dst = &self.spans.iter().find(|s| s.write).unwrap().base;
        for src in self.spans.iter().filter(|s| !s.write) {
            let b = &src.base;
            let _ = writeln!(
                lx.body,
                "  {b}before = icmp ule i64 {b}end, {dst}start
  {b}after = icmp ule i64 {dst}end, {b}start
  {b}apart = or i1 {b}before, {b}after
  {b}safe = and i1 {b}apart, {ok}"
            );
            ok = format!("{b}safe");
        }
        let _ = writeln!(
            lx.body,
            "  %{id}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}serial = icmp eq i8 %{id}mode, 0
  %{id}reuse = and i1 %{id}serial, {ok}
  br i1 %{id}reuse, label %{id}cached, label %{id}ordered, !prof !5"
        );
    }

    pub(super) fn pointer(&self, lx: &mut Lx<'_>, addr: V, me: &str) -> String {
        let (k, d) = self.offsets[&addr];
        let s = &self.spans[k];
        let _ = writeln!(
            lx.body,
            "  {me}mem = getelementptr i8, ptr {}, i64 {}",
            s.base,
            d - s.lo
        );
        format!("{me}mem")
    }

    pub(super) fn previous(&mut self, addr: V, me: &str) -> Option<String> {
        use std::collections::btree_map::Entry;
        match self.saved.entry(self.offsets[&addr]) {
            Entry::Occupied(e) => Some(e.get().clone()),
            Entry::Vacant(e) => {
                e.insert(format!("{me}src"));
                None
            }
        }
    }
}
