//! Make a small, often-called leaf visible in its caller's LLVM module.
//! Keep the public entry in the leaf's own module for dispatch and other callers.

use super::*;

/// A normal entry to this function has no possible result except EXIT_RET.
/// In particular, reject guard exits, polls, traps, nested calls, counting
/// and helpers that could observe the Context. The scalar x87 rounding
/// helper takes only numeric operands and cannot inspect the call stack.
fn eligible(r: &Region) -> bool {
    if r.split || r.blocks.len() > 8 || !r.entries.iter().any(|&(pc, _)| pc == r.pc) {
        return false;
    }
    let mut returns = false;
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        match op {
            Op::Const(_)
            | Op::Param(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..)
            | Op::Load { .. }
            | Op::Store { .. } => {}
            Op::X87(_) if !op.is_helper() => {}
            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) if e.poll.is_none() => {}
            Op::Br(Target::Out(x)) | Op::BrIf(_, Target::Out(x)) if x.kind == EXIT_RET => {
                returns = true;
            }
            _ => return false,
        }
    }
    returns
}

/// Limit module growth to one repeated direct target and bound the cost
/// of cloning its body. Break ties by guest PC for stable cache keys.
pub(super) fn select<'a>(
    caller: &Region,
    by_pc: &HashMap<u32, &'a Region>,
    resolve: &dyn Fn(u32) -> Option<String>,
) -> Option<&'a Region> {
    if caller.split || caller.blocks.len() > 128 {
        return None;
    }
    let mut sites = std::collections::BTreeMap::new();
    for b in &caller.blocks {
        for op in &b.ops {
            match op {
                Op::Count(_) => return None,
                Op::Call(c) => {
                    if let Op::Const(pc) = b.ops[c.exit.pc as usize] {
                        *sites.entry(pc).or_insert(0usize) += 1;
                    }
                }
                _ => {}
            }
        }
    }
    let (_, leaf) = sites
        .into_iter()
        .filter_map(|(pc, n)| {
            if n < 2 || pc == caller.pc {
                return None;
            }
            let &r = by_pc.get(&pc)?;
            let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
            (cost <= 512 && n * cost <= 3072 && eligible(r)).then_some((n, r))
        })
        .max_by_key(|&(n, _)| n)?;
    // Only the ordinary tcc wrapper for this exact primary entry.
    (resolve(leaf.pc)? == format!("tcc_{:x}", leaf.pc)).then_some(leaf)
}

impl Lx<'_> {
    /// The normal call path has pushed the guest return address and
    /// committed its state. The trampoline check precedes the flags reset:
    /// a full stack or pending interrupt returns the target PC unchanged.
    /// The body cannot observe depth, so the wrapper's balanced increment
    /// and decrement cancel. Use the actual RET address even on an unwind.
    pub(super) fn call_leaf(&mut self, me: &str, pc: u32) {
        let from = self.cur.clone();
        let (run, join) = (self.fresh("leaf"), self.fresh("back"));
        let _ = writeln!(
            self.body,
            "  {me}room = call i32 @tcir_recursion_room(ptr %st)
  {me}ok = icmp ne i32 {me}room, 0
  br i1 {me}ok, label %{run}, label %{join}, !prof !5"
        );
        self.label(run.clone());
        self.store_state(S_FLAGS, "0");
        let _ = writeln!(
            self.body,
            "  {me}res = call i64 @t_{pc:x}(ptr %st, ptr %mem, i32 {pc})
  {me}ret = trunc i64 {me}res to i32
  br label %{join}"
        );
        self.label(join);
        let _ = writeln!(
            self.body,
            "  {me}r = phi i32 [ {pc}, %{from} ], [ {me}ret, %{run} ]"
        );
    }
}
